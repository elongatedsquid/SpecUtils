// Ported from: src/SpecFile_csv.cpp, src/SpecFile_gr135.cpp (load_from_Gr135_txt)

//! CSV, TXT, GR135-TXT, SRPM-210 CSV, RadAssist CSV, and Kromek D3S raw loaders and CSV/TXT
//! writers for [`SpecFile`] and [`Measurement`].

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use crate::date_time::{
    DateParseEndianType, TimePoint, is_special, time_duration_bytes_to_seconds,
    time_duration_string_to_seconds, time_from_string, to_extended_iso_string, to_iso_string,
};
use crate::energy_calibration::{EnergyCalType, EnergyCalibration, calibration_is_valid};
use crate::location::{GeographicPoint, LocationState, StateType};
use crate::parse_utils::{
    detector_name_from_remark, dose_units_usv_per_h, sample_num_from_remark, speed_from_remark,
    valid_latitude, valid_longitude,
};
use crate::spec_file::SpecFile;
use crate::spec_file::analysis::{DetectorAnalysis, DetectorAnalysisResult};
use crate::spec_file::enums::{DetectorType, SourceType, cleanup_flags, detector_type_to_string};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    contains, icontains, icontains_bytes, iequals_ascii, ireplace_all, is_c_space, istarts_with,
    parse_double, parse_float, parse_float_bytes, parse_int, split, split_no_delim_compress,
    split_to_floats, split_to_ints, starts_with, to_lower_ascii, trim, trim_bytes, trim_copy,
    valid_utf8,
};
use crate::{Result, SpecUtilsError};

/// Stateful seekable line reader matching C++ `std::istream` + `SpecUtils::safe_get_line`
/// EOF/failbit semantics identically while supporting `stream_position` and `seek`.
struct LineReader<R> {
    reader: R,
    eof_reached: bool,
    fail: bool,
}

impl<R: BufRead + Seek> LineReader<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            eof_reached: false,
            fail: false,
        }
    }

    fn into_inner(self) -> R {
        self.reader
    }

    fn is_good(&self) -> bool {
        !self.eof_reached && !self.fail
    }

    fn set_eof(&mut self) {
        self.eof_reached = true;
    }

    fn stream_position(&mut self) -> std::io::Result<u64> {
        self.reader.stream_position()
    }

    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.eof_reached = false;
        self.fail = false;
        self.reader.seek(pos)
    }

    fn next_line_bytes(&mut self, out: &mut Vec<u8>, max_length: usize) -> std::io::Result<bool> {
        out.clear();
        if self.fail || self.eof_reached {
            self.fail = true;
            return Ok(false);
        }

        loop {
            if max_length != 0 && out.len() >= max_length {
                return Ok(true);
            }
            let buf = self.reader.fill_buf()?;
            if buf.is_empty() {
                self.eof_reached = true;
                return Ok(true);
            }
            let b = buf[0];
            self.reader.consume(1);

            match b {
                b'\r' => {
                    let next = self.reader.fill_buf()?;
                    if next.first() == Some(&b'\n') {
                        self.reader.consume(1);
                    }
                    return Ok(true);
                }
                b'\n' => {
                    return Ok(true);
                }
                _ => {
                    out.push(b);
                    if max_length != 0 && out.len() == max_length {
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
                        return Ok(true);
                    }
                }
            }
        }
    }

    fn next_line_str(&mut self, out: &mut String, max_length: usize) -> std::io::Result<bool> {
        let mut bytes = Vec::new();
        let ok = self.next_line_bytes(&mut bytes, max_length)?;
        out.clear();
        if ok {
            match String::from_utf8(bytes) {
                Ok(s) => *out = s,
                Err(e) => *out = String::from_utf8_lossy(e.as_bytes()).into_owned(),
            }
        }
        Ok(ok)
    }
}

/// Returns `true` if `s` starts with a plausible number literal: a digit, or a leading sign /
/// decimal point followed by a digit.
fn starts_with_number(s: &str) -> bool {
    let bytes = s.as_bytes();
    let Some(&b0) = bytes.first() else {
        return false;
    };
    if b0.is_ascii_digit() {
        return true;
    }
    if matches!(b0, b'-' | b'+' | b'.')
        && let Some(&b1) = bytes.get(1)
    {
        if b1.is_ascii_digit() {
            return true;
        }
        if b0 != b'.'
            && b1 == b'.'
            && let Some(&b2) = bytes.get(2)
            && b2.is_ascii_digit()
        {
            return true;
        }
    }
    false
}

/// Reads up to `buf.len()` bytes from `reader`, stopping early only on EOF.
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

/// Splits raw bytes by `delim` without compressing consecutive delimiters, returning an empty
/// vector for an empty input (matching `split_no_delim_compress`).
fn split_bytes_no_delim_compress(bytes: &[u8], delim: u8) -> Vec<&[u8]> {
    if bytes.is_empty() {
        Vec::new()
    } else {
        bytes.split(|&b| b == delim).collect()
    }
}

