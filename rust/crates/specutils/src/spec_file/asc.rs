// Ported from: src/SpecFile_asc.cpp

//! GADRAS-lineage ASCII (`.asc`/`.ASC`) spectrum format reader and writer.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use crate::date_time::{DateParseEndianType, is_special, time_from_string, to_vax_string};
use crate::energy_calibration::{
    EnergyCalType, EnergyCalibration, fit_poly_energy_cal_from_points,
    polynomial_coef_to_fullrangefraction,
};
use crate::parse_utils::SafeLineReader;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{OccupancyStatus, SourceType, cleanup_flags};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    icontains, iequals_ascii, istarts_with, parse_float, parse_int, split, split_to_floats,
    to_lower_ascii_copy, trim, trim_copy, utf8_limit_str_size,
};
use crate::{Result, SpecUtilsError};

const SM_MIN_CHANNELS: usize = 1;
const SM_MAX_CHANNELS: usize = 131_072;
const SM_MAX_TIME: f32 = 1.0e9;
const SM_NUM_RECORD_PARAMS: usize = 10;
const SM_MIN_RECORD_CHANNELS: usize = 7;
const SM_DNDO_VALUE_WIDTH: usize = 39;
const SM_MAX_TITLE_LEN: usize = 128;

#[inline]
fn canonical_f32_bits(val: f32) -> u32 {
    if val == 0.0 {
        0.0_f32.to_bits()
    } else {
        val.to_bits()
    }
}

/// Returns `true` if `line` (trimmed) is a record delimiter (`! Record # ...` or bare `!`).
fn is_record_marker(line: &str) -> bool {
    let t = trim_copy(line);
    let Some(after_bang) = t.strip_prefix('!') else {
        return false;
    };
    let rest = trim_copy(after_bang);
    rest.is_empty() || istarts_with(&rest, "Record")
}

/// Parses a `<livetime> <realtime> <nchannels>` timing line.
fn parse_timing_line(line: &str, allow_commas: bool) -> Option<(f32, f32, usize)> {
    let tokens = split(line, if allow_commas { " \t," } else { " \t" });
    if tokens.len() != 3 {
        return None;
    }

    let lt = parse_float(&tokens[0])?;
    let rt = parse_float(&tokens[1])?;
    let nc = parse_int(&tokens[2])?;

    if nc < 0 || (nc as usize) > SM_MAX_CHANNELS {
        return None;
    }
    if !lt.is_finite()
        || !rt.is_finite()
        || lt < 0.0
        || rt < 0.0
        || lt > SM_MAX_TIME
        || rt > SM_MAX_TIME
    {
        return None;
    }

    if tokens[2].contains(['.', 'e', 'E']) {
        return None;
    }

    Some((lt, rt, nc as usize))
}

/// Splits a record title line into `(title, det_name)` using `"Det="` or `"Det:"`.
fn split_title_det_name(line: &str) -> (String, String) {
    let title = trim_copy(line);
    let lower = to_lower_ascii_copy(&title);
    let Some(det_pos) = lower.find("det=").or_else(|| lower.find("det:")) else {
        return (title, String::new());
    };

    let after_marker = &title[det_pos + 4..];
    let (det_name, after) = match after_marker.find(|c: char| !matches!(c, ' ' | '\t')) {
        Some(rel_start) => {
            let name_slice = &after_marker[rel_start..];
            let rel_end = name_slice.find([' ', '\t']).unwrap_or(name_slice.len());
            (name_slice[..rel_end].to_owned(), &name_slice[rel_end..])
        }
        None => (String::new(), ""),
    };

    let combined = format!("{} {}", trim_copy(&title[..det_pos]), trim_copy(after));
    (trim_copy(&combined), det_name)
}

/// Infers [`SourceType`] from a record title string.
fn source_type_from_title(title: &str) -> SourceType {
    if icontains(title, "Background") {
        SourceType::Background
    } else if icontains(title, "Calib") {
        SourceType::Calibration
    } else if icontains(title, "Foreground") {
        SourceType::Foreground
    } else if icontains(title, "Intrinsic") {
        SourceType::IntrinsicActivity
    } else {
        SourceType::Unknown
    }
}

/// Returns the value of the first remark starting with `label` (case-insensitive).
fn remark_value(remarks: &[String], label: &str) -> String {
    for remark in remarks {
        if istarts_with(remark, label) {
            let rest = &remark[label.len()..];
            let stripped = rest.trim_start_matches([' ', ':', '=', '\t']);
            return trim_copy(stripped);
        }
    }
    String::new()
}

/// Cleans a string for single-line ASC output: ASCII control chars become spaces, leading `'!'`
/// characters are removed, and byte length is truncated on a UTF-8 boundary to `max_bytes`.
fn clean_line(value: &str, max_bytes: usize) -> String {
    let mut cleaned: String = value
        .chars()
        .map(|c| if (c as u32) < 0x20 { ' ' } else { c })
        .collect();
    trim(&mut cleaned);
    while let Some(rest) = cleaned.strip_prefix('!') {
        cleaned = trim_copy(rest);
    }
    utf8_limit_str_size(&mut cleaned, max_bytes);
    trim(&mut cleaned);
    cleaned
}

/// Formats `value` in fixed-point notation with at least `min_decimals` digits, expanding up to
/// 12 decimals until it round-trips to the exact `f32`.
fn print_fixed(mut value: f32, min_decimals: usize) -> String {
    if !value.is_finite() {
        value = 0.0;
    }
    let mut last = String::new();
    for ndecimals in min_decimals..=12 {
        last = format!("{value:.ndecimals$}");
        if let Ok(parsed) = last.parse::<f64>()
            && parsed.abs() <= f64::from(f32::MAX)
            && (parsed as f32) == value
        {
            return last;
        }
    }
    last
}

/// Formats `value` matching C `snprintf("%*.*E", min_width, precision, value)` (explicit exponent
/// sign and at least 2 exponent digits, right-aligned to `min_width`).
fn format_c_exp_upper(value: f32, precision: usize, min_width: usize) -> String {
    let raw = format!("{value:.precision$E}");
    let formatted = if let Some(epos) = raw.find('E') {
        let mant = &raw[..epos];
        let exp_part = &raw[epos + 1..];
        let (sign, digits) = if let Some(rest) = exp_part.strip_prefix('-') {
            ('-', rest)
        } else if let Some(rest) = exp_part.strip_prefix('+') {
            ('+', rest)
        } else {
            ('+', exp_part)
        };
        if digits.len() < 2 {
            format!("{mant}E{sign}0{digits}")
        } else {
            format!("{mant}E{sign}{digits}")
        }
    } else {
        raw
    };
    if formatted.len() < min_width {
        format!("{}{formatted}", " ".repeat(min_width - formatted.len()))
    } else {
        formatted
    }
}

/// Formats `value` in exponential notation (e.g. `"3.000E+03"`), using enough precision to read
/// back the exact `f32`, right-aligned to `min_width`.
fn print_exponential(mut value: f32, min_width: usize) -> String {
    if !value.is_finite() {
        value = 0.0;
    }
    let mut last = String::new();
    for precision in 3..=8 {
        last = format_c_exp_upper(value, precision, min_width);
        if let Ok(parsed) = last.trim().parse::<f64>()
            && parsed.abs() <= f64::from(f32::MAX)
            && (parsed as f32) == value
        {
            return last;
        }
    }
    last
}

