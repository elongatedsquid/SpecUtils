// Ported from: src/SpecFile_spe.cpp

//! IAEA SPE (`.spe`) and NCF ASCII spectrum file parser and writer, including
//! ORTEC RadEagle, FLIR identiFINDER, Kromek, PeakEasy multi-record, and NCF extensions.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use chrono::{Datelike, Timelike};

use crate::date_time::{DateParseEndianType, TimePoint, is_special, time_from_string};
use crate::energy_calibration::{
    EnergyCalType, EnergyCalibration, fullrangefraction_coef_to_polynomial,
};
use crate::location::{GeographicPoint, LocationState, StateType};
use crate::parse_utils::{float_to_i32, valid_latitude, valid_longitude};
use crate::spec_file::SpecFile;
use crate::spec_file::analysis::{DetectorAnalysis, DetectorAnalysisResult};
use crate::spec_file::enums::{DetectorType, SourceType, cleanup_flags};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    convert_from_utf16_to_utf8, icontains, iends_with, ireplace_all, is_c_space, istarts_with,
    parse_double, parse_float, parse_int, split, split_to_floats, starts_with, to_upper_ascii,
    trim, trim_copy,
};

const MAX_LINE_LEN: usize = 64 * 1024;

fn remove_label(line: &str) -> String {
    match line.find(':') {
        Some(pos) if pos + 1 < line.len() => trim_copy(&line[(pos + 1)..]),
        _ => line.to_owned(),
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

fn read_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0usize;
    while total < buf.len() {
        match reader.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

/// Parses one `f32` from `s` matching C++ `std::stringstream >> float` semantics.
fn parse_sstream_f32(s: &str) -> Option<(f32, &str)> {
    let bytes = s.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() && is_c_space(bytes[start]) {
        start += 1;
    }
    if start >= bytes.len() {
        return None;
    }

    let mut i = start;
    if matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }

    let mut has_digits = false;
    let mut has_nonzero = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digits = true;
        if bytes[i] != b'0' {
            has_nonzero = true;
        }
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            has_digits = true;
            if bytes[i] != b'0' {
                has_nonzero = true;
            }
            i += 1;
        }
    }
    if !has_digits {
        return None;
    }

    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        i += 1;
        if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return None;
        }
    }

    let token = &s[start..i];
    let val: f32 = token.parse().ok()?;
    if val.is_infinite() || (val == 0.0 && has_nonzero) {
        return None;
    }
    Some((val, &s[i..]))
}

fn parse_two_sstream_floats(line: &str) -> Option<(f32, f32)> {
    let (first, rest) = parse_sstream_f32(line)?;
    let (second, _) = parse_sstream_f32(rest)?;
    Some((first, second))
}

fn write_spe_float<W: Write>(output: &mut W, val: f32) -> std::io::Result<()> {
    if val.is_nan() {
        output.write_all(b"nan")
    } else if val.is_infinite() {
        if val.is_sign_positive() {
            output.write_all(b"inf")
        } else {
            output.write_all(b"-inf")
        }
    } else if val == 0.0 {
        output.write_all(b"0")
    } else if val.abs() >= 1.0e12_f32 || val.abs() < 1.0e-5_f32 {
        write!(output, "{val:e}")
    } else {
        write!(output, "{val}")
    }
}

/// Buffered, seekable line reader matching C++ `SpecUtils::safe_get_line` EOF/failbit semantics.
struct SeekableLineReader<'a, R: Read + Seek> {
    reader: BufReader<&'a mut R>,
    eof_reached: bool,
}

impl<'a, R: Read + Seek> SeekableLineReader<'a, R> {
    fn new(inner: &'a mut R) -> Self {
        Self {
            reader: BufReader::new(inner),
            eof_reached: false,
        }
    }

    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.eof_reached = false;
        self.reader.seek(pos)
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> std::io::Result<()> {
        self.reader.read_exact(buf)
    }

    fn next_line_str(&mut self, out: &mut String, max_length: usize) -> std::io::Result<bool> {
        let mut bytes = Vec::new();
        out.clear();
        if self.eof_reached {
            return Ok(false);
        }

        loop {
            if max_length != 0 && bytes.len() >= max_length {
                break;
            }
            let buf = self.reader.fill_buf()?;
            if buf.is_empty() {
                self.eof_reached = true;
                break;
            }
            let b = buf[0];
            self.reader.consume(1);

            match b {
                b'\r' => {
                    let next = self.reader.fill_buf()?;
                    if next.first() == Some(&b'\n') {
                        self.reader.consume(1);
                    }
                    break;
                }
                b'\n' => {
                    break;
                }
                _ => {
                    bytes.push(b);
                    if max_length != 0 && bytes.len() == max_length {
                        let next = self.reader.fill_buf()?;
                        if next.is_empty() {
                            self.eof_reached = true;
                        } else if next[0] == b'\r' {
                            self.reader.consume(1);
                            let after_cr = self.reader.fill_buf()?;
                            if after_cr.first() == Some(&b'\n') {
                                self.reader.consume(1);
                            }
                        } else if next[0] == b'\n' {
                            self.reader.consume(1);
                        }
                        break;
                    }
                }
            }
        }

        match String::from_utf8(bytes) {
            Ok(s) => *out = s,
            Err(e) => *out = String::from_utf8_lossy(e.as_bytes()).into_owned(),
        }
        Ok(true)
    }
}

fn burn_through_section<R: Read + Seek>(
    reader: &mut SeekableLineReader<'_, R>,
    line: &mut String,
    skip_getline: &mut bool,
) -> std::result::Result<(), ()> {
    while reader.next_line_str(line, MAX_LINE_LEN).map_err(|_| ())? {
        trim(line);
        if starts_with(line, "$") {
            *skip_getline = true;
            return Ok(());
        }
    }
    Ok(())
}

struct RecordState {
    meas: Measurement,
    location: Option<LocationState>,
    neutrons_were_cps: bool,
    cal_coeffs: Vec<f32>,
    bin_to_energy: Vec<(i32, f32)>,
    deviation_pairs: Vec<(f32, f32)>,
}

impl RecordState {
    fn new() -> Self {
        Self {
            meas: Measurement::new(),
            location: None,
            neutrons_were_cps: false,
            cal_coeffs: Vec::new(),
            bin_to_energy: Vec::new(),
            deviation_pairs: Vec::new(),
        }
    }

