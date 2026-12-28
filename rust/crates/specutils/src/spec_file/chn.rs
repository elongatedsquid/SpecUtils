// Ported from: src/SpecFile_chn.cpp

//! ORTEC binary CHN spectrum file parser and writer.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use chrono::{Datelike, Timelike};

use crate::date_time::{DateParseEndianType, is_special, time_from_string};
use crate::energy_calibration::{
    EnergyCalType, EnergyCalibration, fullrangefraction_coef_to_polynomial,
};
use crate::parse_utils::{float_to_u32, write_le_f32, write_le_i16, write_le_u16, write_le_u32};
use crate::spec_file::SpecFile;
use crate::spec_file::enums::cleanup_flags;
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{starts_with, trim};

#[inline]
fn read_le_i16_slice(buf: &[u8], off: usize) -> Option<i16> {
    let bytes: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(i16::from_le_bytes(bytes))
}

#[inline]
fn read_le_u16_slice(buf: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

#[inline]
fn read_le_u32_slice(buf: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

#[inline]
fn read_le_f32_slice(buf: &[u8], off: usize) -> Option<f32> {
    let bytes: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(f32::from_le_bytes(bytes))
}

impl SpecFile {
    /// Loads an ORTEC binary `.chn` file from disk.
    // Ported from: src/SpecFile_chn.cpp:SpecFile::load_chn_file
    pub fn load_chn_file(&mut self, filename: &str) -> bool {
        self.reset();

        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);

        let mut firstbyte = [0u8; 1];
        if reader.read_exact(&mut firstbyte).is_err() {
            return false;
        }
        if reader.seek(SeekFrom::Start(0)).is_err() {
            return false;
        }
        if firstbyte[0] != 255 {
            return false;
        }

        let loaded = self.load_from_chn(&mut reader);
        if loaded {
            self.filename = filename.to_owned();
        }
        loaded
    }

    /// Loads an ORTEC binary CHN spectrum from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_chn.cpp:SpecFile::load_from_chn
    pub fn load_from_chn<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: std::result::Result<(), ()> = (|| {
            let eof_pos = input.seek(SeekFrom::End(0)).map_err(|_| ())?;
            input.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;
            if eof_pos < orig_pos {
                return Err(());
            }
            let size = usize::try_from(eof_pos - orig_pos).map_err(|_| ())?;

            if size < 548 {
                // 128 channels plus 32-byte header minimum
                return Err(());
            }

            const HEADER_SIZE: usize = 32;
            let mut header = [0u8; HEADER_SIZE];
            input.read_exact(&mut header).map_err(|_| ())?;

            let firstval = read_le_i16_slice(&header, 0).ok_or(())?;
            if firstval != -1 {
                return Err(());
            }

            let _firstchannel = read_le_u16_slice(&header, 28).ok_or(())?;
            let mut numchannels = read_le_u16_slice(&header, 30).ok_or(())?;

            // If numchannels is non-zero, trust the value given; if zero, deduce from file size
            // and require a power of two in [128, 32768].
            if numchannels == 0 {
                if size < HEADER_SIZE + 512 {
                    return Err(());
                }
                numchannels = ((size - HEADER_SIZE - 512) / 4) as u16;
                if !numchannels.is_power_of_two() || !(128..=32768).contains(&numchannels) {
                    return Err(());
                }
            }

            let nch = usize::from(numchannels);
            if size < HEADER_SIZE + 4 * nch {
                return Err(());
            }

            let monthstr = String::from_utf8_lossy(&header[18..21]);
            let daystr = String::from_utf8_lossy(&header[16..18]);
            let yearstr = String::from_utf8_lossy(&header[21..23]);
            // PeakEasy defaults to '\0' in this spot, so assume year >= 2000 unless explicitly '0'.
            let is_not_2k = header[23] == b'0';
            let hourstr = String::from_utf8_lossy(&header[24..26]);
            let minutestr = String::from_utf8_lossy(&header[26..28]);
            let secondstr = String::from_utf8_lossy(&header[6..8]);

            let real_time_times_fifty = read_le_u32_slice(&header, 8).ok_or(())?;
            let live_time_times_fifty = read_le_u32_slice(&header, 12).ok_or(())?;

            let real_time = (real_time_times_fifty as f32) / 50.0;
            let live_time = (live_time_times_fifty as f32) / 50.0;

            let mut gamma_sum = 0.0_f64;
            let mut channel_data = vec![0.0_f32; nch];

            if numchannels > 2 {
                let mut raw_chans = vec![0u8; 4 * nch];
                input.read_exact(&mut raw_chans).map_err(|_| ())?;

                let mut int_channel_data = Vec::with_capacity(nch);
                for i in 0..nch {
                    int_channel_data.push(read_le_u32_slice(&raw_chans, 4 * i).ok_or(())?);
                }

                int_channel_data[0] = 0;
                int_channel_data[1] = 0;
                int_channel_data[nch - 2] = 0;
                int_channel_data[nch - 1] = 0;

                for (dst, &cnt) in channel_data.iter_mut().zip(int_channel_data.iter()) {
                    let val = cnt as f32;
                    gamma_sum += f64::from(val);
                    *dst = val;
                }
            }

            let current_pos = input.stream_position().map_err(|_| ())?;
            let nbytes_after_spectrum =
                usize::try_from(eof_pos.saturating_sub(current_pos)).map_err(|_| ())?;

            // Cap trailing bytes at 512, the most we inspect.
            let trailer_bytes = nbytes_after_spectrum.min(512);
            let mut trailer = Vec::new();
            let mut chntype: i16 = 0;
            if trailer_bytes > 1 {
                trailer.resize(trailer_bytes, 0u8);
                input.read_exact(&mut trailer).map_err(|_| ())?;
                chntype = read_le_i16_slice(&trailer, 0).ok_or(())?;
            }

            let mut calibcoefs = [0.0_f32, 0.0_f32, 0.0_f32];
            if chntype == -102 && trailer_bytes >= 16 {
                calibcoefs[0] = read_le_f32_slice(&trailer, 4).ok_or(())?;
                calibcoefs[1] = read_le_f32_slice(&trailer, 8).ok_or(())?;
                calibcoefs[2] = read_le_f32_slice(&trailer, 12).ok_or(())?;
            } else if trailer_bytes >= 12 {
                calibcoefs[0] = read_le_f32_slice(&trailer, 4).ok_or(())?;
                calibcoefs[1] = read_le_f32_slice(&trailer, 8).ok_or(())?;
            }

            // At offset 256: 1 byte DetDescLength followed by 63 bytes DetDesc.
            let mut detdesc = String::new();
            if trailer_bytes >= 257 {
                let det_desc_len = usize::from(trailer[256]);
                let det_desc_index = 257usize;
                let end_det_desc = det_desc_index + det_desc_len;
                if det_desc_len > 0 && end_det_desc < trailer_bytes && det_desc_len < 64 {
                    detdesc = String::from_utf8_lossy(&trailer[det_desc_index..end_det_desc])
                        .into_owned();
                    trim(&mut detdesc);
                }
            }

            // At offset 320: 1 byte SampleDescLength followed by 63 bytes title.
            let mut title = String::new();
            if trailer_bytes >= 322 {
                let sample_desc_len = usize::from(trailer[320]);
                let title_index = 321usize;
                let end_title = title_index + sample_desc_len;
                if sample_desc_len > 0 && end_title < trailer_bytes && sample_desc_len < 64 {
                    title = String::from_utf8_lossy(&trailer[title_index..end_title]).into_owned();
                    trim(&mut title);
                }
            }

            let mut meas = Measurement::new();
            meas.live_time = f64::from(live_time);
            meas.real_time = f64::from(real_time);
            meas.gamma_count_sum = gamma_sum;

            let mut calibcoefs_f64: Vec<f64> = calibcoefs.iter().map(|&c| f64::from(c)).collect();
            if (calibcoefs_f64[0].abs() < 1.0e-12 && calibcoefs_f64[1].abs() < 1.0e-12)
                || (calibcoefs_f64[0].abs() < 1.0e-12 && (calibcoefs_f64[1] - 1.0).abs() < 1.0e-8)
            {
                // Unspecified / identity calibration; leave default.
            } else if calibcoefs_f64[1] > 1000.0
                && calibcoefs_f64[1] < 16000.0
                && calibcoefs_f64[0].abs() < 100.0
            {
                // Heuristic detection of Full-Range-Fraction calibration in CHN trailer.
                if calibcoefs_f64[2].abs() >= 0.25 * calibcoefs_f64[1] {
                    calibcoefs_f64[2] = 0.0;
                }
                let mut newcal = EnergyCalibration::new();
                match newcal.set_full_range_fraction(channel_data.len(), &calibcoefs_f64, &[]) {
                    Ok(()) => meas.energy_calibration = Arc::new(newcal),
                    Err(e) => meas
                        .parse_warnings
                        .push(format!("Invalid FRF energy cal: {e}")),
                }
            } else if calibcoefs_f64[1] < 1000.0 {
                let mut newcal = EnergyCalibration::new();
                match newcal.set_polynomial(channel_data.len(), &calibcoefs_f64, &[]) {
                    Ok(()) => meas.energy_calibration = Arc::new(newcal),
                    Err(e) => meas
                        .parse_warnings
                        .push(format!("Invalid polynomial energy cal: {e}")),
                }
            } else if calibcoefs_f64[0] != 0.0 || calibcoefs_f64[1] != 0.0 {
                meas.parse_warnings.push(format!(
                    "Could not identify CHN energy calibration with pars {{{:.6}, {:.6}, {:.6}}}.",
                    calibcoefs_f64[0], calibcoefs_f64[1], calibcoefs_f64[2]
                ));
            }

            if !channel_data.is_empty() {
                meas.gamma_counts = Some(Arc::new(
                    channel_data.into_iter().map(f64::from).collect(),
                ));
            }

            let mut datestr = format!(
                "{daystr}-{monthstr}{}{yearstr} {hourstr}:{minutestr}:{secondstr}",
                if is_not_2k { "-19" } else { "-20" }
            );
            // Match C++ `datestr.c_str()` truncation at first embedded NUL byte.
            if let Some(nul_pos) = datestr.find('\0') {
                datestr.truncate(nul_pos);
            }
            meas.start_time = time_from_string(datestr, DateParseEndianType::MiddleEndianFirst);

            if !title.is_empty() {
                meas.title = title;
            }
            if !detdesc.is_empty() {
                self.remarks
                    .push(format!("Detector Description: {detdesc}"));
            }

            self.measurements.push(Arc::new(meas));
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .map_err(|_| ())?;
            Ok(())
        })();

        if result.is_err() {
            let _ = input.seek(SeekFrom::Start(orig_pos));
            self.reset();
            return false;
        }

        true
    }

    /// Writes selected samples and detector names as an ORTEC integer CHN file.
    // Ported from: src/SpecFile_chn.cpp:SpecFile::write_integer_chn(..., det_names)
    pub fn write_integer_chn_by_det_names<W: Write>(
        &self,
        ostr: &mut W,
        sample_nums: &BTreeSet<i32>,
        det_names: &[String],
    ) -> bool {
        let Ok(det_nums_set) = self.detector_names_to_numbers(det_names) else {
            return false;
        };
        self.write_integer_chn(ostr, sample_nums, &det_nums_set)
    }

    /// Writes selected samples and detector numbers as an ORTEC integer CHN file.
    // Ported from: src/SpecFile_chn.cpp:SpecFile::write_integer_chn(..., det_nums)
    pub fn write_integer_chn<W: Write>(
        &self,
        ostr: &mut W,
        sample_nums: &BTreeSet<i32>,
        det_nums: &BTreeSet<i32>,
    ) -> bool {
        for &sample in sample_nums {
            if !self.sample_numbers.contains(&sample) {
                return false;
            }
        }
        let sample_nums_used = if sample_nums.is_empty() {
            &self.sample_numbers
        } else {
            sample_nums
        };

        let mut det_names = Vec::new();
        if det_nums.is_empty() {
            det_names.clone_from(&self.detector_names);
        } else {
            for &num in det_nums {
                let Some(pos) = self.detector_numbers.iter().position(|&d| d == num) else {
                    return false;
                };
                det_names.push(self.detector_names[pos].clone());
            }
        }

        let Ok(Some(summed)) = self.sum_measurements(sample_nums_used, &det_names, None) else {
            return false;
        };
        let Some(fgammacounts) = summed.gamma_counts() else {
            return false;
        };

        let write_result: std::io::Result<()> = (|| {
            // Bytes 0..6: version (-1), MCA number (0), segment (1)
            write_le_i16(ostr, -1)?;
            write_le_i16(ostr, 0)?;
            write_le_i16(ostr, 1)?;

            let starttime = summed.start_time;
            let (year, month, day, hour, mins, secs) = if !is_special(starttime)
                && let Some(dt) = starttime.to_naive_datetime()
            {
                (
                    dt.year(),
                    dt.month(),
                    dt.day(),
                    dt.hour(),
                    dt.minute(),
                    dt.second(),
                )
            } else {
                (0, 0, 0, 0, 0, 0)
            };

            // Bytes 6..8: ASCII seconds
            let sec_str = format!("{secs:02}");
            let sec_bytes = sec_str.as_bytes();
            ostr.write_all(&sec_bytes[..sec_bytes.len().min(2)])?;

            // Bytes 8..16: real time and live time in 20 ms ticks (times 50).
            // Negative and NaN times become zero.
            let rt_pos = if summed.real_time > 0.0 {
                summed.real_time
            } else {
                0.0
            };
            let rt50 = (50.0_f64 * rt_pos).min(f64::from(u32::MAX));

            let lt_pos = if summed.live_time > 0.0 {
                summed.live_time
            } else {
                0.0
            };
            let lt50 = (50.0_f64 * lt_pos).min(f64::from(u32::MAX));

            write_le_u32(ostr, rt50 as u32)?;
            write_le_u32(ostr, lt50 as u32)?;

            // Bytes 16..28: 12-byte start date/time string
            if is_special(starttime) || starttime.to_naive_datetime().is_none() {
                ostr.write_all(b"00   0000000")?;
            } else {
                let monthstr = match month {
                    1 => "Jan",
                    2 => "Feb",
                    3 => "Mar",
                    4 => "Apr",
                    5 => "May",
                    6 => "Jun",
                    7 => "Jul",
                    8 => "Aug",
                    9 => "Sep",
                    10 => "Oct",
                    11 => "Nov",
                    12 => "Dec",
                    _ => "   ",
                };
                let date_buf = format!(
                    "{:02}{monthstr}{:02}{}{:02}{:02}",
                    day % 100,
                    year.rem_euclid(100),
                    if year >= 2000 { "1" } else { "0" },
                    hour % 100,
                    mins % 100
                );
                let db = date_buf.as_bytes();
                let mut fixed = [b' '; 12];
                let copy_len = db.len().min(12);
                fixed[..copy_len].copy_from_slice(&db[..copy_len]);
                ostr.write_all(&fixed)?;
            }

            // Bytes 28..32: first channel (0) and number of channels
            write_le_u16(ostr, 0)?;
            let nchan = fgammacounts.len().min(usize::from(u16::MAX));
            let numchannels = nchan as u16;
            write_le_u16(ostr, numchannels)?;

            // Channel counts (uint32 LE)
            for &val in &fgammacounts[..nchan] {
                write_le_u32(ostr, float_to_u32(val))?;
            }

            // 512-byte trailer
            let mut calibcoef = match summed.energy_calibration_model() {
                EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                    summed.calibration_coeffs().to_vec()
                }
                EnergyCalType::FullRangeFraction => fullrangefraction_coef_to_polynomial(
                    summed.calibration_coeffs(),
                    fgammacounts.len(),
                ),
                EnergyCalType::LowerChannelEdge | EnergyCalType::InvalidEquationType => Vec::new(),
            };
            if calibcoef.len() < 3 {
                calibcoef.resize(3, 0.0_f64);
            }

            write_le_i16(ostr, -102)?;
            ostr.write_all(b"00")?;
            write_le_f32(ostr, calibcoef[0] as f32)?;
            write_le_f32(ostr, calibcoef[1] as f32)?;
            write_le_f32(ostr, calibcoef[2] as f32)?;
            write_le_f32(ostr, 0.0)?;
            write_le_f32(ostr, 0.0)?;
            write_le_f32(ostr, 0.0)?;
            ostr.write_all(&[0u8; 228])?;

            // Detector description (1-byte length + 63 zero-padded bytes)
            let mut detdesc = summed.title.clone();
            for remark in &self.remarks {
                if starts_with(remark, "Detector Description: ") {
                    detdesc = format!(" {}", &remark[22..]);
                }
            }
            trim(&mut detdesc);
            let det_bytes = detdesc.as_bytes();
            let det_len = det_bytes.len().min(63);
            let mut det_field = [0u8; 64];
            det_field[0] = det_len as u8;
            det_field[1..1 + det_len].copy_from_slice(&det_bytes[..det_len]);
            ostr.write_all(&det_field)?;

            // Sample description / title (1-byte length + 63 zero-padded bytes)
            let titlestr = if self.measurements.len() == 1 {
                self.measurements[0].title.as_str()
            } else {
                ""
            };
            let title_bytes = titlestr.as_bytes();
            let title_len = title_bytes.len().min(63);
            let mut title_field = [0u8; 64];
            title_field[0] = title_len as u8;
            title_field[1..1 + title_len].copy_from_slice(&title_bytes[..title_len]);
            ostr.write_all(&title_field)?;

            // Final 128 zero bytes of trailer
            ostr.write_all(&[0u8; 128])?;
            Ok(())
        })();

        write_result.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::{Cursor, Seek, SeekFrom};
    use std::sync::Arc;

    use crate::date_time::{TimePoint, to_extended_iso_string};
    use crate::energy_calibration::{EnergyCalType, EnergyCalibration};
    use crate::spec_file::SpecFile;
    use crate::spec_file::measurement::Measurement;

    #[test]
    fn chn_roundtrip_and_det_names() {
        let mut sf = SpecFile::new();
        let mut meas = Measurement::new();
        let mut counts = vec![0.0_f64; 128];
        for (i, c) in counts.iter_mut().enumerate().skip(2).take(124) {
            *c = (i as f64) * 3.0;
        }
        meas.set_gamma_counts(Some(Arc::new(counts)), 120.5, 125.0);
        let mut cal = EnergyCalibration::new();
        cal.set_polynomial(128, &[-2.0, 3.5, 0.001], &[]).unwrap();
        meas.set_energy_calibration(Arc::new(cal)).unwrap();
        meas.set_start_time(TimePoint::from_ymd_hms_micro(2021, 7, 4, 12, 34, 56, 0).unwrap());
        meas.set_title("Test CHN Spectrum");
        meas.set_detector_name("DetA");
        sf.add_measurement(meas, true).unwrap();
        sf.add_remark("Detector Description: HPGe-42");

        let samples: BTreeSet<i32> = sf.sample_numbers().clone();
        let mut buf = Vec::new();
        assert!(sf.write_integer_chn_by_det_names(&mut buf, &samples, &["DetA".to_owned()]));
        assert_eq!(buf.len(), 32 + 128 * 4 + 512);

        let mut loaded = SpecFile::new();
        let mut cur = Cursor::new(buf.as_slice());
        assert!(loaded.load_from_chn(&mut cur));
        assert_eq!(loaded.num_measurements(), 1);
        assert_eq!(loaded.remarks(), &["Detector Description: HPGe-42"]);
        let m = loaded.measurement_at_index(0).unwrap();
        assert_eq!(m.title(), "Test CHN Spectrum");
        assert!((m.live_time() - 120.5).abs() < 0.03);
        assert!((m.real_time() - 125.0).abs() < 0.03);
        assert_eq!(
            to_extended_iso_string(m.start_time()),
            "2021-07-04T12:34:56"
        );
        assert_eq!(m.energy_calibration_model(), EnergyCalType::Polynomial);
        assert_eq!(m.calibration_coeffs().len(), 3);
        assert!((m.calibration_coeffs()[0] - (-2.0)).abs() < 1e-6);
        assert!((m.calibration_coeffs()[1] - 3.5).abs() < 1e-6);
        assert!((m.calibration_coeffs()[2] - 0.001).abs() < 1e-6);
    }

    #[test]
    fn chn_zero_channels_header_and_rewind() {
        let mut sf = SpecFile::new();
        let mut meas = Measurement::new();
        meas.set_gamma_counts(Some(Arc::new(vec![5.0_f64; 128])), 10.0, 12.0);
        sf.add_measurement(meas, true).unwrap();

        let mut buf = Vec::new();
        assert!(sf.write_integer_chn(&mut buf, &BTreeSet::new(), &BTreeSet::new()));
        // Zero out numchannels field in header to test fallback power-of-two calculation
        buf[30] = 0;
        buf[31] = 0;

        let mut loaded = SpecFile::new();
        let mut cur = Cursor::new(buf.as_slice());
        assert!(loaded.load_from_chn(&mut cur));
        assert_eq!(
            loaded.measurement_at_index(0).unwrap().num_gamma_channels(),
            128
        );

        // Failure resets and rewinds
        let junk = [0u8; 600];
        let mut cur2 = Cursor::new(junk.as_slice());
        cur2.seek(SeekFrom::Start(13)).unwrap();
        assert!(!loaded.load_from_chn(&mut cur2));
        assert_eq!(cur2.stream_position().unwrap(), 13);
        assert_eq!(loaded.num_measurements(), 0);
    }
}
