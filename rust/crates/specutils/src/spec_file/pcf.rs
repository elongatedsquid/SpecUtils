// Ported from: src/SpecFile_pcf.cpp

//! GADRAS PCF binary spectrum format reader and writer.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use crate::date_time::{
    DateParseEndianType, is_special, time_from_string, to_common_string, to_vax_string,
};
use crate::energy_calibration::{
    EnergyCalType, EnergyCalibration, SM_MAX_CHANNELS, fit_poly_energy_cal_from_points,
    polynomial_coef_to_fullrangefraction,
};
use crate::location::{GeographicPoint, LocationState, RelativeLocation, StateType};
use crate::parse_utils::{
    detector_name_from_remark, distance_from_pcf_title, dx_from_remark, dy_from_remark,
    dz_from_remark, sample_num_from_remark, speed_from_remark, valid_latitude, valid_longitude,
};
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{OccupancyStatus, SourceType, cleanup_flags};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    icontains, iequals_ascii, ireplace_all, istarts_with, parse_double, parse_int, split, trim,
};
use crate::{Result, SpecUtilsError};

const N_DEV_BYTES: usize = 4 * 8 * 8 * 20 * 2 * 2; // 20,480 bytes
const N_DEV_INTS: usize = N_DEV_BYTES / 2; // 10,240 i16 values
const N_DEV_FLOATS: usize = N_DEV_BYTES / 4; // 5,120 f32 values

type DevPairTable = [[[Vec<(f32, f32)>; 8]; 8]; 4];
type CalCacheKey = (usize, Vec<u32>, Vec<(u32, u32)>);