fn istarts_with_bytes(input: &[u8], prefix: &[u8]) -> bool {
    !prefix.is_empty()
        && input.len() >= prefix.len()
        && input[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// Parses a C++ `std::stod` / `std::istream >> double` prefix from `s`, returning `(value, rest)`.
fn parse_prefix_f64(s: &str) -> Option<(f64, &str)> {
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
    if i >= bytes.len() {
        return None;
    }

    let rest = &bytes[i..];
    if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case(b"inf") {
        let end = if rest.len() >= 8 && rest[..8].eq_ignore_ascii_case(b"infinity") {
            i + 8
        } else {
            i + 3
        };
        let val = if bytes[start] == b'-' {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
        return Some((val, &s[end..]));
    }
    if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case(b"nan") {
        let end = i + 3;
        return Some((f64::NAN, &s[end..]));
    }

    let mut has_digits = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digits = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            has_digits = true;
            i += 1;
        }
    }
    if !has_digits {
        return None;
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        let dstart = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > dstart {
            i = j;
        }
    }

    let val: f64 = s[start..i].parse().ok()?;
    Some((val, &s[i..]))
}

/// Parses a C++ `std::istream >> long long` prefix from `s`, returning `(value, rest)`.
fn parse_prefix_i64(s: &str) -> Option<(i64, &str)> {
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
    let dstart = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == dstart {
        return None;
    }
    let val: i64 = s[start..i].parse().ok()?;
    Some((val, &s[i..]))
}

/// Parses a C++ `std::istream >> int` prefix from `s`, returning `(value, rest)`.
fn parse_prefix_i32(s: &str) -> Option<(i32, &str)> {
    let (v, rest) = parse_prefix_i64(s)?;
    let v32 = i32::try_from(v).ok()?;
    Some((v32, rest))
}

/// Formats `val` matching C++ default `std::ostream` floating-point formatting (`%.6g`).
fn fmt_cpp_g6(val: f64) -> String {
    if val.is_nan() {
        return "nan".to_owned();
    }
    if val.is_infinite() {
        return if val.is_sign_negative() {
            "-inf".to_owned()
        } else {
            "inf".to_owned()
        };
    }
    if val == 0.0 {
        return if val.is_sign_negative() {
            "-0".to_owned()
        } else {
            "0".to_owned()
        };
    }

    let neg = val.is_sign_negative();
    let abs_val = val.abs();
    let sci = format!("{abs_val:.5e}");
    let Some(epos) = sci.find('e') else {
        return format!("{val}");
    };
    let mant_str = &sci[..epos];
    let Ok(exp) = sci[epos + 1..].parse::<i32>() else {
        return format!("{val}");
    };

    let mut out = String::new();
    if neg {
        out.push('-');
    }

    if !(-4..6).contains(&exp) {
        let trimmed = mant_str.trim_end_matches('0').trim_end_matches('.');
        out.push_str(trimmed);
        out.push('e');
        if exp < 0 {
            out.push('-');
            let abs_exp = exp.unsigned_abs();
            out.push_str(&format!("{abs_exp:02}"));
        } else {
            out.push('+');
            out.push_str(&format!("{exp:02}"));
        }
        return out;
    }

    // Collect the 6 significant digits (removing the decimal point).
    let digits: String = mant_str.chars().filter(|&c| c != '.').collect();
    if exp < 0 {
        let zeros = (-exp - 1) as usize;
        out.push_str("0.");
        for _ in 0..zeros {
            out.push('0');
        }
        out.push_str(digits.trim_end_matches('0'));
    } else {
        let int_digits = (exp + 1) as usize;
        if int_digits >= digits.len() {
            out.push_str(&digits);
            for _ in 0..(int_digits - digits.len()) {
                out.push('0');
            }
        } else {
            out.push_str(&digits[..int_digits]);
            let frac = digits[int_digits..].trim_end_matches('0');
            if !frac.is_empty() {
                out.push('.');
                out.push_str(frac);
            }
        }
    }
    out
}

/// Parses `"HH:MM:SS"` matching C++ `stringstream >> hour >> colon1 >> minute >> colon2 >> second`.
fn parse_hms_colon(s: &str) -> Option<(i32, i32, i32)> {
    let (hour, rest) = parse_prefix_i32(s)?;
    let rest = rest.trim_start_matches(|c: char| c.is_ascii() && is_c_space(c as u8));
    let rest = rest.strip_prefix(':')?;
    let (minute, rest) = parse_prefix_i32(rest)?;
    let rest = rest.trim_start_matches(|c: char| c.is_ascii() && is_c_space(c as u8));
    let rest = rest.strip_prefix(':')?;
    let (second, _) = parse_prefix_i32(rest)?;
    if (0..=23).contains(&hour) && (0..=59).contains(&minute) && (0..=60).contains(&second) {
        Some((hour, minute, second))
    } else {
        None
    }
}

impl SpecFile {
    /// Loads a TXT, CSV, GR135-TXT, Kromek D3S raw, Spectroscopic Daily File, SRPM-210 CSV, or
    /// RadAssist CSV file from disk.
    // Ported from: src/SpecFile_csv.cpp:SpecFile::load_txt_or_csv_file
    pub fn load_txt_or_csv_file(&mut self, filename: &str) -> bool {
        let Ok(mut file) = File::open(filename) else {
            return false;
        };

        let mut first_bytes = [0u8; 256];
        if read_up_to(&mut file, &mut first_bytes[..255]).is_err() {
            self.reset();
            return false;
        }
        first_bytes[255] = 0;

        let is_utf8_bom =
            first_bytes[0] == 0xEF && first_bytes[1] == 0xBB && first_bytes[2] == 0xBF;

        {
            let start_offset = if is_utf8_bom { 3 } else { 0 };
            let start_slice = &first_bytes[start_offset..255];
            let mut start_str_len = start_slice.len();

            // Leave any partial multi-byte UTF-8 character at the end of the 255-byte window out
            // of the check so valid UTF-8 files aren't rejected.
            let max_back = 3.min(start_str_len);
            for i in 1..=max_back {
                let c = start_slice[start_str_len - i];
                if (c & 0xC0) == 0x80 {
                    continue;
                }
                let seq_len = if (c & 0xE0) == 0xC0 {
                    2
                } else if (c & 0xF0) == 0xE0 {
                    3
                } else if (c & 0xF8) == 0xF0 {
                    4
                } else {
                    0
                };
                if seq_len > i {
                    start_str_len -= i;
                }
                break;
            }

            if !valid_utf8(&start_slice[..start_str_len]) {
                return false;
            }
        }

        let bom_offset = if is_utf8_bom { 3u64 } else { 0u64 };
        if file.seek(SeekFrom::Start(bom_offset)).is_err() {
            self.reset();
            return false;
        }

        const MAX_LINE_LEN: usize = 4 * 1024;
        let mut reader = LineReader::new(BufReader::new(file));
        let mut firstline = String::new();
        let _ = reader.next_line_str(&mut firstline, MAX_LINE_LEN);

        let mut success = false;

        let is_gr135_file =
            contains(&firstline, "counts Live time (s)") && contains(&firstline, "gieger");
        if is_gr135_file && reader.seek(SeekFrom::Start(0)).is_ok() {
            success = self.load_from_gr135_txt_lr(&mut reader);
        }

        let is_d3_raw = !success
            && firstline.len() > (MAX_LINE_LEN - 128)
            && firstline.find("Bin Number, 0, 1,").is_some_and(|p| p < 10);
        if is_d3_raw && reader.seek(SeekFrom::Start(0)).is_ok() {
            success = self.load_from_d3s_raw_lr(&mut reader);
        }

        let is_sdf = !success
            && firstline.len() > 3
            && firstline.as_bytes()[2] == b','
            && (starts_with(&firstline, "GB")
                || starts_with(&firstline, "NB")
                || starts_with(&firstline, "S1")
                || starts_with(&firstline, "S2")
                || starts_with(&firstline, "GS")
                || starts_with(&firstline, "NS")
                || starts_with(&firstline, "ID")
                || starts_with(&firstline, "AB"));
        if is_sdf {
            drop(reader);
            success = self.load_spectroscopic_daily_file(filename);
            if success {
                return true;
            }
            let Ok(reopened) = File::open(filename) else {
                self.reset();
                return false;
            };
            reader = LineReader::new(BufReader::new(reopened));
        }

        if !success
            && firstline.contains("Fields, RSP 1, RSP 2")
            && reader.seek(SeekFrom::Start(0)).is_ok()
        {
            success = self.load_from_srpm210_csv_lr(&mut reader);
        }

        if !success {
            let mut file_inner = reader.into_inner().into_inner();
            if file_inner.seek(SeekFrom::Start(bom_offset)).is_ok() {
                success = self.load_from_txt_or_csv(&mut file_inner);
            }
        }

        if success {
            self.filename = filename.to_owned();
        } else {
            self.reset();
        }

        success
    }

    /// Loads one or more spectra from a TXT or CSV stream (also dispatching RadAssist CSV
    /// exports). Resets `self` and rewinds `istr` to its original position on failure.
    // Ported from: src/SpecFile_csv.cpp:SpecFile::load_from_txt_or_csv
    pub fn load_from_txt_or_csv<R: Read + Seek>(&mut self, istr: &mut R) -> bool {
        self.reset();

        let Ok(startpos) = istr.stream_position() else {
            return false;
        };

        let mut firstdata = [0u8; 19];
        if istr.read_exact(&mut firstdata).is_err() {
            let _ = istr.seek(SeekFrom::Start(startpos));
            return false;
        }

        const NOT_ALLOWED_TXT: [&[u8]; 3] = [b"<?xml", b"<Event", b"<N42InstrumentData"];
        for txt in NOT_ALLOWED_TXT {
            if icontains_bytes(&firstdata, txt) {
                let _ = istr.seek(SeekFrom::Start(startpos));
                return false;
            }
        }

        if istr.seek(SeekFrom::Start(startpos)).is_err() {
            return false;
        }

        let mut reader = LineReader::new(BufReader::new(&mut *istr));

        // Check for RadAssist CSV exports
        {
            let mut line = String::new();
            while reader.next_line_str(&mut line, 4096).unwrap_or(false)
                && trim_copy(&line).is_empty()
                && reader.is_good()
            {}
            trim(&mut line);

            let radassist_full = istarts_with(&line, "RadAssist,");
            if radassist_full || (istarts_with(&line, "Ch") && icontains(&line, "keV")) {
                if reader.seek(SeekFrom::Start(startpos)).is_ok()
                    && self.load_from_radassist_csv_lr(&mut reader)
                {
                    if let Ok(endpos) = reader.stream_position() {
                        drop(reader);
                        let _ = istr.seek(SeekFrom::Start(endpos));
                    }
                    return true;
                }

                // The generic parser would take the live time in channel 0 as counts, so don't
                // fall through for full RadAssist exports.
                if radassist_full {
                    drop(reader);
                    self.reset();
                    let _ = istr.seek(SeekFrom::Start(startpos));
                    return false;
                }
            }

            if reader.seek(SeekFrom::Start(startpos)).is_err() {
                drop(reader);
                self.reset();
                let _ = istr.seek(SeekFrom::Start(startpos));
                return false;
            }
        }

        let mut gamma_sum = 0.0_f64;
        let mut neutron_sum = 0.0_f64;

        while reader.is_good() {
            let mut m = Measurement::new();
            match m.set_info_from_txt_or_csv_lr(&mut reader) {
                Ok(()) => {
                    if m.num_gamma_channels() < 7 && !m.contained_neutron() {
                        break;
                    }
                    gamma_sum += m.gamma_count_sum();
                    neutron_sum += m.neutron_counts_sum();
                    self.measurements.push(Arc::new(m));
                }
                Err(_) => break,
            }
        }

        let endpos = reader.stream_position().ok();
        drop(reader);

        if (gamma_sum < f64::from(f32::EPSILON) && neutron_sum < f64::from(f32::EPSILON))
            || self.measurements.is_empty()
        {
            self.reset();
            let _ = istr.seek(SeekFrom::Start(startpos));
            return false;
        }

        if self
            .cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
            .is_err()
            || self.measurements.is_empty()
        {
            self.reset();
            let _ = istr.seek(SeekFrom::Start(startpos));
            return false;
        }

        if let Some(pos) = endpos {
            let _ = istr.seek(SeekFrom::Start(pos));
        }

        true
    }

    /// Loads an Exploranium GR-135 tab-delimited text export from a stream.
    // Ported from: src/SpecFile_gr135.cpp:SpecFile::load_from_Gr135_txt
    pub fn load_from_gr135_txt<R: Read + Seek>(&mut self, istr: &mut R) -> bool {
        self.reset();

        let Ok(orig_pos) = istr.stream_position() else {
            return false;
        };

        let mut reader = LineReader::new(BufReader::new(&mut *istr));
        if self.load_from_gr135_txt_lr(&mut reader) {
            if let Ok(endpos) = reader.stream_position() {
                drop(reader);
                let _ = istr.seek(SeekFrom::Start(endpos));
            }
            true
        } else {
            drop(reader);
            self.reset();
            let _ = istr.seek(SeekFrom::Start(orig_pos));
            false
        }
    }

    fn load_from_gr135_txt_lr<R: BufRead + Seek>(&mut self, reader: &mut LineReader<R>) -> bool {
        self.reset();
        let Ok(orig_pos) = reader.stream_position() else {
            return false;
        };

        let result = self.load_from_gr135_txt_inner(reader);
        if result.is_ok() {
            true
        } else {
            let _ = reader.seek(SeekFrom::Start(orig_pos));
            self.reset();
            false
        }
    }

    fn load_from_gr135_txt_inner<R: BufRead + Seek>(
        &mut self,
        reader: &mut LineReader<R>,
    ) -> Result<()> {
        let mut line = String::new();
        if !reader.next_line_str(&mut line, 64 * 1024)? {
            return Err(SpecUtilsError::SpecFile(
                "Failed to read GR135 header line".to_owned(),
            ));
        }

        let headers = split(&line, "\t");
        if headers.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "Not the GR135 header expected".to_owned(),
            ));
        }

        let mut measurements: Vec<Measurement> = Vec::new();
        let mut gammacounts: Vec<Vec<f32>> = Vec::new();

        for (i, header) in headers.iter().enumerate() {
            if header.is_empty() {
                continue;
            }

            let mut meas = Measurement::new();

            let Some(pos) = header.find(' ') else {
                return Err(SpecUtilsError::SpecFile(
                    "Invalid GR135 measurement header".to_owned(),
                ));
            };

            let timestamp_rest = &header[pos + 1..];
            let ts_end = timestamp_rest
                .find(" T ")
                .or_else(|| timestamp_rest.find(" R "))
                .or_else(|| timestamp_rest.find(" Q "))
                .or_else(|| timestamp_rest.find(" counts "))
                .ok_or_else(|| {
                    SpecUtilsError::SpecFile(
                        "Couldnt find end of GR135 timestamp string".to_owned(),
                    )
                })?;
            let timestamp_str = &timestamp_rest[..ts_end];
            meas.start_time = time_from_string(
                timestamp_str.to_owned(),
                DateParseEndianType::MiddleEndianFirst,
            );

            let lt_pos = header
                .find("Live time (s)")
                .ok_or_else(|| SpecUtilsError::SpecFile("Couldnt find Live time".to_owned()))?;
            let mut live_time_str = header[lt_pos + 13..].to_owned();
            trim(&mut live_time_str);
            if let Some(sp) = live_time_str.find(' ') {
                live_time_str.truncate(sp);
            }
            if !live_time_str.is_empty() {
                let val = parse_float(&live_time_str).ok_or_else(|| {
                    SpecUtilsError::SpecFile("Error converting live time to float".to_owned())
                })?;
                meas.live_time = val;
            }

            if let Some(npos) = header.find("neutron") {
                let mut neutron_str = header[npos + 7..].to_owned();
                trim(&mut neutron_str);
                if !neutron_str.is_empty() {
                    let val = parse_float(&neutron_str).ok_or_else(|| {
                        SpecUtilsError::SpecFile(
                            "Error converting neutron counts to float".to_owned(),
                        )
                    })?;
                    meas.neutron_counts = vec![val];
                    meas.neutron_counts_sum = f64::from(val);
                    meas.contained_neutron = true;
                }
            }

            if let Some(gpos) = header.find("gieger") {
                let mut remark = header[gpos..].to_owned();
                trim(&mut remark);
                meas.remarks.push(remark);
            }

            meas.gamma_count_sum = 0.0;
            meas.sample_number = (i as i32) + 1;

            measurements.push(meas);
            gammacounts.push(Vec::with_capacity(1024));
        }

        if gammacounts.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "No GR135 txt file header".to_owned(),
            ));
        }

        let mut counts = Vec::new();
        while reader.next_line_str(&mut line, 64 * 1024)? {
            if line.is_empty() {
                continue;
            }
            split_to_floats(&line, &mut counts);
            if counts.len() != measurements.len() {
                return Err(SpecUtilsError::SpecFile(
                    "Unexpected number of channel counts".to_owned(),
                ));
            }
            for (idx, &c) in counts.iter().enumerate() {
                gammacounts[idx].push(c);
                measurements[idx].gamma_count_sum += f64::from(c);
            }
        }

        let len = gammacounts[0].len();
        let len_u32 = u32::try_from(len).unwrap_or(0);
        let is_power_of_two = len_u32 != 0 && len_u32.is_power_of_two();
        if !is_power_of_two {
            return Err(SpecUtilsError::SpecFile(
                "Invalid number of channels".to_owned(),
            ));
        }

        let mut default_cal: Option<Arc<EnergyCalibration>> = None;
        for (mut meas, gc) in measurements.into_iter().zip(gammacounts) {
            meas.gamma_counts = Some(Arc::new(gc));
            if meas.energy_calibration.cal_type() == EnergyCalType::InvalidEquationType {
                if default_cal.is_none() {
                    let mut cal = EnergyCalibration::new();
                    if cal
                        .set_default_polynomial(len, &[0.0_f32, 3.0_f32], &[])
                        .is_ok()
                    {
                        default_cal = Some(Arc::new(cal));
                    }
                }
                if let Some(ref dc) = default_cal {
                    meas.energy_calibration = Arc::clone(dc);
                }
            }
            self.measurements.push(Arc::new(meas));
        }

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        Ok(())
    }

    /// Loads a Leidos SRPM-210 CSV file from a stream.
    // Ported from: src/SpecFile_csv.cpp:SpecFile::load_from_srpm210_csv
    pub fn load_from_srpm210_csv<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        let Ok(orig_pos) = input.stream_position() else {
            self.reset();
            return false;
        };

        let mut reader = LineReader::new(BufReader::new(&mut *input));
        if self.load_from_srpm210_csv_lr(&mut reader) {
            if let Ok(endpos) = reader.stream_position() {
                drop(reader);
                let _ = input.seek(SeekFrom::Start(endpos));
            }
            true
        } else {
            drop(reader);
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            false
        }
    }

    fn load_from_srpm210_csv_lr<R: BufRead + Seek>(&mut self, reader: &mut LineReader<R>) -> bool {
        let Ok(orig_pos) = reader.stream_position() else {
            self.reset();
            return false;
        };

        if self.load_from_srpm210_csv_inner(reader).is_ok() {
            true
        } else {
            let _ = reader.seek(SeekFrom::Start(orig_pos));
            self.reset();
            false
        }
    }

    fn load_from_srpm210_csv_inner<R: BufRead + Seek>(
        &mut self,
        reader: &mut LineReader<R>,
    ) -> Result<()> {
        let mut line = String::new();
        if !reader.next_line_str(&mut line, 64 * 1024)? {
            return Err(SpecUtilsError::SpecFile("Empty SRPM-210 CSV".to_owned()));
        }

        if !line.contains("Fields, RSP 1, RSP 2") {
            return Err(SpecUtilsError::SpecFile(
                "Missing SRPM-210 header".to_owned(),
            ));
        }

        let mut header = split(&line, ",");
        if header.len() < 3 {
            return Err(SpecUtilsError::SpecFile(
                "Too few columns in SRPM-210 header".to_owned(),
            ));
        }
        header.remove(0); // remove "Fields"

        for field in &mut header {
            trim(field);
            let len = field.len();
            if len < 2 {
                continue;
            }
            // Transform "RSP 1" -> "RSP 01" so sorting keeps RSP 2 before RSP 11.
            let bytes = field.as_bytes();
            if bytes[len - 1].is_ascii_digit() && !bytes[len - 2].is_ascii_digit() {
                field.insert(len - 1, '0');
            }
        }

        const LINES_TO_SKIP: [&str; 9] = [
            "PLS_CNTR",
            "GOOD_CNTR",
            "PU_CNTR",
            "COSM_CNTR",
            "PMT_COUNTS_1",
            "PMT_COUNTS_2",
            "PMT_COUNTS_3",
            "PMT_COUNTS_4",
            "XRAY_CNTR",
        ];

        let mut real_times: Vec<f32> = Vec::new();
        let mut live_times: Vec<f32> = Vec::new();
        let mut gamma_counts: Vec<Vec<f32>> = Vec::new();
        let mut neutron_counts: Vec<Vec<f32>> = Vec::new();

        while reader.next_line_str(&mut line, 64 * 1024)? {
            trim(&mut line);
            if line.is_empty() {
                continue;
            }

            let Some(commapos) = line.find(',') else {
                continue;
            };
            let key = line[..commapos].to_owned();
            let rest = &line[commapos + 1..];

            if LINES_TO_SKIP.contains(&key.as_str()) {
                continue;
            }

            let mut line_data = Vec::new();
            if !split_to_floats(rest, &mut line_data) || line_data.is_empty() {
                continue;
            }

            if key == "ACC_TIME_us" {
                real_times = line_data;
            } else if key == "ACC_TIME_LIVE_us" {
                live_times = line_data;
            } else if istarts_with(&key, "Spectrum_") {
                if gamma_counts.len() < line_data.len() {
                    gamma_counts.resize_with(line_data.len(), Vec::new);
                }
                for (i, &val) in line_data.iter().enumerate() {
                    gamma_counts[i].push(val);
                }
            } else if istarts_with(&key, "Ntr_") && icontains(&key, "Total") {
                if neutron_counts.len() < line_data.len() {
                    neutron_counts.resize_with(line_data.len(), Vec::new);
                }
                for (i, &val) in line_data.iter().enumerate() {
                    neutron_counts[i].push(val);
                }
            }
        }

        if gamma_counts.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "No gamma spectra in SRPM-210 CSV".to_owned(),
            ));
        }

        self.reset();

        for (i, gammacount) in gamma_counts.into_iter().enumerate() {
            if gammacount.len() < 7 {
                continue;
            }

            let mut livetime = live_times.get(i).map_or(0.0_f32, |&v| 1.0e-6_f32 * v);
            let mut realtime = real_times.get(i).map_or(0.0_f32, |&v| 1.0e-6_f32 * v);

            if livetime == 0.0 && realtime != 0.0 {
                livetime = realtime;
            }
            if realtime == 0.0 && livetime != 0.0 {
                realtime = livetime;
            }

            let mut m = Measurement::new();
            m.detector_name = header.get(i).cloned().unwrap_or_else(|| format!("Det{i}"));
            m.detector_number = i as i32;
            m.real_time = realtime;
            m.live_time = livetime;
            m.detector_description = "PVT".to_owned();
            m.gamma_count_sum = gammacount.iter().map(|&c| f64::from(c)).sum();
            m.gamma_counts = Some(Arc::new(gammacount));
            if let Some(nc) = neutron_counts.get(i) {
                m.neutron_counts = nc.clone();
            }
            m.neutron_counts_sum = m.neutron_counts.iter().map(|&c| f64::from(c)).sum();
            m.contained_neutron = !m.neutron_counts.is_empty();
            m.sample_number = 1;

            self.measurements.push(Arc::new(m));
        }

        self.detector_type = DetectorType::Srpm210;
        self.instrument_type = "Spectroscopic Portal Monitor".to_owned();
        self.manufacturer = "Leidos".to_owned();
        self.instrument_model = "SRPM-210".to_owned();

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        Ok(())
    }

    /// Loads a Radiation Solutions Inc. (RSI) "RadAssist" CSV export from a stream.
    // Ported from: src/SpecFile_csv.cpp:SpecFile::load_from_radassist_csv
    pub fn load_from_radassist_csv<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let mut reader = LineReader::new(BufReader::new(&mut *input));
        if self.load_from_radassist_csv_lr(&mut reader) {
            if let Ok(endpos) = reader.stream_position() {
                drop(reader);
                let _ = input.seek(SeekFrom::Start(endpos));
            }
            true
        } else {
            drop(reader);
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            false
        }
    }

    fn load_from_radassist_csv_lr<R: BufRead + Seek>(
        &mut self,
        reader: &mut LineReader<R>,
    ) -> bool {
        self.reset();
        let Ok(orig_pos) = reader.stream_position() else {
            return false;
        };

        if self.load_from_radassist_csv_inner(reader).is_ok() {
            true
        } else {
            self.reset();
            let _ = reader.seek(SeekFrom::Start(orig_pos));
            false
        }
    }

    fn load_from_radassist_csv_inner<R: BufRead + Seek>(
        &mut self,
        reader: &mut LineReader<R>,
    ) -> Result<()> {
        let mut line = String::new();
        let mut fields: Vec<String> = Vec::new();

        loop {
            if !radassist_next_line(reader, &mut line, &mut fields)? {
                return Err(SpecUtilsError::SpecFile("Empty file".to_owned()));
            }
            if !line.is_empty() {
                break;
            }
        }

        let full_export = fields
            .first()
            .is_some_and(|f| iequals_ascii(f, "RadAssist"));
        let short_export = !full_export
            && fields.len() >= 3
            && iequals_ascii(&fields[0], "Ch")
            && istarts_with(&fields[1], "En")
            && icontains(&fields[1], "keV");
        if !full_export && !short_export {
            return Err(SpecUtilsError::SpecFile(
                "Not a RadAssist CSV file".to_owned(),
            ));
        }

        let mut spec_names: Vec<String> = Vec::new();
        let mut energies: Vec<f32> = Vec::new();
        let mut spectra: Vec<Vec<f32>> = Vec::new();
        let mut vd_fields: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        let mut vd_field_names: Vec<String> = Vec::new();
        let mut start_time = TimePoint::ZERO;
        let mut analysis = DetectorAnalysis::new();
        let mut num_invalid_counts = 0usize;

        if short_export {
            spec_names.extend_from_slice(&fields[2..]);
            while spec_names.last().is_some_and(String::is_empty) {
                spec_names.pop();
            }
            if spec_names.is_empty() {
                return Err(SpecUtilsError::SpecFile("No spectrum columns".to_owned()));
            }
            let table =
                radassist_read_spectrum_table(reader, &mut line, &mut fields, spec_names.len())?;
            energies = table.energies;
            spectra = table.counts;
            num_invalid_counts += table.num_invalid_counts;
        } else {
            if fields.len() > 2 {
                analysis
                    .algorithm_component_versions
                    .push(("RadAssist".to_owned(), fields[2].clone()));
            }

            while radassist_next_line(reader, &mut line, &mut fields)? {
                if fields.len() < 2 {
                    continue;
                }

                let key = fields[0].clone();
                if iequals_ascii(&key, "Device Type") && fields.len() > 2 {
                    self.instrument_model = fields[2].clone();
                } else if iequals_ascii(&key, "Device Serial") && fields.len() > 2 {
                    self.instrument_id = fields[2].clone();
                } else if iequals_ascii(&key, "Start Time") {
                    start_time = radassist_local_time_field(&fields, &mut self.parse_warnings);
                } else if iequals_ascii(&key, "Analysis Time") {
                    analysis.analysis_start_time =
                        radassist_local_time_field(&fields, &mut self.parse_warnings);
                } else if (iequals_ascii(&key, "TemplLibVers")
                    || iequals_ascii(&key, "SpAnDllVers"))
                    && fields.len() > 2
                {
                    analysis
                        .algorithm_component_versions
                        .push((key, fields[2].clone()));
                } else if iequals_ascii(&key, "Spect.An.") && fields.len() > 3 {
                    let det_name = format!("{}{}", fields[2], fields[3]);
                    while radassist_next_line(reader, &mut line, &mut fields)? && !line.is_empty() {
                        if fields.len() < 7 || fields[0].len() < 3 || !fields[0].starts_with('[') {
                            continue;
                        }
                        let mut nuclide = fields[2].clone();
                        if !fields[3].is_empty() && fields[3] != "0" {
                            nuclide.push('-');
                            nuclide.push_str(&fields[3]);
                        }
                        let mut result = DetectorAnalysisResult::new();
                        result.detector = det_name.clone();
                        result.nuclide = nuclide;
                        result.remark = format!(
                            "SNR={}, Dose={}, Category={}",
                            fields[4], fields[5], fields[6]
                        );
                        analysis.results.push(result);
                    }
                } else if iequals_ascii(&key, "Field") && iequals_ascii(&fields[1], "Unit") {
                    vd_field_names = fields[2..].to_vec();
                    while vd_field_names.last().is_some_and(String::is_empty) {
                        vd_field_names.pop();
                    }

                    while radassist_next_line(reader, &mut line, &mut fields)?
                        && !line.is_empty()
                        && fields.len() >= 2 + vd_field_names.len()
                    {
                        let multiple = if iequals_ascii(&fields[1], "Microsec") {
                            1.0e-6_f64
                        } else if iequals_ascii(&fields[1], "Millisec") {
                            1.0e-3_f64
                        } else {
                            1.0_f64
                        };

                        let mut values = Vec::with_capacity(vd_field_names.len());
                        for field in fields.iter().skip(2).take(vd_field_names.len()) {
                            let Some(val) = parse_double(field) else {
                                break;
                            };
                            values.push(multiple * val);
                        }
                        if values.len() == vd_field_names.len() {
                            vd_fields.insert(fields[0].clone(), values);
                        }
                    }
                } else if iequals_ascii(&key, "Linear Spectrum") {
                    if !spectra.is_empty() {
                        return Err(SpecUtilsError::SpecFile(
                            "Multiple linear spectra".to_owned(),
                        ));
                    }
                    if !radassist_next_line(reader, &mut line, &mut fields)? || fields.len() < 3 {
                        return Err(SpecUtilsError::SpecFile(
                            "Missing linear spectrum header".to_owned(),
                        ));
                    }
                    spec_names = fields[2..].to_vec();
                    while spec_names.last().is_some_and(String::is_empty) {
                        spec_names.pop();
                    }
                    if spec_names.is_empty() {
                        return Err(SpecUtilsError::SpecFile("No spectrum columns".to_owned()));
                    }
                    let table = radassist_read_spectrum_table(
                        reader,
                        &mut line,
                        &mut fields,
                        spec_names.len(),
                    )?;
                    energies = table.energies;
                    spectra = table.counts;
                    num_invalid_counts += table.num_invalid_counts;
                }
            }
        }

        if spectra.is_empty() {
            return Err(SpecUtilsError::SpecFile("No spectra found".to_owned()));
        }

        if short_export {
            if energies[0] != 0.0 {
                return Err(SpecUtilsError::SpecFile(
                    "Channel 0 energy not zero".to_owned(),
                ));
            }
            for (col, counts) in spectra.iter().enumerate() {
                let mut max_other = counts[1];
                for &v in &counts[2..] {
                    if max_other < v {
                        max_other = v;
                    }
                }
                let known_name = iequals_ascii(&spec_names[col], "Last Sample")
                    || iequals_ascii(&spec_names[col], "Selection");
                if counts[0] <= max_other
                    || counts[0] <= 0.0
                    || (!known_name && counts[0] < 1000.0 * max_other)
                {
                    return Err(SpecUtilsError::SpecFile(
                        "Channel 0 doesnt look like a live time".to_owned(),
                    ));
                }
            }
        }

        if num_invalid_counts > 0 {
            self.parse_warnings.push(format!(
                "{num_invalid_counts} channel count values were missing or invalid, and were set to zero."
            ));
        }

        let nchannel = energies.len();
        let mut cal = EnergyCalibration::new();
        let offset = energies[0];
        let gain = (energies[nchannel - 1] - offset) / ((nchannel - 1) as f32);
        let mut is_linear = gain > 0.0;
        for (i, &e) in energies.iter().enumerate() {
            if !is_linear {
                break;
            }
            is_linear = (offset + gain * (i as f32) - e).abs() < 0.51;
        }
        let cal_res = if is_linear {
            cal.set_polynomial(nchannel, &[offset, gain], &[])
        } else {
            cal.set_lower_channel_energy(nchannel, energies)
        };
        if let Err(e) = cal_res {
            self.parse_warnings
                .push(format!("Invalid energy calibration: {e}"));
            cal = EnergyCalibration::new();
        }
        let energy_cal = Arc::new(cal);

        let vd_value = |field: &str, det_name: &str| -> f64 {
            let Some(vals) = vd_fields.get(field) else {
                return -1.0;
            };
            let Some(idx) = vd_field_names.iter().position(|n| n == det_name) else {
                return -1.0;
            };
            vals.get(idx).copied().unwrap_or(-1.0)
        };

        for (col, mut counts) in spectra.into_iter().enumerate() {
            let mut m = Measurement::new();
            let live_time = vd_value("LiveTime", &spec_names[col]);
            let real_time = vd_value("AcqTime", &spec_names[col]);
            m.live_time = (if live_time >= 0.0 {
                live_time
            } else {
                1.0e-6 * f64::from(counts[0])
            }) as f32;
            m.real_time = real_time.max(0.0) as f32;
            counts[0] = 0.0;

            m.gamma_count_sum = counts.iter().map(|&c| f64::from(c)).sum();
            m.gamma_counts = Some(Arc::new(counts));
            m.energy_calibration = Arc::clone(&energy_cal);
            m.start_time = start_time;

            if full_export {
                m.detector_name = spec_names[col].clone();
            } else {
                m.title = spec_names[col].clone();
                m.sample_number = (col + 1) as i32;
            }

            self.measurements.push(Arc::new(m));
        }

        self.manufacturer = "Radiation Solutions Inc.".to_owned();

        if !analysis.results.is_empty() {
            analysis.algorithm_name = "RadAssist".to_owned();
            self.detectors_analysis = Some(Arc::new(analysis));
        }

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;

        if full_export {
            let mut num_physical_dets: BTreeMap<String, f64> = BTreeMap::new();
            for name in &spec_names {
                let det_count = vd_value("DetCount", name);
                if det_count >= 0.0 {
                    num_physical_dets.insert(name.clone(), det_count);
                }
            }
            self.mark_summed_detectors_as_derived(
                cleanup_flags::STANDARD_CLEANUP,
                &num_physical_dets,
            )?;
        }

        Ok(())
    }

    /// Loads a Kromek D3S raw CSV log file from a stream.
    // Ported from: src/SpecFile_csv.cpp:SpecFile::load_from_D3S_raw
    pub fn load_from_d3s_raw<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(startpos) = input.stream_position() else {
            return false;
        };

        let mut reader = LineReader::new(BufReader::new(&mut *input));
        if self.load_from_d3s_raw_lr(&mut reader) {
            if let Ok(endpos) = reader.stream_position() {
                drop(reader);
                let _ = input.seek(SeekFrom::Start(endpos));
            }
            true
        } else {
            drop(reader);
            self.reset();
            let _ = input.seek(SeekFrom::Start(startpos));
            false
        }
    }

    fn load_from_d3s_raw_lr<R: BufRead + Seek>(&mut self, reader: &mut LineReader<R>) -> bool {
        self.reset();
        let Ok(startpos) = reader.stream_position() else {
            return false;
        };

        if self.load_from_d3s_raw_inner(reader).is_ok() {
            true
        } else {
            let _ = reader.seek(SeekFrom::Start(startpos));
            self.reset();
            false
        }
    }

    fn load_from_d3s_raw_inner<R: BufRead + Seek>(
        &mut self,
        reader: &mut LineReader<R>,
    ) -> Result<()> {
        const MAX_LINE_LEN: usize = 512 * 1024;

        let energy_cal: Arc<EnergyCalibration> = {
            let mut first_line = String::new();
            if !reader.next_line_str(&mut first_line, MAX_LINE_LEN)? {
                return Err(SpecUtilsError::SpecFile(
                    "Failed to get first line.".to_owned(),
                ));
            }
            let Some(mut pos) = first_line.find(',') else {
                return Err(SpecUtilsError::SpecFile(
                    "No comma in first line.".to_owned(),
                ));
            };
            if !icontains(&first_line[..pos], "Bin Number") {
                return Err(SpecUtilsError::SpecFile(
                    "No 'Bin Number' in first line before first comma.".to_owned(),
                ));
            }
            pos += 1;
            let fbytes = first_line.as_bytes();
            while pos < fbytes.len() && is_c_space(fbytes[pos]) {
                pos += 1;
            }
            if pos >= fbytes.len() {
                return Err(SpecUtilsError::SpecFile(
                    "Nearly empty first line.".to_owned(),
                ));
            }
            let mut channel_numbers = Vec::new();
            split_to_ints(&first_line[pos..], &mut channel_numbers);

            let mut second_line = String::new();
            if !reader.next_line_str(&mut second_line, MAX_LINE_LEN)? {
                return Err(SpecUtilsError::SpecFile(
                    "Failed to get second line.".to_owned(),
                ));
            }
            let Some(mut pos) = second_line.find(',') else {
                return Err(SpecUtilsError::SpecFile(
                    "No comma in second line.".to_owned(),
                ));
            };
            if !icontains(&second_line[..pos], "Energy[keV]") {
                return Err(SpecUtilsError::SpecFile(
                    "No 'Energy[keV]' in second line before first comma.".to_owned(),
                ));
            }
            pos += 1;
            let sbytes = second_line.as_bytes();
            while pos < sbytes.len() && is_c_space(sbytes[pos]) {
                pos += 1;
            }
            if pos >= sbytes.len() {
                return Err(SpecUtilsError::SpecFile(
                    "Nearly empty second line.".to_owned(),
                ));
            }

            let mut channel_energies = Vec::new();
            split_to_floats(&second_line[pos..], &mut channel_energies);
            if channel_energies.len() < 128 {
                return Err(SpecUtilsError::SpecFile(
                    "Too few channel numbers.".to_owned(),
                ));
            }

            let mut cal = EnergyCalibration::new();
            cal.set_lower_channel_energy(channel_energies.len(), channel_energies)
                .map_err(|e| SpecUtilsError::SpecFile(format!("Invalid channel energies: {e}")))?;
            Arc::new(cal)
        };

        let mut background_line_bytes = Vec::new();
        if !reader.next_line_bytes(&mut background_line_bytes, MAX_LINE_LEN)? {
            return Err(SpecUtilsError::SpecFile(
                "Failed to get background line.".to_owned(),
            ));
        }

        let header_line = if istarts_with_bytes(&background_line_bytes, b"Time,") {
            let hdr = String::from_utf8_lossy(&background_line_bytes).into_owned();
            background_line_bytes.clear();
            hdr
        } else {
            let mut hdr = String::new();
            if !reader.next_line_str(&mut hdr, MAX_LINE_LEN)? {
                return Err(SpecUtilsError::SpecFile(
                    "Failed to get header line.".to_owned(),
                ));
            }
            hdr
        };

        let mut time_index: Option<usize> = None;
        let mut date_index: Option<usize> = None;
        let mut riid_id_index: Option<usize> = None;
        let mut riid_conf_index: Option<usize> = None;
        let mut latitude_index: Option<usize> = None;
        let mut longitude_index: Option<usize> = None;
        let mut sensor_temp_index: Option<usize> = None;
        let mut battery_index: Option<usize> = None;
        let mut live_time_index: Option<usize> = None;
        let mut neutron_index: Option<usize> = None;
        let mut dose_index: Option<usize> = None;
        let mut dose_unit_index: Option<usize> = None;
        let mut bin_start_index: Option<usize> = None;
        let mut bin_last_index: Option<usize> = None;

        let mut headers = split_no_delim_compress(&header_line, ",");
        for (index, hdr) in headers.iter_mut().enumerate() {
            trim(hdr);

            if istarts_with(hdr, "Time") {
                time_index = Some(index);
            } else if istarts_with(hdr, "Date") {
                date_index = Some(index);
            } else if istarts_with(hdr, "Detection_ID") {
                riid_id_index = Some(index);
            } else if istarts_with(hdr, "Confidence") {
                riid_conf_index = Some(index);
            } else if istarts_with(hdr, "Latitude") {
                latitude_index = Some(index);
            } else if istarts_with(hdr, "Longitude") {
                longitude_index = Some(index);
            } else if istarts_with(hdr, "Sensor Temp") {
                sensor_temp_index = Some(index);
            } else if istarts_with(hdr, "Battery") {
                battery_index = Some(index);
            } else if istarts_with(hdr, "Livetime") {
                live_time_index = Some(index);
            } else if istarts_with(hdr, "Neutron Count") {
                neutron_index = Some(index);
            } else if iequals_ascii(hdr, "Dose") {
                dose_index = Some(index);
            } else if istarts_with(hdr, "Dose Unit") {
                dose_unit_index = Some(index);
            } else if istarts_with(hdr, "Bin(") {
                if bin_start_index.is_none() {
                    bin_start_index = Some(index);
                } else {
                    bin_last_index = Some(index);
                }
            }
        }

        let (Some(bin_start), Some(bin_last), Some(live_time_idx)) =
            (bin_start_index, bin_last_index, live_time_index)
        else {
            return Err(SpecUtilsError::SpecFile(
                "Failed to find necessary CSV headers".to_owned(),
            ));
        };

        if bin_last < bin_start || (bin_last - bin_start + 1) != energy_cal.num_channels() {
            return Err(SpecUtilsError::SpecFile(
                "Number of Bin(...) columns doesnt match number of channel energies".to_owned(),
            ));
        }

        let mut detectors_analysis: Option<DetectorAnalysis> = None;
        let mut sample_num = 1i32;

        let mut parse_spectrum_line = |line_bytes: &[u8]| -> Option<Measurement> {
            let fields = split_bytes_no_delim_compress(line_bytes, b',');
            if fields.len() <= bin_last {
                return None;
            }

            let get_field_bytes = |index: Option<usize>| -> &[u8] {
                index
                    .and_then(|idx| fields.get(idx).copied())
                    .unwrap_or(&[])
            };
            let get_field_str = |index: Option<usize>| -> String {
                String::from_utf8_lossy(get_field_bytes(index)).into_owned()
            };

            let mut failed_any_parse = false;
            let mut gamma_sum = 0.0_f64;
            let nchannel = energy_cal.num_channels();
            let mut channel_counts = vec![0.0_f32; nchannel];
            let end_bin = (bin_last + 1).min(bin_start + nchannel).min(fields.len());

            for (channel_num, field) in fields[bin_start..end_bin].iter().enumerate() {
                if channel_num >= channel_counts.len() {
                    break;
                }
                if let Some(val) = parse_float_bytes(field) {
                    channel_counts[channel_num] = val;
                    gamma_sum += f64::from(val);
                } else {
                    failed_any_parse = true;
                }
            }

            if gamma_sum <= 0.0 {
                return None;
            }

            let mut m = Measurement::new();

            // Live time is in milliseconds.
            if let Some(lt) = parse_float_bytes(get_field_bytes(Some(live_time_idx))) {
                m.live_time = lt / 1000.0;
                m.real_time = m.live_time;
            } else {
                m.live_time = 0.0;
            }

            m.gamma_counts = Some(Arc::new(channel_counts));
            m.gamma_count_sum = gamma_sum;
            m.energy_calibration = Arc::clone(&energy_cal);

            let date_str = get_field_str(date_index);
            let time_str = get_field_str(time_index);
            let date_time = format!("{date_str} {time_str}");
            m.start_time = time_from_string(date_time, DateParseEndianType::MiddleEndianFirst);

            if let Some(nc) = parse_float_bytes(get_field_bytes(neutron_index)) {
                m.contained_neutron = true;
                m.neutron_counts_sum = f64::from(nc);
                m.neutron_counts.push(nc);
            }

            let lat_str = get_field_str(latitude_index);
            let lon_str = get_field_str(longitude_index);
            if let (Some((lat, _)), Some((lon, _))) =
                (parse_prefix_f64(&lat_str), parse_prefix_f64(&lon_str))
            {
                if valid_latitude(lat) && valid_longitude(lon) && (lat != lon) {
                    let geo = GeographicPoint {
                        latitude: lat,
                        longitude: lon,
                        ..GeographicPoint::default()
                    };
                    let loc = LocationState {
                        state_type: StateType::Instrument,
                        geo_location: Some(Arc::new(geo)),
                        ..LocationState::default()
                    };
                    m.location = Some(Arc::new(loc));
                }
            } else {
                m.parse_warnings
                    .push("Could not interpret lat/lon".to_owned());
            }

            let temp_str = get_field_str(sensor_temp_index);
            if temp_str.len() > 1 {
                m.remarks.push(format!("Sensor temperature: {temp_str} C"));
            }

            let battery_str = get_field_str(battery_index);
            if battery_str.len() > 1 {
                m.remarks.push(format!("Battery: {battery_str} %"));
            }

            m.sample_number = sample_num;
            sample_num += 1;

            let mut riid_str = get_field_str(riid_id_index);
            if riid_str == "NODET" {
                riid_str.clear();
            }

            let riid_conf_str = get_field_str(riid_conf_index);
            let dose_str = get_field_str(dose_index);
            let raw_dose_unit = get_field_bytes(dose_unit_index);
            let is_latin1_usv = raw_dose_unit == [181, b'S', b'v', b'/', b'h'];
            let dose_unit_str = if is_latin1_usv {
                "uSv/h".to_owned()
            } else {
                String::from_utf8_lossy(raw_dose_unit).into_owned()
            };

            if !riid_str.is_empty() || !dose_str.is_empty() {
                let mut result = DetectorAnalysisResult::new();
                result.nuclide = riid_str.clone();
                result.id_confidence = riid_conf_str.clone();
                result.remark = format!("For sample {}", m.sample_number);

                let mut remark = String::new();
                if !riid_str.is_empty() {
                    remark.push_str("RIID result: ");
                    remark.push_str(&riid_str);
                    if !riid_conf_str.is_empty() {
                        remark.push_str(", confidence: ");
                        remark.push_str(&riid_conf_str);
                    }
                }
                if !dose_str.is_empty() {
                    if !remark.is_empty() {
                        remark.push_str(", ");
                    }
                    remark.push_str("Dose: ");
                    remark.push_str(&dose_str);
                    remark.push(' ');
                    remark.push_str(&dose_unit_str);
                }
                if !remark.is_empty() {
                    m.remarks.push(remark);
                }

                if let Some(mut dose_rate) = parse_float(&dose_str) {
                    let unit_bytes: &[u8] = if is_latin1_usv {
                        b"uSv/h"
                    } else {
                        raw_dose_unit
                    };
                    match dose_units_usv_per_h(unit_bytes) {
                        Ok(unit) => dose_rate *= unit,
                        Err(_) => {
                            m.parse_warnings.push(format!(
                                "Dose rate units ('{dose_str}') couldnt be identified; assuming uSv/hr"
                            ));
                            if !result.remark.is_empty() {
                                result.remark.push_str(", ");
                            }
                            result.remark.push_str("Dose unit not known");
                            if !dose_unit_str.is_empty() {
                                result.remark.push_str(": ");
                                result.remark.push_str(&dose_unit_str);
                            }
                        }
                    }
                    result.dose_rate = dose_rate;
                    m.dose_rate = dose_rate;
                }

                detectors_analysis
                    .get_or_insert_with(DetectorAnalysis::new)
                    .results
                    .push(result);
            }

            if failed_any_parse {
                m.parse_warnings
                    .push("Not all gamma channel data was successfully parsed.".to_owned());
            }

            Some(m)
        };

        if let Some(mut background) = parse_spectrum_line(&background_line_bytes)
            && background.gamma_count_sum() >= 1.0
        {
            background.source_type = SourceType::Background;
            self.measurements.push(Arc::new(background));
        }

        let mut line_bytes = Vec::new();
        while reader.next_line_bytes(&mut line_bytes, MAX_LINE_LEN)? {
            if let Some(mut m) = parse_spectrum_line(&line_bytes)
                && m.gamma_count_sum() >= 1.0
            {
                m.source_type = SourceType::Foreground;
                self.measurements.push(Arc::new(m));
            }
        }

        if self.measurements.is_empty() {
            return Err(SpecUtilsError::SpecFile("No measurements found".to_owned()));
        }

        self.parse_warnings.push(
            "Real time was not provided in the file so has been set to the live-time - dead time is unknown."
                .to_owned(),
        );

        if let Some(da) = detectors_analysis {
            self.detectors_analysis = Some(Arc::new(da));
        }

        self.manufacturer = "Kromek".to_owned();
        self.instrument_model = "D3S".to_owned();
        self.detector_type = DetectorType::KromekD3S;

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        Ok(())
    }

    /// Writes the entire [`SpecFile`] in human-readable TXT format.
    // Ported from: src/SpecFile_csv.cpp:SpecFile::write_txt
    pub fn write_txt<W: Write>(&self, ostr: &mut W) -> bool {
        self.write_txt_inner(ostr).is_ok()
    }

    fn write_txt_inner<W: Write>(&self, ostr: &mut W) -> std::io::Result<()> {
        const ENDLINE: &str = "\r\n";

        write!(ostr, "Original File Name: {}{ENDLINE}", self.filename)?;
        write!(
            ostr,
            "TotalGammaLiveTime: {} seconds{ENDLINE}",
            fmt_cpp_g6(f64::from(self.gamma_live_time))
        )?;
        write!(
            ostr,
            "TotalRealTime: {} seconds{ENDLINE}",
            fmt_cpp_g6(f64::from(self.gamma_real_time))
        )?;
        write!(
            ostr,
            "TotalGammaCounts: {} seconds{ENDLINE}",
            fmt_cpp_g6(self.gamma_count_sum)
        )?;
        write!(
            ostr,
            "TotalNeutron: {} seconds{ENDLINE}",
            fmt_cpp_g6(self.neutron_counts_sum)
        )?;
        if !self.instrument_id.is_empty() {
            write!(ostr, "Serial number {}{ENDLINE}", self.instrument_id)?;
        }

        for remark in &self.remarks {
            write!(ostr, "Remark: {remark}{ENDLINE}")?;
        }

        if !self.manufacturer.is_empty() {
            let mut txt = self.manufacturer.clone();
            ireplace_all(&mut txt, "\n", " ");
            ireplace_all(&mut txt, "\r", " ");
            write!(ostr, "Manufacturer: {txt}{ENDLINE}")?;
        }

        if !self.instrument_model.is_empty() {
            let mut txt = self.instrument_model.clone();
            ireplace_all(&mut txt, "\n", " ");
            ireplace_all(&mut txt, "\r", " ");
            write!(ostr, "Model: {txt}{ENDLINE}")?;
        }

        if self.detector_type != DetectorType::Unknown {
            write!(
                ostr,
                "DetectorType: {}{ENDLINE}",
                detector_type_to_string(self.detector_type)
            )?;
        }

        for m in &self.measurements {
            m.write_txt_inner(ostr)?;
        }

        Ok(())
    }

    /// Writes all measurements in CSV format.
    // Ported from: src/SpecFile_csv.cpp:SpecFile::write_csv
    pub fn write_csv<W: Write>(&self, ostr: &mut W) -> bool {
        for meas in &self.measurements {
            if !meas.write_csv(ostr) {
                return false;
            }
        }
        true
    }
}

