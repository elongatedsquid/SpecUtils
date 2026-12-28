// Ported from: src/SpecFile_aspect.cpp

//! ASPECT (NPC "Aspect", Dubna, Russia) binary `.spc` spectrum file parser.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::date_time::{DateParseEndianType, TimePoint, time_from_string, to_iso_string};
use crate::energy_calibration::EnergyCalibration;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::cleanup_flags;
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{cp1251_to_utf8, parse_float, trim};

const ASPECT_HEADER_SIZE: usize = 512;

#[inline]
fn read_u16le(slice: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = slice.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

#[inline]
fn read_u32le(slice: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = slice.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

impl SpecFile {
    /// Loads an ASPECT binary `.spc` file from disk.
    // Ported from: src/SpecFile_aspect.cpp:SpecFile::load_aspect_spc_file
    pub fn load_aspect_spc_file(&mut self, filename: &str) -> bool {
        self.reset();

        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);

        let loaded = self.load_from_aspect_spc(&mut reader);
        if loaded {
            self.filename = filename.to_owned();
        }
        loaded
    }

    /// Loads an ASPECT binary `.spc` spectrum from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_aspect.cpp:SpecFile::load_from_aspect_spc
    pub fn load_from_aspect_spc<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: std::result::Result<(), ()> = (|| {
            let eof_pos = input.seek(SeekFrom::End(0)).map_err(|_| ())?;
            input.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;

            if eof_pos < orig_pos {
                return Err(());
            }
            let filesize = usize::try_from(eof_pos - orig_pos).map_err(|_| ())?;

            // Smallest sensible file: header + a handful of channels.
            if filesize < (ASPECT_HEADER_SIZE + 4 * 16) {
                return Err(());
            }

            if !(filesize - ASPECT_HEADER_SIZE).is_multiple_of(4) {
                return Err(());
            }

            let mut header = [0u8; ASPECT_HEADER_SIZE];
            input.read_exact(&mut header).map_err(|_| ())?;

            // Structural validation: primary guard against mis-accepting foreign files,
            // since the format has no magic number.
            let buffer = read_u16le(&header, 0x46).ok_or(())?; // ADC buffer size == number of channels
            let first = read_u16le(&header, 0x50).ok_or(())?; // first channel (== 0)
            let last = read_u16le(&header, 0x52).ok_or(())?; // last channel (== buffer - 1)

            if buffer < 16 {
                return Err(());
            }

            let expected_size = ASPECT_HEADER_SIZE
                .checked_add(usize::from(buffer).checked_mul(4).ok_or(())?)
                .ok_or(())?;
            if filesize != expected_size {
                return Err(());
            }

            if first != 0 || last != (buffer - 1) {
                return Err(());
            }

            // Acquisition start time (day, month, year-2000, hour, minute, second).
            let read_dmyhms = |off: usize| -> TimePoint {
                let day = header[off];
                let month = header[off + 1];
                let yr = header[off + 2];
                let hour = header[off + 3];
                let minute = header[off + 4];
                let second = header[off + 5];
                if (day | month | yr | hour | minute | second) == 0 {
                    return TimePoint::ZERO;
                }
                if !(1..=12).contains(&month)
                    || !(1..=31).contains(&day)
                    || hour > 23
                    || minute > 59
                    || second > 59
                {
                    return TimePoint::ZERO;
                }
                let formatted = format!(
                    "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
                    2000 + u32::from(yr),
                    month,
                    day,
                    hour,
                    minute,
                    second
                );
                time_from_string(formatted, DateParseEndianType::MiddleEndianFirst)
            };

            // Require either a valid date, or an all-zero (unset) field.
            let start_time = read_dmyhms(0x38);
            let start_time_blank = (header[0x38]
                | header[0x39]
                | header[0x3A]
                | header[0x3B]
                | header[0x3C]
                | header[0x3D])
                == 0;
            if start_time == TimePoint::ZERO && !start_time_blank {
                return Err(());
            }

            // Live/real time (milliseconds): positive, live <= real, dead time <= 99%.
            let live_ms = read_u32le(&header, 0x3E).ok_or(())?;
            let real_ms = read_u32le(&header, 0x42).ok_or(())?;
            if live_ms == 0 || real_ms == 0 || live_ms > real_ms {
                return Err(());
            }
            if u64::from(live_ms) * 100 < u64::from(real_ms) {
                return Err(());
            }

            // Channel data: `buffer` little-endian uint32 counts.
            let nchan = usize::from(buffer);
            let nbytes = nchan * 4;
            let mut databuf = vec![0u8; nbytes];
            input.read_exact(&mut databuf).map_err(|_| ())?;

            let mut channel_data = Vec::with_capacity(nchan);
            let mut gamma_sum = 0.0_f64;
            for i in 0..nchan {
                let counts = read_u32le(&databuf, 4 * i).ok_or(())?;
                channel_data.push(counts as f32);
                gamma_sum += f64::from(counts);
            }

            if gamma_sum <= 0.0 {
                return Err(());
            }

            // Guard against misread binary whose "counts" sum to an unphysical rate (>10 MHz avg).
            if gamma_sum > (1.0e4 * f64::from(real_ms)) {
                return Err(());
            }

            // File accepted: build the measurement.
            let mut meas = Measurement::new();
            meas.live_time = f64::from(live_ms) / 1000.0;
            meas.real_time = f64::from(real_ms) / 1000.0;
            meas.start_time = start_time;
            meas.gamma_counts = Some(Arc::new(
                channel_data.into_iter().map(f64::from).collect(),
            ));
            meas.gamma_count_sum = gamma_sum;

            // Reads a fixed-length, possibly NUL-terminated Windows-1251 text field as trimmed UTF-8.
            let hdr_str = |off: usize, len: usize| -> String {
                let slice = &header[off..off + len];
                let n = slice.iter().position(|&b| b == 0).unwrap_or(len);
                let mut s = cp1251_to_utf8(&slice[..n]);
                trim(&mut s);
                s
            };

            // Energy calibration coefficients (a0..a3), stored as ASCII strings.
            {
                let mut coefs = vec![0.0_f64; 4];
                let mut any_text = false;
                let mut parse_ok = true;
                for (i, coef_slot) in coefs.iter_mut().enumerate() {
                    let coef = hdr_str(0x80 + 16 * i, 16);
                    if coef.is_empty() {
                        continue;
                    }
                    any_text = true;
                    if let Some(val) = parse_float(&coef)
                        && val.is_finite()
                    {
                        *coef_slot = f64::from(val);
                    } else {
                        parse_ok = false;
                    }
                }

                let usable = coefs[1] != 0.0 || coefs[2] != 0.0 || coefs[3] != 0.0;
                if any_text && parse_ok && usable {
                    while coefs.len() > 2 && coefs.last() == Some(&0.0) {
                        coefs.pop();
                    }
                    let mut newcal = EnergyCalibration::new();
                    match newcal.set_polynomial(nchan, &coefs, &[]) {
                        Ok(()) => meas.energy_calibration = Arc::new(newcal),
                        Err(e) => {
                            if !coefs.is_empty() {
                                meas.parse_warnings
                                    .push(format!("Invalid ASPECT energy calibration: {e}"));
                            }
                        }
                    }
                } else if any_text && !parse_ok {
                    meas.parse_warnings
                        .push("Could not parse ASPECT energy calibration coefficients.".to_owned());
                }
            }

            // Remaining metadata.
            let device = hdr_str(0x00, 16);
            if !device.is_empty() {
                self.instrument_model = device;
            }
            self.manufacturer = "Aspect".to_owned();

            let unit = header[0x10];
            let section = header[0x11];
            if unit != 0 {
                meas.remarks.push(format!("ADC number: {unit}"));
            }
            if section != 0 {
                meas.remarks.push(format!("Section: {section}"));
            }

            let weight = hdr_str(0x18, 16);
            if !weight.is_empty() {
                meas.remarks.push(format!("Sample mass (kg): {weight}"));
            }
            let volume = hdr_str(0x28, 16);
            if !volume.is_empty() {
                meas.remarks.push(format!("Sample volume (L): {volume}"));
            }

            let sample_time = read_dmyhms(0x12);
            if sample_time != TimePoint::ZERO {
                meas.remarks.push(format!(
                    "Sample collection time: {}",
                    to_iso_string(sample_time)
                ));
            }

            let gain = read_u16le(&header, 0x48).ok_or(())?;
            let offset = read_u16le(&header, 0x4A).ok_or(())?;
            let lld = read_u16le(&header, 0x4C).ok_or(())?;
            let uld = read_u16le(&header, 0x4E).ok_or(())?;
            let chwidth = read_u16le(&header, 0x54).ok_or(())?;
            if gain != 0 {
                meas.remarks.push(format!("ADC resolution: {gain}"));
            }
            if offset != 0 {
                meas.remarks.push(format!("ADC offset: {offset}"));
            }
            if lld != 0 {
                meas.remarks
                    .push(format!("Lower discriminator level: {lld}"));
            }
            if uld != 0 {
                meas.remarks
                    .push(format!("Upper discriminator level: {uld}"));
            }
            if chwidth != 0 {
                meas.remarks.push(format!("Channel width: {chwidth}"));
            }

            let prepar = header[0x6A];
            if prepar != 0 {
                let prep_str = if prepar == 1 {
                    "ashing".to_owned()
                } else {
                    format!("type {prepar}")
                };
                meas.remarks.push(format!("Sample preparation: {prep_str}"));
            }
            let prepar_time = read_dmyhms(0x6B);
            if prepar_time != TimePoint::ZERO {
                meas.remarks.push(format!(
                    "Sample preparation time: {}",
                    to_iso_string(prepar_time)
                ));
            }

            // FWHM calibration coefficients (ASCII).
            {
                let mut fwhm = String::new();
                for i in 0..4 {
                    let coef = hdr_str(0xC0 + 16 * i, 16);
                    if !coef.is_empty() {
                        if !fwhm.is_empty() {
                            fwhm.push_str(", ");
                        }
                        fwhm.push_str(&coef);
                    }
                }
                if !fwhm.is_empty() {
                    meas.remarks
                        .push(format!("FWHM calibration coefficients: {fwhm}"));
                }
            }

            // Free-text measurement description (four lines).
            for i in 0..4 {
                let comment = hdr_str(0x100 + 64 * i, 64);
                if !comment.is_empty() {
                    meas.remarks.push(comment);
                }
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
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Seek, SeekFrom};

    use crate::date_time::to_extended_iso_string;
    use crate::spec_file::SpecFile;

    fn make_valid_aspect_bytes() -> Vec<u8> {
        let mut buf = vec![0u8; 512 + 64 * 4];
        let w16 = |b: &mut [u8], off: usize, v: u16| {
            b[off..off + 2].copy_from_slice(&v.to_le_bytes());
        };
        let w32 = |b: &mut [u8], off: usize, v: u32| {
            b[off..off + 4].copy_from_slice(&v.to_le_bytes());
        };

        buf[0x00..0x07].copy_from_slice(b"MKGB-01");
        buf[0x10] = 2;
        buf[0x11] = 3;
        buf[0x12..0x18].copy_from_slice(&[15, 3, 23, 10, 20, 30]);
        buf[0x18..0x1C].copy_from_slice(b"1.25");
        buf[0x28..0x2B].copy_from_slice(b"0.5");
        buf[0x38..0x3E].copy_from_slice(&[16, 3, 23, 14, 25, 36]);
        w32(&mut buf, 0x3E, 95_000);
        w32(&mut buf, 0x42, 100_000);
        w16(&mut buf, 0x46, 64);
        w16(&mut buf, 0x48, 1024);
        w16(&mut buf, 0x4A, 10);
        w16(&mut buf, 0x4C, 5);
        w16(&mut buf, 0x4E, 1020);
        w16(&mut buf, 0x50, 0);
        w16(&mut buf, 0x52, 63);
        w16(&mut buf, 0x54, 1);
        buf[0x6A] = 1;
        buf[0x6B..0x71].copy_from_slice(&[14, 3, 23, 8, 0, 0]);
        buf[0x80..0x84].copy_from_slice(b"-1.5");
        buf[0x90..0x93].copy_from_slice(b"2.5");
        buf[0xA0..0xA5].copy_from_slice(b"0.001");
        buf[0xC0..0xC3].copy_from_slice(b"1.1");
        buf[0xD0..0xD4].copy_from_slice(b"0.02");
        // Windows-1251 "Тест"
        buf[0x100..0x104].copy_from_slice(&[0xD2, 0xE5, 0xF1, 0xF2]);
        buf[0x140..0x150].copy_from_slice(b"Line two comment");

        for i in 0u32..64 {
            w32(&mut buf, 512 + 4 * (i as usize), (i + 1) * 10);
        }
        buf
    }

    #[test]
    fn load_valid_aspect_spc() {
        let bytes = make_valid_aspect_bytes();
        let mut cur = Cursor::new(bytes.as_slice());
        let mut sf = SpecFile::new();
        assert!(sf.load_from_aspect_spc(&mut cur));
        assert_eq!(sf.manufacturer(), "Aspect");
        assert_eq!(sf.instrument_model(), "MKGB-01");
        assert_eq!(sf.gamma_live_time(), 95.0);
        assert_eq!(sf.gamma_real_time(), 100.0);
        assert_eq!(sf.gamma_count_sum(), 20_800.0);
        let m = sf.measurement_at_index(0).unwrap();
        assert_eq!(
            to_extended_iso_string(m.start_time()),
            "2023-03-16T14:25:36"
        );
        assert_eq!(m.calibration_coeffs().len(), 3);
        assert!((m.calibration_coeffs()[0] - (-1.5)).abs() < 1e-6);
        assert!((m.calibration_coeffs()[1] - 2.5).abs() < 1e-6);
        assert!((m.calibration_coeffs()[2] - 0.001).abs() < 1e-6);
        assert_eq!(m.remarks().len(), 15);
        assert_eq!(m.remarks()[13], "Тест");
        assert_eq!(m.remarks()[14], "Line two comment");
    }

    #[test]
    fn reject_invalid_aspect_and_rewind() {
        let mut bad = make_valid_aspect_bytes();
        // Corrupt live_ms > real_ms
        bad[0x3E..0x42].copy_from_slice(&200_000u32.to_le_bytes());

        let mut prefixed = vec![0u8; 5];
        prefixed.extend_from_slice(&bad);
        let mut cur = Cursor::new(prefixed.as_slice());
        cur.seek(SeekFrom::Start(5)).unwrap();

        let mut sf = SpecFile::new();
        sf.set_manufacturer("Prev");
        assert!(!sf.load_from_aspect_spc(&mut cur));
        assert_eq!(cur.stream_position().unwrap(), 5);
        assert!(sf.manufacturer().is_empty());
        assert_eq!(sf.num_measurements(), 0);
    }
}