/// Canonicalizes `f32` bit pattern so `-0.0` and `+0.0` produce identical keys.
#[inline]
fn canonical_f32_bits(val: f32) -> u32 {
    if val == 0.0 {
        0.0_f32.to_bits()
    } else {
        val.to_bits()
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn find_bytes_icase(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

/// Extracts a PCF-encoded remark value (e.g. `"ItemDescription: ..."` -> `"..."`).
fn find_pcf_remark(start: &str, remarks: &[String]) -> String {
    let start_len = start.len();
    for remark in remarks {
        if istarts_with(remark, start) {
            let val = &remark[start_len..];
            if let Some(pos) =
                val.find(|c: char| !matches!(c, ' ' | ':' | '\t' | '\n' | '\r' | '='))
            {
                return val[pos..].to_owned();
            }
            return val.to_owned();
        }
    }
    String::new()
}

/// Extracts a fixed-width NUL-terminated/space-padded ASCII/UTF-8 header field.
fn parse_pcf_field(header: &[u8], offset: usize, len: usize) -> Result<String> {
    if offset.saturating_add(len) > header.len() {
        return Err(SpecUtilsError::SpecFile(
            "Logic error in parse_pcf_field".to_owned(),
        ));
    }
    let slice = &header[offset..offset + len];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    let mut field = String::from_utf8_lossy(&slice[..end]).into_owned();
    trim(&mut field);
    Ok(field)
}

/// Maps a PCF detector name (`"Aa1"`..`"Hd8"` or `"A1"`..`"H8"`) to its deviation-pair
/// `(index, col, panel, mca)` indices, or `None` if non-conforming.
fn pcf_det_name_to_dev_pair_index(name: &str) -> Option<(usize, usize, usize, usize)> {
    let bytes = name.as_bytes();
    if bytes.len() < 2 || bytes.len() > 3 {
        return None;
    }
    let mca_byte = bytes[bytes.len() - 1];
    if !(b'1'..=b'8').contains(&mca_byte) {
        return None;
    }

    let col_char = if bytes.len() == 3 {
        bytes[1].to_ascii_lowercase()
    } else {
        b'a'
    };
    let panel_char = bytes[0].to_ascii_lowercase();

    if !(b'a'..=b'd').contains(&col_char) || !(b'a'..=b'h').contains(&panel_char) {
        return None;
    }

    let col = usize::from(col_char - b'a');
    let panel = usize::from(panel_char - b'a');
    let mca = usize::from(mca_byte - b'1');
    let index = col * (8 * 8 * 2 * 20) + panel * (8 * 2 * 20) + mca * (2 * 20);
    Some((index, col, panel, mca))
}

/// Converts a rounded deviation pair value to `i16` for compressed PCF storage.
fn pcf_compressed_dev_pair_value(rounded_value: f32) -> i16 {
    if rounded_value.is_nan() || rounded_value.is_infinite() {
        return 0;
    }
    if rounded_value >= f32::from(i16::MAX) {
        return i16::MAX;
    }
    if rounded_value <= f32::from(i16::MIN) {
        return i16::MIN;
    }
    rounded_value as i16
}

/// Appends `bytes` to `buf` and resizes `buf` to exact `target_len`, padding with `pad` or
/// truncating if longer.
fn append_fixed_bytes(buf: &mut Vec<u8>, bytes: &[u8], target_len: usize, pad: u8) {
    buf.extend_from_slice(bytes);
    buf.resize(target_len, pad);
}

/// Formats `value` using fixed precision `decimals`, stripping trailing zeros and decimal point.
fn format_trimmed_fixed(value: f64, decimals: usize) -> String {
    if value == 0.0 || value.is_nan() {
        return "0".to_owned();
    }
    let mut answer = format!("{value:.decimals$}");
    if let Some(dec_pos) = answer.find('.')
        && dec_pos != 0
        && !answer.contains('E')
    {
        while answer.len() > dec_pos && (answer.ends_with('0') || answer.ends_with('.')) {
            answer.pop();
        }
    }
    answer
}

/// Formats `value` matching C `snprintf("%.4G", value)` followed by trailing-zero trimming.
fn format_trimmed_g4(value: f64) -> String {
    if value == 0.0 || value.is_nan() {
        return "0".to_owned();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-INF".to_owned()
        } else {
            "INF".to_owned()
        };
    }

    // Format with 3 fractional digits in scientific notation (4 sig figs) to get rounded exponent.
    let sci = format!("{value:.3E}");
    let Some(epos) = sci.find('E') else {
        return sci;
    };
    let mant = &sci[..epos];
    let exp_str = &sci[epos + 1..];
    let exp: i32 = exp_str.parse().unwrap_or(0);

    if (-4..4).contains(&exp) {
        let decimals = (3 - exp).max(0) as usize;
        format_trimmed_fixed(value, decimals)
    } else {
        let mut mant_trimmed = mant.to_owned();
        if let Some(dec_pos) = mant_trimmed.find('.') {
            while mant_trimmed.len() > dec_pos
                && (mant_trimmed.ends_with('0') || mant_trimmed.ends_with('.'))
            {
                mant_trimmed.pop();
            }
        }
        let (sign, digits) = if let Some(rest) = exp_str.strip_prefix('-') {
            ('-', rest)
        } else if let Some(rest) = exp_str.strip_prefix('+') {
            ('+', rest)
        } else {
            ('+', exp_str)
        };
        if digits.len() < 2 {
            format!("{mant_trimmed}E{sign}0{digits}")
        } else {
            format!("{mant_trimmed}E{sign}{digits}")
        }
    }
}

fn write_dev_pair_slot(
    dev_pair_data: &mut [u8],
    index: usize,
    pairs: &[(f32, f32)],
    compressed: bool,
) {
    let valsize = if compressed { 2 } else { 4 };
    for (i, &(e, o)) in pairs.iter().enumerate().take(20) {
        let bytepos = (index + 2 * i) * valsize;
        if compressed {
            let energy = pcf_compressed_dev_pair_value(e.round());
            let offset = pcf_compressed_dev_pair_value(o.round());
            dev_pair_data[bytepos..bytepos + 2].copy_from_slice(&energy.to_le_bytes());
            dev_pair_data[bytepos + 2..bytepos + 4].copy_from_slice(&offset.to_le_bytes());
        } else {
            dev_pair_data[bytepos..bytepos + 4].copy_from_slice(&e.to_le_bytes());
            dev_pair_data[bytepos + 4..bytepos + 8].copy_from_slice(&o.to_le_bytes());
        }
    }
}

fn read_le_f32_from_slice(slice: &[u8]) -> f32 {
    f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
}

fn read_le_i16_from_slice(slice: &[u8]) -> i16 {
    i16::from_le_bytes([slice[0], slice[1]])
}

fn read_le_i32_from_slice(slice: &[u8]) -> i32 {
    i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
}

impl SpecFile {
    /// Returns `(nchannel_file, lower_channel_energies)` for writing a PCF file.
    ///
    /// `nchannel_file` is the maximum channel count needed across all records, rounded up to a
    /// multiple of 64 (so every spectrum record is a multiple of 256 bytes).
    /// `lower_channel_energies` is `Some(...)` only when all calibrated spectra share a compatible
    /// [`EnergyCalType::LowerChannelEdge`] calibration.
    // Ported from: src/SpecFile_pcf.cpp:SpecFile::pcf_file_channel_info
    pub fn pcf_file_channel_info(&self) -> (usize, Option<Arc<Vec<f64>>>) {
        let mut nchannel: usize = 0;
        let mut lower_channel_energies: Option<Arc<Vec<f64>>> = None;

        let mut use_lower_channel = true;
        let mut lower_e_bin: Option<Arc<Vec<f64>>> = None;
        let mut nchannel_uncal: usize = 0;

        for meas in &self.measurements {
            let nmeaschann = meas.num_gamma_channels();
            let cal = &meas.energy_calibration;
            if cal.cal_type() == EnergyCalType::InvalidEquationType || nmeaschann <= 7 {
                nchannel_uncal = nchannel_uncal.max(nmeaschann);
                continue;
            }

            let Some(these_energies) = cal.channel_energies() else {
                nchannel_uncal = nchannel_uncal.max(nmeaschann);
                continue;
            };

            nchannel = nchannel.max(nmeaschann);

            if meas.energy_calibration_model() != EnergyCalType::LowerChannelEdge {
                use_lower_channel = false;
                continue;
            }

            if use_lower_channel {
                match &lower_e_bin {
                    Some(prev) if !Arc::ptr_eq(prev, these_energies) => {
                        if prev.len() != these_energies.len() {
                            use_lower_channel = false;
                            lower_e_bin = None;
                            continue;
                        }
                        for (&lhs, &rhs) in prev.iter().zip(these_energies.iter()) {
                            if (lhs - rhs).abs() > f64::EPSILON.max(0.001_f64 * lhs) {
                                use_lower_channel = false;
                                lower_e_bin = None;
                                break;
                            }
                        }
                    }
                    None => {
                        lower_e_bin = Some(Arc::clone(these_energies));
                    }
                    Some(_) => {}
                }
            }
        }

        if nchannel <= 7 {
            return (0, None);
        }

        if use_lower_channel
            && let Some(bin_ref) = lower_e_bin
            && bin_ref.len() > 7
        {
            nchannel += 1; // GADRAS needs N+1 channels for the lower energy channels record
            if bin_ref.len() == nchannel {
                lower_channel_energies = Some(bin_ref);
            } else {
                let mut binning = vec![0.0_f64; nchannel];
                if bin_ref.len() >= nchannel {
                    binning.copy_from_slice(&bin_ref[..nchannel]);
                } else {
                    let orig_len = bin_ref.len();
                    binning[..orig_len].copy_from_slice(&bin_ref);
                    let last_bin_energy = bin_ref[orig_len - 1];
                    let last_bin_width = bin_ref[orig_len - 1] - bin_ref[orig_len - 2];
                    for (i, slot) in binning.iter_mut().enumerate().skip(orig_len) {
                        *slot = last_bin_energy + ((1 + i - orig_len) as f64) * last_bin_width;
                    }
                }
                lower_channel_energies = Some(Arc::new(binning));
            }
        }

        nchannel = nchannel.max(nchannel_uncal);

        if !nchannel.is_multiple_of(64) {
            nchannel += 64 - (nchannel % 64);
        }

        (nchannel, lower_channel_energies)
    }

    /// Writes the leading `"Energy"` record containing lower channel energies to a PCF stream.
    /// Returns the number of bytes written (`0` if skipped, otherwise `256 + 4 * nchannel_file`).
    // Ported from: src/SpecFile_pcf.cpp:SpecFile::write_lower_channel_energies_to_pcf
    pub fn write_lower_channel_energies_to_pcf<W: Write>(
        &self,
        ostr: &mut W,
        lower_channel_energies: Option<&[f64]>,
        nchannel_file: usize,
    ) -> std::io::Result<usize> {
        let Some(energies) = lower_channel_energies else {
            return Ok(0);
        };
        if nchannel_file < 7 || energies.len() < 7 {
            return Ok(0);
        }

        let mut header = Vec::with_capacity(256);
        append_fixed_bytes(&mut header, b"Energy", 180, b' ');

        let mut datestr = String::new();
        for m in &self.measurements {
            if !is_special(m.start_time()) {
                datestr = to_common_string(m.start_time(), true);
                break;
            }
        }
        if datestr.is_empty() {
            datestr = "01-Jan-1900 00:00:00.00".to_owned();
        }
        append_fixed_bytes(&mut header, datestr.as_bytes(), 180 + 23, b' ');
        header.push(b' '); // tag char (byte 203 -> total 204)

        let dummy_lt_rt = 1.0_f32;
        header.extend_from_slice(&dummy_lt_rt.to_le_bytes()); // live_time
        header.extend_from_slice(&dummy_lt_rt.to_le_bytes()); // real_time
        header.extend_from_slice(&[0u8; 12]); // halflife, molecular_weight, spectrum_multiplier

        let offset = energies[0] as f32;
        let gain = (energies[energies.len() - 1] - energies[0]) as f32;
        header.extend_from_slice(&offset.to_le_bytes());
        header.extend_from_slice(&gain.to_le_bytes());
        header.extend_from_slice(&[0u8; 20]); // quadratic, cubic, low_energy, unused, neutron

        let num_channel = energies.len() as i32;
        header.extend_from_slice(&num_channel.to_le_bytes());
        ostr.write_all(&header)?;

        for &e in energies {
            ostr.write_all(&(e as f32).to_le_bytes())?;
        }

        if nchannel_file > energies.len() {
            let pad_bytes = vec![0u8; 4 * (nchannel_file - energies.len())];
            ostr.write_all(&pad_bytes)?;
        }

        Ok(256 + 4 * nchannel_file)
    }

    /// Writes the optional deviation-pair header and 20,480-byte table to a PCF stream.
    // Ported from: src/SpecFile_pcf.cpp:SpecFile::write_deviation_pairs_to_pcf
    pub fn write_deviation_pairs_to_pcf<W: Write>(&self, ostr: &mut W) -> std::io::Result<()> {
        let mut dev_pairs: BTreeMap<String, Vec<(f32, f32)>> = BTreeMap::new();
        let mut detnames: BTreeSet<String> = self.detector_names.iter().cloned().collect();

        let mut has_some_dev_pairs = false;
        let mut need_compress_pairs = false;

        for meas in &self.measurements {
            if detnames.is_empty() {
                break;
            }
            let name = &meas.detector_name;
            detnames.remove(name);

            if dev_pairs.contains_key(name) {
                continue;
            }

            if meas.gamma_counts.as_ref().is_some_and(|gc| !gc.is_empty()) {
                has_some_dev_pairs |= !meas.deviation_pairs().is_empty();
                let nb = name.as_bytes();
                if nb.len() >= 3
                    && matches!(nb[1], b'c' | b'C' | b'd' | b'D')
                    && (b'a'..=b'g').contains(&nb[0])
                    && (b'1'..=b'8').contains(&nb[2])
                {
                    need_compress_pairs = true;
                }
                dev_pairs.insert(
                    name.clone(),
                    meas.deviation_pairs()
                        .iter()
                        .map(|&(e, o)| (e as f32, o as f32))
                        .collect(),
                );
            }
        }

        if !has_some_dev_pairs {
            dev_pairs.clear();
        }
        if dev_pairs.is_empty() {
            return Ok(());
        }

        let mut header = Vec::with_capacity(256);
        let label: &[u8] = if need_compress_pairs {
            b"DeviationPairsInFileCompressed"
        } else {
            b"DeviationPairsInFile"
        };
        append_fixed_bytes(&mut header, label, 256, b' ');
        ostr.write_all(&header)?;

        let mut dev_pair_data = vec![0u8; N_DEV_BYTES];
        let maxnvals = if need_compress_pairs {
            N_DEV_INTS
        } else {
            N_DEV_FLOATS
        };

        let mut unwritten_dets: BTreeSet<String> = BTreeSet::new();
        let mut written_index: BTreeSet<usize> = BTreeSet::new();

        for (name, pairs) in &dev_pairs {
            let Some((index, _, _, _)) = pcf_det_name_to_dev_pair_index(name) else {
                unwritten_dets.insert(name.clone());
                continue;
            };
            if index + 39 > maxnvals {
                unwritten_dets.insert(name.clone());
                continue;
            }
            written_index.insert(index);
            write_dev_pair_slot(&mut dev_pair_data, index, pairs, need_compress_pairs);
        }

        for name in &unwritten_dets {
            if let Some(dpairs) = dev_pairs.get(name) {
                for index in (0..maxnvals).step_by(40) {
                    if !written_index.contains(&index) {
                        write_dev_pair_slot(&mut dev_pair_data, index, dpairs, need_compress_pairs);
                        written_index.insert(index);
                        break;
                    }
                }
            }
        }

        ostr.write_all(&dev_pair_data)
    }

    /// Writes this [`SpecFile`] in GADRAS PCF binary format.
    // Ported from: src/SpecFile_pcf.cpp:SpecFile::write_pcf
    pub fn write_pcf<W: Write>(&self, ostr: &mut W) -> bool {
        self.write_pcf_inner(ostr).is_ok()
    }

    fn write_pcf_inner<W: Write>(&self, ostr: &mut W) -> Result<()> {
        let (nchannel_file, lower_channel_energies) = self.pcf_file_channel_info();
        if nchannel_file == 0 {
            return Err(SpecUtilsError::SpecFile(
                "No measurements to write to PCF.".to_owned(),
            ));
        }

        let mut gamma_det_names: BTreeSet<&str> = BTreeSet::new();
        for m in &self.measurements {
            if m.gamma_counts.as_ref().is_some_and(|gc| !gc.is_empty()) {
                gamma_det_names.insert(m.detector_name.as_str());
            }
        }
        let num_gamma_detectors = gamma_det_names.len();

        let mut fileid = Vec::with_capacity(256);
        let nrps: i16 = 1 + ((4.0 * (nchannel_file as f64) / 256.0) as i16);
        fileid.extend_from_slice(&nrps.to_le_bytes());

        // "DHS       " (10 bytes) + UUID -> padded/truncated to byte 48
        fileid.extend_from_slice(b"DHS       ");
        append_fixed_bytes(&mut fileid, self.uuid.as_bytes(), 48, b' ');
        append_fixed_bytes(&mut fileid, self.inspection.as_bytes(), 64, b' ');

        let lanenum = self.lane_number as i16;
        fileid.extend_from_slice(&lanenum.to_le_bytes()); // bytes 64..66

        for (i, remark) in self.remarks.iter().enumerate() {
            let mut val = remark.clone();
            trim(&mut val);
            if val.is_empty()
                || istarts_with(&val, "ItemDescription")
                || istarts_with(&val, "CargoType")
                || istarts_with(&val, "ItemToDetectorDistance")
                || istarts_with(&val, "OccupancyNumber")
            {
                continue;
            }
            if i != 0 {
                fileid.extend_from_slice(b"\r\n");
            }
            fileid.extend_from_slice(val.as_bytes());
        }
        fileid.resize(92, b' ');

        append_fixed_bytes(&mut fileid, self.instrument_type.as_bytes(), 120, b' ');
        append_fixed_bytes(&mut fileid, self.manufacturer.as_bytes(), 148, b' ');
        append_fixed_bytes(&mut fileid, self.instrument_model.as_bytes(), 166, b' ');
        append_fixed_bytes(&mut fileid, self.instrument_id.as_bytes(), 184, b' ');

        let item_description = find_pcf_remark("ItemDescription", &self.remarks);
        let item_desc_bytes = item_description.as_bytes();
        let item_desc_slice = &item_desc_bytes[..item_desc_bytes.len().min(20)];
        append_fixed_bytes(&mut fileid, item_desc_slice, 204, b' ');

        append_fixed_bytes(
            &mut fileid,
            self.measurement_location_name.as_bytes(),
            220,
            b' ',
        );

        if self.has_gps_info() {
            let lat = self.mean_latitude();
            let lon = self.mean_longitude();
            let mut gps_str = String::new();
            for ndecimals in (3..=7).rev() {
                gps_str = format!("{lat:.ndecimals$},{lon:.ndecimals$}");
                if gps_str.len() <= 16 {
                    break;
                }
            }
            fileid.extend_from_slice(gps_str.as_bytes());
        }
        fileid.resize(236, b' ');

        let item_dist_str = find_pcf_remark("ItemToDetectorDistance", &self.remarks);
        let itemdist_val = parse_int(&item_dist_str).unwrap_or(0);
        let itemdistance = itemdist_val as i16;
        fileid.extend_from_slice(&itemdistance.to_le_bytes()); // bytes 236..238

        let occnum = self.occupancy_number_from_remarks();
        let occ: i16 = if occnum >= 0 { occnum as i16 } else { 0 };
        fileid.extend_from_slice(&occ.to_le_bytes()); // bytes 238..240

        let cargo_type = find_pcf_remark("CargoType", &self.remarks);
        let cargo_bytes = cargo_type.as_bytes();
        let cargo_slice = &cargo_bytes[..cargo_bytes.len().min(16)];
        append_fixed_bytes(&mut fileid, cargo_slice, 256, b' ');

        ostr.write_all(&fileid)?;

        self.write_deviation_pairs_to_pcf(ostr)?;

        self.write_lower_channel_energies_to_pcf(
            ostr,
            lower_channel_energies.as_deref().map(Vec::as_slice),
            nchannel_file,
        )?;

        let mut passthrough_samples: Vec<i32> = Vec::new();
        let is_passthrough = self.passthrough();

        for meas in &self.measurements {
            let has_gamma = meas.gamma_counts.as_ref().is_some_and(|gc| !gc.is_empty());
            if !has_gamma && !meas.contained_neutron() {
                continue;
            }

            let num_channel = meas.gamma_counts.as_ref().map_or(0, |gc| gc.len()) as i32;

            let live_time = meas.live_time;
            let true_time = meas.real_time;
            let halflife = 0.0_f32;
            let molecular_weight = 0.0_f32;
            let spectrum_multiplier = 0.0_f32;

            let mut sample_num = meas.sample_number;
            if is_passthrough
                && meas.source_type() != SourceType::Background
                && meas.source_type() != SourceType::Calibration
            {
                let pos = passthrough_samples.partition_point(|&s| s < meas.sample_number);
                sample_num = (pos as i32) + 1;
                if passthrough_samples.get(pos) != Some(&meas.sample_number) {
                    passthrough_samples.insert(pos, meas.sample_number);
                }
            }

            let mut spectrum_title = String::new();
            if is_passthrough
                && meas.sample_number >= 0
                && !icontains(&meas.title, "sample")
                && !icontains(&meas.title, "survey")
            {
                match meas.source_type() {
                    SourceType::Background => spectrum_title.push_str(" Background"),
                    SourceType::Calibration => spectrum_title.push_str(" Calibration"),
                    _ => spectrum_title.push_str(&format!(" Survey {sample_num}")),
                }
            }

            if num_gamma_detectors > 1 {
                let detname = if istarts_with(&meas.detector_name, "DetectorInfo") {
                    &meas.detector_name[12..]
                } else {
                    &meas.detector_name
                };
                if spectrum_title.is_empty() {
                    spectrum_title.push_str("Det=");
                } else {
                    spectrum_title.push_str(": Det=");
                }
                spectrum_title.push_str(detname);
            }

            if !is_passthrough
                && !icontains(&meas.title, "Background")
                && !icontains(&meas.title, "Calibration")
                && !icontains(&meas.title, "Foreground")
            {
                match meas.source_type {
                    SourceType::Background => spectrum_title.push_str(" Background"),
                    SourceType::Calibration => spectrum_title.push_str(" Calibration"),
                    _ => spectrum_title.push_str(" Foreground"),
                }
            }

            if let Some(ref loc) = meas.location
                && let Some(ref geo) = loc.geo_location
                && meas.has_gps_info()
            {
                let lat = geo.latitude;
                let lon = geo.longitude;
                let elev = geo.elevation;
                let agl = geo.elevation_offset;
                let heading = loc
                    .orientation
                    .as_ref()
                    .map_or(f64::NAN, |o| o.azimuth);
                let dose = meas.exposure_rate;

                let mut prefix_str = " Lat,Lon".to_owned();
                let mut postfix_str = format!(
                    "{},{}",
                    format_trimmed_fixed(lat, 6),
                    format_trimmed_fixed(lon, 6)
                );

                if !elev.is_nan() {
                    prefix_str.push_str(",E");
                    postfix_str.push(',');
                    postfix_str.push_str(&format_trimmed_fixed(elev, 2));
                }
                if !agl.is_nan() {
                    prefix_str.push_str(",AGL");
                    postfix_str.push(',');
                    postfix_str.push_str(&format_trimmed_fixed(agl, 2));
                }
                if !heading.is_nan() {
                    prefix_str.push_str(",H");
                    postfix_str.push(',');
                    postfix_str.push_str(&format_trimmed_fixed(heading, 3));
                }
                if !dose.is_nan() && dose >= 0.0 {
                    prefix_str.push_str(",D");
                    postfix_str.push(',');
                    postfix_str.push_str(&format_trimmed_g4(dose));
                }

                spectrum_title.push_str(&prefix_str);
                spectrum_title.push('=');
                spectrum_title.push_str(&postfix_str);
            }

            if let Some(ref loc) = meas.location
                && !loc.speed.is_nan()
                && !icontains(&meas.title, "speed")
            {
                spectrum_title.push_str(&format!(" Speed {:.6} m/s", loc.speed));
            }

            if !meas.title.is_empty() {
                spectrum_title = meas.title.clone();
            }

            trim(&mut spectrum_title);
            ireplace_all(&mut spectrum_title, "  ", " ");

            let mut source_list = String::new();
            let mut spectrum_desc = String::new();
            for remark in meas.remarks() {
                if istarts_with(remark, "Description:") {
                    spectrum_desc = remark[12..].to_owned();
                } else if istarts_with(remark, "Source:") {
                    source_list = remark[7..].to_owned();
                }
            }

            trim(&mut spectrum_title);
            trim(&mut spectrum_desc);
            trim(&mut source_list);

            // Pack title, description, and source list into 180 bytes (byte-truncated to <=128 each).
            let mut title_b = spectrum_title.into_bytes();
            title_b.truncate(128);
            let mut desc_b = spectrum_desc.into_bytes();
            desc_b.truncate(128);
            let mut source_b = source_list.into_bytes();
            source_b.truncate(128);

            let mut title_source_description = Vec::with_capacity(180);
            if title_b.len() < 61 && desc_b.len() < 61 && source_b.len() < 61 {
                append_fixed_bytes(&mut title_source_description, &title_b, 60, b' ');
                append_fixed_bytes(&mut title_source_description, &desc_b, 120, b' ');
                append_fixed_bytes(&mut title_source_description, &source_b, 180, b' ');
            } else if title_b.len() + desc_b.len() + source_b.len() < 178 {
                title_source_description.push(0xFF);
                title_source_description.extend_from_slice(&title_b);
                title_source_description.push(0xFF);
                title_source_description.extend_from_slice(&desc_b);
                title_source_description.push(0xFF);
                title_source_description.extend_from_slice(&source_b);
                title_source_description.resize(180, b' ');
            } else {
                if title_b.len() + source_b.len() > 177 {
                    title_b.truncate(177usize.saturating_sub(source_b.len()));
                }
                title_source_description.push(0xFF);
                title_source_description.extend_from_slice(&title_b);
                title_source_description.push(0xFF);
                title_source_description.push(0xFF);
                title_source_description.extend_from_slice(&source_b);
                title_source_description.resize(180, b' ');
            }

            let collection_time = if !is_special(meas.start_time) {
                to_vax_string(meas.start_time())
            } else {
                "                       ".to_owned()
            };

            let mut character_tag = meas.pcf_tag();
            if (character_tag == 0 || character_tag == b' ') && is_passthrough {
                if meas.occupied() == OccupancyStatus::NotOccupied
                    && meas.source_type() != SourceType::Background
                {
                    character_tag = b'-';
                } else if meas.occupied() == OccupancyStatus::Occupied {
                    character_tag = b' ';
                }
            }

            let caltype = meas.energy_calibration.cal_type();
            let mut calib_coef = meas.energy_calibration.coefficients().to_vec();

            if num_channel > 0
                && matches!(
                    caltype,
                    EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial
                )
            {
                calib_coef =
                    polynomial_coef_to_fullrangefraction(&calib_coef, num_channel as usize);
            } else if num_channel > 0
                && caltype == EnergyCalType::LowerChannelEdge
                && !lower_channel_energies.as_ref().is_some_and(|e| e.len() > 7)
            {
                let energies = calib_coef;
                let frac_to_energy: Vec<(f64, f64)> = energies
                    .iter()
                    .enumerate()
                    .map(|(idx, &e)| (idx as f64 / f64::from(num_channel), e))
                    .collect();

                let fitted =
                    fit_poly_energy_cal_from_points(&frac_to_energy, energies.len().min(4))
                        .and_then(|c| {
                            let mut test_cal = EnergyCalibration::new();
                            test_cal.set_full_range_fraction(num_channel as usize, &c, &[])?;
                            Ok(c)
                        });

                calib_coef = match fitted {
                    Ok(c) => c,
                    Err(_) => {
                        if energies.len() > 1 {
                            vec![energies[0], energies[energies.len() - 1] - energies[0]]
                        } else {
                            Vec::new()
                        }
                    }
                };
            }

            let mut offset = calib_coef.first().copied().unwrap_or(0.0);
            let mut gain = calib_coef.get(1).copied().unwrap_or(0.0);
            let mut quadratic = calib_coef.get(2).copied().unwrap_or(0.0);
            let mut cubic = calib_coef.get(3).copied().unwrap_or(0.0);
            let mut low_energy = if caltype == EnergyCalType::FullRangeFraction {
                calib_coef.get(4).copied().unwrap_or(0.0)
            } else {
                0.0
            };

            if let Some(ref lce) = lower_channel_energies
                && lce.len() > 7
            {
                offset = lce[0];
                gain = lce[lce.len() - 1] - lce[0];
                quadratic = 0.0;
                cubic = 0.0;
                low_energy = 0.0;
            }

            let dummy_float = 0.0_f32;
            let neutron_counts = meas.neutron_counts_sum as f32;

            let mut rec_header = Vec::with_capacity(256);
            rec_header.extend_from_slice(&title_source_description);
            append_fixed_bytes(&mut rec_header, collection_time.as_bytes(), 180 + 23, b' ');
            rec_header.push(character_tag);
            rec_header.extend_from_slice(&(live_time as f32).to_le_bytes());
            rec_header.extend_from_slice(&(true_time as f32).to_le_bytes());
            rec_header.extend_from_slice(&halflife.to_le_bytes());
            rec_header.extend_from_slice(&molecular_weight.to_le_bytes());
            rec_header.extend_from_slice(&spectrum_multiplier.to_le_bytes());
            rec_header.extend_from_slice(&(offset as f32).to_le_bytes());
            rec_header.extend_from_slice(&(gain as f32).to_le_bytes());
            rec_header.extend_from_slice(&(quadratic as f32).to_le_bytes());
            rec_header.extend_from_slice(&(cubic as f32).to_le_bytes());
            rec_header.extend_from_slice(&(low_energy as f32).to_le_bytes());
            rec_header.extend_from_slice(&dummy_float.to_le_bytes());
            rec_header.extend_from_slice(&neutron_counts.to_le_bytes());
            rec_header.extend_from_slice(&num_channel.to_le_bytes());
            ostr.write_all(&rec_header)?;

            if num_channel > 0
                && let Some(ref gc) = meas.gamma_counts
            {
                let mut buf = Vec::with_capacity(gc.len() * 4);
                for &c in gc.iter() {
                    buf.extend_from_slice(&(c as f32).to_le_bytes());
                }
                ostr.write_all(&buf)?;
            }

            let nch_usize = num_channel.max(0) as usize;
            if nchannel_file > nch_usize {
                let pad = vec![0u8; (nchannel_file - nch_usize) * 4];
                ostr.write_all(&pad)?;
            }
        }

        Ok(())
    }

    /// Loads a GADRAS PCF binary file from disk.
    // Ported from: src/SpecFile_pcf.cpp:SpecFile::load_pcf_file
    pub fn load_pcf_file(&mut self, filename: &str) -> bool {
        self.reset();

        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);
        let loaded = self.load_from_pcf(&mut reader);
        if loaded {
            self.filename = filename.to_owned();
        }
        loaded
    }

    /// Loads a GADRAS PCF binary spectrum from a seekable stream.
    ///
    /// On failure, resets `self` and seeks `reader` back to its starting position.
    // Ported from: src/SpecFile_pcf.cpp:SpecFile::load_from_pcf
    pub fn load_from_pcf<R: Read + Seek>(&mut self, reader: &mut R) -> bool {
        let Ok(orig_pos) = reader.stream_position() else {
            return false;
        };

        if self.load_from_pcf_inner(reader, orig_pos).is_err() {
            let _ = reader.seek(SeekFrom::Start(orig_pos));
            self.reset();
            return false;
        }
        true
    }

    fn load_from_pcf_inner<R: Read + Seek>(&mut self, reader: &mut R, orig_pos: u64) -> Result<()> {
        let eof_pos = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(orig_pos))?;
        let filelen = eof_pos.saturating_sub(orig_pos) as usize;
        let fileend = eof_pos as usize;

        if filelen > 0 && filelen < 512 {
            return Err(SpecUtilsError::SpecFile("File to small".to_owned()));
        }

        let mut fileid = [0u8; 256];
        reader.read_exact(&mut fileid)?;

        let nrps = u16::from_le_bytes([fileid[0], fileid[1]]);
        let bytes_per_record = 256usize * usize::from(nrps);

        if nrps == 0 || (filelen > 0 && bytes_per_record > filelen) {
            return Err(SpecUtilsError::SpecFile(format!(
                "Invalid number 256 segments per records, NRPS={nrps}"
            )));
        }

        let is_dhs_version = fileid[2] == b'D' || fileid[3] == b'H' || fileid[4] == b'S';
        let mut goodheader = is_dhs_version || &fileid[2..5] == b"   ";

        if !goodheader
            && let Some(pos) = find_bytes(&fileid, b" - ")
            && pos < 20
        {
            goodheader = (pos + 11 < 256
                && fileid[pos + 5] == b'/'
                && fileid[pos + 7] == b'/'
                && fileid[pos + 9] == b'/'
                && fileid[pos + 11] == b' ')
                || (pos + 14 < 256
                    && fileid[pos + 5] == b'/'
                    && fileid[pos + 8] == b'/'
                    && fileid[pos + 11] == b' '
                    && fileid[pos + 14] == b':');
        }

        if !goodheader {
            return Err(SpecUtilsError::SpecFile(format!(
                "Unexpected fileID: '{}'",
                String::from_utf8_lossy(&fileid[0..3])
            )));
        }

        let mut header = [0u8; 256];
        reader.read_exact(&mut header)?;

        let mut detector_names: BTreeSet<String> = BTreeSet::new();
        let mut deviation_pairs: DevPairTable =
            std::array::from_fn(|_| std::array::from_fn(|_| std::array::from_fn(|_| Vec::new())));

        let mut have_deviation_pairs = find_bytes(&header, b"DeviationPairs").is_some();
        let compressed_devpair = find_bytes(&header, b"DeviationPairsInFileCompressed").is_some();

        if have_deviation_pairs {
            let mut dev_pair_bytes = vec![0u8; N_DEV_BYTES];
            reader.read_exact(&mut dev_pair_bytes)?;

            let val_size = if compressed_devpair { 2usize } else { 4usize };
            let num_rows = if compressed_devpair { 4usize } else { 2usize };
            have_deviation_pairs = false;

            for (row_index, row) in deviation_pairs.iter_mut().enumerate().take(num_rows) {
                for (panel_index, panel) in row.iter_mut().enumerate() {
                    for (mca_index, devpairs) in panel.iter_mut().enumerate() {
                        let byte_pos = row_index * 8 * 8 * 20 * 2 * val_size
                            + panel_index * 8 * 20 * 2 * val_size
                            + mca_index * 20 * 2 * val_size;
                        let chunk = &dev_pair_bytes[byte_pos..byte_pos + 40 * val_size];
                        if !chunk.iter().any(|&b| b != 0) {
                            continue;
                        }

                        let mut last_nonzero = 0usize;
                        if compressed_devpair {
                            for i in 0..20 {
                                let v0 = read_le_i16_from_slice(&chunk[4 * i..4 * i + 2]);
                                let v1 = read_le_i16_from_slice(&chunk[4 * i + 2..4 * i + 4]);
                                if v0 != 0 || v1 != 0 {
                                    last_nonzero = i + 1;
                                }
                                devpairs.push((f32::from(v0), f32::from(v1)));
                            }
                        } else {
                            for i in 0..20 {
                                let v0 = read_le_f32_from_slice(&chunk[8 * i..8 * i + 4]);
                                let v1 = read_le_f32_from_slice(&chunk[8 * i + 4..8 * i + 8]);
                                if !v0.is_finite() || !v1.is_finite() {
                                    continue;
                                }
                                devpairs.push((v0, v1));
                                if v0 != 0.0 || v1 != 0.0 {
                                    last_nonzero = devpairs.len();
                                }
                            }
                        }

                        devpairs.truncate(last_nonzero);
                        have_deviation_pairs = have_deviation_pairs || !devpairs.is_empty();
                    }
                }
            }
        } else {
            let current_pos = reader.stream_position()?;
            reader.seek(SeekFrom::Start(current_pos.saturating_sub(256)))?;
        }

        let mut gps_location: Option<Arc<LocationState>> = None;

        if is_dhs_version {
            self.uuid = parse_pcf_field(&fileid, 12, 36)?;
            self.inspection = parse_pcf_field(&fileid, 48, 16)?;
            let lanenumber = read_le_i16_from_slice(&fileid[64..66]);
            if lanenumber > 0 {
                self.lane_number = i32::from(lanenumber);
            }
            let measremark = parse_pcf_field(&fileid, 66, 26)?;
            if !measremark.is_empty() {
                self.remarks.push(measremark.clone());
            }
            self.instrument_type = parse_pcf_field(&fileid, 92, 28)?;
            self.manufacturer = parse_pcf_field(&fileid, 120, 28)?;
            self.instrument_model = parse_pcf_field(&fileid, 148, 18)?;
            self.instrument_id = parse_pcf_field(&fileid, 166, 18)?;
            let item_description = parse_pcf_field(&fileid, 184, 20)?;
            // Mirrors C++ SpecFile_pcf.cpp verbatim (appends `measremark` when `item_description`
            // is non-empty).
            if !item_description.is_empty() {
                self.remarks.push(format!("ItemDescription: {measremark}"));
            }
            self.measurement_location_name = parse_pcf_field(&fileid, 204, 16)?;

            let meas_coords = parse_pcf_field(&fileid, 220, 16)?;
            let meas_coords_components = split(&meas_coords, " ,\t\r\n");
            if meas_coords_components.len() > 2 {
                let lat_opt = parse_double(&meas_coords_components[0]);
                let lon_opt = parse_double(&meas_coords_components[1]);
                match (lat_opt, lon_opt) {
                    (Some(lat), Some(lon)) if valid_latitude(lat) && valid_longitude(lon) => {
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
                        gps_location = Some(Arc::new(loc));
                    }
                    _ => {
                        let warn_msg = "Could not interpret GPS coordinates in file.".to_owned();
                        if !self.parse_warnings.contains(&warn_msg) {
                            self.parse_warnings.push(warn_msg);
                        }
                    }
                }
            }

            let item_dist = read_le_i16_from_slice(&fileid[236..238]);
            if item_dist > 0 {
                self.remarks
                    .push(format!("ItemToDetectorDistance: {item_dist} cm"));
            }

            let occ_num = read_le_i16_from_slice(&fileid[238..240]);
            if occ_num > 0 {
                self.remarks.push(format!("OccupancyNumber: {occ_num}"));
            }

            let cargo_type = parse_pcf_field(&fileid, 240, 16)?;
            if !cargo_type.is_empty() {
                self.remarks.push(format!("CargoType: {cargo_type}"));
            }
        }

        let mut any_contained_neutron = false;
        let mut all_contained_neutron = true;
        let mut all_samples_have_numbers = true;
        let mut some_samples_have_numbers = false;
        let mut record_number = 0usize;

        let mut lower_channel_energy_cal: Option<Arc<EnergyCalibration>> = None;
        let mut energy_coeffs_to_meas: BTreeMap<Vec<u32>, (Vec<f32>, Vec<usize>)> = BTreeMap::new();
        let mut measurements: Vec<Measurement> = Vec::new();

        while (reader.stream_position()? as usize) < fileend.saturating_sub(256) {
            record_number += 1;
            let specstart = reader.stream_position()? as usize;

            let mut rec_hdr = [0u8; 256];
            reader.read_exact(&mut rec_hdr)?;

            let tds = &rec_hdr[0..180];
            let (title_slice, desc_slice, source_slice): (&[u8], &[u8], &[u8]) = if tds[0] == 0xFF {
                let rest = &tds[1..];
                if let Some(p1) = rest.iter().position(|&b| b == 0xFF) {
                    let t = &rest[..p1];
                    let after1 = &rest[p1 + 1..];
                    if after1.is_empty() {
                        (t, &[], &[])
                    } else if let Some(p2) = after1.iter().position(|&b| b == 0xFF) {
                        (t, &after1[..p2], &after1[p2 + 1..])
                    } else {
                        (t, after1, &[])
                    }
                } else {
                    (rest, &[], &[])
                }
            } else {
                (&tds[0..60], &tds[60..120], &tds[120..180])
            };

            let mut spectrum_title = String::from_utf8_lossy(title_slice).into_owned();
            let mut spectrum_desc = String::from_utf8_lossy(desc_slice).into_owned();
            let mut source_list = String::from_utf8_lossy(source_slice).into_owned();

            trim(&mut spectrum_title);
            trim(&mut spectrum_desc);
            trim(&mut source_list);

            let time_raw = &rec_hdr[180..203];
            let time_end = time_raw
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(time_raw.len());
            let collection_time = String::from_utf8_lossy(&time_raw[..time_end]).into_owned();

            let character_tag = rec_hdr[203];
            let mut live_time = read_le_f32_from_slice(&rec_hdr[204..208]);
            let mut true_time = read_le_f32_from_slice(&rec_hdr[208..212]);
            let _halflife = read_le_f32_from_slice(&rec_hdr[212..216]);
            let _molecular_weight = read_le_f32_from_slice(&rec_hdr[216..220]);
            let spectrum_multiplier = read_le_f32_from_slice(&rec_hdr[220..224]);
            let mut energy_cal_terms = vec![
                read_le_f32_from_slice(&rec_hdr[224..228]),
                read_le_f32_from_slice(&rec_hdr[228..232]),
                read_le_f32_from_slice(&rec_hdr[232..236]),
                read_le_f32_from_slice(&rec_hdr[236..240]),
                read_le_f32_from_slice(&rec_hdr[240..244]),
            ];
            let _unused_float = read_le_f32_from_slice(&rec_hdr[244..248]);
            let mut neutron_counts = read_le_f32_from_slice(&rec_hdr[248..252]);
            let num_channel = read_le_i32_from_slice(&rec_hdr[252..256]);

            if num_channel == 0 {
                if reader
                    .seek(SeekFrom::Start((specstart + bytes_per_record) as u64))
                    .is_ok()
                {
                    continue;
                }
                break;
            }

            if num_channel < 0 || (num_channel as usize) > SM_MAX_CHANNELS {
                return Err(SpecUtilsError::SpecFile(format!(
                    "Invalid number of channels: {num_channel}"
                )));
            }

            let nchan = num_channel as usize;
            let data_bytes_needed = nchan * 4;
            let current_pos = reader.stream_position()? as usize;
            if filelen > 0 && current_pos.saturating_add(data_bytes_needed) > fileend {
                return Err(SpecUtilsError::SpecFile(
                    "Channel data extends past end of file".to_owned(),
                ));
            }

            let mut raw_channels = vec![0u8; data_bytes_needed];
            reader.read_exact(&mut raw_channels)?;

            let mut channel_data: Vec<f32> = raw_channels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| {
                    let f = f32::from_le_bytes(*c);
                    if f.is_finite() { f } else { 0.0 }
                })
                .collect();

            if !live_time.is_finite() || live_time < 0.0 {
                live_time = 0.0;
            }
            if !true_time.is_finite() || true_time < 0.0 {
                true_time = 0.0;
            }
            if !neutron_counts.is_finite() {
                neutron_counts = 0.0;
            }
            for f in &mut energy_cal_terms {
                if !f.is_finite() {
                    *f = 0.0;
                }
            }

            let mut meas = Measurement::new();

            let specend = reader.stream_position()? as usize;
            let speclen = specend.saturating_sub(specstart);
            if speclen != bytes_per_record {
                if speclen > bytes_per_record {
                    let msg = format!(
                        "SpecFile::load_from_pcf(...):\n\tUnexpected record length, expected {} but got length {speclen}, - am forcing correct position in file",
                        256 * usize::from(nrps)
                    );
                    meas.parse_warnings.push(msg);
                }

                let nrecords_used = speclen.div_ceil(bytes_per_record);
                let nextpos = specstart + nrecords_used.max(1) * bytes_per_record;
                reader.seek(SeekFrom::Start(nextpos.min(fileend) as u64))?;
            }

            if spectrum_multiplier > 1.0 && spectrum_multiplier.is_finite() {
                for f in &mut channel_data {
                    *f *= spectrum_multiplier;
                }
            }

            if record_number == 1 && iequals_ascii(&spectrum_title, "Energy") {
                let increasing = channel_data.windows(2).all(|w| w[1] >= w[0]);
                if increasing && nchan > 2 {
                    let mut cal = EnergyCalibration::new();
                    let energies_f64: Vec<f64> =
                        channel_data.iter().map(|&v| f64::from(v)).collect();
                    if cal
                        .set_lower_channel_energy(energies_f64.len() - 1, energies_f64)
                        .is_ok()
                    {
                        lower_channel_energy_cal = Some(Arc::new(cal));
                    }
                    continue;
                }
            }

            meas.live_time = f64::from(live_time);
            meas.real_time = f64::from(true_time);
            meas.location = gps_location.clone();

            let has_neutrons = f64::from(neutron_counts) > 0.00000001;
            meas.contained_neutron = has_neutrons;
            any_contained_neutron = any_contained_neutron || has_neutrons;
            all_contained_neutron = all_contained_neutron && has_neutrons;

            meas.gamma_count_sum = channel_data.iter().map(|&f| f64::from(f)).sum();
            meas.neutron_counts = vec![f64::from(neutron_counts)];
            meas.neutron_counts_sum = f64::from(neutron_counts);

            let dx = dx_from_remark(&spectrum_title).map_or(f64::NAN, |v| 10.0 * v);
            let dy = dy_from_remark(&spectrum_title).map_or(f64::NAN, |v| 10.0 * v);
            let dz = dz_from_remark(&spectrum_title).map_or(f64::NAN, |v| 10.0 * v);
            let speed = speed_from_remark(&spectrum_title).unwrap_or(f64::NAN);
            let distance = distance_from_pcf_title(&spectrum_title);

            if !speed.is_nan()
                || !dx.is_nan()
                || !dy.is_nan()
                || !dz.is_nan()
                || !distance.is_empty()
            {
                let mut rel_loc = RelativeLocation::default();
                rel_loc.from_cartesian(dx, dy, dz);
                rel_loc.origin_description = distance;

                let location = LocationState {
                    state_type: StateType::Item,
                    speed,
                    geo_location: gps_location.as_ref().and_then(|g| g.geo_location.clone()),
                    relative_location: Some(Arc::new(rel_loc)),
                    orientation: None,
                };
                meas.location = Some(Arc::new(location));
            }

            meas.detector_name = detector_name_from_remark(&spectrum_title);
            meas.sample_number = sample_num_from_remark(&spectrum_title);

            if meas.sample_number < 0 {
                all_samples_have_numbers = false;
            }
            some_samples_have_numbers = some_samples_have_numbers || meas.sample_number >= 0;

            meas.start_time =
                time_from_string(collection_time, DateParseEndianType::MiddleEndianFirst);

            if icontains(&spectrum_title, "Background") {
                meas.source_type = SourceType::Background;
            } else if icontains(&spectrum_title, "Calib") {
                meas.source_type = SourceType::Calibration;
            } else {
                meas.source_type = SourceType::Foreground;
            }

            meas.title = spectrum_title.clone();

            if !spectrum_desc.is_empty() {
                meas.remarks.push(format!("Description: {spectrum_desc}"));
            }
            if !source_list.is_empty() {
                meas.remarks.push(format!("Source: {source_list}"));
            }

            meas.pcf_tag = character_tag;
            meas.occupied = match character_tag {
                b'-' => OccupancyStatus::NotOccupied,
                b' ' => {
                    if meas.source_type == SourceType::Background {
                        OccupancyStatus::NotOccupied
                    } else {
                        OccupancyStatus::Occupied
                    }
                }
                _ => OccupancyStatus::Unknown,
            };

            // Override occupancy status if "OCC=" or "OCC =" is present in the title.
            {
                let tb = spectrum_title.as_bytes();
                let occ_match = find_bytes_icase(tb, b"OCC=")
                    .map(|p| p + 4)
                    .or_else(|| find_bytes_icase(tb, b"OCC =").map(|p| p + 5));
                if let Some(mut pos) = occ_match {
                    while pos < tb.len() && crate::string_algo::is_c_space(tb[pos]) {
                        pos += 1;
                    }
                    let first_char = tb.get(pos).copied().unwrap_or(b'F').to_ascii_uppercase();
                    if matches!(first_char, b'T' | b'1' | b'Y') {
                        meas.occupied = OccupancyStatus::Occupied;
                    } else {
                        meas.occupied = OccupancyStatus::NotOccupied;
                    }
                }
            }

            while energy_cal_terms.last() == Some(&0.0) {
                energy_cal_terms.pop();
            }

            let meas_idx = measurements.len();
            if let Some(ref lce_cal) = lower_channel_energy_cal {
                if lce_cal.coefficients().len() == channel_data.len() + 1 {
                    meas.energy_calibration = Arc::clone(lce_cal);
                } else {
                    meas.parse_warnings.push(
                        "PCF specified lower channel energies, but number of channels didnt match up for this record."
                            .to_owned(),
                    );
                    let key: Vec<u32> = energy_cal_terms
                        .iter()
                        .map(|&v| canonical_f32_bits(v))
                        .collect();
                    energy_coeffs_to_meas
                        .entry(key)
                        .or_insert_with(|| (energy_cal_terms, Vec::new()))
                        .1
                        .push(meas_idx);
                }
            } else {
                let key: Vec<u32> = energy_cal_terms
                    .iter()
                    .map(|&v| canonical_f32_bits(v))
                    .collect();
                energy_coeffs_to_meas
                    .entry(key)
                    .or_insert_with(|| (energy_cal_terms, Vec::new()))
                    .1
                    .push(meas_idx);
            }

            meas.gamma_counts = Some(Arc::new(
                channel_data.into_iter().map(f64::from).collect(),
            ));
            detector_names.insert(meas.detector_name.clone());
            measurements.push(meas);
        }

        if any_contained_neutron && !all_contained_neutron {
            for p in &mut measurements {
                p.contained_neutron = true;
            }
        } else if !any_contained_neutron {
            for p in &mut measurements {
                p.neutron_counts.clear();
                p.neutron_counts_sum = 0.0;
            }
        }

        if measurements.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "Didnt read in any Measurements".to_owned(),
            ));
        }

        if detector_names.len() == 2 && detector_names.contains("") {
            detector_names.remove("");
            if let Some(det_name) = detector_names.iter().next().cloned() {
                for p in &mut measurements {
                    if p.detector_name.is_empty() {
                        p.detector_name = det_name.clone();
                    }
                }
            }
        }

        if !all_samples_have_numbers {
            if some_samples_have_numbers {
                let first_sample = measurements
                    .iter()
                    .position(|m| m.sample_number >= 0)
                    .ok_or_else(|| {
                        SpecUtilsError::SpecFile("someSamplesHaveNumbers was a lie!".to_owned())
                    })?;

                let mut sample_nums: BTreeMap<String, BTreeSet<i32>> = BTreeMap::new();
                for m in &measurements[first_sample..] {
                    if m.sample_number >= 0 {
                        sample_nums
                            .entry(m.detector_name.clone())
                            .or_default()
                            .insert(m.sample_number);
                    }
                }

                let mut last_assigned = -1i32;
                for m in measurements[..first_sample].iter_mut().rev() {
                    let samples = sample_nums.entry(m.detector_name.clone()).or_default();
                    let val = if !samples.contains(&last_assigned) {
                        last_assigned
                    } else if let Some(&first) = samples.iter().next() {
                        first - 1
                    } else {
                        -1
                    };
                    last_assigned = val;
                    samples.insert(val);
                    m.sample_number = val;
                }

                for m in &mut measurements[first_sample..] {
                    if m.sample_number >= 0 {
                        last_assigned = m.sample_number;
                        continue;
                    }
                    let samples = sample_nums.entry(m.detector_name.clone()).or_default();
                    let mut samplenum = last_assigned;
                    while samples.contains(&samplenum) && samplenum < i32::MAX {
                        samplenum += 1;
                    }
                    last_assigned = samplenum;
                    samples.insert(samplenum);
                    m.sample_number = samplenum;
                }
            } else {
                let mut sample_num = 1i32;
                let mut detectors_seen: BTreeSet<String> = BTreeSet::new();
                for meas in &mut measurements {
                    if detectors_seen.contains(&meas.detector_name) {
                        sample_num += 1;
                        detectors_seen.clear();
                    }
                    meas.sample_number = sample_num;
                    detectors_seen.insert(meas.detector_name.clone());
                }
            }
        }

        let mut det_name_to_devs: BTreeMap<String, Vec<(f32, f32)>> = BTreeMap::new();
        if have_deviation_pairs {
            let max_cols = if compressed_devpair { 4usize } else { 2usize };
            let mut used_deviation_pairs = [[[false; 8]; 8]; 4];

            for name in &detector_names {
                if let Some((_, col, panel, mca)) = pcf_det_name_to_dev_pair_index(name)
                    && col < max_cols
                {
                    det_name_to_devs.insert(name.clone(), deviation_pairs[col][panel][mca].clone());
                    used_deviation_pairs[col][panel][mca] = true;
                }
            }

            for name in &detector_names {
                if det_name_to_devs.contains_key(name) {
                    continue;
                }
                'find_slot: for col in 0..max_cols {
                    for panel in 0..8 {
                        for mca in 0..8 {
                            if !used_deviation_pairs[col][panel][mca] {
                                used_deviation_pairs[col][panel][mca] = true;
                                det_name_to_devs
                                    .insert(name.clone(), deviation_pairs[col][panel][mca].clone());
                                break 'find_slot;
                            }
                        }
                    }
                }
            }
        }

        let mut prev_cals: BTreeMap<CalCacheKey, Arc<EnergyCalibration>> = BTreeMap::new();
        for (coefs_bits, (coefs, meas_indices)) in energy_coeffs_to_meas {
            if coefs.is_empty() {
                continue;
            }
            if coefs.len() == 1 {
                let msg = format!(
                    "PCF FRF calibration only had one coefficient ({:.6})",
                    coefs[0]
                );
                for idx in meas_indices {
                    measurements[idx].parse_warnings.push(msg.clone());
                }
                continue;
            }

            for idx in meas_indices {
                let nchannel = measurements[idx].num_gamma_channels();
                if nchannel < 2 {
                    continue;
                }
                let dev_pairs: &[(f32, f32)] = if have_deviation_pairs {
                    det_name_to_devs
                        .get(&measurements[idx].detector_name)
                        .map_or(&[], Vec::as_slice)
                } else {
                    &[]
                };
                let dev_bits: Vec<(u32, u32)> = dev_pairs
                    .iter()
                    .map(|&(e, o)| (canonical_f32_bits(e), canonical_f32_bits(o)))
                    .collect();
                let calinfo: CalCacheKey = (nchannel, coefs_bits.clone(), dev_bits);

                if let Some(prev) = prev_cals.get(&calinfo) {
                    measurements[idx].energy_calibration = Arc::clone(prev);
                } else {
                    let mut newcal = EnergyCalibration::new();
                    let coefs_f64: Vec<f64> = coefs.iter().map(|&c| f64::from(c)).collect();
                    let dev_f64: Vec<(f64, f64)> = dev_pairs
                        .iter()
                        .map(|&(e, o)| (f64::from(e), f64::from(o)))
                        .collect();
                    match newcal.set_full_range_fraction(nchannel, &coefs_f64, &dev_f64) {
                        Ok(()) => {
                            let arc_cal = Arc::new(newcal);
                            prev_cals.insert(calinfo, Arc::clone(&arc_cal));
                            measurements[idx].energy_calibration = arc_cal;
                        }
                        Err(e) => {
                            measurements[idx]
                                .parse_warnings
                                .push(format!("PCF FRF calibration invalid: {e}"));
                        }
                    }
                }
            }
        }

        self.measurements = measurements.into_iter().map(Arc::new).collect();
        self.cleanup_after_load(cleanup_flags::DONT_CHANGE_OR_REORDER_SAMPLES)?;

        if !self.passthrough() {
            for m in &mut self.measurements {
                Arc::make_mut(m).occupied = OccupancyStatus::Unknown;
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Arc;

    use super::*;
    use crate::date_time::{DateParseEndianType, time_from_string};
    use crate::energy_calibration::EnergyCalibration;
    use crate::spec_file::enums::{SourceType, cleanup_flags};

    #[test]
    fn pcf_roundtrip_multi_detector_and_dev_pairs() -> Result<()> {
        let mut spec = SpecFile::new();
        spec.set_uuid("01234567-89ab-cdef-0123-456789abcdef");
        spec.set_inspection("Primary");
        spec.set_lane_number(4);
        spec.set_instrument_type("PortalMonitor");
        spec.set_manufacturer("Acme");
        spec.set_instrument_model("RPM-100");
        spec.set_instrument_id("SN99");
        spec.set_measurement_location_name("Lane4");
        spec.set_remarks(vec![
            "General remark".to_owned(),
            "ItemToDetectorDistance: 250 cm".to_owned(),
            "OccupancyNumber: 12".to_owned(),
            "CargoType: Produce".to_owned(),
        ]);

        let mut cal_a = EnergyCalibration::new();
        cal_a.set_full_range_fraction(
            128,
            &[0.0, 3000.0, 5.0],
            &[(661.7, 2.5), (1460.8, -1.25)],
        )?;
        let cal_a = Arc::new(cal_a);

        let mut cal_b = EnergyCalibration::new();
        cal_b.set_polynomial(128, &[-2.0, 23.5], &[(511.0, 1.0), (2614.5, -3.0)])?;
        let cal_b = Arc::new(cal_b);

        let t0 = time_from_string(
            "2024-03-05T10:11:12.34".to_owned(),
            DateParseEndianType::MiddleEndianFirst,
        );

        for (sample, is_bg) in [(1, true), (2, false)] {
            for (det_idx, (det_name, cal)) in [("Aa1", &cal_a), ("Ba1", &cal_b)].iter().enumerate()
            {
                let mut m = Measurement::new();
                let counts: Vec<f64> = (0..128)
                    .map(|ch| (ch + sample as usize * 10 + det_idx) as f64)
                    .collect();
                m.set_gamma_counts(Some(Arc::new(counts)), 9.5, 10.0);
                m.set_neutron_counts(vec![if is_bg { 0.0 } else { 15.0 }], 10.0);
                m.set_energy_calibration(Arc::clone(cal))?;
                m.set_sample_number(sample);
                m.set_detector_name(*det_name);
                m.set_source_type(if is_bg {
                    SourceType::Background
                } else {
                    SourceType::Foreground
                });
                m.set_start_time(t0);
                m.set_title(format!(
                    "{} Survey {} Det={} Speed 2.5 m/s dx=10 dy=20 @250 cm",
                    if is_bg { "Background" } else { "Foreground" },
                    sample,
                    det_name
                ));
                m.set_remarks(vec![
                    "Description: Test plot desc".to_owned(),
                    "Source: Cs137,10uCi".to_owned(),
                ]);
                m.set_pcf_tag(b'T');
                spec.add_measurement(m, false)?;
            }
        }
        spec.cleanup_after_load(cleanup_flags::DONT_CHANGE_OR_REORDER_SAMPLES)?;

        let mut buf = Vec::new();
        assert!(spec.write_pcf(&mut buf));
        assert!(buf.len().is_multiple_of(256));

        let mut reread = SpecFile::new();
        let mut cursor = Cursor::new(&buf);
        assert!(reread.load_from_pcf(&mut cursor));

        assert_eq!(reread.uuid(), spec.uuid());
        assert_eq!(reread.inspection(), "Primary");
        assert_eq!(reread.lane_number(), 4);
        assert_eq!(reread.instrument_type(), "PortalMonitor");
        assert_eq!(reread.manufacturer(), "Acme");
        assert_eq!(reread.instrument_model(), "RPM-100");
        assert_eq!(reread.instrument_id(), "SN99");
        assert_eq!(reread.measurement_location_name(), "Lane4");
        assert!(
            reread
                .remarks()
                .iter()
                .any(|r| r == "ItemToDetectorDistance: 250 cm")
        );
        assert!(reread.remarks().iter().any(|r| r == "OccupancyNumber: 12"));
        assert!(reread.remarks().iter().any(|r| r == "CargoType: Produce"));

        assert_eq!(reread.num_measurements(), 4);
        let m0 = reread.measurement_at_index(0)?;
        assert_eq!(m0.detector_name(), "Aa1");
        assert_eq!(m0.pcf_tag(), b'T');
        assert_eq!(m0.source_type(), SourceType::Background);
        assert_eq!(m0.deviation_pairs().len(), 2);
        assert!((m0.deviation_pairs()[0].0 - 661.7).abs() < 1e-3);
        assert!((m0.deviation_pairs()[0].1 - 2.5).abs() < 1e-4);
        assert!((m0.deviation_pairs()[1].0 - 1460.8).abs() < 1e-3);
        assert!((m0.deviation_pairs()[1].1 - (-1.25)).abs() < 1e-4);
        assert!((m0.speed() - 2.5).abs() < 1e-4);
        assert!((m0.dx() - 100.0).abs() < 1e-3);
        assert!((m0.dy() - 200.0).abs() < 1e-3);
        assert_eq!(
            m0.remarks(),
            &[
                "Description: Test plot desc".to_owned(),
                "Source: Cs137,10uCi".to_owned()
            ]
        );

        let m1 = reread.measurement_at_index(1)?;
        assert_eq!(m1.detector_name(), "Ba1");
        assert_eq!(m1.deviation_pairs(), &[(511.0, 1.0), (2614.5, -3.0)]);
        assert!((reread.neutron_counts_sum() - 30.0).abs() < 1e-4);

        Ok(())
    }

    #[test]
    fn pcf_roundtrip_lower_channel_energies() -> Result<()> {
        let mut energies = Vec::with_capacity(65);
        for i in 0..=64 {
            energies.push(10.0 + (i as f64) * 20.0 + (i as f64) * (i as f64) * 0.05);
        }
        let mut cal = EnergyCalibration::new();
        cal.set_lower_channel_energy(64, energies.clone())?;
        let cal = Arc::new(cal);

        let mut spec = SpecFile::new();
        let mut m = Measurement::new();
        m.set_gamma_counts(Some(Arc::new(vec![3.0_f64; 64])), 5.0, 6.0);
        m.set_energy_calibration(cal)?;
        m.set_title("LowerEdge Foreground");
        m.set_source_type(SourceType::Foreground);
        spec.add_measurement(m, true)?;

        let (nch, lce) = spec.pcf_file_channel_info();
        assert_eq!(nch, 128); // 64 + 1 = 65 -> rounded up to multiple of 64 = 128
        assert!(lce.is_some());

        let mut buf = Vec::new();
        assert!(spec.write_pcf(&mut buf));

        let mut reread = SpecFile::new();
        let mut cursor = Cursor::new(&buf);
        assert!(reread.load_from_pcf(&mut cursor));
        assert_eq!(reread.num_measurements(), 1);
        let rm = reread.measurement_at_index(0)?;
        assert_eq!(
            rm.energy_calibration_model(),
            EnergyCalType::LowerChannelEdge
        );
        assert_eq!(rm.num_gamma_channels(), 64);
        assert!((rm.gamma_count_sum() - 192.0).abs() < 1e-4);
        if let Some(re) = rm.channel_energies() {
            assert_eq!(re.len(), energies.len());
            for (a, b) in re.iter().zip(energies.iter()) {
                assert!((a - b).abs() < 1e-4);
            }
        } else {
            return Err(SpecUtilsError::SpecFile(
                "Missing channel energies after reload".to_owned(),
            ));
        }

        Ok(())
    }

    #[test]
    fn pcf_compressed_dev_pairs_and_long_title() -> Result<()> {
        let mut cal = EnergyCalibration::new();
        cal.set_full_range_fraction(64, &[0.0, 3000.0], &[(500.0, 3.0), (1500.0, -4.0)])?;
        let cal = Arc::new(cal);

        let mut spec = SpecFile::new();
        let mut m = Measurement::new();
        m.set_gamma_counts(Some(Arc::new(vec![1.0_f64; 64])), 1.0, 1.0);
        m.set_energy_calibration(cal)?;
        m.set_detector_name("ac1"); // triggers compressed deviation pairs
        let long_title = format!("{} Det=ac1 OCC=True", "A".repeat(70));
        m.set_title(long_title.clone());
        m.set_remarks(vec![
            "Description: Long desc".to_owned(),
            "Source: Co60".to_owned(),
        ]);
        spec.add_measurement(m, true)?;

        let mut buf = Vec::new();
        assert!(spec.write_pcf(&mut buf));
        assert!(find_bytes(&buf, b"DeviationPairsInFileCompressed").is_some());

        let mut reread = SpecFile::new();
        let mut cursor = Cursor::new(&buf);
        assert!(reread.load_from_pcf(&mut cursor));
        let rm = reread.measurement_at_index(0)?;
        assert_eq!(rm.title(), long_title);
        assert_eq!(rm.deviation_pairs(), &[(500.0, 3.0), (1500.0, -4.0)]);
        assert_eq!(
            rm.remarks(),
            &[
                "Description: Long desc".to_owned(),
                "Source: Co60".to_owned()
            ]
        );

        Ok(())
    }

    #[test]
    fn pcf_load_failure_resets_and_rewinds() {
        let mut spec = SpecFile::new();
        spec.set_uuid("existing-uuid");
        let junk = b"prefix_bytes_not_a_pcf_file_at_all";
        let mut cursor = Cursor::new(&junk[..]);
        assert!(cursor.seek(SeekFrom::Start(7)).is_ok());

        assert!(!spec.load_from_pcf(&mut cursor));
        assert_eq!(cursor.position(), 7);
        assert!(spec.uuid().is_empty());
        assert_eq!(spec.num_measurements(), 0);
    }
}