/// Formats a record parameter (`"0"` for zero/non-finite, otherwise exponential).
fn print_param(value: f32) -> String {
    if value == 0.0 || !value.is_finite() {
        "0".to_owned()
    } else {
        print_exponential(value, 0)
    }
}

/// Computes the 5 full-range-fraction energy calibration coefficients for `meas`.
fn frf_coefficients(meas: &Measurement) -> [f32; 5] {
    let mut answer = [0.0_f32; 5];
    let cal = meas.energy_calibration();
    let nchannel = meas.num_gamma_channels();
    if !cal.valid() || nchannel < 2 {
        return answer;
    }

    let coefs: Vec<f32> = match cal.cal_type() {
        EnergyCalType::FullRangeFraction => cal.coefficients().to_vec(),
        EnergyCalType::Polynomial => {
            polynomial_coef_to_fullrangefraction(cal.coefficients(), nchannel)
        }
        EnergyCalType::LowerChannelEdge => {
            let points: Vec<(f32, f32)> = cal
                .channel_energies()
                .map(|energies| {
                    energies
                        .iter()
                        .enumerate()
                        .map(|(i, &e)| ((i as f64 / nchannel as f64) as f32, e))
                        .collect()
                })
                .unwrap_or_default();

            if points.is_empty() {
                Vec::new()
            } else {
                fit_poly_energy_cal_from_points(&points, points.len().min(4)).unwrap_or_else(|_| {
                    if points.len() > 1 {
                        vec![points[0].1, points[points.len() - 1].1 - points[0].1]
                    } else {
                        Vec::new()
                    }
                })
            }
        }
        EnergyCalType::UnspecifiedUsingDefaultPolynomial | EnergyCalType::InvalidEquationType => {
            Vec::new()
        }
    };

    for (dst, &src) in answer.iter_mut().zip(coefs.iter()) {
        *dst = if src.is_finite() { src } else { 0.0 };
    }
    answer
}

/// Builds the ASC record title line, preserving source type and (when `include_det_name`)
/// detector name (`Det=<name>`).
fn record_title(meas: &Measurement, include_det_name: bool) -> String {
    let cleaned = clean_line(meas.title(), SM_MAX_TITLE_LEN);
    let (mut title, _unused_det_name) = split_title_det_name(&cleaned);

    let det_field = if include_det_name && !trim_copy(meas.detector_name()).is_empty() {
        let mut field = format!(
            "Det={}",
            clean_line(meas.detector_name(), SM_MAX_TITLE_LEN / 2)
        );
        field = field.replace(' ', "_");
        field
    } else {
        String::new()
    };

    let det_room = if det_field.is_empty() {
        0
    } else {
        det_field.len() + 1
    };
    utf8_limit_str_size(&mut title, SM_MAX_TITLE_LEN.saturating_sub(det_room));
    trim(&mut title);

    if source_type_from_title(&title) != meas.source_type() {
        let type_word = match meas.source_type() {
            SourceType::Background => " Background",
            SourceType::Calibration => " Calibration",
            SourceType::Foreground => " Foreground",
            SourceType::IntrinsicActivity => " Intrinsic Activity",
            SourceType::Unknown => "",
        };

        let mut with_type = title.clone();
        utf8_limit_str_size(
            &mut with_type,
            SM_MAX_TITLE_LEN.saturating_sub(det_room + type_word.len()),
        );
        with_type = format!("{}{type_word}", trim_copy(&with_type));
        if source_type_from_title(&with_type) == meas.source_type() {
            title = trim_copy(&with_type);
        }
    }

    if det_field.is_empty() {
        return title;
    }

    let det_last_ok = (title.len() + det_room <= 60) && !title.contains('<');
    if title.is_empty() {
        det_field
    } else if det_last_ok {
        format!("{title} {det_field}")
    } else {
        format!("{det_field} {title}")
    }
}

