// Ported from: src/SpecFile_tka.cpp

//! Canberra/Genie TKA ASCII spectrum file parser and writer, including JAC
//! date-header variants, Georadis `.spc` calibration footer variants, and
//! headerless single-column channel count lists.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use crate::date_time::{DateParseEndianType, TimePoint, is_special, time_from_string};
use crate::energy_calibration::EnergyCalibration;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::cleanup_flags;
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{ireplace_all, is_c_space, split_to_floats, trim};

const MAX_TKA_FILE_SIZE: u64 = 512 * 1024;
const MAX_TKA_LINE_READ: usize = 128;

/// Parses one `f32` from `s` matching C++ `std::stringstream >> float` semantics.
fn parse_sstream_f32(s: &str) -> Option<f32> {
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

    let val: f32 = s[start..i].parse().ok()?;
    if val.is_infinite() || (val == 0.0 && has_nonzero) {
        return None;
    }
    Some(val)
}

fn write_tka_float<W: Write>(output: &mut W, val: f32) -> std::io::Result<()> {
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

    fn stream_position(&mut self) -> std::io::Result<u64> {
        self.reader.stream_position()
    }

    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.eof_reached = false;
        self.reader.seek(pos)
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

/// Reads the next numeric line:
/// - `-1` on EOF
/// - `0` on empty/whitespace-only line
/// - `1` on parsed number (written to `val`)
/// - `2` on Georadis calibration footer line (saved in `georadis_line`)
fn get_next_number<R: Read + Seek>(
    reader: &mut SeekableLineReader<'_, R>,
    georadis_line: &mut String,
    val: &mut f32,
) -> std::result::Result<i32, ()> {
    let mut line = String::new();
    if !reader
        .next_line_str(&mut line, MAX_TKA_LINE_READ)
        .map_err(|_| ())?
    {
        return Ok(-1);
    }

    if line.len() > 64 {
        return Err(());
    }

    trim(&mut line);
    if line.is_empty() {
        return Ok(0);
    }

    if line
        .bytes()
        .any(|b| !matches!(b, b'+' | b'-' | b'.' | b'0'..=b'9' | b'E' | b'e'))
    {
        if line
            .bytes()
            .any(|b| !matches!(b, b'+' | b'-' | b'.' | b',' | b'0'..=b'9' | b' ' | b'\t'))
        {
            return Err(());
        }
        *georadis_line = line;
        return Ok(2);
    }

    if line.len() > 32 {
        return Err(());
    }

    let Some(parsed) = parse_sstream_f32(&line) else {
        return Err(());
    };
    *val = parsed;
    Ok(1)
}

impl SpecFile {
    /// Loads a TKA (or JAC / Georadis / headerless single-column) spectrum file from disk.
    // Ported from: src/SpecFile_tka.cpp:SpecFile::load_tka_file
    pub fn load_tka_file(&mut self, filename: &str) -> bool {
        self.reset();

        let Ok(mut file) = File::open(filename) else {
            return false;
        };

        let success = self.load_from_tka(&mut file);
        if success {
            self.filename = filename.to_owned();
        }
        success
    }

    /// Parses a TKA (or JAC / Georadis / headerless single-column) spectrum from a seekable reader.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_tka.cpp:SpecFile::load_from_tka
    pub fn load_from_tka<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        if self.load_from_tka_impl(input, orig_pos).is_err() {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            return false;
        }

        true
    }

    fn load_from_tka_impl<R: Read + Seek>(
        &mut self,
        input: &mut R,
        orig_pos: u64,
    ) -> std::result::Result<(), ()> {
        let eof_pos = input.seek(SeekFrom::End(0)).map_err(|_| ())?;
        input.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;
        if eof_pos < orig_pos || (eof_pos - orig_pos) > MAX_TKA_FILE_SIZE {
            return Err(());
        }

        let mut reader = SeekableLineReader::new(input);
        let mut georadis_line = String::new();

        let mut livetime = 0.0_f32;
        loop {
            match get_next_number(&mut reader, &mut georadis_line, &mut livetime)? {
                1 => break,
                0 => continue,
                _ => return Err(()),
            }
        }

        let mut realtime = 0.0_f32;
        loop {
            match get_next_number(&mut reader, &mut georadis_line, &mut realtime)? {
                1 => break,
                0 => continue,
                _ => return Err(()),
            }
        }

        // Check for optional JAC date/time header on the third line.
        let after_time_pos = reader.stream_position().map_err(|_| ())?;
        let mut start_time = TimePoint::ZERO;
        let mut is_jac = false;
        {
            let mut line = String::new();
            if reader
                .next_line_str(&mut line, MAX_TKA_LINE_READ)
                .map_err(|_| ())?
            {
                let parsed = time_from_string(line, DateParseEndianType::MiddleEndianFirst);
                if !is_special(parsed) {
                    start_time = parsed;
                    is_jac = true;
                }
            }
        }
        if !is_jac {
            reader
                .seek(SeekFrom::Start(after_time_pos))
                .map_err(|_| ())?;
        }

        let mut countssum = 0.0_f64;
        let mut channel_counts: Vec<f32> = Vec::new();
        let mut dummy = 0.0_f32;
        let mut rval;
        loop {
            rval = get_next_number(&mut reader, &mut georadis_line, &mut dummy)?;
            if rval < 0 || rval == 2 {
                break;
            }
            if rval == 1 {
                countssum += f64::from(dummy);
                channel_counts.push(dummy);
            }
        }

        let is_georadis = rval == 2;
        let plausible_times = livetime > 0.0_f32
            && realtime > 0.0_f32
            && livetime <= 2_592_000.0_f32
            && realtime <= 2_592_000.0_f32;
        let is_tka = is_jac || is_georadis || plausible_times;

        if !is_tka {
            channel_counts.splice(0..0, [livetime, realtime]);
            countssum += f64::from(livetime);
            countssum += f64::from(realtime);
            livetime = 0.0_f32;
            realtime = 0.0_f32;
        }

        if channel_counts.len() < 16 {
            return Err(());
        }

        let mut georadis_cal: Vec<f32> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        if rval == 2 {
            if !is_special(start_time) {
                return Err(());
            }

            ireplace_all(&mut georadis_line, ",", ".");
            split_to_floats(&georadis_line, &mut georadis_cal);
            if georadis_cal.len() != 4 || georadis_cal[2] <= 0.0_f32 {
                return Err(());
            }

            loop {
                rval = get_next_number(&mut reader, &mut georadis_line, &mut dummy)?;
                if rval != 0 {
                    break;
                }
            }
            if rval != -1 {
                return Err(());
            }

            let microseconds = livetime.max(realtime) > 4.0_f32 * 3600.0_f32 * 1000.0_f32;
            let to_seconds = if microseconds { 1.0e-6_f32 } else { 1.0e-3_f32 };
            livetime *= to_seconds;
            realtime *= to_seconds;
            if microseconds {
                warnings.push(
                    "The times were taken to be in microseconds (as for Georadis LabCenter \
                     exports), since as milliseconds they would be implausibly long."
                        .to_owned(),
                );
            }
        }

        if livetime < 0.0_f32
            || realtime < 0.0_f32
            || livetime > 2_592_000.0_f32
            || realtime > 2_592_000.0_f32
        {
            return Err(());
        }

        let swapped_times = livetime > (realtime + f32::EPSILON);
        if swapped_times {
            std::mem::swap(&mut livetime, &mut realtime);
        }

        let nchannels = channel_counts.len();
        let mut meas = Measurement::new();
        meas.real_time = realtime;
        meas.live_time = livetime;
        meas.gamma_count_sum = countssum;
        meas.gamma_counts = Some(Arc::new(channel_counts));
        meas.start_time = start_time;
        meas.parse_warnings.extend(warnings);
        if swapped_times {
            meas.parse_warnings.push(
                "The first time in the file was larger than the second, so it was taken as the \
                 real time, and the second as the live time (instead of live time, then real time)."
                    .to_owned(),
            );
        }

        if !georadis_cal.is_empty() {
            self.manufacturer = "Georadis".to_owned();
            let mut cal = EnergyCalibration::new();
            match cal.set_polynomial(nchannels, &[georadis_cal[0], georadis_cal[2]], &[]) {
                Ok(()) => {
                    meas.energy_calibration = Arc::new(cal);
                }
                Err(e) => {
                    meas.parse_warnings
                        .push(format!("Invalid energy calibration: {e}"));
                }
            }

            if georadis_cal[1] != 0.0_f32 || georadis_cal[3] != 0.0_f32 {
                meas.parse_warnings.push(
                    "The second and fourth values of the calibration line were non-zero, but their \
                     meaning is unknown, so they were ignored."
                        .to_owned(),
                );
            }
        }

        self.measurements.push(Arc::new(meas));
        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
            .map_err(|_| ())?;

        Ok(())
    }

    /// Writes the summed spectrum for the given samples and detector numbers in TKA ASCII format.
    // Ported from: src/SpecFile_tka.cpp:SpecFile::write_tka
    pub fn write_tka<W: Write>(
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
            write_tka_float(output, summed.live_time())?;
            output.write_all(b"\r\n")?;
            write_tka_float(output, summed.real_time())?;
            output.write_all(b"\r\n")?;
            for &f in counts.iter() {
                write_tka_float(output, f)?;
                output.write_all(b"\r\n")?;
            }
            output.write_all(b"\r\n")?;
            output.flush()?;
            Ok(())
        })();

        res.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;
    use std::io::Cursor;

    #[test]
    fn tka_parse_and_roundtrip() {
        let mut txt = String::from("120.5\r\n125.75\r\n");
        for i in 0..32 {
            let _ = write!(txt, "{i}\r\n");
        }
        let mut cursor = Cursor::new(txt.as_bytes());
        let mut sf = SpecFile::new();
        assert!(sf.load_from_tka(&mut cursor));
        assert_eq!(sf.num_measurements(), 1);
        let Ok(m) = sf.measurement_at_index(0) else {
            return;
        };
        assert!((m.live_time() - 120.5).abs() < 1e-4);
        assert!((m.real_time() - 125.75).abs() < 1e-4);
        assert_eq!(m.num_gamma_channels(), 32);
        assert!((m.gamma_count_sum() - 496.0).abs() < 1e-5);

        let mut out = Vec::new();
        assert!(sf.write_tka(&mut out, &BTreeSet::new(), &BTreeSet::new()));
        let mut rt = SpecFile::new();
        let mut out_cursor = Cursor::new(out.as_slice());
        assert!(rt.load_from_tka(&mut out_cursor));
        let Ok(rm) = rt.measurement_at_index(0) else {
            return;
        };
        assert!((rm.live_time() - 120.5).abs() < 1e-4);
        assert!((rm.real_time() - 125.75).abs() < 1e-4);
        assert_eq!(rm.num_gamma_channels(), 32);
    }

    #[test]
    fn tka_jac_georadis_swapped_and_headerless() {
        // JAC with timestamp on line 3
        let mut jac = String::from("50\n55\n2023-02-18 14:10:08\n");
        for i in 0..20 {
            let _ = writeln!(jac, "{i}");
        }
        let mut sf = SpecFile::new();
        assert!(sf.load_from_tka(&mut Cursor::new(jac.as_bytes())));
        if let Ok(m) = sf.measurement_at_index(0) {
            assert!(!is_special(m.start_time()));
            assert_eq!(m.num_gamma_channels(), 20);
        }

        // Georadis with comma decimals and ms times
        let mut geo = String::from("10000\n12000\n");
        for i in 0..20 {
            let _ = writeln!(geo, "{i}");
        }
        geo.push_str("6,39 0,000000 3,000000 0,000000\n");
        assert!(sf.load_from_tka(&mut Cursor::new(geo.as_bytes())));
        assert_eq!(sf.manufacturer(), "Georadis");
        if let Ok(m) = sf.measurement_at_index(0) {
            assert!((m.live_time() - 10.0).abs() < 1e-4);
            assert!((m.real_time() - 12.0).abs() < 1e-4);
            assert!(m.energy_calibration().valid());
            assert!((m.calibration_coeffs()[0] - 6.39).abs() < 1e-4);
            assert!((m.calibration_coeffs()[1] - 3.0).abs() < 1e-4);
        }

        // Swapped times (live > real)
        let mut swapped = String::from("2020\n1995\n");
        for i in 0..20 {
            let _ = writeln!(swapped, "{i}");
        }
        assert!(sf.load_from_tka(&mut Cursor::new(swapped.as_bytes())));
        if let Ok(m) = sf.measurement_at_index(0) {
            assert!((m.live_time() - 1995.0).abs() < 1e-3);
            assert!((m.real_time() - 2020.0).abs() < 1e-3);
            assert!(!m.parse_warnings().is_empty());
        }

        // Headerless single column starting with 0
        let mut plain = String::from("0\n0\n");
        for i in 0..16 {
            let _ = writeln!(plain, "{i}");
        }
        assert!(sf.load_from_tka(&mut Cursor::new(plain.as_bytes())));
        if let Ok(m) = sf.measurement_at_index(0) {
            assert_eq!(m.live_time(), 0.0);
            assert_eq!(m.real_time(), 0.0);
            assert_eq!(m.num_gamma_channels(), 18);
        }
    }

    #[test]
    fn tka_failure_resets_and_rewinds() {
        let data = b"10\n20\nnot_a_number\n";
        let mut cursor = Cursor::new(&data[..]);
        assert!(cursor.seek(SeekFrom::Start(3)).is_ok());

        let mut sf = SpecFile::new();
        sf.set_manufacturer("Previous");
        assert!(!sf.load_from_tka(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(sf.num_measurements(), 0);
        assert_eq!(cursor.position(), 3);
    }
}