    fn finalize_into(mut self, measurements: &mut Vec<Arc<Measurement>>) {
        let nchannel = self.meas.num_gamma_channels();

        if nchannel > 1 {
            while self.cal_coeffs.last() == Some(&0.0_f32) {
                self.cal_coeffs.pop();
            }

            if !self.cal_coeffs.is_empty() {
                let mut newcal = EnergyCalibration::new();
                match newcal.set_polynomial(nchannel, &self.cal_coeffs, &self.deviation_pairs) {
                    Ok(()) => {
                        self.meas.energy_calibration = Arc::new(newcal);
                        if !self.bin_to_energy.is_empty() {
                            self.meas.parse_warnings.push(
                                "A lower channel energy calibration was also specified in file, but not used."
                                    .to_owned(),
                            );
                        }
                    }
                    Err(e) => {
                        self.meas
                            .parse_warnings
                            .push(format!("Energy cal provided invalid: {e}"));
                    }
                }
            }

            if !self.bin_to_energy.is_empty() && !self.meas.energy_calibration.valid() {
                let lower_res: std::result::Result<(), String> = (|| {
                    let nlower = self.bin_to_energy.len();
                    if nchannel != nlower && (nchannel + 1) != nlower {
                        return Err(format!(
                            "Invalid number of lower channel energies ({nlower}) for {nchannel} gamma channels."
                        ));
                    }

                    let mut prev_chan_num = self.bin_to_energy[0].0.wrapping_sub(1);
                    let mut lower_energies = Vec::with_capacity(nlower);
                    for &(chan_num, energy) in &self.bin_to_energy {
                        if chan_num != prev_chan_num.wrapping_add(1) {
                            return Err(format!(
                                "Channels not in increasing number ({chan_num} follows {prev_chan_num})"
                            ));
                        }
                        prev_chan_num = chan_num;
                        lower_energies.push(energy);
                    }

                    let mut newcal = EnergyCalibration::new();
                    newcal
                        .set_lower_channel_energy(nchannel, lower_energies)
                        .map_err(|e| e.to_string())?;
                    self.meas.energy_calibration = Arc::new(newcal);
                    Ok(())
                })();

                if let Err(err_msg) = lower_res {
                    self.meas
                        .parse_warnings
                        .push(format!("Invalid lower channel energies: {err_msg}"));

                    let num = self.bin_to_energy.len();
                    if num > 0 {
                        let mut remark = String::from("Calibration in file from:");
                        for (i, &(bin, energy)) in self.bin_to_energy.iter().enumerate().take(5) {
                            let sep = if i > 0 { ", " } else { " " };
                            let _ = write!(remark, "{sep}bin {bin}->{energy} keV");
                        }
                        if num > 5 {
                            remark.push_str(" ... ");
                            for (i, &(bin, energy)) in
                                self.bin_to_energy.iter().enumerate().skip(num - 5)
                            {
                                let sep = if i > 0 { ", " } else { " " };
                                let _ = write!(remark, "{sep}bin {bin}->{energy} keV");
                            }
                        }
                        self.meas.remarks.push(remark);
                    }
                }
            }
        }

        if self.neutrons_were_cps {
            if self.meas.real_time > 0.0_f32 {
                self.meas.neutron_counts_sum *= f64::from(self.meas.real_time);
                for count in &mut self.meas.neutron_counts {
                    *count *= self.meas.real_time;
                }
            } else {
                self.meas.remarks.push(
                    "Neutron counts is in counts per second (real time was zero, so could not determine gross counts)"
                        .to_owned(),
                );
            }
        }

        if let Some(loc) = self.location {
            self.meas.location = Some(Arc::new(loc));
        }

        if nchannel > 0 {
            measurements.push(Arc::new(self.meas));
        }
    }
}

impl SpecFile {
    /// Loads an IAEA SPE (or NCF) spectrum file from disk, handling ASCII, UTF-8 BOM, and
    /// UTF-16 LE/BE BOM encodings.
    // Ported from: src/SpecFile_spe.cpp:SpecFile::load_iaea_file
    pub fn load_iaea_file(&mut self, filename: &str) -> bool {
        self.reset();

        let Ok(mut file) = File::open(filename) else {
            return false;
        };

        let mut first_bytes = [0u8; 7];
        let Ok(nfirst_bytes) = read_up_to(&mut file, &mut first_bytes) else {
            return false;
        };

        if file.seek(SeekFrom::Start(0)).is_err() {
            return false;
        }

        if nfirst_bytes < 4 {
            return false;
        }

        let is_ncf = first_bytes[0] == b'E'
            && first_bytes[1] == b'X'
            && first_bytes[2] == b'P'
            && first_bytes[3] == b'T'
            && first_bytes[4] == b'I'
            && first_bytes[5] == b'D'
            && first_bytes[6] == b':';

        let mut is_ascii = first_bytes[0] == b'$';

        let is_utf8 = first_bytes[0] == 0xEF
            && first_bytes[1] == 0xBB
            && first_bytes[2] == 0xBF
            && first_bytes[3] == b'$';

        let is_utf16_big_endian =
            first_bytes[0] == 0xFE && first_bytes[1] == 0xFF && first_bytes[3] == b'$';

        let is_utf16_little_endian =
            first_bytes[0] == 0xFF && first_bytes[1] == 0xFE && first_bytes[2] == b'$';

        if !is_ncf && !is_ascii && !is_utf8 && !is_utf16_big_endian && !is_utf16_little_endian {
            if !first_bytes[0].is_ascii_alphanumeric()
                || !first_bytes[1].is_ascii_alphanumeric()
                || !first_bytes[2].is_ascii_alphanumeric()
                || !first_bytes[3].is_ascii_alphanumeric()
            {
                return false;
            }

            let Ok(eof_pos) = file.seek(SeekFrom::End(0)) else {
                return false;
            };
            if file.seek(SeekFrom::Start(0)).is_err() || eof_pos == 0 {
                return false;
            }

            let read_len = (eof_pos as usize).min(1024);
            let mut headerdata = vec![0u8; read_len];
            let Ok(nread) = read_up_to(&mut file, &mut headerdata) else {
                return false;
            };
            headerdata.truncate(nread);
            if file.seek(SeekFrom::Start(0)).is_err() {
                return false;
            }

            is_ascii = contains_bytes(&headerdata, b"$DATA:")
                && contains_bytes(&headerdata, b"$MEAS_TIM:");
            if !is_ascii {
                return false;
            }
        }

        let loaded = if is_ascii || is_utf8 || is_ncf {
            if is_utf8 && file.seek(SeekFrom::Start(3)).is_err() {
                return false;
            }
            self.load_from_iaea(&mut file)
        } else if is_utf16_big_endian || is_utf16_little_endian {
            let Ok(eof_pos) = file.seek(SeekFrom::End(0)) else {
                return false;
            };
            if file.seek(SeekFrom::Start(2)).is_err() {
                return false;
            }
            let filelen = eof_pos as usize;
            if filelen > 1024 * 1024 || filelen <= 256 {
                return false;
            }

            let content_len_bytes = (filelen - 2) + (filelen % 2);
            let mut raw_data = vec![0u8; content_len_bytes];
            if file.read_exact(&mut raw_data[..(filelen - 2)]).is_err() {
                return false;
            }

            let mut code_units = Vec::with_capacity(content_len_bytes / 2);
            for &[b0, b1] in raw_data.as_chunks::<2>().0 {
                let unit = if is_utf16_little_endian {
                    u16::from_le_bytes([b0, b1])
                } else {
                    u16::from_be_bytes([b0, b1])
                };
                code_units.push(unit);
            }

            let utf8_str = convert_from_utf16_to_utf8(&code_units);
            let mut cursor = Cursor::new(utf8_str.into_bytes());
            self.load_from_iaea(&mut cursor)
        } else {
            false
        };

        if loaded {
            self.filename = filename.to_owned();
        }

        loaded
    }