impl SpecFile {
    /// Loads a GADRAS-lineage ASCII (`.asc`/`.ASC`) file from disk.
    // Ported from: src/SpecFile_asc.cpp:SpecFile::load_asc_file
    pub fn load_asc_file(&mut self, filename: &str) -> bool {
        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);
        let success = self.load_from_asc(&mut reader);
        if success {
            self.filename = filename.to_owned();
        }
        success
    }

    /// Loads a GADRAS-lineage ASCII (`.asc`/`.ASC`) spectrum from a seekable stream.
    ///
    /// Handles all three ASC variants:
    /// - Format A: `<nchan> ECAL ...` with optional DNDO metadata block and `! Record #` records.
    /// - Format B: bare `<nchan>` followed by `! Record #` records.
    /// - Format C: `<nchan> <live> <real> <neutron>` followed by `<nchan>` counts.
    ///
    /// On failure, resets `self` and seeks `reader` back to its starting position.
    // Ported from: src/SpecFile_asc.cpp:SpecFile::load_from_asc
    pub fn load_from_asc<R: Read + Seek>(&mut self, reader: &mut R) -> bool {
        let Ok(orig_pos) = reader.stream_position() else {
            return false;
        };

        if self.load_from_asc_inner(reader, orig_pos).is_err() {
            self.reset();
            let _ = reader.seek(SeekFrom::Start(orig_pos));
            return false;
        }
        true
    }

    fn load_from_asc_inner<R: Read + Seek>(&mut self, reader: &mut R, orig_pos: u64) -> Result<()> {
        let eof_pos = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(orig_pos))?;
        let filesize = eof_pos.saturating_sub(orig_pos) as usize;

        if filesize < 8 {
            return Err(SpecUtilsError::SpecFile(
                "File too small to be an ASC file".to_owned(),
            ));
        }
        if filesize > 64 * 1024 * 1024 {
            return Err(SpecUtilsError::SpecFile(
                "File too large to be an ASC file".to_owned(),
            ));
        }

        let mut lines: Vec<String> = Vec::new();
        {
            let buf_reader = BufReader::new(reader);
            let mut line_reader = SafeLineReader::new(buf_reader);
            let mut line = String::new();
            while line_reader.next_line_str(&mut line, 65536)? {
                line.retain(|c| c != '\0' && c != '\x1a');
                lines.push(std::mem::take(&mut line));
                if lines.len() > 4 * 1024 * 1024 {
                    return Err(SpecUtilsError::SpecFile(
                        "Too many lines to be an ASC file".to_owned(),
                    ));
                }
            }
        }

        if lines.is_empty() {
            return Err(SpecUtilsError::SpecFile("Empty file".to_owned()));
        }

        let hdr_tokens = split(&lines[0], " \t");
        if hdr_tokens.is_empty() {
            return Err(SpecUtilsError::SpecFile("No header".to_owned()));
        }

        let is_format_a = hdr_tokens.len() >= 2
            && (iequals_ascii(&hdr_tokens[1], "ECAL") || iequals_ascii(&hdr_tokens[1], "E"));
        let is_format_c = !is_format_a && hdr_tokens.len() == 4;

        // --- Format C: plain single-column spectrum ---
        if is_format_c {
            let nchan_i = parse_int(&hdr_tokens[0])
                .ok_or_else(|| SpecUtilsError::SpecFile("Not a Format-C ASC header".to_owned()))?;
            let livetime = parse_float(&hdr_tokens[1])
                .ok_or_else(|| SpecUtilsError::SpecFile("Not a Format-C ASC header".to_owned()))?;
            let realtime = parse_float(&hdr_tokens[2])
                .ok_or_else(|| SpecUtilsError::SpecFile("Not a Format-C ASC header".to_owned()))?;
            let neutron = parse_float(&hdr_tokens[3])
                .ok_or_else(|| SpecUtilsError::SpecFile("Not a Format-C ASC header".to_owned()))?;

            if nchan_i < SM_MIN_CHANNELS as i32 || nchan_i > SM_MAX_CHANNELS as i32 {
                return Err(SpecUtilsError::SpecFile("Invalid channel count".to_owned()));
            }
            if livetime < 0.0 || realtime < 0.0 || livetime > SM_MAX_TIME || realtime > SM_MAX_TIME
            {
                return Err(SpecUtilsError::SpecFile(
                    "Invalid live/real time".to_owned(),
                ));
            }

            let nchan = nchan_i as usize;
            let mut channel_counts: Vec<f32> = Vec::with_capacity(nchan);
            let mut countssum = 0.0_f64;

            for raw_line in &lines[1..] {
                let val = trim_copy(raw_line);
                if val.is_empty() {
                    continue;
                }
                let mut vals = Vec::new();
                if !split_to_floats(&val, &mut vals) {
                    return Err(SpecUtilsError::SpecFile(
                        "Invalid channel value in Format-C ASC file".to_owned(),
                    ));
                }
                for f in vals {
                    channel_counts.push(f);
                    countssum += f64::from(f);
                }
                if channel_counts.len() > nchan {
                    return Err(SpecUtilsError::SpecFile(
                        "Format-C ASC file contained more than the declared number of channels"
                            .to_owned(),
                    ));
                }
            }

            if channel_counts.len() != nchan {
                return Err(SpecUtilsError::SpecFile(
                    "Format-C ASC file did not contain the declared number of channels".to_owned(),
                ));
            }

            let mut meas = Measurement::new();
            meas.live_time = livetime;
            meas.real_time = realtime;
            meas.gamma_count_sum = countssum;
            meas.gamma_counts = Some(Arc::new(channel_counts));
            if neutron >= 0.0 {
                meas.contained_neutron = true;
                meas.neutron_counts.push(neutron);
                meas.neutron_counts_sum = f64::from(neutron);
            }

            self.measurements.push(Arc::new(meas));
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
            return Ok(());
        }

        // --- Formats A & B: "! Record #" delimited records ---
        let mut ecal_coeffs: Vec<f32> = Vec::new();
        let mut line_idx = 1usize;
        let file_nchan: usize;

        if is_format_a {
            let hdr_nchan = parse_int(&hdr_tokens[0]).ok_or_else(|| {
                SpecUtilsError::SpecFile("Invalid ECAL header channel count".to_owned())
            })?;
            if hdr_nchan < SM_MIN_CHANNELS as i32 || hdr_nchan > SM_MAX_CHANNELS as i32 {
                return Err(SpecUtilsError::SpecFile(
                    "Invalid ECAL header channel count".to_owned(),
                ));
            }
            file_nchan = hdr_nchan as usize;

            for tok in &hdr_tokens[2..] {
                let c = parse_float(tok).ok_or_else(|| {
                    SpecUtilsError::SpecFile("Invalid ECAL coefficient".to_owned())
                })?;
                ecal_coeffs.push(c);
            }

            // Optional PCF-style DNDO metadata block
            while line_idx < lines.len() && !is_record_marker(&lines[line_idx]) {
                let raw = &lines[line_idx];
                if let Some(ann_pos) = raw.rfind("! ") {
                    let field = trim_copy(&raw[ann_pos + 2..]);
                    let value = trim_copy(&raw[..ann_pos]);
                    if !value.is_empty() {
                        if iequals_ascii(&field, "UUID") {
                            self.uuid = value;
                        } else if iequals_ascii(&field, "Manufacturer") {
                            self.manufacturer = value;
                        } else if iequals_ascii(&field, "InstrumentModel") {
                            self.instrument_model = value;
                        } else if iequals_ascii(&field, "InstrumentID") {
                            self.instrument_id = value;
                        } else if iequals_ascii(&field, "InstrumentType") {
                            self.instrument_type = value;
                        } else if iequals_ascii(&field, "MeasurementLocationName") {
                            self.measurement_location_name = value;
                        } else if iequals_ascii(&field, "MeasurementRemark") {
                            self.remarks.push(value);
                        } else if iequals_ascii(&field, "LaneNumber") {
                            if let Some(lane) = parse_int(&value)
                                && lane > 0
                            {
                                self.lane_number = lane;
                            }
                        } else if icontains(&field, "Inspection") {
                            self.inspection = value;
                        } else if icontains(&field, "Cargo") {
                            self.remarks.push(format!("CargoType: {value}"));
                        } else if value != "0" {
                            self.remarks.push(format!("{field}: {value}"));
                        }
                    }
                }
                line_idx += 1;
            }
        } else {
            if hdr_tokens.len() != 1 {
                return Err(SpecUtilsError::SpecFile("Not an ASC header".to_owned()));
            }
            let hdr_nchan = parse_int(&hdr_tokens[0]).ok_or_else(|| {
                SpecUtilsError::SpecFile("Not an ASC channel-count header".to_owned())
            })?;
            if hdr_nchan < SM_MIN_CHANNELS as i32 || hdr_nchan > SM_MAX_CHANNELS as i32 {
                return Err(SpecUtilsError::SpecFile(
                    "Not an ASC channel-count header".to_owned(),
                ));
            }
            file_nchan = hdr_nchan as usize;

            let mut peek = 1usize;
            while peek < lines.len() && trim_copy(&lines[peek]).is_empty() {
                peek += 1;
            }
            if peek >= lines.len() || !is_record_marker(&lines[peek]) {
                return Err(SpecUtilsError::SpecFile(
                    "Bare-count ASC file not followed by a record marker".to_owned(),
                ));
            }
        }

        let mut energy_cals: BTreeMap<(usize, Vec<u32>), Arc<EnergyCalibration>> = BTreeMap::new();
        let mut measurements: Vec<Measurement> = Vec::new();

        while line_idx < lines.len() {
            while line_idx < lines.len() && !is_record_marker(&lines[line_idx]) {
                if !trim_copy(&lines[line_idx]).is_empty() {
                    return Err(SpecUtilsError::SpecFile(
                        "Unexpected content between ASC records".to_owned(),
                    ));
                }
                line_idx += 1;
            }
            if line_idx >= lines.len() {
                break;
            }

            line_idx += 1; // consume the record marker
            if line_idx >= lines.len() {
                return Err(SpecUtilsError::SpecFile(
                    "Record marker at end of file".to_owned(),
                ));
            }

            let mut meas = Measurement::new();

            let title_idx = line_idx;
            let (title, det_name) = split_title_det_name(&lines[title_idx]);
            meas.source_type = source_type_from_title(&title);
            meas.title = title;
            meas.detector_name = det_name;

            let mut livetime = 0.0_f32;
            let mut realtime = 0.0_f32;
            let mut nchan = 0usize;

            let gadras_timing = if title_idx + 5 < lines.len()
                && trim_copy(&lines[title_idx + 3]).len() <= 1
                && lines[title_idx..title_idx + 5]
                    .iter()
                    .all(|l| !is_record_marker(l))
            {
                parse_timing_line(&lines[title_idx + 5], true)
            } else {
                None
            };

            if let Some((lt, rt, nc)) = gadras_timing {
                livetime = lt;
                realtime = rt;
                nchan = nc;

                let description = trim_copy(&lines[title_idx + 1]);
                let source_list = trim_copy(&lines[title_idx + 2]);
                let tag = trim_copy(&lines[title_idx + 3]);
                let date = trim_copy(&lines[title_idx + 4]);

                if !description.is_empty() {
                    meas.remarks.push(format!("Description: {description}"));
                }
                if !source_list.is_empty() {
                    meas.remarks.push(format!("Source: {source_list}"));
                }
                if let Some(&tag_byte) = tag.as_bytes().first() {
                    meas.pcf_tag = tag_byte;
                }
                if !date.is_empty() {
                    meas.start_time =
                        time_from_string(date.clone(), DateParseEndianType::MiddleEndianFirst);
                    if is_special(meas.start_time) {
                        meas.parse_warnings
                            .push(format!("Could not interpret start time '{date}'."));
                    }
                }

                line_idx = title_idx + 6;
            } else {
                line_idx = title_idx + 1;
                let mut found_timing = false;
                let mut preamble: Vec<String> = Vec::new();
                const MAX_PREAMBLE: usize = 64;
                let mut scanned = 0usize;

                while line_idx < lines.len() && scanned < MAX_PREAMBLE {
                    scanned += 1;
                    let line = &lines[line_idx];
                    if is_record_marker(line) {
                        return Err(SpecUtilsError::SpecFile(
                            "Record missing its timing line".to_owned(),
                        ));
                    }

                    if let Some((lt, rt, nc)) = parse_timing_line(line, false) {
                        livetime = lt;
                        realtime = rt;
                        nchan = nc;
                        found_timing = true;
                        line_idx += 1;
                        break;
                    }

                    let trimmed = trim_copy(line);
                    if !trimmed.is_empty() {
                        preamble.push(trimmed);
                    }
                    line_idx += 1;
                }

                if !found_timing {
                    return Err(SpecUtilsError::SpecFile(
                        "Could not find record timing line".to_owned(),
                    ));
                }

                if let Some(last_pre) = preamble.last() {
                    let t =
                        time_from_string(last_pre.clone(), DateParseEndianType::MiddleEndianFirst);
                    if !is_special(t) {
                        meas.start_time = t;
                        preamble.pop();
                    }
                }

                for pre in preamble {
                    if pre.contains(',') {
                        for part in split(&pre, ",") {
                            let p = trim_copy(&part);
                            if !p.is_empty() {
                                meas.remarks.push(p);
                            }
                        }
                    } else {
                        meas.remarks.push(pre);
                    }
                }
            }

            let mut all_vals: Vec<f32> = Vec::with_capacity(nchan + 16);
            while line_idx < lines.len() {
                if is_record_marker(&lines[line_idx]) {
                    break;
                }
                let trimmed = trim_copy(&lines[line_idx]);
                line_idx += 1;
                if trimmed.is_empty() {
                    continue;
                }

                let mut vals = Vec::new();
                if !split_to_floats(&trimmed, &mut vals) {
                    return Err(SpecUtilsError::SpecFile(
                        "Invalid channel data in ASC record".to_owned(),
                    ));
                }
                all_vals.extend(vals);

                if all_vals.len() > nchan + 4096 {
                    return Err(SpecUtilsError::SpecFile(
                        "ASC record contained too many values".to_owned(),
                    ));
                }
            }

            if all_vals.len() < nchan {
                return Err(SpecUtilsError::SpecFile(
                    "ASC record did not contain the declared number of channels".to_owned(),
                ));
            }

            if nchan < SM_MIN_RECORD_CHANNELS {
                continue;
            }

            if nchan > file_nchan {
                meas.parse_warnings.push(format!(
                    "Record channel count ({nchan}) is larger than the file-level declared channel count ({file_nchan})."
                ));
            }

            let have_params = all_vals.len() >= nchan + SM_NUM_RECORD_PARAMS;
            let counts_start = if have_params {
                SM_NUM_RECORD_PARAMS
            } else {
                all_vals.len() - nchan
            };
            let mut channel_counts: Vec<f32> = all_vals[counts_start..counts_start + nchan]
                .iter()
                .map(|&v| if v.is_finite() { v } else { 0.0 })
                .collect();

            if all_vals.len() > nchan + SM_NUM_RECORD_PARAMS {
                meas.parse_warnings.push(format!(
                    "Ignored {} values after the channel counts.",
                    all_vals.len() - nchan - SM_NUM_RECORD_PARAMS
                ));
            }

            let mut record_ecal: Vec<f32> = Vec::new();
            if have_params {
                let multiplier = all_vals[2];
                if multiplier > 0.0 && multiplier != 1.0 && multiplier.is_finite() {
                    for v in &mut channel_counts {
                        *v *= multiplier;
                    }
                }

                record_ecal.extend_from_slice(&all_vals[3..8]);

                let occupied = all_vals[8];
                if occupied > 0.5 {
                    meas.occupied = OccupancyStatus::Occupied;
                } else if occupied < -0.5 {
                    meas.occupied = OccupancyStatus::NotOccupied;
                }

                let neutrons = all_vals[9];
                if neutrons > 0.0 && neutrons.is_finite() {
                    meas.contained_neutron = true;
                    meas.neutron_counts = vec![neutrons];
                    meas.neutron_counts_sum = f64::from(neutrons);
                }
            }

            let countssum: f64 = channel_counts.iter().map(|&v| f64::from(v)).sum();
            meas.live_time = livetime;
            meas.real_time = realtime;
            meas.gamma_count_sum = countssum;
            meas.gamma_counts = Some(Arc::new(channel_counts));

            for cal_coeffs in [&record_ecal, &ecal_coeffs] {
                let mut coeffs = cal_coeffs.clone();
                while coeffs.last() == Some(&0.0) {
                    coeffs.pop();
                }

                if coeffs.len() < 2 || coeffs.iter().any(|c| !c.is_finite()) {
                    continue;
                }

                let key_bits: Vec<u32> = coeffs.iter().map(|&c| canonical_f32_bits(c)).collect();
                let key = (nchan, key_bits);

                if let Some(existing) = energy_cals.get(&key) {
                    meas.energy_calibration = Arc::clone(existing);
                    break;
                }

                let mut newcal = EnergyCalibration::new();
                if newcal.set_full_range_fraction(nchan, &coeffs, &[]).is_ok() {
                    let arc_cal = Arc::new(newcal);
                    energy_cals.insert(key, Arc::clone(&arc_cal));
                    meas.energy_calibration = arc_cal;
                    break;
                }
                meas.parse_warnings
                    .push("Failed to interpret ASC energy calibration.".to_owned());
            }

            measurements.push(meas);
        }

        if measurements.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "No spectra found in ASC file".to_owned(),
            ));
        }

        let any_neutrons = measurements.iter().any(|m| m.contained_neutron);
        if any_neutrons {
            for m in &mut measurements {
                if !m.contained_neutron {
                    m.contained_neutron = true;
                    m.neutron_counts = vec![0.0];
                    m.neutron_counts_sum = 0.0;
                }
            }
        }

        let mut det_names: BTreeSet<String> = measurements
            .iter()
            .map(|m| m.detector_name.clone())
            .collect();

        if det_names.len() == 2 && det_names.contains("") {
            if let Some(det_name) = det_names.iter().next_back().cloned() {
                for m in &mut measurements {
                    if m.detector_name.is_empty() {
                        m.detector_name = det_name.clone();
                    }
                }
            }
            det_names.remove("");
        }

        let mixed_names = det_names.len() > 1 && det_names.contains("");
        let mut sample_num = 1i32;
        let mut detectors_seen: BTreeSet<String> = BTreeSet::new();
        for i in 0..measurements.len() {
            let name = measurements[i].detector_name.clone();
            let unnamed_boundary = mixed_names
                && i > 0
                && (name.is_empty() || measurements[i - 1].detector_name.is_empty());
            if detectors_seen.contains(&name) || unnamed_boundary {
                sample_num += 1;
                detectors_seen.clear();
            }
            measurements[i].sample_number = sample_num;
            detectors_seen.insert(name);
        }

        // Stable sort by (sample_number, detector_name).
        measurements.sort_by(|lhs, rhs| {
            lhs.sample_number
                .cmp(&rhs.sample_number)
                .then_with(|| lhs.detector_name.cmp(&rhs.detector_name))
        });

        self.measurements = measurements.into_iter().map(Arc::new).collect();
        self.cleanup_after_load(cleanup_flags::DONT_CHANGE_OR_REORDER_SAMPLES)?;

        Ok(())
    }

    /// Writes all spectra in this [`SpecFile`] in GADRAS-lineage ASCII (`.asc`) format.
    // Ported from: src/SpecFile_asc.cpp:SpecFile::write_asc
    pub fn write_asc<W: Write>(&self, output: &mut W) -> bool {
        self.write_asc_inner(output).is_ok()
    }

    fn write_asc_inner<W: Write>(&self, output: &mut W) -> Result<()> {
        const EOL: &str = "\r\n";

        let mut meass: Vec<&Measurement> = Vec::new();
        let mut extra_neutrons: BTreeMap<i32, f64> = BTreeMap::new();
        let mut gamma_det_names: BTreeSet<&str> = BTreeSet::new();
        let mut max_nchannel = 0usize;

        for m in &self.measurements {
            match &m.gamma_counts {
                Some(gc) if gc.len() >= SM_MIN_RECORD_CHANNELS => {
                    meass.push(m.as_ref());
                    gamma_det_names.insert(m.detector_name.as_str());
                    max_nchannel = max_nchannel.max(gc.len());
                }
                _ => {
                    if m.contained_neutron {
                        *extra_neutrons.entry(m.sample_number).or_insert(0.0) +=
                            m.neutron_counts_sum;
                    }
                }
            }
        }

        if meass.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "No gamma spectra to write to ASC.".to_owned(),
            ));
        }

        let record_cals: Vec<[f32; 5]> = meass.iter().map(|m| frf_coefficients(m)).collect();

        let has_calibration = |coefs: &[f32; 5]| coefs[1..].iter().any(|&c| c != 0.0);
        let header_cal = if record_cals.iter().all(has_calibration) {
            record_cals[0]
        } else {
            [0.0_f32; 5]
        };

        write!(output, "{:>6} ECAL", max_nchannel as i32)?;
        for &coef in &header_cal {
            let formatted = format!("{coef:.2}");
            let token = if formatted.len() <= 10 {
                formatted.as_str()
            } else {
                "0.00"
            };
            write!(output, " {token}")?;
        }
        write!(output, "{EOL}")?;

        // DNDO file-level metadata block
        const DNDO_LABELS: [&str; 6] = [
            "ItemDescription",
            "CargoType",
            "ItemToDetectorDistance",
            "OccupancyNumber",
            "Occupancy number",
            "MeasurementCoordinates",
        ];
        let remark = self
            .remarks
            .iter()
            .find(|r| !DNDO_LABELS.iter().any(|lbl| istarts_with(r, lbl)))
            .map_or("", String::as_str);

        let mut coordinates = remark_value(&self.remarks, "MeasurementCoordinates");
        if self.has_gps_info() {
            let lat = self.mean_latitude();
            let lon = self.mean_longitude();
            for ndecimals in (3..=7).rev() {
                coordinates = format!("{lat:.ndecimals$},{lon:.ndecimals$}");
                if coordinates.len() <= 16 {
                    break;
                }
            }
        }

        let int16_str = |value: i32| value.clamp(0, 32767).to_string();

        let item_dist_str = remark_value(&self.remarks, "ItemToDetectorDistance");
        let item_dist = parse_int(&item_dist_str).unwrap_or(0);

        let dndo_lines: [(String, &str); 14] = [
            (clean_line(&self.uuid, 36), "UUID"),
            (clean_line(&self.inspection, 16), "DNDO%Inspection"),
            (int16_str(self.lane_number), "LaneNumber"),
            (clean_line(remark, 26), "MeasurementRemark"),
            (clean_line(&self.instrument_type, 28), "InstrumentType"),
            (clean_line(&self.manufacturer, 28), "Manufacturer"),
            (clean_line(&self.instrument_model, 18), "InstrumentModel"),
            (clean_line(&self.instrument_id, 18), "InstrumentID"),
            (
                clean_line(&remark_value(&self.remarks, "ItemDescription"), 20),
                "ItemDescription",
            ),
            (
                clean_line(&self.measurement_location_name, 16),
                "MeasurementLocationName",
            ),
            (clean_line(&coordinates, 16), "MeasurementCoordinates"),
            (int16_str(item_dist), "ItemToDetectorDistance"),
            (
                int16_str(self.occupancy_number_from_remarks()),
                "OccupancyNumber",
            ),
            (
                clean_line(&remark_value(&self.remarks, "CargoType"), 16),
                "DNDOCargo",
            ),
        ];

        let have_dndo_info = dndo_lines
            .iter()
            .any(|(val, _)| !val.is_empty() && val != "0");

        if have_dndo_info {
            for (val, label) in &dndo_lines {
                let mut padded = val.as_bytes().to_vec();
                padded.resize(SM_DNDO_VALUE_WIDTH, b' ');
                output.write_all(&padded)?;
                write!(output, "! {label}{EOL}")?;
            }
        }

        fn line_or_space(s: &str) -> &str {
            if s.is_empty() { " " } else { s }
        }
        let valid_time = |t: f32| {
            if t.is_finite() && t > 0.0 {
                t.min(SM_MAX_TIME)
            } else {
                0.0
            }
        };

        let multi_det = gamma_det_names.len() > 1;
        for (index, &meas) in meass.iter().enumerate() {
            write!(output, "! Record # {}{EOL}", index + 1)?;
            let title = record_title(meas, multi_det);
            write!(output, "{}{EOL}", line_or_space(&title))?;
            let desc = clean_line(
                &remark_value(&meas.remarks, "Description:"),
                SM_MAX_TITLE_LEN,
            );
            write!(output, "{}{EOL}", line_or_space(&desc))?;
            let src = clean_line(&remark_value(&meas.remarks, "Source:"), SM_MAX_TITLE_LEN);
            write!(output, "{}{EOL}", line_or_space(&src))?;

            let tag_b = meas.pcf_tag;
            let tag = if tag_b > b' ' && tag_b <= b'~' && tag_b != b'!' {
                tag_b as char
            } else {
                ' '
            };
            write!(output, "{tag}{EOL}")?;

            if !is_special(meas.start_time) {
                write!(output, "{}", to_vax_string(meas.start_time))?;
            }
            write!(output, "{EOL}")?;

            let Some(ref counts) = meas.gamma_counts else {
                continue;
            };
            write!(
                output,
                "{} {} {}{EOL}",
                print_fixed(valid_time(meas.live_time), 2),
                print_fixed(valid_time(meas.real_time), 2),
                counts.len()
            )?;

            let ecal = &record_cals[index];
            let occupancy = match meas.occupied {
                OccupancyStatus::Occupied => 1.0_f32,
                OccupancyStatus::NotOccupied => -1.0_f32,
                OccupancyStatus::Unknown => 0.0_f32,
            };
            let mut neutron_sum = if meas.contained_neutron {
                meas.neutron_counts_sum
            } else {
                0.0
            };
            if let Some(extra) = extra_neutrons.remove(&meas.sample_number) {
                neutron_sum += extra;
            }
            let neutrons = neutron_sum as f32;

            let params: [f32; SM_NUM_RECORD_PARAMS] = [
                0.0, 0.0, 0.0, ecal[0], ecal[1], ecal[2], ecal[3], ecal[4], occupancy, neutrons,
            ];
            for (i, &p) in params.iter().enumerate() {
                if i != 0 {
                    output.write_all(b" ")?;
                }
                write!(output, "{}", print_param(p))?;
            }
            write!(output, "{EOL}")?;

            let mut integral = true;
            let mut any_negative = false;
            for &y in counts.iter() {
                integral = integral && y.is_finite() && y.abs() <= 1.0e8_f32 && y == y.round();
                any_negative = any_negative || y < 0.0;
            }
            let exponential_width = if any_negative { 11usize } else { 10usize };

            let mut line_len = 0usize;
            for (i, &raw_y) in counts.iter().enumerate() {
                let y = if raw_y.is_finite() {
                    raw_y.clamp(-3.0e38_f32, 3.0e38_f32)
                } else {
                    0.0
                };
                let last = i + 1 == counts.len();

                if integral {
                    let value = (y.round() as i64).to_string();
                    output.write_all(value.as_bytes())?;
                    line_len += value.len() + 1;
                    if last || line_len > 76 {
                        output.write_all(EOL.as_bytes())?;
                        line_len = 0;
                    } else {
                        output.write_all(b" ")?;
                    }
                } else {
                    let value = format!(" {}", print_exponential(y, exponential_width - 1));
                    output.write_all(value.as_bytes())?;
                    line_len += value.len();
                    if last || line_len >= 80 {
                        output.write_all(EOL.as_bytes())?;
                        line_len = 0;
                    }
                }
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
    use crate::date_time::{DateParseEndianType, TimePoint, is_special, time_from_string};
    use crate::energy_calibration::EnergyCalibration;
    use crate::spec_file::enums::{OccupancyStatus, SourceType, cleanup_flags};
    use crate::string_algo::{istarts_with, starts_with};

    #[test]
    fn asc_write_and_read_back() -> Result<()> {
        // Mirrors unit_tests/test_spec_file_roundtrip.cpp: "ASC write and read back"
        let mut spec = SpecFile::new();
        spec.set_uuid("01234567-89ab-cdef-0123-456789abcdef");
        spec.set_inspection("Primary");
        spec.set_lane_number(3);
        spec.set_instrument_type("PortalMonitor");
        spec.set_manufacturer("Acme");
        spec.set_instrument_model("RPM-9000");
        spec.set_instrument_id("SN1234");
        spec.set_measurement_location_name("Gate 3");
        spec.set_remarks(vec![
            "Some remark".to_owned(),
            "ItemDescription: Truck".to_owned(),
            "CargoType: Bananas".to_owned(),
            "OccupancyNumber: 7".to_owned(),
        ]);

        let mut poly_cal = EnergyCalibration::new();
        poly_cal.set_polynomial(1024, &[-1.25, 2.937_713, 1.2e-5], &[])?;
        let poly_cal = Arc::new(poly_cal);

        let mut frf_cal = EnergyCalibration::new();
        frf_cal.set_full_range_fraction(1024, &[3.5, 3001.237, -10.5, 1.25, 0.5], &[])?;
        let frf_cal = Arc::new(frf_cal);

        let det_names = ["Aa1", "Ba1"];
        let start = time_from_string(
            "2024-03-05T10:11:12.34".to_owned(),
            DateParseEndianType::MiddleEndianFirst,
        );

        for sample in 1..=3_i32 {
            for (det, &det_name) in det_names.iter().enumerate() {
                let non_integer = sample == 3 && det == 1;
                let mut counts = vec![0.0_f32; 1024];
                for (i, slot) in counts.iter_mut().enumerate() {
                    let mut v = ((7 * i + 13 * det + 101 * (sample as usize)) % 1000) as f32;
                    if non_integer {
                        v = 0.123 * v - 1.5;
                    }
                    *slot = v;
                }

                let mut m = Measurement::new();
                m.set_gamma_counts(
                    Some(Arc::new(counts)),
                    299.987 + sample as f32,
                    300.0123 + sample as f32,
                );
                m.set_neutron_counts(
                    vec![(10 * (sample - 1) + det as i32) as f32],
                    299.987 + sample as f32,
                );
                m.set_energy_calibration(Arc::clone(if det == 0 { &poly_cal } else { &frf_cal }))?;
                m.set_sample_number(sample);
                m.set_detector_name(det_name);
                m.set_source_type(if sample == 1 {
                    SourceType::Background
                } else {
                    SourceType::Foreground
                });
                m.set_title(if sample == 1 {
                    String::new()
                } else {
                    format!("Survey {sample}")
                });
                let offset_us = i64::from(300 * (sample - 1)) * 1_000_000;
                m.set_start_time(TimePoint::from_micros(start.as_micros() + offset_us));
                m.set_remarks(vec![
                    "Description: Inject run, test".to_owned(),
                    "Source: Cs137,100uCi{26,10}".to_owned(),
                ]);
                m.set_pcf_tag(if sample == 2 { b'T' } else { 0 });
                m.set_occupancy_status(if sample == 1 {
                    OccupancyStatus::NotOccupied
                } else {
                    OccupancyStatus::Occupied
                });
                spec.add_measurement(m, false)?;
            }
        }
        spec.cleanup_after_load(cleanup_flags::DONT_CHANGE_OR_REORDER_SAMPLES)?;
        assert_eq!(spec.num_measurements(), 6);

        let mut out_bytes = Vec::new();
        assert!(spec.write_asc(&mut out_bytes));
        let asc =
            String::from_utf8(out_bytes).map_err(|e| SpecUtilsError::SpecFile(e.to_string()))?;

        assert!(istarts_with(&asc, "  1024 ECAL "));
        assert!(asc.contains("Primary                                ! DNDO%Inspection\r\n"));
        assert!(asc.contains(
            "\r\n! Record # 1\r\nBackground Det=Aa1\r\nInject run, test\r\nCs137,100uCi{26,10}\r\n \r\n05-Mar-2024 10:11:12.34\r\n"
        ));
        assert!(asc.contains("! Record # 6\r\nSurvey 3 Foreground Det=Ba1\r\n"));
        assert!(!asc.contains("! Record # 7"));

        let mut reread = SpecFile::new();
        let mut cursor = Cursor::new(asc.as_bytes());
        assert!(reread.load_from_asc(&mut cursor));

        assert_eq!(reread.uuid(), spec.uuid());
        assert_eq!(reread.inspection(), "Primary");
        assert_eq!(reread.lane_number(), 3);
        assert_eq!(reread.instrument_type(), "PortalMonitor");
        assert_eq!(reread.manufacturer(), "Acme");
        assert_eq!(reread.instrument_model(), "RPM-9000");
        assert_eq!(reread.instrument_id(), "SN1234");
        assert_eq!(reread.measurement_location_name(), "Gate 3");
        for remark in spec.remarks() {
            assert_eq!(reread.remarks().iter().filter(|r| *r == remark).count(), 1);
        }

        assert_eq!(reread.num_measurements(), spec.num_measurements());
        for i in 0..spec.num_measurements() {
            let orig = spec.measurement_at_index(i)?;
            let back = reread.measurement_at_index(i)?;
            let expected_title = if orig.title().is_empty() {
                "Background".to_owned()
            } else {
                format!("{} Foreground", orig.title())
            };
            assert_eq!(back.title(), expected_title);
            assert_eq!(back.sample_number(), orig.sample_number());
            assert_eq!(back.detector_name(), orig.detector_name());
            assert_eq!(back.source_type(), orig.source_type());
            assert_eq!(back.occupied(), orig.occupied());
            assert_eq!(back.pcf_tag(), orig.pcf_tag());
            assert!((back.live_time() - orig.live_time()).abs() <= orig.live_time().abs() * 2.5e-7);
            assert!((back.real_time() - orig.real_time()).abs() <= orig.real_time().abs() * 2.5e-7);
            assert_eq!(back.start_time(), orig.start_time());
            assert!(back.contained_neutron());
            assert_eq!(back.neutron_counts_sum(), orig.neutron_counts_sum());
            assert_eq!(back.remarks(), orig.remarks());

            let (Some(orig_c), Some(back_c)) = (orig.gamma_counts(), back.gamma_counts()) else {
                return Err(SpecUtilsError::SpecFile("Missing gamma counts".to_owned()));
            };
            assert_eq!(back_c.len(), orig_c.len());
            for (&oc, &bc) in orig_c.iter().zip(back_c.iter()) {
                let diff = (f64::from(oc) - f64::from(bc)).abs();
                assert!(diff / f64::from(oc).abs().max(1.0) < 2.5e-7);
            }

            let (Some(orig_e), Some(back_e)) = (orig.channel_energies(), back.channel_energies())
            else {
                return Err(SpecUtilsError::SpecFile(
                    "Missing channel energies".to_owned(),
                ));
            };
            assert_eq!(orig_e.len(), back_e.len());
            for (&oe, &be) in orig_e.iter().zip(back_e.iter()) {
                assert!((f64::from(oe) - f64::from(be)).abs() < 0.01);
            }
        }

        let mut rewritten_bytes = Vec::new();
        assert!(reread.write_asc(&mut rewritten_bytes));
        let rewritten = String::from_utf8(rewritten_bytes)
            .map_err(|e| SpecUtilsError::SpecFile(e.to_string()))?;
        assert_eq!(rewritten, asc);

        Ok(())
    }

    #[test]
    fn asc_record_parameters_interpreted_like_gadras() -> Result<()> {
        let asc = "     8 ECAL 0.00 3000.00 0.00 0.00 0.00\r\n\
                   ! Record # 1\r\n\
                   Foreground Det: Aa1\r\n\
                   Some description\r\n\
                   Cs137,1uCi\r\n\
                   K\r\n\
                   01-Feb-2020 01:02:03.45\r\n\
                   10.00 12.00 8\r\n\
                   0 0 2.000E+00 1.000E+00 1.500E+03 0 0 0 1.000E+00 4.200E+01\r\n\
                   1 2 3 4 5 6 7 8\r\n\
                   ! Record # 2\r\n\
                   Background Det: Aa1\r\n\
                    \r\n\
                    \r\n\
                    \r\n\
                   \r\n\
                   20.00 20.00 8\r\n\
                   0 0 0 0 0 0 0 0 -1.000E+00 0\r\n\
                   1 1 1 1 1 1 1 1\r\n";

        let mut spec = SpecFile::new();
        let mut cursor = Cursor::new(asc.as_bytes());
        assert!(spec.load_from_asc(&mut cursor));
        assert_eq!(spec.num_measurements(), 2);

        let fore = spec.measurement_at_index(0)?;
        let back = spec.measurement_at_index(1)?;

        assert_eq!(fore.title(), "Foreground");
        assert_eq!(fore.detector_name(), "Aa1");
        assert_eq!(fore.source_type(), SourceType::Foreground);
        assert_eq!(fore.sample_number(), 1);
        assert_eq!(fore.pcf_tag(), b'K');
        assert_eq!(
            fore.remarks(),
            &[
                "Description: Some description".to_owned(),
                "Source: Cs137,1uCi".to_owned()
            ]
        );
        assert_eq!(
            fore.start_time(),
            time_from_string(
                "2020-02-01T01:02:03.45".to_owned(),
                DateParseEndianType::MiddleEndianFirst
            )
        );
        assert_eq!(fore.live_time(), 10.0);
        assert_eq!(fore.real_time(), 12.0);
        assert!((fore.gamma_count_sum() - 72.0).abs() < 1e-4);
        assert_eq!(fore.occupied(), OccupancyStatus::Occupied);
        assert!(fore.contained_neutron());
        assert!((fore.neutron_counts_sum() - 42.0).abs() < 1e-4);
        if let Some(e) = fore.channel_energies() {
            assert!((e[e.len() - 1] - 1501.0).abs() < 1e-3);
        }

        assert_eq!(back.title(), "Background");
        assert_eq!(back.source_type(), SourceType::Background);
        assert_eq!(back.sample_number(), 2);
        assert_eq!(back.pcf_tag(), 0);
        assert!(back.remarks().is_empty());
        assert!(is_special(back.start_time()));
        assert!((back.gamma_count_sum() - 8.0).abs() < 1e-4);
        assert_eq!(back.occupied(), OccupancyStatus::NotOccupied);
        assert!(back.contained_neutron());
        assert_eq!(back.neutron_counts_sum(), 0.0);
        if let Some(e) = back.channel_energies() {
            assert!((e[e.len() - 1] - 3000.0).abs() < 1e-3);
        }

        let gadras_titles = "8\r\n\
                             ! Record # 1\r\n\
                             Survey 1 Det=Ab2 Foreground @250cm\r\n\
                              \r\n \r\n \r\n\r\n\
                             10.00, 12.00, 8\r\n\
                             0 0 0 0 0 0 0 0 0 0\r\n\
                             1 2 3 4 5 6 7 8 9 10\r\n";
        let mut titles = SpecFile::new();
        let mut tcursor = Cursor::new(gadras_titles.as_bytes());
        assert!(titles.load_from_asc(&mut tcursor));
        assert_eq!(titles.num_measurements(), 1);
        let survey = titles.measurement_at_index(0)?;
        assert_eq!(survey.detector_name(), "Ab2");
        assert_eq!(survey.title(), "Survey 1 Foreground @250cm");
        assert_eq!(survey.source_type(), SourceType::Foreground);
        assert_eq!(survey.live_time(), 10.0);
        assert!((survey.gamma_count_sum() - 36.0).abs() < 1e-4);
        assert_eq!(survey.parse_warnings().len(), 1);

        Ok(())
    }

    #[test]
    fn asc_titles_keep_source_type_and_detector_name() -> Result<()> {
        let mut cal = EnergyCalibration::new();
        cal.set_full_range_fraction(64, &[0.0, 3000.0], &[])?;
        let cal = Arc::new(cal);

        let mut spec = SpecFile::new();
        let titles = [
            ("x".repeat(140), SourceType::Background),
            ("Recalibrated item".to_owned(), SourceType::Foreground),
            ("Cs137 Det: 7".to_owned(), SourceType::Foreground),
            (
                format!("{} Background", "z".repeat(110)),
                SourceType::Background,
            ),
        ];

        for (i, (title, st)) in titles.iter().enumerate() {
            let mut m = Measurement::new();
            m.set_gamma_counts(Some(Arc::new(vec![1.0_f32; 64])), 1.0, 1.0);
            m.set_energy_calibration(Arc::clone(&cal))?;
            m.set_title(title.clone());
            m.set_source_type(*st);
            m.set_detector_name(format!("Det {i}"));
            m.set_sample_number(1);
            spec.add_measurement(m, false)?;
        }
        spec.cleanup_after_load(cleanup_flags::DONT_CHANGE_OR_REORDER_SAMPLES)?;

        let mut out_bytes = Vec::new();
        assert!(spec.write_asc(&mut out_bytes));
        let asc =
            String::from_utf8(out_bytes).map_err(|e| SpecUtilsError::SpecFile(e.to_string()))?;

        assert!(asc.contains("\r\nDet=Det_0 xxxx"));
        assert!(asc.contains("\r\nCs137 Foreground Det=Det_2\r\n"));

        let mut reread = SpecFile::new();
        let mut cursor = Cursor::new(asc.as_bytes());
        assert!(reread.load_from_asc(&mut cursor));
        assert_eq!(reread.num_measurements(), 4);

        let first = reread.measurement_at_index(0)?;
        assert_eq!(first.source_type(), SourceType::Background);
        assert_eq!(first.detector_name(), "Det_0");
        assert!(starts_with(first.title(), "xxxx"));
        assert!(first.title().len() < 128);

        let second = reread.measurement_at_index(1)?;
        assert_eq!(second.title(), "Recalibrated item");
        assert_eq!(second.source_type(), SourceType::Calibration);

        let third = reread.measurement_at_index(2)?;
        assert_eq!(third.title(), "Cs137 Foreground");
        assert_eq!(third.detector_name(), "Det_2");

        let last = reread.measurement_at_index(3)?;
        assert_eq!(last.source_type(), SourceType::Background);
        assert_eq!(last.detector_name(), "Det_3");
        assert!(istarts_with(last.title(), "zzzz"));

        Ok(())
    }

    #[test]
    fn asc_records_keep_samples_and_format_c() -> Result<()> {
        let make_asc = |title_dates: &[(&str, &str)]| -> String {
            let mut asc = "8\r\n".to_owned();
            for (i, &(t, d)) in title_dates.iter().enumerate() {
                asc.push_str(&format!(
                    "! Record # {}\r\n{t}\r\n \r\n \r\n \r\n{d}\r\n1.00 1.00 8\r\n0 0 0 0 0 0 0 0 0 0\r\n1 1 1 1 1 1 1 1\r\n",
                    i + 1
                ));
            }
            asc
        };

        let load = |asc: &str| -> Vec<(i32, String)> {
            let mut spec = SpecFile::new();
            let mut cursor = Cursor::new(asc.as_bytes());
            assert!(spec.load_from_asc(&mut cursor));
            spec.measurements()
                .iter()
                .map(|m| {
                    (
                        m.sample_number(),
                        format!("{}:{}", m.detector_name(), m.title()),
                    )
                })
                .collect()
        };

        assert_eq!(
            load(&make_asc(&[("Background", ""), ("Foreground Det=Aa1", "")])),
            vec![
                (1, "Aa1:Background".to_owned()),
                (2, "Aa1:Foreground".to_owned())
            ]
        );
        assert_eq!(
            load(&make_asc(&[
                ("Background", ""),
                ("Foreground Det=Aa1", ""),
                ("Foreground Det=Ba1", "")
            ])),
            vec![
                (1, ":Background".to_owned()),
                (2, "Aa1:Foreground".to_owned()),
                (2, "Ba1:Foreground".to_owned())
            ]
        );
        assert_eq!(
            load(&make_asc(&[
                ("Foreground Det=Ba1", "01-Feb-2020 01:00:05.00"),
                ("Foreground Det=Aa1", "01-Feb-2020 01:00:06.00"),
                ("Background Det=Ba1", "01-Feb-2020 00:00:00.00"),
                ("Background Det=Aa1", "01-Feb-2020 00:00:01.00")
            ])),
            vec![
                (1, "Aa1:Foreground".to_owned()),
                (1, "Ba1:Foreground".to_owned()),
                (2, "Aa1:Background".to_owned()),
                (2, "Ba1:Background".to_owned())
            ]
        );

        // Format C: <nchan> <live> <real> -1
        let fmt_c = "8 12.5 15.0 -1\n1\n2\n3\n4\n5\n6\n7\n8\n";
        let mut fc = SpecFile::new();
        let mut ccursor = Cursor::new(fmt_c.as_bytes());
        assert!(fc.load_from_asc(&mut ccursor));
        assert_eq!(fc.num_measurements(), 1);
        let m = fc.measurement_at_index(0)?;
        assert_eq!(m.num_gamma_channels(), 8);
        assert_eq!(m.live_time(), 12.5);
        assert_eq!(m.real_time(), 15.0);
        assert!(!m.contained_neutron());
        assert!((m.gamma_count_sum() - 36.0).abs() < 1e-4);

        // Failure resets and rewinds
        let bad = b"prefix_bad_asc_content_here";
        let mut bcursor = Cursor::new(&bad[..]);
        assert!(bcursor.seek(SeekFrom::Start(6)).is_ok());
        assert!(!fc.load_from_asc(&mut bcursor));
        assert_eq!(bcursor.position(), 6);
        assert_eq!(fc.num_measurements(), 0);

        Ok(())
    }
}