impl Measurement {
    /// Parses a single measurement from a generic TXT or CSV stream. On failure, resets `self`
    /// and rewinds `istr` to its original position.
    // Ported from: src/SpecFile_csv.cpp:Measurement::set_info_from_txt_or_csv
    pub fn set_info_from_txt_or_csv<R: Read + Seek>(&mut self, istr: &mut R) -> Result<()> {
        let orig_pos = istr.stream_position()?;
        let mut reader = LineReader::new(BufReader::new(&mut *istr));
        match self.set_info_from_txt_or_csv_lr(&mut reader) {
            Ok(()) => {
                let endpos = reader.stream_position()?;
                drop(reader);
                istr.seek(SeekFrom::Start(endpos))?;
                Ok(())
            }
            Err(e) => {
                drop(reader);
                self.reset();
                let _ = istr.seek(SeekFrom::Start(orig_pos));
                Err(e)
            }
        }
    }

    fn set_info_from_txt_or_csv_lr<R: BufRead + Seek>(
        &mut self,
        reader: &mut LineReader<R>,
    ) -> Result<()> {
        let orig_pos = reader.stream_position()?;

        if self.set_info_from_avid_mobile_txt_lr(reader).is_ok() {
            return Ok(());
        }
        self.reset();

        let res = self.set_info_from_txt_or_csv_inner(reader);
        if res.is_err() {
            self.reset();
            let _ = reader.seek(SeekFrom::Start(orig_pos));
        }
        res
    }