    /// Parses an IAEA SPE (or NCF) spectrum from a seekable reader.
    ///
    /// On failure, resets `self` and seeks `istr` back to its original position.
    // Ported from: src/SpecFile_spe.cpp:SpecFile::load_from_iaea
    pub fn load_from_iaea<R: Read + Seek>(&mut self, istr: &mut R) -> bool {
        let Ok(orig_pos) = istr.stream_position() else {
            return false;
        };

        self.reset();

        if self.load_from_iaea_impl(istr, orig_pos).is_err() {
            let _ = istr.seek(SeekFrom::Start(orig_pos));
            self.reset();
            return false;
        }

        true
    }

    fn load_from_iaea_impl<R: Read + Seek>(
        &mut self,
        istr: &mut R,
        orig_pos: u64,
    ) -> std::result::Result<(), ()> {
        let mut reader = SeekableLineReader::new(istr);
        let mut line = String::new();

        while reader
            .next_line_str(&mut line, MAX_LINE_LEN)
            .map_err(|_| ())?
        {
            trim(&mut line);
            if !line.is_empty() {
                break;
            }
        }

        let mut is_ncf = false;

        if line.is_empty() || !line.starts_with('$') {
            let eof_pos = reader.seek(SeekFrom::End(0)).map_err(|_| ())?;
            reader.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;
            let filesize = eof_pos.saturating_sub(orig_pos) as usize;
            let headerdata_size = 2048usize.min(filesize + 1);
            let to_read = headerdata_size.saturating_sub(1);
            let mut headerdata = vec![0u8; to_read];
            if to_read > 0 {
                reader.read_exact(&mut headerdata).map_err(|_| ())?;
            }
            reader.seek(SeekFrom::Start(0)).map_err(|_| ())?;

            is_ncf = contains_bytes(&headerdata, b"EXPTID:")
                && contains_bytes(&headerdata, b"SAMPID:")
                && contains_bytes(&headerdata, b"DATA:");

            if (!contains_bytes(&headerdata, b"$DATE_MEA:")
                || !contains_bytes(&headerdata, b"$DATA:"))
                && !is_ncf
            {
                return Err(());
            }
        }

        let mut skip_getline = false;
        let mut anaresult: Option<DetectorAnalysis> = None;
        let mut rec = RecordState::new();

        let mut first_iter = true;
        while first_iter
            || skip_getline
            || reader
                .next_line_str(&mut line, MAX_LINE_LEN)
                .map_err(|_| ())?
        {
            first_iter = false;
            trim(&mut line);
            to_upper_ascii(&mut line);
            skip_getline = false;

            if is_ncf && !line.is_empty() && !line.starts_with('$') {
                line.insert(0, '$');
            }

            if starts_with(&line, "$DATA:") {
                let mut sum = 0.0_f64;
                let mut channel_data: Vec<f32> = Vec::new();

                if !is_ncf {
                    if !reader
                        .next_line_str(&mut line, MAX_LINE_LEN)
                        .map_err(|_| ())?
                    {
                        return Err(());
                    }

                    trim(&mut line);
                    let channelstrs = split(&line, " \t,");

                    let mut firstchannel = 0i32;
                    let mut lastchannel = 0i32;
                    if channelstrs.len() == 2 {
                        if let (Some(fc), Some(lc)) =
                            (parse_int(&channelstrs[0]), parse_int(&channelstrs[1]))
                        {
                            firstchannel = fc;
                            lastchannel = lc;
                        }
                    } else {
                        self.parse_warnings.push(
                            "Error reading DATA section of IAEA file, unexpected number of fields in first line."
                                .to_owned(),
                        );
                    }

                    if firstchannel < lastchannel
                        && firstchannel >= 0
                        && (lastchannel - firstchannel) < (65536 + 2)
                    {
                        channel_data.reserve((lastchannel - firstchannel) as usize + 1);
                    }
                }

                let mut num_cd_error = 0i32;
                let mut num_cd_error_current = 0i32;
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);

                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }

                    if line.is_empty() {
                        continue;
                    }

                    let mut linevalues = Vec::new();
                    let ok = split_to_floats(&line, &mut linevalues);

                    if !ok {
                        num_cd_error += 1;
                        num_cd_error_current += 1;

                        if num_cd_error < 2 {
                            let mut msg = format!(
                                "Error converting channel data to counts for line: '{line}'"
                            );
                            if msg.len() > 1023 {
                                crate::string_algo::utf8_limit_str_size(&mut msg, 1023);
                            }
                            rec.meas.parse_warnings.push(msg);
                        }

                        if num_cd_error_current > 1 {
                            rec.meas
                                .parse_warnings
                                .push("$DATA section seems to be improperly terminated".to_owned());
                            break;
                        }

                        continue;
                    }

                    num_cd_error_current = 0;

                    for &v in &linevalues {
                        sum += f64::from(v);
                    }
                    channel_data.extend_from_slice(&linevalues);
                }

