// Ported from: src/SpecFile_lis.cpp

//! ORTEC digiBASE / digiBASE-E binary list-mode (`.lis`) spectrum file parser.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::date_time::TimePoint;
use crate::energy_calibration::EnergyCalibration;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{OccupancyStatus, QualityStatus, SourceType, cleanup_flags};
use crate::spec_file::measurement::Measurement;

#[inline]
fn read_le_i32(slice: &[u8], off: usize) -> Option<i32> {
    let bytes: [u8; 4] = slice.get(off..off + 4)?.try_into().ok()?;
    Some(i32::from_le_bytes(bytes))
}

#[inline]
fn read_le_f32(slice: &[u8], off: usize) -> Option<f32> {
    let bytes: [u8; 4] = slice.get(off..off + 4)?.try_into().ok()?;
    Some(f32::from_le_bytes(bytes))
}

#[inline]
fn read_le_f64(slice: &[u8], off: usize) -> Option<f64> {
    let bytes: [u8; 8] = slice.get(off..off + 8)?.try_into().ok()?;
    Some(f64::from_le_bytes(bytes))
}

/// Reads a single 4-byte little-endian `u32` from `reader`, returning `None` on EOF or short read.
fn read_next_u32_le<R: Read>(reader: &mut R) -> Option<u32> {
    let mut buf = [0u8; 4];
    reader.read_exact(&mut buf).ok()?;
    Some(u32::from_le_bytes(buf))
}

/// Extracts a NUL-terminated string from a fixed-width header field.
fn cstr_from_fixed(bytes: &[u8]) -> String {
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..len]).into_owned()
}

/// Converts an OLE Automation date (`days` since 1899-12-30) to a [`TimePoint`].
// Ported from: src/SpecFile_lis.cpp:datetime_ole_to_posix
fn datetime_ole_to_posix(ole_dt: f64) -> TimePoint {
    // 1899-12-30 relative to 1970-01-01 in days.
    const OLE_ZERO_DAYS: i64 = -25_569;
    // time_point_t counts int64 microseconds, which overflows past ~1.07E8 days.
    const MAX_DAYS: f64 = 1.0e8;

    let intpart = ole_dt.trunc();
    let fractpart = ole_dt - intpart;

    if intpart.abs() > MAX_DAYS {
        return if intpart > 0.0 {
            TimePoint::from_micros(i64::MAX)
        } else {
            TimePoint::from_micros(i64::MIN)
        };
    }

    let days = intpart as i64;
    let base_us = (OLE_ZERO_DAYS + days) * 86_400 * 1_000_000;
    let nmilli = (86_400_000.0_f64 * fractpart).round_ties_even() as i64;
    let delta_us = nmilli * 1_000;

    if ole_dt >= 0.0 {
        TimePoint::from_micros(base_us + delta_us)
    } else {
        TimePoint::from_micros(base_us - delta_us)
    }
}

