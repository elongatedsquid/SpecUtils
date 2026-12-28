// Ported from: src/SpecFile_phd.cpp

//! IMS2.0 PHD ASCII spectrum file parser.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::date_time::{DateParseEndianType, time_from_string};
use crate::energy_calibration::{
    EnergyCalibration, SM_MAX_CHANNELS, fit_poly_energy_cal_from_points,
};
use crate::parse_utils::SafeLineReader;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::cleanup_flags;
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{iequals_ascii, is_c_space, istarts_with, split, split_to_floats, trim};

const MAX_PHD_LINE_LEN: usize = 1024 * 1024;
const MAX_PHD_LINES: usize = 32 * 1024;
const MAX_G_ENERGY_LINE_LEN: usize = 64 * 1024;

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

impl SpecFile {
    /// Loads a PHD ASCII spectrum file from disk.
    // Ported from: src/SpecFile_phd.cpp:SpecFile::load_phd_file
    pub fn load_phd_file(&mut self, filename: &str) -> bool {
        self.reset();

        let Ok(mut input) = File::open(filename) else {
            return false;
        };

        let success = self.load_from_phd(&mut input);
        if success {
            self.filename = filename.to_owned();
        }
        success
    }

    /// Loads a PHD ASCII spectrum from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_phd.cpp:SpecFile::load_from_phd
    pub fn load_from_phd<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        if self.load_from_phd_inner(input).is_ok() {
            true
        } else {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            false
        }
    }

    fn load_from_phd_inner<R: Read + Seek>(
        &mut self,
        input: &mut R,
    ) -> std::result::Result<(), ()> {
        let mut meas = Measurement::new();

        // The #g_Energy calibration points (channel, energy); applied after the whole file is read
        // because #g_Spectrum may appear before or after #g_Energy.
        let mut have_g_energy = false;
        let mut channel_energy_pairs: Vec<(f32, f32)> = Vec::new();

        let mut reader = SafeLineReader::new(BufReader::new(input));
        let mut line = String::new();
        let mut linenum: usize = 0;
        let mut tested_first_line = false;
        let mut reuse_line = false;

        loop {
            if !reuse_line {
                if !reader
                    .next_line_str(&mut line, MAX_PHD_LINE_LEN)
                    .map_err(|_| ())?
                {
                    break;
                }
                linenum += 1;
            }
            reuse_line = false;

            if line.len() >= MAX_PHD_LINE_LEN - 1 {
                return Err(());
            }
            if linenum > MAX_PHD_LINES {
                return Err(());
            }

            trim(&mut line);
            if line.is_empty() {
                continue;
            }

            if !tested_first_line {
                tested_first_line = true;
                if !istarts_with(&line, "BEGIN") {
                    return Err(());
                }
                continue;
            }

            if istarts_with(&line, "#Collection") {
                let _ = reader
                    .next_line_str(&mut line, MAX_PHD_LINE_LEN)
                    .map_err(|_| ())?;
                linenum += 1;
                continue;
            }

            if istarts_with(&line, "#Acquisition") {
                let _ = reader
                    .next_line_str(&mut line, MAX_PHD_LINE_LEN)
                    .map_err(|_| ())?;
                linenum += 1;
                trim(&mut line);

                let fields = split(&line, " \t");
                if fields.len() < 4 {
                    continue;
                }

                if let Some(rt) = parse_sstream_f32(&fields[2]) {
                    meas.real_time = rt;
                }
                if let Some(lt) = parse_sstream_f32(&fields[3]) {
                    meas.live_time = lt;
                }
                meas.start_time = time_from_string(
                    format!("{} {}", fields[0], fields[1]),
                    DateParseEndianType::MiddleEndianFirst,
                );
                continue;
            }

            if istarts_with(&line, "#g_Spectrum") {
                if meas.gamma_counts.as_ref().is_some_and(|c| !c.is_empty()) {
                    let warning =
                        "Multiple spectrum elements found in PHD file; only using last one.";
                    if !meas.parse_warnings.iter().any(|w| w == warning) {
                        meas.parse_warnings.push(warning.to_owned());
                    }
                }

                let _ = reader
                    .next_line_str(&mut line, MAX_PHD_LINE_LEN)
                    .map_err(|_| ())?;
                linenum += 1;
                trim(&mut line);

                let mut fields = Vec::new();
                split_to_floats(&line, &mut fields);

                if fields.is_empty()
                    || fields[0] < 32.0
                    || fields[0] > 65536.0
                    || fields[0].floor() != fields[0]
                {
                    return Err(());
                }

                let upper_energy = if fields.len() > 1 && fields[1] > 500.0 && fields[1] < 13000.0 {
                    fields[1]
                } else {
                    0.0
                };
                let nchannel = fields[0] as usize;
                if !(1..=SM_MAX_CHANNELS).contains(&nchannel) {
                    return Err(());
                }

                let mut counts = vec![0.0_f32; nchannel];
                let mut last_channel: usize = 0;

                while reader
                    .next_line_str(&mut line, MAX_PHD_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if line.is_empty() {
                        continue;
                    }

                    if line.starts_with('#') {
                        reuse_line = true;
                        break;
                    }

                    split_to_floats(&line, &mut fields);
                    if fields.is_empty() {
                        continue;
                    }

                    if fields.len() == 1 {
                        return Err(());
                    }

                    if fields[0].floor() != fields[0]
                        || fields[0] < 0.0
                        || fields[0].is_nan()
                        || fields[0].is_infinite()
                    {
                        return Err(());
                    }

                    if fields[0] > (nchannel + 1) as f32 {
                        return Err(());
                    }

                    let start_channel = fields[0] as usize;
                    if last_channel != 0
                        && (start_channel <= last_channel || start_channel > nchannel)
                    {
                        return Err(());
                    }
                    last_channel = start_channel;

                    for (idx, &val) in fields.iter().enumerate().skip(1) {
                        let Some(ch) = (start_channel + idx).checked_sub(2) else {
                            break;
                        };
                        if ch >= nchannel {
                            break;
                        }
                        counts[ch] = val;
                    }
                }

                meas.gamma_count_sum = counts.iter().map(|&cc| f64::from(cc)).sum();
                meas.gamma_counts = Some(Arc::new(counts));

                if upper_energy > 0.0 && nchannel > 0 {
                    let mut newcal = EnergyCalibration::new();
                    if newcal
                        .set_full_range_fraction(nchannel, &[0.0_f32, upper_energy], &[])
                        .is_ok()
                    {
                        meas.energy_calibration = Arc::new(newcal);
                    }
                }

                continue;
            }

            if istarts_with(&line, "#g_Energy") {
                have_g_energy = true;
                channel_energy_pairs.clear();

                while reader
                    .next_line_str(&mut line, MAX_G_ENERGY_LINE_LEN)
                    .map_err(|_| ())?
                {
                    trim(&mut line);
                    if line.is_empty() {
                        continue;
                    }

                    if istarts_with(&line, "#") {
                        reuse_line = true;
                        break;
                    }

                    if iequals_ascii(&line, "STOP") {
                        break;
                    }

                    let mut fields = Vec::new();
                    let split_success = split_to_floats(&line, &mut fields);
                    if !split_success || fields.len() < 2 {
                        continue;
                    }

                    let energy = fields[0];
                    let channel = fields[1];
                    if energy > 0.0 && channel >= 0.0 {
                        channel_energy_pairs.push((channel, energy));
                    }
                }

                continue;
            }

            // #Calibration, #g_Resolution, #g_Efficiency are currently skipped.
        }

        let num_channels = meas.num_gamma_channels();
        if num_channels == 0 {
            return Err(());
        }

        if have_g_energy {
            let cal_res: std::result::Result<Arc<EnergyCalibration>, String> = (|| {
                if channel_energy_pairs.is_empty() {
                    return Err("No valid energy-channel pairs found".to_owned());
                }

                let num_coefficients = if channel_energy_pairs.len() == 1 {
                    if channel_energy_pairs[0].1 <= 100.0 {
                        return Err("Single calibration point with energy <= 100 keV".to_owned());
                    }
                    1
                } else if channel_energy_pairs.len() >= 5 {
                    3
                } else {
                    2
                };

                let coeffs =
                    fit_poly_energy_cal_from_points(&channel_energy_pairs, num_coefficients)
                        .map_err(|e| e.to_string())?;

                if coeffs.len() < 2 {
                    return Err("Failed to compute calibration coefficients".to_owned());
                }
                if coeffs[1] <= 0.0 {
                    return Err("Negative or zero gain in energy calibration".to_owned());
                }

                let mut newcal = EnergyCalibration::new();
                newcal
                    .set_polynomial(num_channels, &coeffs, &[])
                    .map_err(|e| e.to_string())?;

                let upper_energy_cal = newcal.upper_energy().map_err(|e| e.to_string())?;
                if upper_energy_cal < 300.0 {
                    return Err("Upper energy < 300 keV".to_owned());
                }
                if upper_energy_cal > 15000.0 {
                    return Err("Upper energy > 15 MeV".to_owned());
                }

                if meas.energy_calibration.valid()
                    && let Ok(existing_upper) = meas.energy_calibration.upper_energy()
                {
                    let diff_percent =
                        (upper_energy_cal - existing_upper).abs() / existing_upper * 100.0;
                    if diff_percent > 10.0 {
                        meas.parse_warnings.push(
                            "Energy calibration from #g_Energy section differs significantly from upper energy value"
                                .to_owned(),
                        );
                    }
                }

                Ok(Arc::new(newcal))
            })();

            match cal_res {
                Ok(cal) => meas.energy_calibration = cal,
                Err(msg) => meas
                    .parse_warnings
                    .push(format!("Failed to parse #g_Energy section: {msg}")),
            }
        }

        self.measurements.push(Arc::new(meas));
        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
            .map_err(|_| ())?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date_time::is_special;
    use crate::energy_calibration::EnergyCalType;
    use std::io::Cursor;

    #[test]
    fn phd_parse_with_g_energy_before_spectrum() {
        let content = concat!(
            "BEGIN IMS2.0\n",
            "#Collection\n",
            "2012/10/11 09:34:51.7 2011/10/13 09:32:43.6 14377.2\n",
            "#Acquisition\n",
            "2012/09/15 09:52:14.0 3605.0 3600.0\n",
            "#g_Energy\n",
            "100.0 10.0 0.01\n",
            "500.0 50.0 0.01\n",
            "#g_Spectrum\n",
            "64 640.0\n",
            "1 10 20 30 40\n",
            "5 50 60 70 80\n",
            "#g_Resolution\n",
            "59.540 0.9400 0.00705\n",
            "STOP\n",
        );

        let mut sf = SpecFile::new();
        assert!(sf.load_from_phd(&mut Cursor::new(content.as_bytes())));
        assert_eq!(sf.num_measurements(), 1);
        let Ok(m) = sf.measurement_at_index(0) else {
            return;
        };
        assert!((m.real_time() - 3605.0).abs() < 1e-3);
        assert!((m.live_time() - 3600.0).abs() < 1e-3);
        assert!(!is_special(m.start_time()));
        assert_eq!(m.num_gamma_channels(), 64);
        assert!((m.gamma_count_sum() - 360.0).abs() < 1e-5);
        assert_eq!(m.gamma_channel_content(0), 10.0);
        assert_eq!(m.gamma_channel_content(4), 50.0);
        assert_eq!(m.energy_calibration_model(), EnergyCalType::Polynomial);
        assert!((m.calibration_coeffs()[1] - 10.0).abs() < 1e-3);
    }

    #[test]
    fn phd_negative_gain_rejected_with_warning_and_failure_rewinds() {
        let content = concat!(
            "BEGIN IMS2.0\n",
            "#g_Spectrum\n",
            "64 1000.0\n",
            "1 1 2 3 4\n",
            "#g_Energy\n",
            "300.0 0.0 0.01\n",
            "0.1 100.0 0.01\n",
            "STOP\n",
        );

        let mut sf = SpecFile::new();
        assert!(sf.load_from_phd(&mut Cursor::new(content.as_bytes())));
        if let Ok(m) = sf.measurement_at_index(0) {
            assert_eq!(
                m.energy_calibration_model(),
                EnergyCalType::FullRangeFraction
            );
            assert!(
                m.parse_warnings()
                    .iter()
                    .any(|w| w.contains("Negative or zero gain"))
            );
        }

        // Failure resets self and rewinds stream.
        let bad = b"xxxNOT_BEGIN\n#g_Spectrum\n64\n";
        let mut cursor = Cursor::new(&bad[..]);
        assert!(cursor.seek(SeekFrom::Start(3)).is_ok());
        sf.set_manufacturer("Previous");
        assert!(!sf.load_from_phd(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(sf.num_measurements(), 0);
        assert_eq!(cursor.position(), 3);
    }

    #[test]
    fn phd_multiple_spectra_quadratic_cal_and_zero_start_channel() {
        let content = concat!(
            "BEGIN IMS2.0\n",
            "#g_Spectrum\n",
            "64 640.0\n",
            "1 5 5\n",
            "#g_Spectrum\n",
            "64 640.0\n",
            "0 99\n",
            "1 1 2 3 4\n",
            "#g_Energy\n",
            "100.0 10.0 0.01\n",
            "200.0 20.0 0.01\n",
            "300.0 30.0 0.01\n",
            "400.0 40.0 0.01\n",
            "500.0 50.0 0.01\n",
            "STOP\n",
        );

        let mut sf = SpecFile::new();
        assert!(sf.load_from_phd(&mut Cursor::new(content.as_bytes())));
        if let Ok(m) = sf.measurement_at_index(0) {
            assert!((m.gamma_count_sum() - 10.0).abs() < 1e-5);
            assert!(
                m.parse_warnings()
                    .iter()
                    .any(|w| w.contains("Multiple spectrum elements"))
            );
            assert_eq!(m.energy_calibration_model(), EnergyCalType::Polynomial);
            assert!((m.calibration_coeffs()[1] - 10.0).abs() < 1e-2);
        }
    }
}