                rec.meas.gamma_counts = Some(Arc::new(channel_data));
                rec.meas.gamma_count_sum = sum;
            } else if starts_with(&line, "$MEAS_TIM:") {
                if !reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    return Err(());
                }
                let fields = split(&line, " \t,");
                if fields.len() == 2 {
                    rec.meas.live_time = parse_float(&fields[0]).unwrap_or(0.0);
                    rec.meas.real_time = parse_float(&fields[1]).unwrap_or(0.0);
                    if rec.meas.real_time <= f32::EPSILON {
                        rec.meas.real_time = rec.meas.live_time;
                    }
                } else {
                    self.parse_warnings.push(
                        "Error reading MEAS_TIM section of IAEA file, unexpected number of fields."
                            .to_owned(),
                    );
                }
            } else if starts_with(&line, "$DATE_MEA:") {
                if !reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    return Err(());
                }

                trim(&mut line);
                rec.meas.start_time =
                    time_from_string(line.clone(), DateParseEndianType::MiddleEndianFirst);
            } else if starts_with(&line, "$SPEC_ID:") {
                let mut remark = String::new();
                let mut num_unlabeled_spec_id_lines = 0usize;

                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }

                    if line.is_empty() {
                        continue;
                    }

                    if starts_with(&line, "RE ") {
                        if icontains(&line, "SGA") {
                            self.remarks
                                .push("Detector has under water option".to_owned());
                        }
                        self.manufacturer = "Ortec".to_owned();
                        self.instrument_model = format!("RadEagle {}", &line[3..]);
                        self.instrument_type = "RadionuclideIdentifier".to_owned();
                    } else if starts_with(&line, "SN#") {
                        self.instrument_id = trim_copy(&line[3..]);
                    } else if starts_with(&line, "HW#") {
                        let rest = &line[3..];
                        let mut hw = String::new();
                        if let Some(hw_pos) = rest.find("HW") {
                            let mut s = &rest[(hw_pos + 2)..];
                            if let Some(pos) = s.find("SW") {
                                s = &s[..pos];
                            }
                            hw = trim_copy(s);
                        }

                        let mut sw = String::new();
                        if let Some(sw_pos) = rest.find("SW") {
                            let mut s = &rest[(sw_pos + 2)..];
                            if let Some(pos) = s.find("HW") {
                                s = &s[..pos];
                            }
                            sw = trim_copy(s);
                        }

                        if !hw.is_empty() {
                            self.component_versions
                                .push(("HardwareVersion".to_owned(), hw));
                        }
                        if !sw.is_empty() {
                            self.component_versions
                                .push(("SoftwareVersion".to_owned(), sw));
                        }
                    } else {
                        num_unlabeled_spec_id_lines += 1;
                        if !remark.is_empty() {
                            remark.push(' ');
                        }
                        remark.push_str(&line);
                    }
                }

                if num_unlabeled_spec_id_lines == 1 {
                    rec.meas.title.push_str(&remark);
                } else if !remark.is_empty() {
                    self.remarks.push(remark);
                }
            } else if starts_with(&line, "$ENER_FIT:") || starts_with(&line, "$GAIN_OFFSET_XIA:") {
                if !starts_with(&line, "$GAIN_OFFSET_XIA:") || rec.cal_coeffs.is_empty() {
                    if !reader
                        .next_line_str(&mut line, MAX_LINE_LEN)
                        .map_err(|_| ())?
                    {
                        return Err(());
                    }
                    trim(&mut line);
                    if !split_to_floats(&line, &mut rec.cal_coeffs) {
                        rec.cal_coeffs.clear();
                    }
                } else {
                    let _ = reader
                        .next_line_str(&mut line, MAX_LINE_LEN)
                        .map_err(|_| ())?;
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        continue;
                    }
                }
            } else if starts_with(&line, "$MCA_CAL:") || starts_with(&line, "$NONLIN_ENER_FIT:") {
                if reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    let npar = parse_int(&line).unwrap_or(0);

                    if !line.is_empty()
                        && npar >= 1
                        && reader
                            .next_line_str(&mut line, MAX_LINE_LEN)
                            .map_err(|_| ())?
                    {
                        trim(&mut line);

                        if iends_with(&line, "kev") {
                            line.truncate(line.len() - 3);
                            trim(&mut line);
                        }

                        let success = split_to_floats(&line, &mut rec.cal_coeffs);
                        if !success {
                            rec.cal_coeffs.clear();
                        }

                        let all_zeros = rec
                            .cal_coeffs
                            .iter()
                            .all(|&c| f64::from(c.abs()) < 1.0e-8_f64);

                        if !all_zeros && rec.cal_coeffs.len() != (npar as usize) {
                            self.parse_warnings.push(format!(
                                "Unexpected number of calibration parameters in IAEA file, expected {npar} found {}",
                                rec.cal_coeffs.len()
                            ));
                        }
                    }
                }
            } else if is_ncf && starts_with(&line, "$GAIN:") {
                if rec.cal_coeffs.len() < 2 {
                    rec.cal_coeffs.resize(2, 0.0_f32);
                }
                let valuestr = remove_label(&line);
                rec.cal_coeffs[1] = parse_float(&valuestr).ok_or(())?;
            } else if is_ncf && starts_with(&line, "$ZERO:") {
                if rec.cal_coeffs.is_empty() {
                    rec.cal_coeffs.resize(1, 0.0_f32);
                }
                let valuestr = remove_label(&line);
                rec.cal_coeffs[0] = parse_float(&valuestr).ok_or(())?;
            } else if is_ncf && starts_with(&line, "$OPTQUAD:") {
                if rec.cal_coeffs.len() < 3 {
                    rec.cal_coeffs.resize(3, 0.0_f32);
                }
                let valuestr = remove_label(&line);
                rec.cal_coeffs[2] = parse_float(&valuestr).ok_or(())?;
            } else if starts_with(&line, "$SPEC_CAL:") {
                if !reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    return Err(());
                }
                trim(&mut line);

                if starts_with(&line, "$") {
                    skip_getline = true;
                    continue;
                }

                let mut parts = Vec::new();
                if split_to_floats(&line, &mut parts) && parts.len() >= 2 {
                    rec.cal_coeffs = parts;
                }
            } else if is_ncf && starts_with(&line, "$RLTIME:") {
                let valuestr = remove_label(&line);
                rec.meas.real_time = parse_float(&valuestr).ok_or(())?;
            } else if is_ncf && starts_with(&line, "$LIVTIM:") {
                let valuestr = remove_label(&line);
                rec.meas.live_time = parse_float(&valuestr).ok_or(())?;
            } else if is_ncf && starts_with(&line, "$STARTDATE:") {
                let valuestr = remove_label(&line);
                rec.meas.start_time =
                    time_from_string(valuestr, DateParseEndianType::MiddleEndianFirst);
            } else if is_ncf && starts_with(&line, "$EXPTID:") {
                self.remarks
                    .push(format!("EXPTID: {}", remove_label(&line)));
            } else if is_ncf && starts_with(&line, "$GEOM:") {
                self.remarks.push(format!("GEOM: {}", remove_label(&line)));
            } else if is_ncf && starts_with(&line, "$SAMPID:") {
                rec.meas.title = remove_label(&line);
            } else if is_ncf && starts_with(&line, "$FILENAME:") {
                self.remarks
                    .push(format!("FILENAME: {}", remove_label(&line)));
            } else if is_ncf && starts_with(&line, "$MCA:") {
                self.instrument_id = remove_label(&line);
            } else if starts_with(&line, "$GPS:") {
                let mut speed = f32::NAN;
                let mut longitude = f64::NAN;
                let mut latitude = f64::NAN;

                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }

                    let valuestr = match line.find('=') {
                        Some(pos) if pos + 1 < line.len() => trim_copy(&line[(pos + 1)..]),
                        _ => String::new(),
                    };

                    if starts_with(&line, "Lon=") {
                        longitude = parse_double(&valuestr).unwrap_or(f64::NAN);
                    } else if starts_with(&line, "Lat=") {
                        latitude = parse_double(&valuestr).unwrap_or(f64::NAN);
                    } else if starts_with(&line, "Speed=") {
                        speed = parse_float(&valuestr).unwrap_or(f32::NAN);
                    } else if !line.is_empty() {
                        self.remarks.push(line.clone());
                    }
                }

                if !speed.is_nan() || (valid_longitude(longitude) && valid_latitude(latitude)) {
                    let loc = rec.location.get_or_insert_with(|| LocationState {
                        state_type: StateType::Instrument,
                        ..LocationState::default()
                    });
                    loc.speed = speed;
                    if valid_longitude(longitude) && valid_latitude(latitude) {
                        loc.geo_location = Some(Arc::new(GeographicPoint {
                            longitude,
                            latitude,
                            ..GeographicPoint::default()
                        }));
                    }
                }
            } else if starts_with(&line, "$GPS_COORDINATES:") {
                if reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    self.remarks.push(format!("GPS Coordinates: {line}"));
                }
            } else if starts_with(&line, "$NEUTRONS:") {
                if !reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    return Err(());
                }
                trim(&mut line);
                if let Some(val) = parse_float(&line) {
                    rec.meas.neutron_counts.push(val);
                    rec.meas.neutron_counts_sum += f64::from(val);
                    rec.meas.contained_neutron = true;
                } else {
                    self.parse_warnings
                        .push(format!("Error parsing neutron counts from line: {line}"));
                }
            } else if starts_with(&line, "$NEUTRONS_LIVETIME:") {
                if !reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    return Err(());
                }
                trim(&mut line);
                rec.meas.remarks.push(format!("Neutron Live Time: {line}"));
            } else if starts_with(&line, "$NEUTRON_CPS:") {
                if !reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    return Err(());
                }
                trim(&mut line);
                if let Some(val) = parse_float(&line) {
                    rec.neutrons_were_cps = true;
                    rec.meas.neutron_counts.push(val);
                    rec.meas.neutron_counts_sum += f64::from(val);
                    rec.meas.contained_neutron = true;
                } else {
                    self.parse_warnings
                        .push(format!("Error parsing neutron cps from line: {line}"));
                }
            } else if starts_with(&line, "COMMENT:") {
                if let Some(pos) = line.find(':')
                    && pos + 1 != line.len()
                {
                    let trimmed = trim_copy(&line[(pos + 1)..]);
                    if !trimmed.is_empty() {
                        rec.meas.remarks.push(trimmed);
                    }
                }
            } else if starts_with(&line, "$SPEC_REM:") || starts_with(&line, "$COMMENT:") {
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    if !line.is_empty() {
                        rec.meas.remarks.push(line.clone());
                    }
                }
            } else if starts_with(&line, "$ROI:") {
                burn_through_section(&mut reader, &mut line, &mut skip_getline)?;
            } else if starts_with(&line, "$ROI_INFO:") {
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    if !line.is_empty() {
                        let mut parts = Vec::new();
                        split_to_floats(&line, &mut parts);
                        if parts.len() > 7 {
                            let to_int = |val: f32| float_to_i32(val.trunc());
                            let roinum = to_int(parts[0]);
                            let startbin = to_int(parts[1]);
                            let endbin = to_int(parts[2]);
                            let meanbin = parts[3];
                            let fwhmbins = parts[4];
                            let roiarea = to_int(parts[5]);
                            let peakarea = to_int(parts[6]);
                            let areauncert = to_int(parts[7]);

                            rec.meas.remarks.push(format!(
                                "ROI in file: {{ \"roinum\": {roinum}, \"startbin\": {startbin}, \
                                 \"endbin\": {endbin}, \"meanbin\": {meanbin:.2}, \"fwhmbins\": {fwhmbins:.2}, \
                                 \"roiarea\": {roiarea}, \"peakarea\": {peakarea}, \
                                 \"peakareauncert\": {areauncert} }}"
                            ));
                        }
                    }
                }
            } else if starts_with(&line, "$ENER_DATA:")
                || starts_with(&line, "$MCA_CAL_DATA:")
                || starts_with(&line, "$ENER_TABLE:")
            {
                if reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    while reader
                        .next_line_str(&mut line, MAX_LINE_LEN)
                        .map_err(|_| ())?
                    {
                        trim(&mut line);
                        if starts_with(&line, "$") {
                            skip_getline = true;
                            break;
                        }
                        if !line.is_empty() {
                            let mut parts = Vec::new();
                            split_to_floats(&line, &mut parts);
                            if parts.len() == 2 {
                                let bin = float_to_i32(parts[0]);
                                let energy = parts[1];
                                if (0..131_072).contains(&bin)
                                    && (0.0_f32..3_000_000.0_f32).contains(&energy)
                                {
                                    rec.bin_to_energy.push((bin, energy));
                                }
                            }
                        }
                    }
                }
            } else if starts_with(&line, "$SHAPE_CAL:")
                || starts_with(&line, "$PEAKLABELS:")
                || starts_with(&line, "$CAMBIO:")
            {
                burn_through_section(&mut reader, &mut line, &mut skip_getline)?;
            } else if starts_with(&line, "$APPLICATION_ID:") {
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    if !line.is_empty() {
                        self.remarks.push(line.clone());
                    }
                }
            } else if starts_with(&line, "$DEVICE_ID:") {
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }

                    if icontains(&line, "identiFINDER") {
                        if icontains(&line, "LG") {
                            self.detector_type = DetectorType::IdentiFinderLaBr3;
                            self.instrument_model = line.clone();
                            self.manufacturer = "FLIR".to_owned();
                            if icontains(&line, "LGH") {
                                rec.meas.contained_neutron = true;
                            }
                        } else if icontains(&line, "NG") {
                            self.detector_type = DetectorType::IdentiFinderNG;
                            self.instrument_model = line.clone();
                            self.manufacturer = "FLIR".to_owned();
                            if icontains(&line, "NGH") {
                                rec.meas.contained_neutron = true;
                            }
                        } else if icontains(&line, "T1") || icontains(&line, "T2") {
                            self.detector_type = DetectorType::IdentiFinderTungsten;
                            self.instrument_model = line.clone();
                            self.manufacturer = "FLIR".to_owned();
                        } else {
                            self.instrument_model = line.clone();
                            self.manufacturer = "FLIR".to_owned();
                            self.detector_type = DetectorType::IdentiFinderUnknown;
                        }
                    } else if istarts_with(&line, "SN#") {
                        let trimmed = trim_copy(&line[3..]);
                        if !trimmed.is_empty() {
                            self.instrument_id = trimmed;
                        }
                    } else {
                        self.remarks.push(line.clone());
                    }
                }
            } else if starts_with(&line, "$FLIR_DATASET_NUMBER:") {
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    if !line.is_empty() {
                        self.remarks.push(format!("FLIR DATSET NUMBER: {line}"));
                    }
                }
            } else if starts_with(&line, "$FLIR_GAMMA_DETECTOR_INFORMATION:") {
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    if !line.is_empty() {
                        self.remarks
                            .push(format!("GAMMA DETECTOR INFORMATION: {line}"));
                    }
                }
            } else if starts_with(&line, "$FLIR_NEUTRON_DETECTOR_INFORMATION:") {
                rec.meas.contained_neutron = true;
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    if !line.is_empty() {
                        self.remarks
                            .push(format!("NEUTRON DETECTOR INFORMATION: {line}"));
                    }
                }
            } else if starts_with(&line, "$FLIR_SPECTRUM_TYPE:") {
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    if icontains(&line, "IntrinsicActivity") {
                        rec.meas.source_type = SourceType::IntrinsicActivity;
                    } else if icontains(&line, "Measurement") {
                        rec.meas.source_type = SourceType::Foreground;
                    }
                }
            } else if starts_with(&line, "$FLIR_REACHBACK:") {
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    if !line.is_empty() {
                        self.remarks.push(format!("Reachback url: {line}"));
                    }
                }
            } else if starts_with(&line, "$FLIR_DOSE_RATE_SWMM:") {
                let mut remark = String::new();
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    if !line.is_empty() {
                        if !remark.is_empty() {
                            remark.push_str(", ");
                        }
                        remark.push_str(&line);
                    }
                }
                if !remark.is_empty() {
                    self.remarks.push(format!("Dose information: {remark}"));
                }
            } else if starts_with(&line, "$FLIR_ANALYSIS_RESULTS:") {
                let mut analines = Vec::new();
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    if !line.is_empty() {
                        analines.push(line.clone());
                    }
                }

                if analines.is_empty() {
                    continue;
                }

                let Some(numresults) = parse_int(&analines[0]) else {
                    continue;
                };
                if numresults <= 0 {
                    continue;
                }

                let numresults_u = numresults as usize;
                if analines.len() != (1 + 4 * numresults_u) {
                    let remark = analines.join(", ");
                    self.remarks.push(format!(
                        "FLIR_ANALYSIS_RESULTS not in expected format: {remark}"
                    ));
                    continue;
                }

                let ana = anaresult.get_or_insert_with(DetectorAnalysis::new);
                for ananum in 0..numresults_u {
                    let mut result = DetectorAnalysisResult::new();
                    result.nuclide = analines[1 + 4 * ananum].clone();
                    result.nuclide_type = analines[2 + 4 * ananum].clone();
                    result.id_confidence = analines[4 + 4 * ananum].clone();
                    result.remark = analines[3 + 4 * ananum].clone();
                    ana.results.push(result);
                }
            } else if starts_with(&line, "$DOSE_RATE:") {
                if !reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    return Err(());
                }

                trim(&mut line);
                skip_getline = starts_with(&line, "$");

                if let Some(dose_rate) = parse_float(&line) {
                    rec.meas.dose_rate = dose_rate;
                } else {
                    self.parse_warnings
                        .push(format!("Error reading DOSE_RATE, line: {line}"));
                }
            } else if starts_with(&line, "$RADIONUCLIDES:") {
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }

                    if let Some(nuc_end) = line.find(['*', '[']) {
                        let mut result = DetectorAnalysisResult::new();
                        result.nuclide = line[..nuc_end].to_owned();

                        if let (Some(conf_start), Some(conf_end)) = (line.find('['), line.find(']'))
                            && conf_end > conf_start
                        {
                            result.id_confidence = line[(conf_start + 1)..conf_end].to_owned();
                        }
                        result.remark = line.clone();

                        let ana = anaresult.get_or_insert_with(DetectorAnalysis::new);
                        ana.results.push(result);
                    }
                }
            } else if starts_with(&line, "$SPEC_INTEGRAL:") {
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    if !line.is_empty() {
                        self.remarks.push(format!("SPEC_INTEGRAL: {line}"));
                    }
                }
            } else if starts_with(&line, "$IDENTIFY_PARAMETER:") {
                let mut calibcoefs: Vec<f32> = Vec::new();
                while !skip_getline
                    && reader
                        .next_line_str(&mut line, MAX_LINE_LEN)
                        .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }

                    let slope = icontains(&line, "Energieeichung_Steigung");
                    let offset = icontains(&line, "Energieeichung_Offset");
                    let quad = icontains(&line, "Energieeichung_Quadrat");
                    if (slope || offset || quad)
                        && reader
                            .next_line_str(&mut line, MAX_LINE_LEN)
                            .map_err(|_| ())?
                    {
                        trim(&mut line);
                        if starts_with(&line, "$") {
                            skip_getline = true;
                            break;
                        }

                        if slope {
                            if calibcoefs.len() < 2 {
                                calibcoefs.resize(2, 0.0_f32);
                            }
                            calibcoefs[1] = parse_float(&line).ok_or(())?;
                        } else if offset {
                            if calibcoefs.is_empty() {
                                calibcoefs.resize(1, 0.0_f32);
                            }
                            calibcoefs[0] = parse_float(&line).ok_or(())?;
                        } else if quad {
                            if calibcoefs.len() < 3 {
                                calibcoefs.resize(3, 0.0_f32);
                            }
                            calibcoefs[2] = parse_float(&line).ok_or(())?;
                        }
                    }
                }

                if !calibcoefs.is_empty() && rec.cal_coeffs.is_empty() {
                    rec.cal_coeffs = calibcoefs;
                }
            } else if starts_with(&line, "$NON_LINEAR_DEVIATIONS:") {
                let _ = reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?;
                trim(&mut line);

                let npairs_int = parse_int(&line).unwrap_or(0);
                let npairs = if npairs_int > 0 {
                    npairs_int as usize
                } else {
                    0
                };

                if line.is_empty() || npairs < 1 {
                    continue;
                }

                let mut pairs: Vec<(f32, f32)> = Vec::new();
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }

                    let Some((energy, deviation)) = parse_two_sstream_floats(&line) else {
                        pairs.clear();
                        break;
                    };
                    pairs.push((energy, deviation));
                }

                if pairs.len() == npairs {
                    rec.deviation_pairs = pairs;
                } else if npairs > 0 || !pairs.is_empty() {
                    self.parse_warnings.push(format!(
                        "Error parsing deviation pairs, expected {}, read in {}; not using",
                        npairs as i32,
                        pairs.len() as i32
                    ));
                }
            } else if starts_with(&line, "$ENDRECORD:") {
                let finished = std::mem::replace(&mut rec, RecordState::new());
                finished.finalize_into(&mut self.measurements);
            } else if starts_with(&line, "$RT:")
                || starts_with(&line, "$DT:")
                || starts_with(&line, "$TRANSFORMED_DATA:")
            {
                burn_through_section(&mut reader, &mut line, &mut skip_getline)?;
            } else if starts_with(&line, "$IDENTIFY_NUKLIDE:")
                || starts_with(&line, "$IDENTIFY_PEAKS:")
                || starts_with(&line, "$PRESETS:")
                || starts_with(&line, "$ICD_TYPE:")
                || starts_with(&line, "$TEMPERATURE:")
                || starts_with(&line, "$CPS:")
                || starts_with(&line, "$PEC_ID:")
            {
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }

                    if line == "Live Time"
                        && reader
                            .next_line_str(&mut line, MAX_LINE_LEN)
                            .map_err(|_| ())?
                    {
                        if starts_with(&line, "$") {
                            skip_getline = true;
                            break;
                        }
                        self.remarks
                            .push(format!("A preset live time of {line} was used"));
                    }
                }
            } else if starts_with(&line, "$FLIR_NEUTRON_SWMM:") {
                if !reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    break;
                }
                trim(&mut line);
                skip_getline = starts_with(&line, "$");
                if skip_getline {
                    continue;
                }

                let Some(neutron_live_time) = parse_float(&line) else {
                    self.parse_warnings
                        .push(format!("Failed to parse '{line}' as neutron live time"));
                    burn_through_section(&mut reader, &mut line, &mut skip_getline)?;
                    continue;
                };

                if !reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    break;
                }
                trim(&mut line);
                skip_getline = starts_with(&line, "$");
                if skip_getline {
                    continue;
                }

                let Some(neutron_counts) = parse_float(&line) else {
                    self.parse_warnings
                        .push(format!("Failed to parse '{line}' as neutron counts"));
                    burn_through_section(&mut reader, &mut line, &mut skip_getline)?;
                    continue;
                };

                if !reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    break;
                }
                trim(&mut line);
                skip_getline = starts_with(&line, "$");
                if skip_getline {
                    continue;
                }

                if line != "0.000" {
                    self.parse_warnings.push(format!(
                        "Unexpected third line value in neutron section: '{line}', expected '0.000'."
                    ));
                }

                if !reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    break;
                }
                trim(&mut line);
                skip_getline = starts_with(&line, "$");
                if skip_getline {
                    continue;
                }

                if line != "1.000" && line != "0.000" {
                    self.parse_warnings.push(format!(
                        "Unexpected fourth line value in neutron section: '{line}', expected '0.000' or '1.000'."
                    ));
                }

                if neutron_live_time <= 0.0_f32 || neutron_counts < 0.0_f32 {
                    self.parse_warnings.push(format!(
                        "Negative neutron live time or counts value: {neutron_live_time:.6} seconds, {neutron_counts:.6} counts."
                    ));
                } else {
                    if rec.meas.real_time > 0.0_f32
                        && (neutron_live_time - rec.meas.real_time).abs() > 5.0_f32
                    {
                        self.parse_warnings.push(format!(
                            "Neutron live-time is different from gamma real-time ({neutron_live_time:.6} vs {:.6}).",
                            rec.meas.real_time
                        ));
                    }
                    rec.meas.neutron_counts_sum += f64::from(neutron_counts);
                    rec.meas.neutron_counts.push(neutron_counts);
                    if rec.meas.neutron_live_time != 0.0_f32 {
                        self.parse_warnings.push(
                            "Multiple $FLIR_NEUTRON_SWMM sections in a record; summing their live times."
                                .to_owned(),
                        );
                    }
                    rec.meas.neutron_live_time = rec.meas.neutron_live_time.max(0.0_f32);
                    rec.meas.neutron_live_time += neutron_live_time;
                }

                burn_through_section(&mut reader, &mut line, &mut skip_getline)?;
            } else if starts_with(&line, "$KROMEK_INFO:") {
                if is_special(rec.meas.start_time)
                    || rec.meas.real_time <= f32::EPSILON
                    || rec.meas.real_time > 1.0e9_f32
                    || rec.meas.real_time.is_infinite()
                    || rec.meas.real_time.is_nan()
                {
                    self.parse_warnings
                        .push("Not correcting Kromek time to be start of measurement".to_owned());
                } else {
                    let ms = (1000.0_f64 * f64::from(rec.meas.real_time)).round() as i64;
                    rec.meas.start_time =
                        TimePoint::from_micros(rec.meas.start_time.as_micros() - ms * 1000);
                }

                let mut kromek_lines = Vec::new();
                while reader
                    .next_line_str(&mut line, MAX_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if starts_with(&line, "$") {
                        skip_getline = true;
                        break;
                    }
                    kromek_lines.push(line.clone());
                }

                for index in 0..kromek_lines.len().saturating_sub(1) {
                    let label = &kromek_lines[index];
                    let value = &kromek_lines[index + 1];

                    if !label.contains(':') {
                        continue;
                    }

                    if label == "DETECTOR_SERIAL_NO:"
                        || label == "PRODUCT_SERIAL_NO:"
                        || label == "DEVICE_SERIAL_NO:"
                    {
                        if !self.instrument_id.is_empty() {
                            self.instrument_id.push_str(", ");
                        }
                        if !self.instrument_id.contains(value.as_str()) {
                            self.instrument_id.push_str(value);
                        }
                    } else if label == "DETECTOR_TYPE:"
                        || label == "DETECTOR_TYPE_ID:"
                        || label == "PRODUCT_FAMILY:"
                    {
                        if !self.instrument_model.is_empty() {
                            self.instrument_model.push_str(", ");
                        }
                        if !self.instrument_model.contains(value.as_str()) {
                            self.instrument_model.push_str(value);
                        }
                    } else {
                        self.remarks.push(format!("{label} {value}"));
                    }
                }
            }
        }

        rec.finalize_into(&mut self.measurements);

        if let Some(ana) = anaresult {
            self.detectors_analysis = Some(Arc::new(ana));
        }

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
            .map_err(|_| ())?;

        Ok(())
    }

    /// Writes the summed spectrum for the given samples and detector numbers in IAEA SPE format.
    // Ported from: src/SpecFile_spe.cpp:SpecFile::write_iaea_spe
    pub fn write_iaea_spe<W: Write>(
        &self,
        output: &mut W,
        sample_nums: &BTreeSet<i32>,
        det_nums: &BTreeSet<i32>,
    ) -> bool {
        for &sample in sample_nums {
            if !self.sample_numbers.contains(&sample) {
                return false;
            }
        }
        let samples = if sample_nums.is_empty() {
            self.sample_numbers.clone()
        } else {
            sample_nums.clone()
        };

        let mut det_names = Vec::new();
        for &num in det_nums {
            let Some(pos) = self.detector_numbers.iter().position(|&d| d == num) else {
                return false;
            };
            det_names.push(self.detector_names[pos].clone());
        }
        if det_nums.is_empty() {
            det_names = self.detector_names.clone();
        }

        let Ok(Some(summed)) = self.sum_measurements(&samples, &det_names, None) else {
            return false;
        };

        let Some(counts) = summed.gamma_counts() else {
            return false;
        };
        if counts.is_empty() {
            return false;
        }

        let res: std::io::Result<()> = (|| {
            let mut title = summed.title().to_owned();
            ireplace_all(&mut title, "\r\n", " ");
            ireplace_all(&mut title, "\r", " ");
            ireplace_all(&mut title, "\n", " ");

            if !title.is_empty() {
                write!(output, "$SPEC_ID:\r\n{title}\r\n")?;
            }

            let mut remarks = self.remarks.clone();
            remarks.extend(summed.remarks.iter().cloned());

            if !remarks.is_empty() || !title.is_empty() {
                output.write_all(b"$SPEC_REM:\r\n")?;
                for mut remark in remarks {
                    ireplace_all(&mut remark, "\r\n", " ");
                    ireplace_all(&mut remark, "\r", " ");
                    ireplace_all(&mut remark, "\n", " ");
                    if !remark.is_empty() {
                        write!(output, "{remark}\r\n")?;
                    }
                }
            }

            if !is_special(summed.start_time)
                && let Some(dt) = summed.start_time.to_naive_datetime()
            {
                let year = dt.year();
                let month = dt.month();
                let day = dt.day();
                let hour = dt.hour();
                let mins = dt.minute();
                let secs = dt.second();
                write!(
                    output,
                    "$DATE_MEA:\r\n{month:02}/{day:02}/{year:04} {hour:02}:{mins:02}:{secs:02}\r\n"
                )?;
            }

            if summed.real_time > 0.0_f32 && summed.live_time > 0.0_f32 {
                write!(
                    output,
                    "$MEAS_TIM:\r\n{:.5} {:.5}\r\n",
                    summed.live_time, summed.real_time
                )?;
            }

            write!(output, "$DATA:\r\n0 {}\r\n", counts.len() - 1)?;
            for &count in counts.iter() {
                if count.floor() == count && count.abs() < 9.0e18_f32 {
                    write!(output, "{}\r\n", count as i64)?;
                } else {
                    write_spe_float(output, count)?;
                    output.write_all(b"\r\n")?;
                }
            }

            let coefs = match summed.energy_calibration.cal_type() {
                EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                    summed.energy_calibration.coefficients().to_vec()
                }
                EnergyCalType::FullRangeFraction => fullrangefraction_coef_to_polynomial(
                    summed.energy_calibration.coefficients(),
                    counts.len(),
                ),
                EnergyCalType::LowerChannelEdge | EnergyCalType::InvalidEquationType => Vec::new(),
            };

            if !coefs.is_empty() {
                output.write_all(b"$ENER_FIT:\r\n")?;
                for (i, &c) in coefs.iter().enumerate() {
                    if i > 0 {
                        output.write_all(b" ")?;
                    }
                    write_spe_float(output, c)?;
                }
                output.write_all(b"\r\n")?;

                write!(output, "$MCA_CAL:\r\n{}\r\n", coefs.len())?;
                for (i, &c) in coefs.iter().enumerate() {
                    if i > 0 {
                        output.write_all(b" ")?;
                    }
                    write_spe_float(output, c)?;
                }
                output.write_all(b"\r\n")?;
            }

            output.write_all(b"$ENDRECORD:\r\n")?;
            Ok(())
        })();

        res.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sample_spe_text() -> String {
        let mut s = String::from(
            "$SPEC_ID:\r\nTest Cs137 Spectrum\r\n\
             $SPEC_REM:\r\nFirst remark\r\nSecond remark\r\n\
             $DATE_MEA:\r\n02/29/2016 14:31:47\r\n\
             $MEAS_TIM:\r\n100.5 105.25\r\n\
             $DATA:\r\n0 15\r\n",
        );
        for i in 0..16 {
            let _ = write!(s, "{}\r\n", i * 10);
        }
        s.push_str(
            "$ENER_FIT:\r\n1.5 2.5\r\n\
             $NON_LINEAR_DEVIATIONS:\r\n2\r\n10.0 0.5\r\n30.0 -0.5\r\n\
             $GPS:\r\nLat=37.6789\r\nLon=-121.7012\r\nSpeed=1.25\r\nAlt=120\r\n\
             $NEUTRONS:\r\n42\r\n\
             $ENDRECORD:\r\n",
        );
        s
    }

    #[test]
    fn spe_parse_and_roundtrip() {
        let text = sample_spe_text();
        let mut cursor = Cursor::new(text.as_bytes());
        let mut sf = SpecFile::new();
        assert!(sf.load_from_iaea(&mut cursor));
        assert_eq!(sf.num_measurements(), 1);
        assert!(sf.has_gps_info());
        assert!((sf.mean_latitude() - 37.6789).abs() < 1e-6);
        assert!((sf.mean_longitude() - (-121.7012)).abs() < 1e-6);

        let Ok(m) = sf.measurement_at_index(0) else {
            return;
        };
        assert_eq!(m.title(), "Test Cs137 Spectrum");
        assert!((m.live_time() - 100.5).abs() < 1e-4);
        assert!((m.real_time() - 105.25).abs() < 1e-4);
        assert_eq!(m.num_gamma_channels(), 16);
        assert!((m.gamma_count_sum() - 1200.0).abs() < 1e-6);
        assert!(m.contained_neutron());
        assert!((m.neutron_counts_sum() - 42.0).abs() < 1e-6);
        assert_eq!(m.deviation_pairs().len(), 2);
        assert!((m.speed() - 1.25).abs() < 1e-5);

        let mut out = Vec::new();
        assert!(sf.write_iaea_spe(&mut out, &BTreeSet::new(), &BTreeSet::new()));
        let mut rt = SpecFile::new();
        let mut out_cursor = Cursor::new(out.as_slice());
        assert!(rt.load_from_iaea(&mut out_cursor));
        assert_eq!(rt.num_measurements(), 1);
        let Ok(rm) = rt.measurement_at_index(0) else {
            return;
        };
        assert_eq!(rm.title(), "Test Cs137 Spectrum");
        assert_eq!(rm.num_gamma_channels(), 16);
        assert!((rm.gamma_count_sum() - 1200.0).abs() < 1e-4);
        assert!((rm.live_time() - 100.5).abs() < 1e-4);
        assert!((rm.real_time() - 105.25).abs() < 1e-4);
        assert_eq!(rm.start_time(), m.start_time());
    }

    #[test]
    fn spe_multi_record_and_vendor_extensions() {
        let mut s = String::from(
            "$SPEC_ID:\r\nRE 3SG-H-GPS\r\nSN# 98765\r\nHW# HW 2.1 SW 2.34\r\n\
             $DATE_MEA:\r\n01/15/2020 10:00:00\r\n\
             $MEAS_TIM:\r\n10 20\r\n\
             $NEUTRON_CPS:\r\n2.5\r\n\
             $DOSE_RATE:\r\n0.15\r\n\
             $RADIONUCLIDES:\r\nCs137*[9.5]\r\n\
             $DATA:\r\n0 15\r\n",
        );
        for _ in 0..16 {
            s.push_str("5\r\n");
        }
        s.push_str(
            "$ENER_FIT:\r\n0 3\r\n\
             $ENDRECORD:\r\n\
             $SPEC_ID:\r\nSecond Record\r\n\
             $DATE_MEA:\r\n01/15/2020 10:01:00\r\n\
             $MEAS_TIM:\r\n30 35\r\n\
             $DATA:\r\n0 15\r\n",
        );
        for _ in 0..16 {
            s.push_str("10\r\n");
        }
        s.push_str("$ENDRECORD:\r\n");

        let mut cursor = Cursor::new(s.as_bytes());
        let mut sf = SpecFile::new();
        assert!(sf.load_from_iaea(&mut cursor));
        assert_eq!(sf.num_measurements(), 2);
        assert_eq!(sf.manufacturer(), "Ortec");
        assert_eq!(sf.instrument_model(), "RadEagle 3SG-H-GPS");
        assert_eq!(sf.instrument_id(), "98765");
        assert_eq!(sf.component_versions().len(), 2);
        assert!(sf.detectors_analysis().is_some());

        let Ok(m0) = sf.measurement_at_index(0) else {
            return;
        };
        assert!((m0.neutron_counts_sum() - 50.0).abs() < 1e-4);
        assert!((m0.dose_rate() - 0.15).abs() < 1e-5);
    }

    #[test]
    fn spe_failure_resets_and_rewinds() {
        let data = b"NOT AN IAEA FILE AT ALL\n12345\n";
        let mut cursor = Cursor::new(&data[..]);
        assert!(cursor.seek(SeekFrom::Start(4)).is_ok());

        let mut sf = SpecFile::new();
        sf.set_manufacturer("Previous");
        assert!(!sf.load_from_iaea(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(sf.num_measurements(), 0);
        assert_eq!(cursor.position(), 4);
    }

    #[test]
    fn spe_utf16_and_utf8_bom_file() {
        let spe = sample_spe_text();
        let Ok(dir) = tempfile::tempdir() else {
            return;
        };

        // UTF-8 BOM
        let utf8_path = dir.path().join("utf8.spe");
        let mut utf8_bytes = vec![0xEF, 0xBB, 0xBF];
        utf8_bytes.extend_from_slice(spe.as_bytes());
        assert!(std::fs::write(&utf8_path, &utf8_bytes).is_ok());
        let mut sf = SpecFile::new();
        assert!(sf.load_iaea_file(&utf8_path.to_string_lossy()));
        assert_eq!(sf.num_measurements(), 1);

        // UTF-16 LE BOM (pad to > 256 bytes)
        let mut long_spe = spe;
        while long_spe.len() < 200 {
            long_spe.push(' ');
        }
        let utf16_path = dir.path().join("utf16le.spe");
        let mut utf16_bytes = vec![0xFF, 0xFE];
        for cu in long_spe.encode_utf16() {
            utf16_bytes.extend_from_slice(&cu.to_le_bytes());
        }
        assert!(std::fs::write(&utf16_path, &utf16_bytes).is_ok());
        let mut sf2 = SpecFile::new();
        assert!(sf2.load_iaea_file(&utf16_path.to_string_lossy()));
        assert_eq!(sf2.num_measurements(), 1);
    }
}