impl SpecFile {
    /// Loads an ORTEC digiBASE / digiBASE-E list-mode `.lis` file from disk.
    // Ported from: src/SpecFile_lis.cpp:SpecFile::load_ortec_listmode_file
    pub fn load_ortec_listmode_file(&mut self, filename: &str) -> bool {
        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);
        let success = self.load_from_ortec_listmode(&mut reader);
        if success {
            self.filename = filename.to_owned();
        }
        success
    }

    /// Loads an ORTEC digiBASE / digiBASE-E list-mode stream from a seekable reader.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_lis.cpp:SpecFile::load_from_ortec_listmode
    pub fn load_from_ortec_listmode<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: std::result::Result<(), ()> = (|| {
            const HEADER_SIZE: usize = 256;
            let mut header = [0u8; HEADER_SIZE];
            input.read_exact(&mut header).map_err(|_| ())?;

            let magicnum = read_le_i32(&header, 0).ok_or(())?;
            if magicnum != -13 {
                return Err(());
            }

            let lmstyle = read_le_i32(&header, 4).ok_or(())?;
            if lmstyle != 1 && lmstyle != 4 {
                // Only digiBASE (1) and digiBASE-E (4) are supported; PRO List (2) is unsupported.
                return Err(());
            }

            let olestartdate = read_le_f64(&header, 8).ok_or(())?;
            let devaddress = cstr_from_fixed(&header[16..96]);
            let mcb_type = cstr_from_fixed(&header[96..105]);
            let serialnumstr = cstr_from_fixed(&header[105..121]);
            let txtdescription = cstr_from_fixed(&header[121..201]);

            let energy_cal_valid = header[201];
            // header[202..206]: energyunits
            let offset = read_le_f32(&header, 206).ok_or(())?;
            let gain = read_le_f32(&header, 210).ok_or(())?;
            let quadratic = read_le_f32(&header, 214).ok_or(())?;
            // header[218..231]: shape_cal_valid, shapeoffset, shapegain, shapequad
            // header[231..235]: conversiongain
            let detectoridint = read_le_i32(&header, 235).ok_or(())?;
            let mut realtime = read_le_f32(&header, 239).ok_or(())?;
            let mut livetime = read_le_f32(&header, 243).ok_or(())?;
            // header[247..256]: dummy (9 bytes)

            let ninitialbin = if lmstyle == 4 { 2048usize } else { 1024usize };
            let mut histogram = vec![0.0_f32; ninitialbin];
            let events_start = orig_pos.checked_add(HEADER_SIZE as u64).ok_or(())?;

            if lmstyle == 1 {
                let mut previous_time = 0u32;
                let mut firsttimestamp = 0u64;
                let mut lasttimestamp = 0u64;
                let mut timeepoch = 0u64;
                let mut prev_was_timestamp = false;

                // Pass 1: find the first two timestamp words to determine initial time_msb.
                let mut firsttimestamps = [0u32; 2];
                let mut ts_idx = 0usize;
                while ts_idx < 2 {
                    let Some(event) = read_next_u32_le(input) else {
                        break;
                    };
                    if event > 0x7fff_ffff {
                        firsttimestamps[ts_idx] = event & 0x7fe0_0000;
                        ts_idx += 1;
                    }
                }

                let mut time_msb =
                    if firsttimestamps[0] != 0 && firsttimestamps[0] == firsttimestamps[1] {
                        firsttimestamps[0].wrapping_sub(2_097_152)
                    } else {
                        firsttimestamps[0]
                    };

                input.seek(SeekFrom::Start(events_start)).map_err(|_| ())?;

                while let Some(event) = read_next_u32_le(input) {
                    if event <= 0x7fff_ffff {
                        // Bits 31=0 (event), 30..21=10-bit amplitude, 20..0=21-bit us timestamp.
                        let mut amplitude = (event & 0x7fe0_0000) >> 21;
                        let raw_lsb = event & 0x001f_ffff;
                        let time_lsb = if raw_lsb != 0 || prev_was_timestamp {
                            raw_lsb
                        } else {
                            2_097_152
                        };
                        let timestamp = timeepoch + u64::from(time_msb) + u64::from(time_lsb);

                        if amplitude > 16384 {
                            return Err(());
                        }
                        amplitude = amplitude.saturating_sub(1);

                        let bin = amplitude as usize;
                        if bin >= histogram.len() {
                            let next_pow2 = (bin + 1).next_power_of_two();
                            histogram.resize(next_pow2, 0.0_f32);
                        }
                        histogram[bin] += 1.0_f32;

                        if firsttimestamp == 0 {
                            firsttimestamp = timestamp;
                        }
                        lasttimestamp = timestamp;
                        prev_was_timestamp = false;
                    } else {
                        // Bits 31=1 (time), 30..0=current time in microseconds.
                        let this_time = event & 0x7fff_ffff;
                        if this_time < previous_time {
                            timeepoch += 2_147_483_648;
                        }
                        previous_time = this_time;
                        time_msb = this_time & 0xffe0_0000;
                        prev_was_timestamp = true;
                    }
                }

                if realtime == 0.0_f32 {
                    realtime = 1.0e-6_f32 * (lasttimestamp.wrapping_sub(firsttimestamp) as f32);
                }
                if livetime == 0.0_f32 {
                    livetime = 1.0e-6_f32 * (lasttimestamp.wrapping_sub(firsttimestamp) as f32);
                }
            } else {
                // lmstyle == 4 (digiBASE-E)
                let mut firstlivetimes = [0u32; 2];
                let mut firstrealtimes = [0u32; 2];
                let mut i = 0usize;
                let mut j = 0usize;

                while i < 2 && j < 2 {
                    let Some(event) = read_next_u32_le(input) else {
                        break;
                    };
                    let msb = (event & 0x8000_0000) != 0;
                    let ssb = (event & 0x4000_0000) != 0;
                    if msb && ssb {
                        // ADC Word
                    } else if msb {
                        firstrealtimes[i] = event & 0x3FFF_FFFF;
                        i += 1;
                    } else if ssb {
                        firstlivetimes[j] = event & 0x3FFF_FFFF;
                        j += 1;
                    }
                }

                let mut num_out_of_order = 0usize;
                let mut num_events = 0usize;
                let mut firsttimestamp = 0u64;
                let mut lasttimestamp = 0u64;
                let mut realtime_ns = 10_000_000u64 * u64::from(firstrealtimes[0]);
                let mut livetime_ns = 10_000_000u64 * u64::from(firstlivetimes[0]);

                input.seek(SeekFrom::Start(events_start)).map_err(|_| ())?;

                while let Some(event) = read_next_u32_le(input) {
                    if (event & 0xC000_0000) == 0xC000_0000 {
                        // ADC Word: 17-bit time pre-scale in 80 ns ticks, 11-bit amplitude
                        let ticks = event & 0x0001_FFFF;
                        let timestamp_ns = realtime_ns + 80 * u64::from(ticks);

                        if firsttimestamp == 0 {
                            firsttimestamp = timestamp_ns;
                        }
                        num_events += 1;
                        if timestamp_ns < lasttimestamp {
                            num_out_of_order += 1;
                        }
                        lasttimestamp = timestamp_ns;

                        let amplitude = (event & 0x0FFE_0000) >> 17;
                        if amplitude > 16384 {
                            return Err(());
                        }
                        let bin = amplitude as usize;
                        if bin >= histogram.len() {
                            let next_pow2 = (bin + 1).next_power_of_two();
                            histogram.resize(next_pow2, 0.0_f32);
                        }
                        histogram[bin] += 1.0_f32;
                    } else if (event & 0x8000_0000) == 0x8000_0000 {
                        // RT Word: 30-bit Real Time counter in 10 ms ticks
                        realtime_ns = 10_000_000u64 * u64::from(event & 0x3FFF_FFFF);
                    } else if (event & 0x4000_0000) == 0x4000_0000 {
                        // LT Word: 30-bit Live Time counter in 10 ms ticks
                        livetime_ns = 10_000_000u64 * u64::from(event & 0x3FFF_FFFF);
                    }
                }

                if num_events == 0 {
                    return Err(());
                }
                if num_out_of_order > 2 && num_out_of_order > (num_events / 100) {
                    return Err(());
                }

                if realtime == 0.0_f32 {
                    realtime = 1.0e-9_f32 * (lasttimestamp.wrapping_sub(firsttimestamp) as f32);
                }
                if livetime == 0.0_f32 {
                    let base_lt_ns = 10_000_000u64 * u64::from(firstlivetimes[0]);
                    livetime = 1.0e-9_f32 * (livetime_ns.wrapping_sub(base_lt_ns) as f32);
                }
            }

            let gammasum: f64 = histogram.iter().map(|&v| f64::from(v)).sum();
            if gammasum < 1.0 && realtime == 0.0_f32 {
                return Err(());
            }

            let det_name = if lmstyle == 1 {
                "digiBASE"
            } else {
                "digiBASE-E"
            };

            let mut meas = Measurement::new();
            meas.live_time = f64::from(livetime);
            meas.real_time = f64::from(realtime);
            meas.contained_neutron = false;
            meas.sample_number = 1;
            meas.occupied = OccupancyStatus::Unknown;
            meas.gamma_count_sum = gammasum;
            meas.neutron_counts_sum = 0.0;
            meas.detector_name = det_name.to_owned();
            meas.detector_number = 0;
            meas.detector_description = format!("{det_name} ListMode data");
            meas.quality_status = QualityStatus::Missing;
            meas.source_type = SourceType::Unknown;

            if energy_cal_valid != 0 && (gain != 0.0_f32 || quadratic != 0.0_f32) {
                let mut cal = EnergyCalibration::new();
                match cal.set_polynomial(
                    histogram.len(),
                    &[f64::from(offset), f64::from(gain), f64::from(quadratic)],
                    &[],
                ) {
                    Ok(()) => meas.energy_calibration = Arc::new(cal),
                    Err(_) => meas.parse_warnings.push(format!(
                        "Energy calibration given in file of polynomial {{{offset:.6}, {gain:.6}, {quadratic:.6}}}, was invalid."
                    )),
                }
            }

            if olestartdate > 0.0 {
                meas.start_time = datetime_ole_to_posix(olestartdate);
            }

            meas.gamma_counts = Some(Arc::new(histogram.into_iter().map(f64::from).collect()));
            meas.title = txtdescription.clone();

            self.instrument_type = "Spectroscopic Personal Radiation Detector".to_owned();
            self.manufacturer = "ORTEC".to_owned();
            self.instrument_model = det_name.to_owned();
            self.instrument_id = serialnumstr;
            if self.instrument_id.is_empty() && detectoridint != 0 {
                self.instrument_id = format!("{detectoridint}");
            }

            if !txtdescription.is_empty() {
                self.remarks.push(format!("Description: {txtdescription}"));
            }
            if !devaddress.is_empty() {
                self.remarks.push(format!("Device Address: {devaddress}"));
            }
            if !mcb_type.is_empty() {
                self.remarks.push(format!("MCB Type: {mcb_type}"));
            }

            self.measurements.push(Arc::new(meas));
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .map_err(|_| ())?;

            if self.measurements.is_empty() {
                return Err(());
            }

            Ok(())
        })();

        if result.is_err() {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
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

    fn make_lis_header(lmstyle: i32, ole_date: f64, realtime: f32, livetime: f32) -> Vec<u8> {
        let mut hdr = vec![0u8; 256];
        hdr[0..4].copy_from_slice(&(-13i32).to_le_bytes());
        hdr[4..8].copy_from_slice(&lmstyle.to_le_bytes());
        hdr[8..16].copy_from_slice(&ole_date.to_le_bytes());
        hdr[16..20].copy_from_slice(b"USB0");
        hdr[96..104].copy_from_slice(b"digiBASE");
        hdr[105..111].copy_from_slice(b"SN1234");
        hdr[121..132].copy_from_slice(b"Test Run 01");
        hdr[201] = 1; // energy_cal_valid
        hdr[206..210].copy_from_slice(&(-2.5_f32).to_le_bytes());
        hdr[210..214].copy_from_slice(&3.0_f32.to_le_bytes());
        hdr[214..218].copy_from_slice(&0.0001_f32.to_le_bytes());
        hdr[239..243].copy_from_slice(&realtime.to_le_bytes());
        hdr[243..247].copy_from_slice(&livetime.to_le_bytes());
        hdr
    }

    #[test]
    fn load_digibase_style1_and_style4() -> crate::Result<()> {
        // 2020-01-01T12:00:00 in OLE date: 43831.5
        let mut buf = make_lis_header(1, 43831.5, 0.0, 0.0);
        // Timestamp word at t = 1_000_000 us, then 3 events at channels 100 (amp=101) and 200 (amp=201)
        let events: [u32; 5] = [
            0x8000_0000 | 0x0010_0000,
            (101u32 << 21) | 100,
            (101u32 << 21) | 500_100,
            (201u32 << 21) | 1_000_100,
            0x8000_0000 | 0x0020_0000,
        ];
        for ev in events {
            buf.extend_from_slice(&ev.to_le_bytes());
        }

        let mut sf = SpecFile::new();
        let mut cur = Cursor::new(buf.as_slice());
        assert!(sf.load_from_ortec_listmode(&mut cur));
        assert_eq!(sf.manufacturer(), "ORTEC");
        assert_eq!(sf.instrument_model(), "digiBASE");
        assert_eq!(sf.instrument_id(), "SN1234");
        let m = sf.measurement_at_index(0)?;
        assert_eq!(m.num_gamma_channels(), 1024);
        assert_eq!(m.gamma_count_sum(), 3.0);
        assert_eq!(m.gamma_channel_content(100), 2.0);
        assert_eq!(m.gamma_channel_content(200), 1.0);
        assert!((m.real_time() - 1.0).abs() < 1.0e-4);
        assert_eq!(
            to_extended_iso_string(m.start_time()),
            "2020-01-01T12:00:00"
        );
        assert_eq!(m.calibration_coeffs().len(), 3);
        assert!((m.calibration_coeffs()[0] - (-2.5)).abs() < 1e-6);
        assert!((m.calibration_coeffs()[1] - 3.0).abs() < 1e-6);
        assert!((m.calibration_coeffs()[2] - 0.0001).abs() < 1e-7);

        // Style 4 (digiBASE-E)
        let mut buf4 = make_lis_header(4, 43831.5, 0.0, 0.0);
        let events4: [u32; 6] = [
            0x8000_0000 | 10,                 // RT = 100 ms
            0x4000_0000 | 10,                 // LT = 100 ms
            0xC000_0000 | (500u32 << 17),     // ADC ch 500, ticks = 0
            0x8000_0000 | 110,                // RT = 1100 ms
            0x4000_0000 | 105,                // LT = 1050 ms
            0xC000_0000 | (500u32 << 17) | 5, // ADC ch 500, ticks = 5
        ];
        for ev in events4 {
            buf4.extend_from_slice(&ev.to_le_bytes());
        }
        let mut cur4 = Cursor::new(buf4.as_slice());
        assert!(sf.load_from_ortec_listmode(&mut cur4));
        assert_eq!(sf.instrument_model(), "digiBASE-E");
        let m4 = sf.measurement_at_index(0)?;
        assert_eq!(m4.num_gamma_channels(), 2048);
        assert_eq!(m4.gamma_channel_content(500), 2.0);
        assert!((m4.real_time() - 1.0).abs() < 0.01);
        assert!((m4.live_time() - 0.95).abs() < 0.01);

        // Bad magic resets and rewinds
        let mut bad = buf;
        bad[0] = 0;
        let mut cur_bad = Cursor::new(bad.as_slice());
        assert!(cur_bad.seek(SeekFrom::Start(4)).is_ok());
        assert!(!sf.load_from_ortec_listmode(&mut cur_bad));
        assert_eq!(cur_bad.stream_position().ok(), Some(4));
        assert_eq!(sf.num_measurements(), 0);
        Ok(())
    }
}
