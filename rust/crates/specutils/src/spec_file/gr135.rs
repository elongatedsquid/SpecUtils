// Ported from: src/SpecFile_gr135.cpp

//! Exploranium GR-130 and GR-135 (v1/v2) binary spectrum file parser and writers.
//!
//! Note: `load_from_gr135_txt` is implemented in `spec_file::csv`.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use chrono::{Datelike, Timelike};

use crate::date_time::{TimePoint, is_special};
use crate::energy_calibration::{
    EnergyCalType, EnergyCalibration, fullrangefraction_coef_to_polynomial,
};
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{DetectorType, cleanup_flags};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::icontains;

#[inline]
fn read_le_u16(slice: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = slice.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

#[inline]
fn read_le_u32(slice: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = slice.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

#[inline]
fn read_le_f32(slice: &[u8], off: usize) -> Option<f32> {
    let bytes: [u8; 4] = slice.get(off..off + 4)?.try_into().ok()?;
    Some(f32::from_le_bytes(bytes))
}

/// Canonicalizes a non-NaN `f32` into `u32` bits (mapping `-0.0` to `+0.0`) for map lookup.
#[inline]
fn f32_key_bits(v: f32) -> u32 {
    if v == 0.0 {
        0.0_f32.to_bits()
    } else {
        v.to_bits()
    }
}

/// Matches C++ `std::max(0.0, v)` where NaN yields `0.0`.
#[inline]
fn max_zero_f64(v: f64) -> f64 {
    if v > 0.0 { v } else { 0.0 }
}

/// Parses leading whitespace followed by an unsigned 16-bit decimal integer, matching
/// C++ `std::stringstream(s) >> uint16_t`.
fn parse_istream_u16(s: &str) -> u16 {
    let trimmed = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() {
        return 0;
    }
    let mut i = 0usize;
    if bytes[i] == b'+' {
        i += 1;
    }
    let digit_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == digit_start {
        return 0;
    }
    trimmed[digit_start..i].parse::<u16>().unwrap_or(0)
}

/// Converts `(year, month, day, hour, minute, second)` to `TimePoint` using Howard Hinnant's
/// `date::year_month_day::to_days()` civil-date formula, matching C++ `SpecFile_gr135.cpp`
/// even for unset/zero BCD timestamps.
fn bcd_date_to_time_point(datepos: &[u8]) -> Option<TimePoint> {
    if datepos.len() < 6 {
        return None;
    }
    let mut timeinfo = [0u8; 6];
    for (dst, &b) in timeinfo.iter_mut().zip(datepos.iter().take(6)) {
        *dst = 10u8.wrapping_mul((b & 0xF0) >> 4).wrapping_add(b & 0x0F);
    }

    let year = 2000 + i32::from(timeinfo[0]);
    let m = u32::from(timeinfo[1]);
    let d = u32::from(timeinfo[2]);

    let y = year - i32::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let m_adj = if m > 2 { m - 3 } else { m + 9 };
    let doy = ((153u32.wrapping_mul(m_adj).wrapping_add(2)) / 5)
        .wrapping_add(d)
        .wrapping_sub(1);
    let doe = yoe
        .wrapping_mul(365)
        .wrapping_add(yoe / 4)
        .wrapping_sub(yoe / 100)
        .wrapping_add(doy);
    let days = i64::from(era * 146_097 + (doe as i32) - 719_468);
    let secs = days * 86_400
        + i64::from(timeinfo[3]) * 3_600
        + i64::from(timeinfo[4]) * 60
        + i64::from(timeinfo[5]);
    Some(TimePoint::from_micros(secs * 1_000_000))
}

fn push_unique_warning(warnings: &mut Vec<String>, msg: &str) {
    if !warnings.iter().any(|w| w == msg) {
        warnings.push(msg.to_owned());
    }
}

type CalCache = BTreeMap<(u16, Vec<u32>), Arc<EnergyCalibration>>;

fn set_energy_cal(
    energy_cals: &mut CalCache,
    nchannel: u16,
    coeffs: &[f32],
    meas: &mut Measurement,
) {
    // A NaN coefficient (from a corrupt file) is not looked up or cached; it is invalid anyway.
    let cacheable = coeffs.iter().all(|c| !c.is_nan());
    let key = if cacheable {
        Some((nchannel, coeffs.iter().map(|&c| f32_key_bits(c)).collect()))
    } else {
        None
    };

    if let Some(ref k) = key
        && let Some(cached) = energy_cals.get(k)
    {
        meas.energy_calibration = Arc::clone(cached);
        return;
    }

    let mut energy_cal = EnergyCalibration::new();
    let coeffs_f64: Vec<f64> = coeffs.iter().map(|&c| f64::from(c)).collect();
    if let Err(e) = energy_cal.set_polynomial(usize::from(nchannel), &coeffs_f64, &[])
        && coeffs != [0.0_f32, 0.0_f32, 0.0_f32]
    {
        meas.parse_warnings
            .push(format!("Provided energy calibration invalid: {e}"));
    }

    let cal_arc = Arc::new(energy_cal);
    if let Some(k) = key {
        energy_cals.insert(k, Arc::clone(&cal_arc));
    }
    meas.energy_calibration = cal_arc;
}

fn try_set_energy_cal(
    energy_cals: &mut CalCache,
    nchannel: u16,
    coeffs: &[f32],
    meas: &mut Measurement,
) -> bool {
    if coeffs.len() < 2 || nchannel < 2 {
        return false;
    }
    for &c in coeffs {
        if !c.is_finite() || c.abs() > 1.0e5_f32 {
            return false;
        }
    }
    if coeffs[1] <= 0.0_f32 || coeffs[0].abs() > 1000.0_f32 {
        return false;
    }
    let n = f64::from(nchannel);
    let quad = if coeffs.len() > 2 {
        f64::from(coeffs[2]) * n * n
    } else {
        0.0
    };
    let upper_energy = f64::from(coeffs[0]) + f64::from(coeffs[1]) * n + quad;
    if !upper_energy.is_finite() || upper_energy <= 10.0 || upper_energy > 1.0e5 {
        return false;
    }

    let key = (nchannel, coeffs.iter().map(|&c| f32_key_bits(c)).collect());
    if let Some(cached) = energy_cals.get(&key) {
        if cached.cal_type() == EnergyCalType::InvalidEquationType {
            return false;
        }
        meas.energy_calibration = Arc::clone(cached);
        return true;
    }

    let mut energy_cal = EnergyCalibration::new();
    let coeffs_f64: Vec<f64> = coeffs.iter().map(|&c| f64::from(c)).collect();
    if energy_cal
        .set_polynomial(usize::from(nchannel), &coeffs_f64, &[])
        .is_err()
    {
        return false;
    }
    let cal_arc = Arc::new(energy_cal);
    energy_cals.insert(key, Arc::clone(&cal_arc));
    meas.energy_calibration = cal_arc;
    true
}

fn encode_bcd_timestamp(t: TimePoint, dst: &mut [u8]) {
    if is_special(t) || dst.len() < 6 {
        return;
    }
    let Some(dt) = t.to_naive_datetime() else {
        return;
    };
    let year = dt.year();
    if year > 2000 && year < 2254 {
        dst[0] = (year - 2000) as u8;
        dst[1] = dt.month() as u8;
        dst[2] = dt.day() as u8;
        dst[3] = dt.hour() as u8;
        dst[4] = dt.minute() as u8;
        dst[5] = dt.second() as u8;
        for b in dst.iter_mut().take(6) {
            *b = ((*b / 10) << 4) | (*b % 10);
        }
    }
}

impl SpecFile {
    /// Loads an Exploranium binary GR-130 or GR-135 (v1/v2) `.dat` file from disk.
    // Ported from: src/SpecFile_gr135.cpp:SpecFile::load_binary_exploranium_file
    pub fn load_binary_exploranium_file(&mut self, filename: &str) -> bool {
        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);
        let loaded = self.load_from_binary_exploranium(&mut reader);
        if loaded {
            self.filename = filename.to_owned();
        }
        loaded
    }

    /// Loads an Exploranium binary GR-130 or GR-135 (v1/v2) file from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_gr135.cpp:SpecFile::load_from_binary_exploranium
    pub fn load_from_binary_exploranium<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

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
            if !(513..=20 * 1024 * 1024).contains(&size) {
                return Err(());
            }

            let mut buffer = vec![0u8; size];
            input.read_exact(&mut buffer).map_err(|_| ())?;

            // Identify record start offsets before decoding, since record size is needed while decoding.
            let mut recordstarts: Vec<usize> = Vec::new();
            let scan_limit = size - 1 - 2 * 256;
            let mut i = 0usize;
            while i < scan_limit {
                let data = &buffer[i..];
                if data.len() >= 9 && &data[0..4] == b"ZZZZ" {
                    // Record type: A=Spectrum, S=Survey, C=CZT, D=Dose
                    let is135v2 = matches!(data[8], b'A' | b'S' | b'C');
                    let is135v1 = matches!(data[4], b'A' | b'S' | b'C');
                    let is130v0 = matches!(data[6], b'A' | b'S' | b'D');

                    let dt_spectrum = (is135v2 && data[8] == b'A')
                        || (is135v1 && data[4] == b'A')
                        || (is130v0 && data[6] == b'A');
                    let dt_czt = (is135v2 && data[8] == b'C') || (is135v1 && data[4] == b'C');

                    let record_size = recordstarts.last().map_or(0, |&last| i - last);
                    let num_channels = if is130v0 { 256 } else { 1024 };
                    let valid = (is135v2 || is135v1 || is130v0)
                        && (dt_spectrum || dt_czt)
                        && ((record_size > num_channels * 2) || recordstarts.is_empty());
                    if valid {
                        recordstarts.push(i);
                        i += 512;
                    }
                }

                let search_from = i + 1;
                if search_from + 4 > size {
                    break;
                }
                match buffer[search_from..].windows(4).position(|w| w == b"ZZZZ") {
                    Some(rel) => i = search_from + rel,
                    None => break,
                }
            }

            let mut energy_cals: CalCache = BTreeMap::new();
            const MAX_CAL_SEARCH_ATTEMPTS: usize = 100_000;
            let mut num_cal_search_attempts = 0usize;

            for (j, &rec_start) in recordstarts.iter().enumerate() {
                let data = &buffer[rec_start..];
                let record_size = if j == recordstarts.len() - 1 {
                    size - rec_start
                } else {
                    recordstarts[j + 1] - rec_start
                };

                // Min of 512 ensures all hardcoded header offsets are in-bounds (max used: data+79).
                if !(512..=5 * 1024).contains(&record_size) {
                    return Err(());
                }

                let is135v2 = matches!(data[8], b'A' | b'S' | b'C');
                let is135v1 = matches!(data[4], b'A' | b'S' | b'C');
                let is130v0 = matches!(data[6], b'A' | b'S' | b'D');

                let dt_czt = (is135v2 && data[8] == b'C') || (is135v1 && data[4] == b'C');

                let found1350 = data[4] == b'1' && data[5] == b'3' && data[6] == b'5';
                let found1024 = data[5] == 0x00 && data[6] == 0x04;

                if is135v2 && !found1350 {
                    self.parse_warnings.push(
                        "The header is missing the string \"135\" at offsets 5, 6, and 7"
                            .to_owned(),
                    );
                }
                if is135v1 && !found1024 {
                    self.parse_warnings.push(
                        "The header is missing the 16-bit integer \"1024\" at offsets 6 and 7'"
                            .to_owned(),
                    );
                }

                let mut meas = Measurement::new();

                // Date/time extraction (BCD)
                let date_offset = if is130v0 {
                    7
                } else if is135v1 {
                    if record_size == 2099 {
                        7
                    } else if record_size == 2124 || record_size == 2127 {
                        13
                    } else {
                        7
                    }
                } else {
                    13
                };

                if let Some(tp) = bcd_date_to_time_point(&data[date_offset..]) {
                    meas.start_time = tp;
                }

                if is_special(meas.start_time) {
                    for off in 0..75usize {
                        if let Some(tp) = bcd_date_to_time_point(&data[4 + off..]) {
                            meas.start_time = tp;
                            break;
                        }
                    }
                }

                // Neutron info
                meas.contained_neutron = is135v2;
                if is135v2 {
                    let neutsum = read_le_u16(data, 36).ok_or(())?;
                    meas.neutron_counts_sum = f64::from(neutsum);
                    meas.neutron_counts = vec![f64::from(neutsum)];
                }

                // Serial number and version
                let serialnum = if is135v2 {
                    read_le_u16(data, 40).ok_or(())?
                } else if is130v0 {
                    read_le_u16(data, 27).ok_or(())?
                } else if is135v1 {
                    read_le_u16(data, 28).ok_or(())?
                } else {
                    0
                };

                if serialnum != 0 {
                    self.instrument_id = format!("{serialnum}");
                }

                let calpos = if is130v0 || (is135v1 && record_size == 2099) {
                    31usize
                } else if is135v2 || (is135v1 && record_size == 2124) {
                    44usize
                } else {
                    0usize
                };

                let datapos: usize;
                let mut nchannels: u16;

                if is130v0 {
                    nchannels = 256;
                    let real_time = read_le_u16(data, 14).ok_or(())?;
                    let live_time_thousandths = read_le_u32(data, 47).ok_or(())?;
                    datapos = 47;

                    let lt = f64::from(live_time_thousandths) / 1000.0;
                    let rt = f64::from(real_time);
                    meas.real_time = rt.max(lt);
                    meas.live_time = rt.min(lt);
                    meas.contained_neutron = false;
                } else if is135v1 {
                    nchannels = read_le_u16(data, 5).ok_or(())?;
                    let live_time_thousandths = if record_size == 2099 {
                        datapos = 50;
                        read_le_u32(data, 50).ok_or(())?
                    } else {
                        datapos = 75;
                        read_le_u32(data, 75).ok_or(())?
                    };
                    meas.contained_neutron = false;
                    let t = f64::from(live_time_thousandths) / 1000.0;
                    meas.live_time = t;
                    meas.real_time = t;
                } else {
                    // is135v2
                    nchannels = read_le_u16(data, 19).ok_or(())?;
                    let real_time_thousandths = read_le_u32(data, 21).ok_or(())?;
                    let nneutrons = read_le_u16(data, 36).ok_or(())?;
                    let live_time_thousandths = read_le_u32(data, 75).ok_or(())?;
                    datapos = 75;

                    let lt = f64::from(live_time_thousandths) / 1000.0;
                    let rt = f64::from(real_time_thousandths) / 1000.0;
                    meas.real_time = rt.max(lt);
                    meas.live_time = rt.min(lt);

                    meas.contained_neutron = true;
                    meas.neutron_counts_sum = f64::from(nneutrons);
                    meas.neutron_counts = vec![f64::from(nneutrons)];
                }

                const MONTH: f64 = 30.0 * 24.0 * 60.0 * 60.0;
                if !(0.1_f64..=MONTH).contains(&meas.live_time) {
                    meas.live_time = 0.0;
                }
                if !(0.1_f64..=MONTH).contains(&meas.real_time) {
                    meas.real_time = 0.0;
                }

                if is130v0 {
                    meas.detector_description = "GR-130".to_owned();
                } else if is135v1 {
                    meas.detector_description = "GR-135 v1".to_owned();
                } else if is135v2 {
                    meas.detector_description = "GR-135 v2".to_owned();
                }
                if dt_czt {
                    meas.detector_description.push_str(", CZT");
                }

                meas.title = format!(
                    "{}, RecordSize: {} bytes",
                    meas.detector_description, record_size as i32
                );
                meas.detector_number = i32::from(dt_czt);
                meas.sample_number = (j + 1) as i32;

                let expected_num_channels: u16 = if is130v0 { 256 } else { 1024 };
                if expected_num_channels != nchannels {
                    if nchannels != 256 {
                        nchannels = expected_num_channels;
                    }
                    push_unique_warning(
                        &mut self.parse_warnings,
                        "The expected and read number of channels didnt agree",
                    );
                }

                let mut calcoeffs = [0.0_f32; 3];
                if calpos != 0 {
                    calcoeffs[0] = read_le_f32(data, calpos).ok_or(())?;
                    calcoeffs[1] = read_le_f32(data, calpos + 4).ok_or(())?;
                    calcoeffs[2] = read_le_f32(data, calpos + 8).ok_or(())?;
                }
                set_energy_cal(&mut energy_cals, nchannels, &calcoeffs, &mut meas);

                let nch = usize::from(nchannels);
                let mut channel_data = vec![0.0_f64; nch];
                if nch >= 3 {
                    for (ch, dst) in channel_data.iter_mut().enumerate().take(nch - 1).skip(2) {
                        let chanpos = rec_start + datapos + 2 * ch;
                        let counts = if chanpos + 2 < size {
                            read_le_u16(&buffer, chanpos).unwrap_or(0)
                        } else {
                            0
                        };
                        let val = f64::from(counts);
                        *dst = val;
                        meas.gamma_count_sum += val;
                    }
                }
                meas.gamma_counts = Some(Arc::new(channel_data));

                // Search for irregular calibration in GR-135 v1 records if standard offset failed.
                if is135v1
                    && meas.energy_calibration.cal_type() != EnergyCalType::Polynomial
                    && record_size > 1024 * 2
                    && record_size < 5 * 1024
                    && num_cal_search_attempts < MAX_CAL_SEARCH_ATTEMPTS
                {
                    let max_off = record_size - 1024 * 2;
                    let mut off = 0usize;
                    while off + 12 <= max_off && num_cal_search_attempts < MAX_CAL_SEARCH_ATTEMPTS {
                        num_cal_search_attempts += 1;
                        if let (Some(c0), Some(c1), Some(c2)) = (
                            read_le_f32(data, 1 + off),
                            read_le_f32(data, 5 + off),
                            read_le_f32(data, 9 + off),
                        ) && try_set_energy_cal(
                            &mut energy_cals,
                            nchannels,
                            &[c0, c1, c2],
                            &mut meas,
                        ) && meas.energy_calibration.cal_type()
                            != EnergyCalType::InvalidEquationType
                        {
                            push_unique_warning(
                                &mut self.parse_warnings,
                                "Irregular GR energy calibration apparently found.",
                            );
                            break;
                        }
                        off += 1;
                    }
                }

                // Fallback to model-specific default energy calibration if no valid polynomial cal found.
                if meas.energy_calibration.cal_type() != EnergyCalType::Polynomial {
                    let mut using_guessed_val = false;
                    let mut default_coefs = [0.0_f32; 3];

                    if is135v1 || is135v2 {
                        if dt_czt {
                            default_coefs[1] = (122.06_f32 - 14.4_f32) / (126.0_f32 - 10.0_f32);
                            default_coefs[0] = 14.4_f32 - default_coefs[1] * 10.0_f32;
                            default_coefs[2] = 0.0_f32;
                            using_guessed_val = true;
                            push_unique_warning(
                                &mut self.parse_warnings,
                                "Default GR135 energy calibration for CZT has been assumed.",
                            );
                        } else {
                            default_coefs[0] = 0.11533801_f32;
                            default_coefs[1] = 2.8760445_f32;
                            default_coefs[2] = 0.0006023737_f32;
                            using_guessed_val = true;
                            push_unique_warning(
                                &mut self.parse_warnings,
                                "Default GR135 energy calibration for NaI has been assumed.",
                            );
                        }
                    } else if is130v0 {
                        let nbin = f32::from(nchannels);
                        default_coefs[0] = -21.84_f32;
                        default_coefs[1] = 3111.04_f32 / (nbin + 1.0_f32);
                        default_coefs[2] = 432.84_f32 / (nbin + 1.0_f32) / (nbin + 1.0_f32);
                        using_guessed_val = true;
                        push_unique_warning(
                            &mut self.parse_warnings,
                            "Default GR130 energy calibration for NaI has been assumed.",
                        );
                    }

                    if using_guessed_val {
                        set_energy_cal(&mut energy_cals, nchannels, &default_coefs, &mut meas);
                    }
                }

                if j == 0 {
                    self.manufacturer = "Exploranium".to_owned();
                    self.instrument_model = if is130v0 { "GR130" } else { "GR135" }.to_owned();
                    self.instrument_type = "Radionuclide Identifier".to_owned();
                    if !is130v0 {
                        self.detector_type = DetectorType::Exploranium;
                    }
                }

                self.measurements.push(Arc::new(meas));
            }

            if self.measurements.is_empty() {
                return Err(());
            }

            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .map_err(|_| ())?;

            if self.measurements.is_empty() {
                return Err(());
            }

            Ok(())
        })();

        if result.is_err() {
            let _ = input.seek(SeekFrom::Start(orig_pos));
            self.reset();
            return false;
        }

        true
    }

    /// Writes spectra in Exploranium binary GR-130 v0 format (560-byte records, 256 channels).
    // Ported from: src/SpecFile_gr135.cpp:SpecFile::write_binary_exploranium_gr130v0
    pub fn write_binary_exploranium_gr130v0<W: Write>(&self, output: &mut W) -> bool {
        let mut nwrote = 0usize;

        for origmeas in &self.measurements {
            if origmeas.gamma_counts.as_ref().is_none_or(|gc| gc.len() < 5) {
                continue;
            }

            let mut meas = (**origmeas).clone();
            const NOUTCHANNEL: usize = 256;
            let ninputchannel = meas.num_gamma_channels();

            if ninputchannel > NOUTCHANNEL {
                let min_e = meas.gamma_energy_min();
                let delta_e = meas.gamma_energy_max() - min_e;

                let mut newcal = EnergyCalibration::new();
                let rebinned = newcal
                    .set_polynomial(NOUTCHANNEL, &[min_e, delta_e / (NOUTCHANNEL as f64)], &[])
                    .and_then(|()| meas.rebin(Arc::new(newcal)));
                if rebinned.is_err()
                    && meas
                        .combine_gamma_channels(ninputchannel / NOUTCHANNEL)
                        .is_err()
                {
                    return false;
                }
            }

            let mut buffer = [0u8; 560];
            buffer[0..4].copy_from_slice(b"ZZZZ");
            buffer[4..6].copy_from_slice(&560u16.to_le_bytes());
            buffer[6] = b'A';

            encode_bcd_timestamp(meas.start_time, &mut buffer[7..13]);

            let real_time_f = max_zero_f64(meas.real_time)
                .round()
                .min(f64::from(u16::MAX));
            let real_time = real_time_f as u16;
            buffer[14..16].copy_from_slice(&real_time.to_le_bytes());
            buffer[16] = u8::from(meas.gamma_energy_max() > 2000.0);
            buffer[17] = 0;
            buffer[22] = b'R';

            let serialint = parse_istream_u16(&self.instrument_id);
            buffer[27..29].copy_from_slice(&serialint.to_le_bytes());

            let softwareversion: u16 = 301;
            buffer[29..31].copy_from_slice(&softwareversion.to_le_bytes());
            buffer[31] = b'C';

            let lt_f = max_zero_f64((1000.0 * meas.live_time()).round());
            let ltime = if lt_f > f64::from(u32::MAX) {
                u32::MAX
            } else {
                lt_f as u32
            };
            buffer[47..51].copy_from_slice(&ltime.to_le_bytes());

            let Some(gammacounts) = meas.gamma_counts.as_ref() else {
                return false;
            };
            let mut channelcounts = Vec::with_capacity(gammacounts.len());
            for &c in gammacounts.iter() {
                let counts = max_zero_f64(c).round();
                let val = if counts > f64::from(u16::MAX) {
                    u16::MAX
                } else {
                    counts as u16
                };
                channelcounts.push(val);
            }

            // Copy channels 2..(min(len - 1, 255)) into buffer[51..557] (max 253 channels = 506 bytes).
            let ncopy = if gammacounts.len() <= 256 {
                gammacounts.len().saturating_sub(3)
            } else {
                253
            };
            for (k, &cnt) in channelcounts.iter().skip(2).take(ncopy).enumerate() {
                let off = 51 + 2 * k;
                buffer[off..off + 2].copy_from_slice(&cnt.to_le_bytes());
            }

            // Bytes 557..559: cosmic channel (0); byte 559: CHSUM (0).
            if output.write_all(&buffer).is_err() {
                return false;
            }
            nwrote += 1;
        }

        nwrote > 0
    }

    /// Writes spectra in Exploranium binary GR-135 v2 format (2124-byte records, 1024 channels).
    // Ported from: src/SpecFile_gr135.cpp:SpecFile::write_binary_exploranium_gr135v2
    pub fn write_binary_exploranium_gr135v2<W: Write>(&self, output: &mut W) -> bool {
        let mut nwrote = 0usize;

        for origmeas in &self.measurements {
            if origmeas.gamma_counts.as_ref().is_none_or(|gc| gc.len() < 5) {
                continue;
            }

            let mut meas = (**origmeas).clone();
            const NOUTCHANNEL: u16 = 1024;
            let nout_usize = usize::from(NOUTCHANNEL);
            let ninputchannel = meas.num_gamma_channels();

            if ninputchannel > nout_usize {
                let min_e = meas.gamma_energy_min();
                let max_e = meas.gamma_energy_max();
                let delta_e = max_e - min_e;
                if max_e <= min_e && !ninputchannel.is_multiple_of(nout_usize) {
                    if meas
                        .combine_gamma_channels(ninputchannel / nout_usize)
                        .is_err()
                    {
                        return false;
                    }
                } else if max_e <= min_e {
                    if meas.truncate_gamma_channels(0, nout_usize, true).is_err() {
                        return false;
                    }
                } else {
                    let mut newcal = EnergyCalibration::new();
                    if newcal
                        .set_polynomial(nout_usize, &[min_e, delta_e / (nout_usize as f64)], &[])
                        .is_err()
                    {
                        return false;
                    }
                    if meas.rebin(Arc::new(newcal)).is_err() {
                        return false;
                    }
                }
            }

            let buffer_size = 76 + 2 * nout_usize;
            let mut buffer = vec![0u8; buffer_size];
            buffer[0..4].copy_from_slice(b"ZZZZ");
            buffer[4..8].copy_from_slice(b"1350");

            let is_czt = icontains(&meas.detector_name, "CZT");
            buffer[8] = if is_czt { b'C' } else { b'A' };

            let samplnum = meas.sample_number as u32;
            buffer[9..13].copy_from_slice(&samplnum.to_le_bytes());

            encode_bcd_timestamp(meas.start_time, &mut buffer[13..19]);

            buffer[19..21].copy_from_slice(&NOUTCHANNEL.to_le_bytes());

            let rt_f = (1000.0_f64 * max_zero_f64(meas.real_time))
                .round()
                .min(f64::from(u32::MAX));
            let real_time_thousandths = rt_f as u32;
            buffer[21..25].copy_from_slice(&real_time_thousandths.to_le_bytes());

            let neutcount =
                max_zero_f64(meas.neutron_counts_sum().round()).min(f64::from(u16::MAX));
            let nneutron = neutcount as u16;
            buffer[36..38].copy_from_slice(&nneutron.to_le_bytes());

            let serialint = parse_istream_u16(&self.instrument_id);
            buffer[40..42].copy_from_slice(&serialint.to_le_bytes());

            let softwareversion: u16 = 201;
            buffer[42..44].copy_from_slice(&softwareversion.to_le_bytes());

            let calcoeffs = match meas.energy_calibration.cal_type() {
                EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                    meas.energy_calibration.coefficients().to_vec()
                }
                EnergyCalType::FullRangeFraction => fullrangefraction_coef_to_polynomial(
                    meas.energy_calibration.coefficients(),
                    meas.num_gamma_channels(),
                ),
                EnergyCalType::LowerChannelEdge | EnergyCalType::InvalidEquationType => Vec::new(),
            };
            for (k, &coef) in calcoeffs.iter().take(3).enumerate() {
                let off = 44 + 4 * k;
                buffer[off..off + 4].copy_from_slice(&(coef as f32).to_le_bytes());
            }

            let mut live_time_thousandths = 0u32;
            if meas.live_time.is_finite() && meas.live_time >= 0.0 {
                let lt = max_zero_f64((1000.0 * meas.live_time).round())
                    .min(f64::from(u32::MAX));
                live_time_thousandths = lt as u32;
            }
            buffer[75..79].copy_from_slice(&live_time_thousandths.to_le_bytes());

            let Some(counts) = meas.gamma_counts.as_ref() else {
                return false;
            };
            let mut channelcounts = Vec::with_capacity(counts.len());
            for &cnt in counts.iter() {
                let c = max_zero_f64(cnt.round()).min(f64::from(u16::MAX));
                channelcounts.push(c as u16);
            }

            if channelcounts.len() > 2 {
                let ncopy = counts.len().min(nout_usize) - 2;
                for (k, &cnt) in channelcounts.iter().skip(2).take(ncopy).enumerate() {
                    let off = 79 + 2 * k;
                    buffer[off..off + 2].copy_from_slice(&cnt.to_le_bytes());
                }
            }

            if output.write_all(&buffer).is_err() {
                return false;
            }
            nwrote += 1;
        }

        nwrote > 0
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Seek, SeekFrom};
    use std::sync::Arc;

    use crate::date_time::{TimePoint, to_extended_iso_string};
    use crate::energy_calibration::{EnergyCalType, EnergyCalibration};
    use crate::spec_file::SpecFile;
    use crate::spec_file::enums::DetectorType;
    use crate::spec_file::measurement::Measurement;

    #[test]
    fn gr135v2_roundtrip() -> crate::Result<()> {
        let mut sf = SpecFile::new();
        sf.set_instrument_id("4321");

        let mut meas = Measurement::new();
        let mut counts = vec![0.0_f64; 1024];
        for (i, c) in counts.iter_mut().enumerate().take(1023).skip(2) {
            *c = ((i * 7) % 500) as f64;
        }
        meas.set_gamma_counts(Some(Arc::new(counts)), 95.5, 100.25);
        meas.set_neutron_counts(vec![42.0], 100.25);
        let mut cal = EnergyCalibration::new();
        cal.set_polynomial(1024, &[-1.5, 2.9, 0.0005], &[])?;
        meas.set_energy_calibration(Arc::new(cal))?;
        if let Some(tp) = TimePoint::from_ymd_hms_micro(2022, 8, 19, 14, 35, 22, 0) {
            meas.set_start_time(tp);
        }
        sf.add_measurement(meas, true)?;

        let mut buf = Vec::new();
        assert!(sf.write_binary_exploranium_gr135v2(&mut buf));
        assert_eq!(buf.len(), 2124);

        let mut loaded = SpecFile::new();
        let mut cur = Cursor::new(buf.as_slice());
        assert!(loaded.load_from_binary_exploranium(&mut cur));
        assert_eq!(loaded.num_measurements(), 1);
        assert_eq!(loaded.manufacturer(), "Exploranium");
        assert_eq!(loaded.instrument_model(), "GR135");
        assert_eq!(loaded.instrument_id(), "4321");
        assert_eq!(loaded.detector_type(), DetectorType::Exploranium);

        let m = loaded.measurement_at_index(0)?;
        assert!((m.live_time() - 95.5).abs() < 0.01);
        assert!((m.real_time() - 100.25).abs() < 0.01);
        assert!(m.contained_neutron());
        assert_eq!(m.neutron_counts_sum(), 42.0);
        assert_eq!(
            to_extended_iso_string(m.start_time()),
            "2022-08-19T14:35:22"
        );
        assert_eq!(m.energy_calibration_model(), EnergyCalType::Polynomial);
        assert_eq!(m.calibration_coeffs().len(), 3);
        assert!((m.calibration_coeffs()[0] - (-1.5)).abs() < 1e-5);
        assert!((m.calibration_coeffs()[1] - 2.9).abs() < 1e-5);
        assert!((m.calibration_coeffs()[2] - 0.0005).abs() < 1e-6);
        assert_eq!(m.num_gamma_channels(), 1024);
        Ok(())
    }

    #[test]
    fn gr130v0_roundtrip_and_failure_rewind() -> crate::Result<()> {
        let mut sf = SpecFile::new();
        sf.set_instrument_id("987");

        let mut meas = Measurement::new();
        let mut counts = vec![0.0_f64; 256];
        for (i, c) in counts.iter_mut().enumerate().take(255).skip(2) {
            *c = (i as f64) * 2.0;
        }
        meas.set_gamma_counts(Some(Arc::new(counts)), 50.0, 60.0);
        if let Some(tp) = TimePoint::from_ymd_hms_micro(2019, 5, 11, 9, 8, 7, 0) {
            meas.set_start_time(tp);
        }
        sf.add_measurement(meas, true)?;

        let mut buf = Vec::new();
        assert!(sf.write_binary_exploranium_gr130v0(&mut buf));
        assert_eq!(buf.len(), 560);

        let mut loaded = SpecFile::new();
        let mut cur = Cursor::new(buf.as_slice());
        assert!(loaded.load_from_binary_exploranium(&mut cur));
        assert_eq!(loaded.instrument_model(), "GR130");
        assert_eq!(loaded.instrument_id(), "987");
        let m = loaded.measurement_at_index(0)?;
        assert_eq!(m.num_gamma_channels(), 256);
        assert!((m.live_time() - 50.0).abs() < 0.01);
        assert!((m.real_time() - 60.0).abs() < 0.01);
        assert_eq!(
            to_extended_iso_string(m.start_time()),
            "2019-05-11T09:08:07"
        );

        // Failure resets and seeks back to original position
        let junk = [0u8; 600];
        let mut cur2 = Cursor::new(junk.as_slice());
        assert!(cur2.seek(SeekFrom::Start(17)).is_ok());
        assert!(!loaded.load_from_binary_exploranium(&mut cur2));
        assert_eq!(cur2.stream_position().ok(), Some(17));
        assert_eq!(loaded.num_measurements(), 0);
        Ok(())
    }

    #[test]
    fn gr135v2_and_gr130v0_multi_record_rebin() -> crate::Result<()> {
        let mut sf = SpecFile::new();
        for sample in 1..=2 {
            let mut meas = Measurement::new();
            let counts = vec![5.0_f64; 2048];
            meas.set_gamma_counts(Some(Arc::new(counts)), 10.0, 11.0);
            let mut cal = EnergyCalibration::new();
            cal.set_polynomial(2048, &[0.0, 1.5], &[])?;
            meas.set_energy_calibration(Arc::new(cal))?;
            meas.set_sample_number(sample);
            sf.add_measurement(meas, true)?;
        }

        let mut buf130 = Vec::new();
        assert!(sf.write_binary_exploranium_gr130v0(&mut buf130));
        assert_eq!(buf130.len(), 2 * 560);
        let mut loaded130 = SpecFile::new();
        let mut cur130 = Cursor::new(buf130.as_slice());
        assert!(loaded130.load_from_binary_exploranium(&mut cur130));
        assert_eq!(loaded130.num_measurements(), 2);

        let mut buf135 = Vec::new();
        assert!(sf.write_binary_exploranium_gr135v2(&mut buf135));
        assert_eq!(buf135.len(), 2 * 2124);
        let mut loaded135 = SpecFile::new();
        let mut cur135 = Cursor::new(buf135.as_slice());
        assert!(loaded135.load_from_binary_exploranium(&mut cur135));
        assert_eq!(loaded135.num_measurements(), 2);
        Ok(())
    }
}