    fn set_info_from_txt_or_csv_inner<R: BufRead + Seek>(
        &mut self,
        reader: &mut LineReader<R>,
    ) -> Result<()> {
        const K_CHANNEL: i32 = 0;
        const K_ENERGY: i32 = 1;
        const K_COUNTS: i32 = 2;
        const MAXLEN: usize = 1024 * 1024;

        let mut energy_units: f32 = 1.0;
        let mut column_map: BTreeMap<usize, i32> = BTreeMap::new();
        let mut poly_calib_coeff: Vec<f32> = Vec::new();

        let mut line = String::new();
        let mut nlines_used: usize = 0;
        let mut nlines_total: usize = 0;
        let mut location: Option<LocationState> = None;

        while reader.next_line_str(&mut line, MAXLEN)? {
            if line.len() > (MAXLEN - 5) {
                return Err(SpecUtilsError::SpecFile("Found to long of line".to_owned()));
            }

            trim(&mut line);
            to_lower_ascii(&mut line);

            if line.is_empty() {
                continue;
            }

            nlines_total += 1;
            if nlines_total > 75 {
                return Err(SpecUtilsError::SpecFile(
                    "To many lines of info before spectrum data".to_owned(),
                ));
            }

            let has_comma = line.contains(',');
            let no_split_space = column_map.is_empty()
                && !line.as_bytes()[0].is_ascii_digit()
                && !istarts_with(&line, "Channel Energy Counts");
            let delim = if has_comma {
                ","
            } else if no_split_space {
                "\t,;"
            } else {
                "\t, ;"
            };

            let split_fields = split(&line, delim);
            let mut fields: Vec<String> = Vec::with_capacity(split_fields.len());
            for mut s in split_fields {
                trim(&mut s);
                if !s.is_empty() {
                    fields.push(s);
                }
            }

            let nfields = fields.len();
            if nfields == 0 {
                continue;
            }

            if starts_with_number(&fields[0]) {
                let no_column_map_yet = column_map.is_empty()
                    || (column_map.len() == 1 && column_map.values().next() != Some(&K_COUNTS));
                if no_column_map_yet {
                    if nfields == 1 {
                        return Err(SpecUtilsError::SpecFile(
                            "Headerless single-column data; leaving for TKA parser".to_owned(),
                        ));
                    } else if nfields == 2
                        && fields[1].as_bytes().first().is_some_and(u8::is_ascii_digit)
                    {
                        column_map.insert(0, K_ENERGY);
                        column_map.insert(1, K_COUNTS);
                    } else if nfields > 2
                        && nfields < 9
                        && fields[1].as_bytes().first().is_some_and(u8::is_ascii_digit)
                        && fields[2].as_bytes().first().is_some_and(u8::is_ascii_digit)
                    {
                        if fields[0].contains('.') {
                            column_map.insert(0, K_ENERGY);
                            column_map.insert(1, K_COUNTS);
                        } else {
                            column_map.insert(0, K_CHANNEL);
                            column_map.insert(1, K_ENERGY);
                            column_map.insert(2, K_COUNTS);
                        }
                    } else {
                        let first_ch = fields[0].chars().next().unwrap_or(' ');
                        return Err(SpecUtilsError::SpecFile(format!(
                            "unrecognized line that started with digit '{first_ch}'"
                        )));
                    }
                }

                if no_column_map_yet && fields.len() == 4 {
                    let mut cals = Vec::new();
                    if split_to_floats(&line, &mut cals) {
                        let eqn: Vec<f32> = if cals.len() > 1 {
                            cals[1..].to_vec()
                        } else {
                            Vec::new()
                        };

                        if eqn.len() >= 3 && eqn[0].abs() < 3000.0 && eqn[1] >= 0.0 {
                            let current_pos = reader.stream_position()?;
                            let mut channeldata = String::new();
                            let mut parsed_special = false;

                            if reader.next_line_str(&mut channeldata, MAXLEN)? {
                                nlines_total += 1;
                                let post_pos = reader.stream_position()?;
                                let eof_pos = reader.seek(SeekFrom::End(0))?;
                                reader.seek(SeekFrom::Start(post_pos))?;
                                if post_pos == eof_pos {
                                    reader.set_eof();
                                }

                                let mut channels = Vec::new();
                                if split_to_floats(&channeldata, &mut channels) {
                                    if post_pos == eof_pos {
                                        nlines_used += 1;
                                        let nchan = channels.len();
                                        if nchan >= 64 {
                                            let mut newcal = EnergyCalibration::new();
                                            if newcal.set_polynomial(nchan, &eqn, &[]).is_ok() {
                                                self.energy_calibration = Arc::new(newcal);
                                                self.gamma_counts = Some(Arc::new(channels));
                                                parsed_special = true;
                                            }
                                        }
                                    } else if channels.len() == 2 {
                                        let mut col_channels = Vec::new();
                                        let mut col_ok = true;
                                        let mut str_line = String::new();
                                        while reader.next_line_str(&mut str_line, MAXLEN)? {
                                            nlines_total += 1;
                                            trim(&mut str_line);
                                            if str_line.is_empty() {
                                                continue;
                                            }
                                            let mut vals = Vec::new();
                                            if !split_to_floats(&str_line, &mut vals)
                                                || vals.len() != 2
                                            {
                                                col_ok = false;
                                                break;
                                            }
                                            nlines_used += 1;
                                            col_channels.push(vals[1]);
                                        }

                                        if col_ok {
                                            let valid_calib = calibration_is_valid(
                                                EnergyCalType::Polynomial,
                                                &eqn,
                                                &[],
                                                col_channels.len(),
                                            );
                                            if valid_calib && col_channels.len() >= 64 {
                                                nlines_used += 1;
                                                self.live_time = cals[0];
                                                let mut newcal = EnergyCalibration::new();
                                                if newcal
                                                    .set_polynomial(col_channels.len(), &eqn, &[])
                                                    .is_ok()
                                                {
                                                    self.energy_calibration = Arc::new(newcal);
                                                    self.gamma_counts =
                                                        Some(Arc::new(col_channels));
                                                    parsed_special = true;
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            if parsed_special {
                                break;
                            }
                            reader.seek(SeekFrom::Start(current_pos))?;
                        }
                    }
                }

                let mut channels: Vec<i32> = Vec::new();
                let mut counts: Vec<f32> = Vec::new();
                let mut energies: Vec<f32> = Vec::new();

                let mut position = reader.stream_position()?;

                loop {
                    nlines_total += 1;

                    if line.len() > (MAXLEN - 5) {
                        return Err(SpecUtilsError::SpecFile("Found to long of line".to_owned()));
                    }

                    trim(&mut line);
                    let data_fields: Vec<String> = split(&line, "\t, ;")
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect();

                    if !data_fields.is_empty() {
                        if !starts_with_number(&data_fields[0]) {
                            reader.seek(SeekFrom::Start(position))?;
                            break;
                        }

                        let mut channel: i32 = 0;
                        let mut energy: f32 = 0.0;
                        let mut count: f32 = 0.0;

                        for (col, field) in data_fields.iter().enumerate() {
                            if let Some(&col_type) = column_map.get(&col) {
                                match col_type {
                                    K_CHANNEL => {
                                        if let Some(v) = parse_int(field) {
                                            channel = v;
                                        }
                                    }
                                    K_ENERGY => {
                                        if let Some(v) = parse_float(field) {
                                            energy = v;
                                        }
                                    }
                                    K_COUNTS => {
                                        if let Some(v) = parse_float(field) {
                                            count = v;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }

                        if energy.is_finite() && count.is_finite() {
                            energy *= energy_units;

                            if energies.last().is_some_and(|&prev| prev > energy)
                                || channels.last().is_some_and(|&prev| prev > channel)
                            {
                                return Err(SpecUtilsError::SpecFile(
                                    "Found decreasing energy".to_owned(),
                                ));
                            }

                            nlines_used += 1;
                            energies.push(energy);
                            counts.push(count);
                            channels.push(channel);
                            position = reader.stream_position()?;
                        }
                    }

                    if !reader.next_line_str(&mut line, MAXLEN)? {
                        break;
                    }
                }

                if counts.is_empty() {
                    return Err(SpecUtilsError::SpecFile(
                        "Didnt find any channel counts".to_owned(),
                    ));
                }

                let counts_len = counts.len();
                self.gamma_counts = Some(Arc::new(counts));

                if energies.len() >= counts_len && energies.last().is_some_and(|&e| e != 0.0) {
                    if energies.len() > 2 && energies[1] > 20000.0 {
                        for val in &mut energies {
                            *val *= 0.001;
                        }
                    }

                    let mut newcal = EnergyCalibration::new();
                    match newcal.set_lower_channel_energy(counts_len, energies) {
                        Ok(()) => self.energy_calibration = Arc::new(newcal),
                        Err(e) => self
                            .parse_warnings
                            .push(format!("Lower channel energies provided were invalid: {e}")),
                    }
                }

                break;
            } else if column_map.empty_and_is_header(&fields[0]) {
                nlines_used += 1;

                for (i, field) in fields.iter().enumerate() {
                    if starts_with(field, "channel")
                        || starts_with(field, "ch")
                        || starts_with(field, "Канал")
                        || field == "##"
                    {
                        column_map.insert(i, K_CHANNEL);
                    } else if starts_with(field, "energy") || starts_with(field, "en") {
                        column_map.insert(i, K_ENERGY);
                        if contains(field, "mev") {
                            energy_units = 1000.0;
                        } else if contains(field, "(ev)") || contains(field, "[ev]") {
                            energy_units = 0.001;
                        }

                        let kevpos = field.find("(kev)").or_else(|| field.find("[kev]"));
                        if let Some(kp) = kevpos
                            && field.len() - kp > 3
                            && kp + 5 <= field.len()
                        {
                            let mut restofline = field[kp + 5..].to_owned();
                            trim(&mut restofline);
                            if istarts_with(&restofline, "count")
                                || istarts_with(&restofline, "data")
                                || istarts_with(&restofline, "signal")
                                || istarts_with(&restofline, "detector")
                                || istarts_with(&restofline, "Отсчеты")
                            {
                                column_map.insert(i + 1, K_COUNTS);
                            }
                        }
                    } else if starts_with(field, "counts")
                        || starts_with(field, "data")
                        || starts_with(field, "selection")
                        || starts_with(field, "signal")
                        || starts_with(field, "detector")
                    {
                        let num_records =
                            column_map.values().filter(|&&v| v >= K_COUNTS).count() as i32;
                        column_map.insert(i, K_COUNTS + num_records);
                    }
                }

                let has_energy_col = column_map.values().any(|&v| v == K_ENERGY);
                let has_counts_col = column_map.values().any(|&v| v >= K_COUNTS);
                if has_energy_col && !has_counts_col && fields.iter().any(|f| starts_with(f, "eff"))
                {
                    return Err(SpecUtilsError::SpecFile(
                        "File appears to be an efficiency CSV, not a spectrum file.".to_owned(),
                    ));
                }
            } else if starts_with(&fields[0], "remark") {
                nlines_used += 1;
                let mut used = false;

                if let Some(pos) = fields.iter().position(|f| f == "starttime")
                    && pos + 1 < fields.len()
                {
                    used = true;
                    self.start_time = time_from_string(
                        fields[pos + 1].clone(),
                        DateParseEndianType::MiddleEndianFirst,
                    );
                }
                if let Some(pos) = fields.iter().position(|f| f == "livetime")
                    && pos + 1 < fields.len()
                {
                    used = true;
                    self.live_time = time_duration_string_to_seconds(&fields[pos + 1]);
                }
                if let Some(pos) = fields.iter().position(|f| f == "realtime")
                    && pos + 1 < fields.len()
                {
                    used = true;
                    self.real_time = time_duration_string_to_seconds(&fields[pos + 1]);
                }

                if self.sample_number < 0 {
                    self.sample_number = sample_num_from_remark(&line);
                    used |= self.sample_number > -1;
                }

                if location.as_ref().is_none_or(|l| l.speed.is_nan())
                    && let Ok(speed) = speed_from_remark(&line)
                {
                    let loc = location.get_or_insert_with(|| LocationState {
                        state_type: StateType::Instrument,
                        ..LocationState::default()
                    });
                    loc.speed = speed;
                    self.location = Some(Arc::new(loc.clone()));
                    used = true;
                }

                if self.detector_name.is_empty() {
                    self.detector_name = detector_name_from_remark(&line);
                    used |= !self.detector_name.is_empty();
                }

                if !used && let Some(pos) = line.find([' ', ':', '\t']) {
                    let remark = &line[pos + 1..];
                    let Some(non_sep) = remark.find(|c: char| !matches!(c, ' ' | ':' | '\t'))
                    else {
                        return Err(SpecUtilsError::SpecFile("Empty remark value".to_owned()));
                    };
                    self.remarks.push(remark[non_sep..].to_owned());
                }
            } else if istarts_with(&fields[0], "starttime")
                || istarts_with(&fields[0], "Measurement start")
                || istarts_with(&fields[0], "Started at")
            {
                nlines_used += 1;

                let mut timestr = String::new();
                if nfields > 1 {
                    timestr = fields[1].clone();
                }
                if nfields > 2 {
                    timestr.push(' ');
                    timestr.push_str(&fields[2]);
                }

                if timestr.len() < 2
                    && let Some(colonpos) = fields[0].find(':')
                    && fields[0].len() - colonpos > 2
                {
                    timestr = fields[0][colonpos + 1..].to_owned();
                    trim(&mut timestr);
                }

                self.start_time = time_from_string(timestr, DateParseEndianType::MiddleEndianFirst);
            } else if istarts_with(&fields[0], "LiveTime")
                || istarts_with(&fields[0], "live time")
                || istarts_with(&fields[0], "Живое время")
            {
                nlines_used += 1;

                if nfields > 1 {
                    self.live_time = time_duration_string_to_seconds(&fields[1]);
                } else if fields[0].len() >= 8 {
                    let fbytes = fields[0].as_bytes();
                    let start = (fbytes.len() - 1).min(8);
                    let rest = &fbytes[start..];
                    if let Some(semipos) =
                        rest.iter().position(|&b| matches!(b, b' ' | b':' | b'\t'))
                        && (semipos + 2) < fbytes.len()
                    {
                        let after = trim_bytes(&rest[semipos + 1..]);
                        self.live_time = time_duration_bytes_to_seconds(after);
                    }
                }
            } else if istarts_with(&fields[0], "realtime")
                || istarts_with(&fields[0], "Real time")
                || istarts_with(&fields[0], "Total time")
                || istarts_with(&fields[0], "Реальное время")
            {
                nlines_used += 1;

                if nfields > 1 {
                    self.real_time = time_duration_string_to_seconds(&fields[1]);
                } else if let Some(semipos) = fields[0].find(':')
                    && (semipos + 2) < fields[0].len()
                {
                    let mut restofline = fields[0][semipos + 1..].to_owned();
                    trim(&mut restofline);
                    self.real_time = time_duration_string_to_seconds(&restofline);
                }
            } else if starts_with(&fields[0], "neutroncount") {
                nlines_used += 1;

                if nfields > 1 {
                    let Some((val, _)) = parse_prefix_f64(&fields[1]) else {
                        return Err(SpecUtilsError::SpecFile(format!(
                            "Invalid neutroncount: {}",
                            fields[1]
                        )));
                    };
                    self.neutron_counts_sum = val;
                    self.contained_neutron = true;
                }
            } else if starts_with(&fields[0], "samplenumber") {
                nlines_used += 1;

                if nfields > 1 {
                    let Some((val, _)) = parse_prefix_i32(&fields[1]) else {
                        return Err(SpecUtilsError::SpecFile(format!(
                            "Invalid samplenumber: {}",
                            fields[1]
                        )));
                    };
                    self.sample_number = val;
                }
            } else if starts_with(&fields[0], "detectorname") {
                nlines_used += 1;

                if nfields > 1 {
                    self.detector_name = fields[1].clone();
                }
            } else if starts_with(&fields[0], "detectortype") {
                nlines_used += 1;

                if nfields > 1 {
                    self.detector_description = fields[1].clone();
                }
            } else if starts_with(&fields[0], "title") {
                nlines_used += 1;

                if let Some(pos) = line.find([' ', ':', '\t']) {
                    let rest = &line[pos + 1..];
                    let Some(non_sep) = rest.find(|c: char| !matches!(c, ' ' | ':' | '\t')) else {
                        return Err(SpecUtilsError::SpecFile("Empty title".to_owned()));
                    };
                    self.title = rest[non_sep..].to_owned();
                }
            } else if starts_with(&fields[0], "calibcoeff") {
                nlines_used += 1;

                let mut a = 0.0_f32;
                let mut b = 0.0_f32;
                let mut c = 0.0_f32;
                let mut d = 0.0_f32;
                if let Some(pos) = line.find("a=")
                    && pos + 2 < line.len()
                    && let Some(v) = parse_float(&line[pos + 2..])
                {
                    a = v;
                }
                if let Some(pos) = line.find("b=")
                    && pos + 2 < line.len()
                    && let Some(v) = parse_float(&line[pos + 2..])
                {
                    b = v;
                }
                if let Some(pos) = line.find("c=")
                    && pos + 2 < line.len()
                    && let Some(v) = parse_float(&line[pos + 2..])
                {
                    c = v;
                }
                if let Some(pos) = line.find("d=")
                    && pos + 2 < line.len()
                    && let Some(v) = parse_float(&line[pos + 2..])
                {
                    d = v;
                }

                if c > 0.0 || b > 0.0 {
                    poly_calib_coeff = vec![d, c, b, a];
                }
            } else if poly_calib_coeff.is_empty()
                && starts_with(&fields[0], "energy calibration")
                && fields.len() >= 3
                && starts_with(&fields[1], "offset:")
                && starts_with(&fields[2], "slope:")
            {
                let mut vals_map: BTreeMap<String, f32> = BTreeMap::new();
                vals_map.insert("offset".to_owned(), 0.0);
                vals_map.insert("slope".to_owned(), 0.0);
                vals_map.insert("quadratic".to_owned(), 0.0);

                for field in &fields[1..] {
                    let parts = split(field, ": \t");
                    if parts.len() >= 2
                        && let Some(val) = parse_float(&parts[1])
                    {
                        vals_map.insert(parts[0].clone(), val);
                    }
                }

                poly_calib_coeff = vec![
                    vals_map.get("offset").copied().unwrap_or(0.0),
                    vals_map.get("slope").copied().unwrap_or(0.0),
                    vals_map.get("quadratic").copied().unwrap_or(0.0),
                ];
                while poly_calib_coeff.last() == Some(&0.0) {
                    poly_calib_coeff.pop();
                }
            } else if column_map.is_empty() && nfields >= 2 {
                let mut has_energy = false;
                let mut has_eff = false;
                let mut has_counts = false;
                for f in &fields {
                    if starts_with(f, "en") {
                        has_energy = true;
                    }
                    if starts_with(f, "eff") {
                        has_eff = true;
                    }
                    if starts_with(f, "count")
                        || starts_with(f, "data")
                        || starts_with(f, "signal")
                        || starts_with(f, "detector")
                    {
                        has_counts = true;
                    }
                }

                if has_energy && has_eff && !has_counts {
                    return Err(SpecUtilsError::SpecFile(
                        "File appears to be an efficiency CSV, not a spectrum file.".to_owned(),
                    ));
                }
            }
        }

        if nlines_total < 10 || nlines_used < ((0.25 * (nlines_total as f64)).ceil() as usize) {
            return Err(SpecUtilsError::SpecFile(
                "Not enough (useful) lines in the file.".to_owned(),
            ));
        }

        let nchannel = self.gamma_counts.as_ref().map_or(0, |gc| gc.len());
        if nchannel >= 2
            && poly_calib_coeff.len() >= 2
            && self.energy_calibration.cal_type() == EnergyCalType::InvalidEquationType
        {
            let mut newcal = EnergyCalibration::new();
            match newcal.set_polynomial(nchannel, &poly_calib_coeff, &[]) {
                Ok(()) => self.energy_calibration = Arc::new(newcal),
                Err(e) => self.parse_warnings.push(format!(
                    "Provided energy calibration coefficients apear to be invalid: {e}"
                )),
            }
        }

        if (2..65540).contains(&nchannel)
            && !column_map.is_empty()
            && self.energy_calibration.cal_type() == EnergyCalType::InvalidEquationType
        {
            let have_channel_col = column_map.values().any(|&v| v == K_COUNTS);
            let have_energy_col = column_map.values().any(|&v| v == K_ENERGY);

            if have_channel_col && !have_energy_col {
                let mut newcal = EnergyCalibration::new();
                if newcal
                    .set_default_polynomial(
                        nchannel,
                        &[0.0_f32, 3000.0_f32 / (nchannel as f32)],
                        &[],
                    )
                    .is_ok()
                {
                    self.energy_calibration = Arc::new(newcal);
                }
            }
        }

        if nchannel < 5 || self.energy_calibration.cal_type() == EnergyCalType::InvalidEquationType
        {
            return Err(SpecUtilsError::SpecFile(
                "Measurement::set_info_from_txt_or_csv(...)\n\tI was unable to load the spectrum, probably due to missing data or an invalid line somewhere"
                    .to_owned(),
            ));
        }

        if self.contained_neutron {
            self.neutron_counts = vec![self.neutron_counts_sum as f32];
        }

        if let Some(ref gc) = self.gamma_counts {
            for &f in gc.iter() {
                self.gamma_count_sum += f64::from(f);
            }
        }

        if self.real_time > f32::EPSILON && self.live_time.abs() < f32::EPSILON {
            self.live_time = self.real_time;
            self.parse_warnings.push(
                "Measurement did not contain Live Time, so setting this to Real Time".to_owned(),
            );
        } else if self.live_time > f32::EPSILON && self.real_time.abs() < f32::EPSILON {
            self.real_time = self.live_time;
            self.parse_warnings.push(
                "Measurement did not contain Real Time, so setting this to Live Time".to_owned(),
            );
        }

        Ok(())
    }

    /// Parses an Avid / RSL mobile text spectrum from a stream. On failure, rewinds `istr` to
    /// its original position.
    // Ported from: src/SpecFile_csv.cpp:Measurement::set_info_from_avid_mobile_txt
    pub fn set_info_from_avid_mobile_txt<R: Read + Seek>(&mut self, istr: &mut R) -> Result<()> {
        let orig_pos = istr.stream_position()?;
        let mut reader = LineReader::new(BufReader::new(&mut *istr));
        match self.set_info_from_avid_mobile_txt_lr(&mut reader) {
            Ok(()) => {
                let endpos = reader.stream_position()?;
                drop(reader);
                istr.seek(SeekFrom::Start(endpos))?;
                Ok(())
            }
            Err(e) => {
                drop(reader);
                let _ = istr.seek(SeekFrom::Start(orig_pos));
                Err(e)
            }
        }
    }

    fn set_info_from_avid_mobile_txt_lr<R: BufRead + Seek>(
        &mut self,
        reader: &mut LineReader<R>,
    ) -> Result<()> {
        let orig_pos = reader.stream_position()?;
        let res = self.set_info_from_avid_mobile_txt_inner(reader, orig_pos);
        if res.is_err() {
            let _ = reader.seek(SeekFrom::Start(orig_pos));
        }
        res
    }

    fn set_info_from_avid_mobile_txt_inner<R: BufRead + Seek>(
        &mut self,
        reader: &mut LineReader<R>,
        orig_pos: u64,
    ) -> Result<()> {
        let mut line = String::new();
        if !reader.next_line_str(&mut line, 64 * 1024)? {
            return Err(SpecUtilsError::SpecFile(String::new()));
        }

        if line.len() < 8 || line.len() > 100 {
            return Err(SpecUtilsError::SpecFile(String::new()));
        }

        const ALLOWED_BYTES: &[u8] = b"0123456789 ,\r\n\t+-e.";
        if line.as_bytes().iter().any(|b| !ALLOWED_BYTES.contains(b)) {
            return Err(SpecUtilsError::SpecFile(String::new()));
        }

        let flinefields = split(&line, " ,\t");
        if flinefields.len() != 4 {
            return Err(SpecUtilsError::SpecFile(String::new()));
        }

        let mut fline = Vec::new();
        if !split_to_floats(&line, &mut fline) || fline.len() != 4 {
            return Err(SpecUtilsError::SpecFile(String::new()));
        }

        let eqn = fline[1..].to_vec();
        let realtime = fline[0];
        if realtime < -f32::EPSILON {
            return Err(SpecUtilsError::SpecFile(String::new()));
        }

        if !reader.next_line_str(&mut line, 64 * 1024)? {
            return Err(SpecUtilsError::SpecFile(String::new()));
        }

        if !split_to_floats(&line, &mut fline) {
            return Err(SpecUtilsError::SpecFile(String::new()));
        }

        if fline.len() < 127 && fline.len() != 2 {
            return Err(SpecUtilsError::SpecFile(String::new()));
        }

        let counts = if fline.len() >= 127 {
            if reader.next_line_str(&mut line, 64 * 1024)? && !line.is_empty() {
                return Err(SpecUtilsError::SpecFile(String::new()));
            }
            fline
        } else {
            let mut channelnum = fline[0];
            let counts0 = fline[1];

            if channelnum.abs() > f32::EPSILON
                && (f64::from(channelnum) - 1.0).abs() > f64::from(f32::EPSILON)
            {
                return Err(SpecUtilsError::SpecFile(String::new()));
            }
            if counts0 < -f32::EPSILON {
                return Err(SpecUtilsError::SpecFile(String::new()));
            }

            channelnum -= 1.0;
            reader.seek(SeekFrom::Start(orig_pos))?;
            reader.next_line_str(&mut line, 64 * 1024)?;

            let mut col_counts = Vec::new();
            while reader.next_line_str(&mut line, 64 * 1024)? {
                trim(&mut line);
                if line.is_empty() {
                    continue;
                }
                if !split_to_floats(&line, &mut fline) || fline.len() != 2 {
                    return Err(SpecUtilsError::SpecFile(String::new()));
                }
                if (channelnum + 1.0 - fline[0]).abs() > 0.9 {
                    return Err(SpecUtilsError::SpecFile(String::new()));
                }
                channelnum = fline[0];
                col_counts.push(fline[1]);
            }
            col_counts
        };

        let nchannel = counts.len();
        if nchannel < 127 {
            return Err(SpecUtilsError::SpecFile(String::new()));
        }

        let mut newcal = EnergyCalibration::new();
        newcal.set_polynomial(nchannel, &eqn, &[])?;
        self.energy_calibration = Arc::new(newcal);

        self.live_time = realtime;
        self.contained_neutron = false;
        self.neutron_counts.clear();
        self.neutron_counts_sum = 0.0;
        self.gamma_count_sum = counts.iter().map(|&f| f64::from(f)).sum();
        self.gamma_counts = Some(Arc::new(counts));

        Ok(())
    }

    /// Writes this [`Measurement`] in human-readable TXT format.
    // Ported from: src/SpecFile_csv.cpp:Measurement::write_txt
    pub fn write_txt<W: Write>(&self, ostr: &mut W) -> bool {
        self.write_txt_inner(ostr).is_ok()
    }

    fn write_txt_inner<W: Write>(&self, ostr: &mut W) -> std::io::Result<()> {
        const ENDLINE: &str = "\r\n";

        write!(ostr, "{ENDLINE}{ENDLINE}")?;

        for (i, orig_remark) in self.remarks.iter().enumerate() {
            let mut remark = orig_remark.clone();
            if i == 0 {
                if !remark.contains("Survey") && self.sample_number >= 0 {
                    remark.push_str(&format!(" Survey {} ", self.sample_number));
                }

                let found_name = detector_name_from_remark(&remark);
                if found_name.is_empty() && !self.detector_name.is_empty() {
                    remark.push(' ');
                    remark.push_str(&self.detector_name);
                    remark.push(' ');
                }

                if !remark.contains("Speed")
                    && let Some(ref loc) = self.location
                    && !loc.speed.is_nan()
                {
                    remark.push_str(&format!(" Speed {:.6} m/s", loc.speed));
                }
            }
            write!(ostr, "Remark: {remark}{ENDLINE}")?;
        }

        if !is_special(self.start_time) {
            write!(
                ostr,
                "StartTime: {}{ENDLINE}",
                to_extended_iso_string(self.start_time)
            )?;
        }
        write!(
            ostr,
            "LiveTime: {} seconds{ENDLINE}",
            fmt_cpp_g6(f64::from(self.live_time))
        )?;
        write!(
            ostr,
            "RealTime: {} seconds{ENDLINE}",
            fmt_cpp_g6(f64::from(self.real_time))
        )?;
        write!(ostr, "SampleNumber: {}{ENDLINE}", self.sample_number)?;
        if !self.detector_name.is_empty() {
            write!(ostr, "DetectorName: {}{ENDLINE}", self.detector_name)?;
        }
        if !self.detector_description.is_empty() {
            write!(ostr, "DetectorType: {}{ENDLINE}", self.detector_description)?;
        }

        if !self.title.is_empty() {
            let mut txt = self.title.clone();
            ireplace_all(&mut txt, "\n", " ");
            ireplace_all(&mut txt, "\r", " ");
            write!(ostr, "Title: {txt}{ENDLINE}")?;
        }

        if let Some(ref loc) = self.location
            && let Some(ref geo) = loc.geo_location
            && valid_latitude(geo.latitude)
            && valid_longitude(geo.longitude)
        {
            write!(ostr, "Latitude: {}{ENDLINE}", fmt_cpp_g6(geo.latitude))?;
            write!(ostr, "Longitude: {}{ENDLINE}", fmt_cpp_g6(geo.longitude))?;
            if !is_special(geo.position_time) {
                write!(
                    ostr,
                    "Position Time: {}{ENDLINE}",
                    to_iso_string(geo.position_time)
                )?;
            }
        }

        let eq_type_str = match self.energy_calibration.cal_type() {
            EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                "Polynomial"
            }
            EnergyCalType::FullRangeFraction => "FullRangeFraction",
            EnergyCalType::LowerChannelEdge => "LowerChannelEdge",
            EnergyCalType::InvalidEquationType => "Unknown",
        };
        write!(ostr, "EquationType: {eq_type_str}{ENDLINE}Coefficients: ")?;
        for (i, &c) in self.energy_calibration.coefficients().iter().enumerate() {
            if i != 0 {
                write!(ostr, " ")?;
            }
            write!(ostr, "{}", fmt_cpp_g6(f64::from(c)))?;
        }
        write!(ostr, "{ENDLINE}")?;

        if self.contained_neutron {
            write!(
                ostr,
                "NeutronCount: {}{ENDLINE}",
                fmt_cpp_g6(self.neutron_counts_sum)
            )?;
        }

        let nchannel = self.gamma_counts.as_ref().map_or(0, |gc| gc.len());
        let channel_energies = self.energy_calibration.channel_energies();
        let has_energies = channel_energies.is_some_and(|ce| ce.len() >= nchannel);

        write!(
            ostr,
            "Channel {} Counts{ENDLINE}",
            if has_energies { "Energy" } else { "Channel" }
        )?;

        if let Some(ref gc) = self.gamma_counts {
            for (i, &count) in gc.iter().enumerate() {
                let energy_or_ch = if has_energies
                    && let Some(ce) = channel_energies
                    && let Some(&e) = ce.get(i)
                {
                    e
                } else {
                    i as f32
                };
                write!(
                    ostr,
                    "{i} {} {}{ENDLINE}",
                    fmt_cpp_g6(f64::from(energy_or_ch)),
                    fmt_cpp_g6(f64::from(count))
                )?;
            }
        }

        write!(ostr, "{ENDLINE}")?;
        Ok(())
    }

    /// Writes this [`Measurement`] in two-column CSV format (`Energy, Data` or `Channel, Data`).
    // Ported from: src/SpecFile_csv.cpp:Measurement::write_csv
    pub fn write_csv<W: Write>(&self, ostr: &mut W) -> bool {
        self.write_csv_inner(ostr).is_ok()
    }

    fn write_csv_inner<W: Write>(&self, ostr: &mut W) -> std::io::Result<()> {
        const ENDLINE: &str = "\r\n";

        let nchannel = self.gamma_counts.as_ref().map_or(0, |gc| gc.len());
        let channel_energies = self.energy_calibration.channel_energies();
        let has_energies = channel_energies.is_some_and(|ce| ce.len() >= nchannel);

        if has_energies
            && let Some(ce) = channel_energies
            && let Some(ref gc) = self.gamma_counts
        {
            write!(ostr, "Energy, Data{ENDLINE}")?;
            for (&energy, &count) in ce.iter().zip(gc.iter()) {
                write!(
                    ostr,
                    "{},{}{ENDLINE}",
                    fmt_cpp_g6(f64::from(energy)),
                    fmt_cpp_g6(f64::from(count))
                )?;
            }
        } else if has_energies {
            write!(ostr, "Energy, Data{ENDLINE}")?;
        } else {
            write!(ostr, "Channel, Data{ENDLINE}")?;
            if let Some(ref gc) = self.gamma_counts {
                for (i, &count) in gc.iter().enumerate() {
                    write!(ostr, "{i},{}{ENDLINE}", fmt_cpp_g6(f64::from(count)))?;
                }
            }
        }

        write!(ostr, "{ENDLINE}")?;
        Ok(())
    }
}

fn radassist_next_line<R: BufRead + Seek>(
    reader: &mut LineReader<R>,
    line: &mut String,
    fields: &mut Vec<String>,
) -> std::io::Result<bool> {
    if !reader.next_line_str(line, 4096)? {
        return Ok(false);
    }
    trim(line);
    fields.clear();
    if !line.is_empty() {
        *fields = split_no_delim_compress(line, ",");
        for f in fields.iter_mut() {
            trim(f);
        }
    }
    Ok(true)
}

fn radassist_field_as_double(fields: &[String], index: usize) -> Result<f64> {
    let Some(f) = fields.get(index) else {
        return Err(SpecUtilsError::SpecFile("Invalid numeric field".to_owned()));
    };
    if f.is_empty() {
        return Err(SpecUtilsError::SpecFile("Invalid numeric field".to_owned()));
    }
    parse_double(f).ok_or_else(|| SpecUtilsError::SpecFile("Invalid numeric field".to_owned()))
}

struct RadAssistTable {
    energies: Vec<f32>,
    counts: Vec<Vec<f32>>,
    num_invalid_counts: usize,
}

fn radassist_read_spectrum_table<R: BufRead + Seek>(
    reader: &mut LineReader<R>,
    line: &mut String,
    fields: &mut Vec<String>,
    ncols: usize,
) -> Result<RadAssistTable> {
    let mut energies: Vec<f32> = Vec::new();
    let mut counts: Vec<Vec<f32>> = vec![Vec::new(); ncols];
    let mut num_invalid_counts = 0usize;

    while radassist_next_line(reader, line, fields)? && !line.is_empty() {
        let Some(channel) = fields.first().and_then(|f| parse_int(f)) else {
            break;
        };
        if channel != energies.len() as i32 {
            return Err(SpecUtilsError::SpecFile(
                "Unexpected channel number".to_owned(),
            ));
        }
        energies.push(radassist_field_as_double(fields, 1)? as f32);
        for (col, col_counts) in counts.iter_mut().enumerate().take(ncols) {
            let value = if let Some(f) = fields.get(2 + col)
                && let Some(v) = parse_float(f)
            {
                v
            } else {
                num_invalid_counts += 1;
                0.0_f32
            };
            col_counts.push(value);
        }
    }
    if energies.len() < 16 {
        return Err(SpecUtilsError::SpecFile("Not enough channels".to_owned()));
    }
    Ok(RadAssistTable {
        energies,
        counts,
        num_invalid_counts,
    })
}

fn radassist_local_time_field(fields: &[String], parse_warnings: &mut Vec<String>) -> TimePoint {
    if fields.len() < 3 || !istarts_with(&fields[2], "UTC") {
        return TimePoint::ZERO;
    }
    let Some((epoch, _)) = parse_prefix_i64(&fields[2][3..]) else {
        return TimePoint::ZERO;
    };
    if epoch <= 0 || epoch > 253_402_300_799_i64 {
        return TimePoint::ZERO;
    }

    let Some((hour, minute, second)) = fields.get(4).and_then(|s| parse_hms_colon(s)) else {
        parse_warnings.push(format!(
            "Could not determine local time from '{}', so UTC time was used.",
            fields[0]
        ));
        return TimePoint::from_micros(epoch * 1_000_000);
    };

    const DAY: i64 = 24 * 3600;
    let mut offset =
        (3600 * i64::from(hour) + 60 * i64::from(minute) + i64::from(second)) - (epoch % DAY);
    if offset > 14 * 3600 {
        offset -= DAY;
    }
    if offset <= -12 * 3600 {
        offset += DAY;
    }
    offset = 900 * ((offset as f64) / 900.0).round() as i64;

    TimePoint::from_micros((epoch + offset) * 1_000_000)
}

trait ColumnMapExt {
    fn empty_and_is_header(&self, first_field: &str) -> bool;
}

impl ColumnMapExt for BTreeMap<usize, i32> {
    fn empty_and_is_header(&self, first_field: &str) -> bool {
        self.is_empty()
            && (istarts_with(first_field, "channel")
                || istarts_with(first_field, "counts")
                || istarts_with(first_field, "Ch")
                || istarts_with(first_field, "Канал")
                || istarts_with(first_field, "data")
                || istarts_with(first_field, "energy (")
                || istarts_with(first_field, "energy(")
                || istarts_with(first_field, "energy[")
                || istarts_with(first_field, "energy_")
                || iequals_ascii(first_field, "energy")
                || iequals_ascii(first_field, "en")
                || iequals_ascii(first_field, "en (")
                || first_field == "##")
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::io::{Cursor, Seek, SeekFrom, Write as _};

    use crate::spec_file::SpecFile;
    use crate::spec_file::enums::{DetectorType, SourceType};

    #[test]
    fn gr135_txt_parse_and_failure_rewind() -> crate::Result<()> {
        let mut txt = String::from(
            "1 03/15/2021 12:00:00 T counts Live time (s) 60.5 neutron 12 gieger 3.2\t\
             2 03/15/2021 12:05:00 R counts Live time (s) 30.0 neutron 4\n",
        );
        for ch in 0..32 {
            let _ = writeln!(txt, "{}\t{}", ch + 1, (ch + 1) * 2);
        }

        let mut sf = SpecFile::new();
        let mut cur = Cursor::new(txt.as_bytes());
        assert!(sf.load_from_gr135_txt(&mut cur));
        assert_eq!(sf.num_measurements(), 2);

        let m0 = sf.measurement_at_index(0)?;
        assert_eq!(m0.num_gamma_channels(), 32);
        assert!((m0.live_time() - 60.5).abs() < 1e-4);
        assert!(m0.contained_neutron());
        assert!((m0.neutron_counts_sum() - 12.0).abs() < 1e-5);
        assert!(m0.remarks().iter().any(|r| r.contains("gieger 3.2")));

        let m1 = sf.measurement_at_index(1)?;
        assert!((m1.live_time() - 30.0).abs() < 1e-4);
        assert!((m1.neutron_counts_sum() - 4.0).abs() < 1e-5);

        // Failure resets and rewinds
        let bad = b"xxxNot a GR135 header\n1\t2\n";
        let mut cur_bad = Cursor::new(bad.as_slice());
        cur_bad.seek(SeekFrom::Start(3))?;
        assert!(!sf.load_from_gr135_txt(&mut cur_bad));
        assert_eq!(cur_bad.stream_position()?, 3);
        assert_eq!(sf.num_measurements(), 0);
        Ok(())
    }

    #[test]
    fn srpm210_csv_parse_and_failure_rewind() -> crate::Result<()> {
        let mut csv = String::from(
            "Fields, RSP 1, RSP 2, RSP 11\n\
             PLS_CNTR, 100, 200, 300\n\
             ACC_TIME_us, 10000000, 10000000, 10000000\n\
             ACC_TIME_LIVE_us, 9500000, 9600000, 9700000\n\
             Ntr_A_Total, 5, 7, 9\n",
        );
        for ch in 0..16 {
            let _ = writeln!(csv, "Spectrum_{ch}, {}, {}, {}", ch + 1, ch + 2, ch + 3);
        }

        let mut sf = SpecFile::new();
        let mut cur = Cursor::new(csv.as_bytes());
        assert!(sf.load_from_srpm210_csv(&mut cur));
        assert_eq!(sf.detector_type(), DetectorType::Srpm210);
        assert_eq!(sf.manufacturer(), "Leidos");
        assert_eq!(sf.instrument_model(), "SRPM-210");
        assert_eq!(sf.num_measurements(), 3);
        assert_eq!(
            sf.detector_names(),
            &[
                "RSP 01".to_owned(),
                "RSP 02".to_owned(),
                "RSP 11".to_owned()
            ]
        );

        let m0 = sf.measurement_at_index(0)?;
        assert!((m0.real_time() - 10.0).abs() < 1e-4);
        assert!((m0.live_time() - 9.5).abs() < 1e-4);
        assert!(m0.contained_neutron());
        assert!((m0.neutron_counts_sum() - 5.0).abs() < 1e-5);

        let bad = b"xxxBadHeader, A, B\n";
        let mut cur_bad = Cursor::new(bad.as_slice());
        cur_bad.seek(SeekFrom::Start(3))?;
        assert!(!sf.load_from_srpm210_csv(&mut cur_bad));
        assert_eq!(cur_bad.stream_position()?, 3);
        assert_eq!(sf.num_measurements(), 0);
        Ok(())
    }

    #[test]
    fn radassist_csv_full_and_short_and_rewind() -> crate::Result<()> {
        let mut full = String::from(
            "RadAssist, Version, 2.3.4\n\
             Device Type, , RS-700\n\
             Device Serial, , SN-7001\n\
             Start Time, , UTC1680000000, 2023-03-28, 10:40:00\n\
             Analysis Time, , UTC1680000060, 2023-03-28, 10:41:00\n\
             TemplLibVers, , 4.1\n\
             Spect.An., , Det, 1\n\
             [1], 0, Cs, 137, 12.5, 0.45, IND\n\
             \n\
             Field, Unit, Det1, Det2, Sum\n\
             LiveTime, Microsec, 50000000, 50000000, 100000000\n\
             AcqTime, Microsec, 52000000, 52000000, 104000000\n\
             DetCount, , 1, 1, 2\n\
             \n\
             Linear Spectrum, ,\n\
             Ch, En (keV), Det1, Det2, Sum\n",
        );
        for ch in 0..32 {
            let e = (ch as f32) * 3.0;
            let c1 = if ch == 0 { 50_000_000 } else { ch + 1 };
            let c2 = if ch == 0 { 50_000_000 } else { (ch + 1) * 2 };
            let _ = writeln!(full, "{ch}, {e:.1}, {c1}, {c2}, {}", c1 + c2);
        }

        let mut sf = SpecFile::new();
        let mut cur = Cursor::new(full.as_bytes());
        assert!(sf.load_from_radassist_csv(&mut cur));
        assert_eq!(sf.manufacturer(), "Radiation Solutions Inc.");
        assert_eq!(sf.instrument_model(), "RS-700");
        assert_eq!(sf.instrument_id(), "SN-7001");
        assert_eq!(sf.num_measurements(), 3);
        assert!(sf.detectors_analysis().is_some());

        // Short RadAssist export
        let mut short = String::from("Ch, En (keV), Last Sample, Selection\n");
        for ch in 0..32 {
            let e = (ch as f32) * 3.0;
            let c1 = if ch == 0 { 30_000_000 } else { ch + 2 };
            let c2 = if ch == 0 { 60_000_000 } else { ch + 4 };
            let _ = writeln!(short, "{ch}, {e:.1}, {c1}, {c2}");
        }
        let mut sf2 = SpecFile::new();
        assert!(sf2.load_from_radassist_csv(&mut Cursor::new(short.as_bytes())));
        assert_eq!(sf2.num_measurements(), 2);
        let sm0 = sf2.measurement_at_index(0)?;
        assert!((sm0.live_time() - 30.0).abs() < 1e-3);
        assert_eq!(sm0.gamma_channel_content(0), 0.0);

        // Failure rewinds
        let bad = b"xxxNotRadAssist,1,2\n";
        let mut cur_bad = Cursor::new(bad.as_slice());
        cur_bad.seek(SeekFrom::Start(3))?;
        assert!(!sf2.load_from_radassist_csv(&mut cur_bad));
        assert_eq!(cur_bad.stream_position()?, 3);
        assert_eq!(sf2.num_measurements(), 0);
        Ok(())
    }

    #[test]
    fn d3s_raw_parse_and_failure_rewind() -> crate::Result<()> {
        let mut raw: Vec<u8> = Vec::new();
        let mut line1 = String::from("Bin Number");
        let mut line2 = String::from("Energy[keV]");
        for ch in 0..128 {
            let _ = write!(line1, ",{ch}");
            let _ = write!(line2, ",{:.1}", (ch as f32) * 3.0);
        }
        line1.push('\n');
        line2.push('\n');
        raw.extend_from_slice(line1.as_bytes());
        raw.extend_from_slice(line2.as_bytes());

        // Background line (columns match header below)
        let mut bg = b"10:00:00,2023-05-01,NODET,,37.67,-121.70,25.5,85,10000,3,0.12,".to_vec();
        bg.extend_from_slice(&[181, b'S', b'v', b'/', b'h']);
        for ch in 0..128 {
            let _ = write!(&mut bg, ",{}", (ch % 5) + 1);
        }
        bg.push(b'\n');
        raw.extend_from_slice(&bg);

        let mut hdr = String::from(
            "Time,Date,Detection_ID,Confidence,Latitude,Longitude,Sensor Temp,Battery,Livetime,Neutron Count,Dose,Dose Unit",
        );
        for ch in 0..128 {
            let _ = write!(hdr, ",Bin({ch})");
        }
        hdr.push('\n');
        raw.extend_from_slice(hdr.as_bytes());

        let mut fg =
            b"10:01:00,2023-05-01,Cs-137,9,37.68,-121.71,26.0,84,20000,7,1.25,uSv/h".to_vec();
        for ch in 0..128 {
            let _ = write!(&mut fg, ",{}", (ch % 10) + 2);
        }
        fg.push(b'\n');
        raw.extend_from_slice(&fg);

        let mut sf = SpecFile::new();
        let mut cur = Cursor::new(raw.as_slice());
        assert!(sf.load_from_d3s_raw(&mut cur));
        assert_eq!(sf.detector_type(), DetectorType::KromekD3S);
        assert_eq!(sf.manufacturer(), "Kromek");
        assert_eq!(sf.instrument_model(), "D3S");
        assert_eq!(sf.num_measurements(), 2);

        let m_bg = sf.measurement_at_index(0)?;
        assert_eq!(m_bg.source_type(), SourceType::Background);
        assert!((m_bg.live_time() - 10.0).abs() < 1e-4);
        assert!((m_bg.neutron_counts_sum() - 3.0).abs() < 1e-4);
        assert!((m_bg.dose_rate() - 0.12).abs() < 1e-4);

        let m_fg = sf.measurement_at_index(1)?;
        assert_eq!(m_fg.source_type(), SourceType::Foreground);
        assert!((m_fg.live_time() - 20.0).abs() < 1e-4);
        assert!((m_fg.neutron_counts_sum() - 7.0).abs() < 1e-4);
        assert!((m_fg.dose_rate() - 1.25).abs() < 1e-4);
        assert!(sf.detectors_analysis().is_some());

        // Failure rewinds
        let bad = b"xxxNotD3S,1,2\n";
        let mut cur_bad = Cursor::new(bad.as_slice());
        cur_bad.seek(SeekFrom::Start(3))?;
        assert!(!sf.load_from_d3s_raw(&mut cur_bad));
        assert_eq!(cur_bad.stream_position()?, 3);
        assert_eq!(sf.num_measurements(), 0);
        Ok(())
    }
}
