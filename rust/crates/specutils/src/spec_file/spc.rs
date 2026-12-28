// Ported from: src/SpecFile_spc.cpp

//! ORTEC binary (integer & float) and IAEA/identiFINDER ASCII SPC spectrum parsers and writers.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use chrono::{Datelike, Timelike};

use crate::date_time::{DateParseEndianType, TimePoint, is_special, time_from_string};
use crate::energy_calibration::{
    EnergyCalType, EnergyCalibration, fullrangefraction_coef_to_polynomial,
};
use crate::location::{GeographicPoint, LocationState, StateType};
use crate::parse_utils::{
    conventional_lat_and_long_strs_to_flt, dose_units_usv_per_h, float_to_i32, float_to_u32,
    read_le_f32, read_le_f64, read_le_i16, read_le_u16, safe_get_line, write_le_f32, write_le_f64,
    write_le_i16, write_le_u16, write_le_u32,
};
use crate::serial_to_detector_model::{
    DetectorModel, detective_model_from_serial, guess_detective_model_from_serial,
};
use crate::spec_file::SpecFile;
use crate::spec_file::analysis::{DetectorAnalysis, DetectorAnalysisResult};
use crate::spec_file::enums::{DetectorType, SpcBinaryType, cleanup_flags};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    icontains, iequals_ascii, ireplace_all, is_c_space, istarts_with, parse_double_bytes,
    parse_float, parse_float_bytes, parse_int, split, split_to_floats, starts_with, trim,
    trim_copy,
};

#[inline]
fn is_ascii_alnum_or_space(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b' '
}

#[inline]
fn is_ascii_alnum_space_or_period(b: u8) -> bool {
    b == b'.' || is_ascii_alnum_or_space(b)
}

/// Removes leading NULs that may directly follow a report-block heading (e.g.
/// `"Found Nuclides\0Cs137"`), then truncates at the NUL that ends the block.
fn truncate_at_block_nul(block: &[u8]) -> &[u8] {
    let Some(start) = block.iter().position(|&b| b != 0) else {
        return &[];
    };
    let rest = &block[start..];
    match rest.iter().position(|&b| b == 0) {
        Some(end) => &rest[..end],
        None => rest,
    }
}

/// Returns true if the (trimmed) line starts with a number, including an optional sign or
/// decimal point (e.g. `"-5"`, `"+3"`, `".5"`, `"-.5"`).
fn starts_with_number(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut pos = 0usize;
    if pos < bytes.len() && matches!(bytes[pos], b'-' | b'+') {
        pos += 1;
    }
    if pos < bytes.len() && bytes[pos] == b'.' {
        pos += 1;
    }
    pos < bytes.len() && bytes[pos].is_ascii_digit()
}

/// IAEA block labels that represent items to put into `SpecFile::remarks`.
const NS_IAEA_COMMENT_LABELS: &[&str] = &[
    "Comment",
    "AcquisitionMode",
    "CrystalType",
    "Confidence",
    "MinDoseRate",
    "MaxDoseRate",
    "AvgDoseRate",
    "MinNeutrons",
    "MaxNeutrons",
    "BuiltInSrcType",
    "BuiltInSrcActivity",
    "HousingType",
    "GMType",
    "He3Pressure",
    "He3Length",
    "He3Diameter",
    "ModMaterial",
    "ModVolume",
    "ModThickness",
    "LastSourceStabTime",
    "LastSourceStabFG",
    "LastCalibTime",
    "LastCalibSource",
    "LastCalibFG",
    "LastCalibFWHM",
    "LastCalibTemp",
    "StabilType",
    "StartupStatus",
    "TemperatureBoard",
    "TemperatureBoardRange",
    "BatteryVoltage",
    "Uptime",
    "DoseRateMax20min",
    "BackgroundSubtraction",
    "FWHMCCoeff",
    "ROI",
    "CalibPoint",
    "NeutronAlarm",
    "GammaDetector",
    "NeutronDetector",
    "SurveyId",
    "EventNumber",
    "Configuration",
];

/// IAEA block labels that represent information to put into `SpecFile::component_versions`.
const NS_IAEA_VERSION_LABELS: &[&str] = &[
    "Hardware",
    "TemplateLibraryVersion",
    "NativeAlgorithmVersion",
    "ApiVersion",
    "Firmware",
    "Operating System",
    "Application",
    "SoftwareVersion",
];

fn pad_iaea_prefix(label: &str) -> String {
    let mut out = if label.len() >= 22 {
        let mut end = 22;
        while end > 0 && !label.is_char_boundary(end) {
            end -= 1;
        }
        label[..end].to_owned()
    } else {
        let mut s = String::with_capacity(24);
        s.push_str(label);
        while s.len() < 22 {
            s.push(' ');
        }
        s
    };
    out.push_str(": ");
    out
}

fn print_to_iaea_datetime(t: TimePoint) -> String {
    let Some(dt) = t.to_naive_datetime() else {
        return "00.00.0000 00:00:00".to_owned();
    };
    format!(
        "{:02}.{:02}.{:04} {:02}:{:02}:{:02}",
        dt.day(),
        dt.month(),
        dt.year(),
        dt.hour(),
        dt.minute(),
        dt.second()
    )
}

fn float_to_i64(val: f32) -> i64 {
    if val.is_nan() || val.is_infinite() {
        return 0;
    }
    let rounded = val.round();
    if rounded.abs() >= 9_223_372_036_854_775_808.0_f32 {
        return if rounded.is_sign_negative() {
            i64::MIN
        } else {
            i64::MAX
        };
    }
    rounded as i64
}

fn format_c_sci_9(val: f32) -> String {
    if !val.is_finite() {
        return format!("{val}");
    }
    let s = format!("{val:.9e}");
    let Some(e_pos) = s.find('e') else {
        return s;
    };
    let mantissa = &s[..e_pos];
    let exp_str = &s[e_pos + 1..];
    let (sign, digits) = if let Some(rest) = exp_str.strip_prefix('-') {
        ('-', rest)
    } else if let Some(rest) = exp_str.strip_prefix('+') {
        ('+', rest)
    } else {
        ('+', exp_str)
    };
    if digits.len() == 1 {
        format!("{mantissa}e{sign}0{digits}")
    } else {
        format!("{mantissa}e{sign}{digits}")
    }
}

/// Finds the first occurrence of `needle` in `haystack`.
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Mimics `std::stringstream strm(val); strm >> f; strm >> units;` for dose rate lines.
fn parse_sstream_f32_and_units(s: &str) -> Option<(f32, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && is_c_space(bytes[i]) {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let start = i;
    if matches!(bytes[i], b'+' | b'-') {
        i += 1;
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
    let num: f32 = s[start..i].parse().ok()?;
    if !num.is_finite() {
        return None;
    }

    let mut u_start = i;
    while u_start < bytes.len() && is_c_space(bytes[u_start]) {
        u_start += 1;
    }
    let mut u_end = u_start;
    while u_end < bytes.len() && !is_c_space(bytes[u_end]) {
        u_end += 1;
    }
    Some((num, &s[u_start..u_end]))
}

fn find_colon_info_pos(line: &str) -> (Option<usize>, Option<usize>) {
    let colonpos = line.find(':');
    let info_pos = colonpos.and_then(|cp| {
        line[cp..]
            .find(|c: char| c != ':' && c != ' ')
            .map(|rel| cp + rel)
    });
    (colonpos, info_pos)
}

fn bytes_to_lossy_string(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn write_zero_pad<W: Write>(output: &mut W, pos: &mut usize, target: usize) -> std::io::Result<()> {
    const ZEROS: [u8; 128] = [0u8; 128];
    while *pos < target {
        let chunk = (target - *pos).min(ZEROS.len());
        output.write_all(&ZEROS[..chunk])?;
        *pos += chunk;
    }
    Ok(())
}

fn write_fixed_zero_padded<W: Write>(
    output: &mut W,
    pos: &mut usize,
    data: &[u8],
    width: usize,
) -> std::io::Result<()> {
    let copy_len = data.len().min(width);
    output.write_all(&data[..copy_len])?;
    *pos += copy_len;
    let remaining = width - copy_len;
    if remaining > 0 {
        let target = *pos + remaining;
        write_zero_pad(output, pos, target)?;
    }
    Ok(())
}

impl SpecFile {
    /// Loads either a binary ORTEC `.spc` or an IAEA/identiFINDER ASCII `.spc` file from disk.
    // Ported from: src/SpecFile_spc.cpp:SpecFile::load_spc_file
    pub fn load_spc_file(&mut self, filename: &str) -> bool {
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

        let is_binary = firstbyte[0] == 0x01;
        if !is_binary && !firstbyte[0].is_ascii_alphabetic() {
            return false;
        }

        let loaded = if is_binary {
            self.load_from_binary_spc(&mut reader)
        } else {
            self.load_from_iaea_spc(&mut reader)
        };

        if loaded {
            self.filename = filename.to_owned();
        }
        loaded
    }

    /// Loads an IAEA/identiFINDER ASCII `.spc` spectrum from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_spc.cpp:SpecFile::load_from_iaea_spc
    pub fn load_from_iaea_spc<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: std::result::Result<(), ()> = {
            let mut reader = BufReader::new(&mut *input);
            (|| -> std::result::Result<(), ()> {
                let mut analysis: Option<DetectorAnalysis> = None;
                let mut meas = Measurement::new();

                let mut det_length = String::new();
                let mut det_diameter = String::new();
                let mut gamma_det = String::new();

                let mut line_bytes = Vec::new();
                let mut length: i32 = -1;
                let mut linenum: i32 = 0;
                let mut nnotrecognized: i32 = 0;
                let mut tested_first_line = false;
                let mut calibcoeff_poly: Vec<f32> = Vec::new();
                let mut channel_counts: Option<Vec<f32>> = None;

                const MAX_LEN: usize = 1024 * 1024;

                loop {
                    let sol_pos = reader.stream_position().map_err(|_| ())?;
                    let read_ok =
                        safe_get_line(&mut reader, &mut line_bytes, MAX_LEN).map_err(|_| ())?;
                    if !read_ok {
                        break;
                    }
                    if line_bytes.len() >= MAX_LEN - 1 {
                        return Err(());
                    }

                    let mut line = bytes_to_lossy_string(&line_bytes);
                    trim(&mut line);

                    if line.is_empty() {
                        continue;
                    }

                    if !tested_first_line {
                        tested_first_line = true;
                        let lb = line.as_bytes();
                        let b3 = lb.get(3).copied().unwrap_or(0);
                        if lb.len() < 3
                            || !lb[0].is_ascii_alphanumeric()
                            || !lb[1].is_ascii_alphanumeric()
                            || !lb[2].is_ascii_alphanumeric()
                            || !(lb[0] != lb[1] || lb[0] != lb[2] || lb[2] != b3)
                        {
                            return Err(());
                        }
                    }

                    let (colonpos, mut info_pos) = find_colon_info_pos(&line);

                    // Support `realtime=609.475` style lines.
                    if colonpos.is_none()
                        && info_pos.is_none()
                        && let Some(equalpos) = line.find('=')
                    {
                        let lb = line.as_bytes();
                        if equalpos > 0
                            && (equalpos + 1) < lb.len()
                            && lb[equalpos - 1].is_ascii_alphabetic()
                            && lb[equalpos + 1].is_ascii_digit()
                            && lb.iter().all(|&b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'=' | b'.')
                            })
                        {
                            info_pos = Some(equalpos + 1);
                        }
                    }

                    let mut is_remark = false;
                    for &label in NS_IAEA_COMMENT_LABELS {
                        if istarts_with(&line, label) {
                            is_remark = true;
                            if let Some(ip) = info_pos {
                                let mut remark = format!("{label} : {}", &line[ip..]);
                                trim(&mut remark);
                                self.remarks.push(remark);

                                // Re-read "AvgDoseRate" into Measurement::dose_rate later on,
                                // while keeping it in remarks alongside min/max dose rate.
                                if iequals_ascii(label, "AvgDoseRate") {
                                    is_remark = false;
                                }
                            }
                            break;
                        }
                    }

                    let mut is_version = false;
                    for &label in NS_IAEA_VERSION_LABELS {
                        if istarts_with(&line, label) {
                            is_version = true;
                            if let Some(ip) = info_pos {
                                self.component_versions
                                    .push((label.to_owned(), line[ip..].to_owned()));
                            }
                            break;
                        }
                    }

                    if is_version {
                        // Already recorded in component_versions.
                    } else if is_remark {
                        if istarts_with(&line, "GammaDetector")
                            && let Some(ip) = info_pos
                        {
                            gamma_det = line[ip..].to_owned();
                        }
                    } else if istarts_with(&line, "SpectrumName") {
                        if let Some(ip) = info_pos {
                            let info = &line[ip..];
                            if icontains(info, "ident") || icontains(info, "Field") {
                                if icontains(info, "R500") {
                                    if icontains(info, "LG") || icontains(info, "LaBr") {
                                        self.detector_type = DetectorType::IdentiFinderR500LaBr;
                                    } else if icontains(info, "ULCS") || icontains(info, "NaI") {
                                        self.detector_type = DetectorType::IdentiFinderR500NaI;
                                    }
                                } else if icontains(info, "LaBr") {
                                    if self.instrument_model.is_empty() {
                                        self.instrument_model = "IdentiFINDER-LaBr3".to_owned();
                                    }
                                    self.detector_type = DetectorType::IdentiFinderLaBr3;
                                } else if icontains(info, "400 T1") || icontains(info, "400 T2") {
                                    if self.instrument_model.is_empty() {
                                        self.instrument_model = "identiFINDER-T".to_owned();
                                    }
                                    self.detector_type = DetectorType::IdentiFinderTungsten;
                                } else {
                                    if self.instrument_model.is_empty() {
                                        self.instrument_model = "identiFINDER".to_owned();
                                    }
                                    self.detector_type = DetectorType::IdentiFinderUnknown;
                                }
                            } else if icontains(&line, "Raider") {
                                self.detector_type = DetectorType::MicroRaider;
                                if self.instrument_model.is_empty() {
                                    self.instrument_model = "MicroRaider".to_owned();
                                }
                                if self.manufacturer.is_empty() {
                                    self.manufacturer = "FLIR".to_owned();
                                }
                            }
                        }
                    } else if istarts_with(&line, "DetectorType") {
                        // Recognized tag (value currently unused in C++).
                    } else if istarts_with(&line, "DetectorLength") {
                        if let Some(ip) = info_pos {
                            det_length = line[ip..].to_owned();
                        }
                    } else if istarts_with(&line, "DetectorDiameter") {
                        if let Some(ip) = info_pos {
                            det_diameter = line[ip..].to_owned();
                        }
                    } else if istarts_with(&line, "XUnit") {
                        if let Some(ip) = info_pos
                            && !istarts_with(&line[ip..], "keV")
                        {
                            meas.parse_warnings
                                .push(format!("Unexpected x-unit: {}", &line[ip..]));
                        }
                    } else if istarts_with(&line, "YUnit") {
                        // Ignored.
                    } else if istarts_with(&line, "Length") {
                        if let Some(ip) = info_pos {
                            length = parse_int(&line[ip..]).unwrap_or(0);
                        }
                    } else if istarts_with(&line, "SubSpcNum") {
                        let sub_spc_num = match info_pos {
                            Some(ip) => parse_int(&line[ip..]).unwrap_or(0),
                            None => 1,
                        };
                        if sub_spc_num > 1 {
                            return Err(());
                        }
                    } else if istarts_with(&line, "StartSubSpc")
                        || istarts_with(&line, "StopSubSpc")
                    {
                        // Ignored.
                    } else if istarts_with(&line, "Realtime") {
                        if let Some(ip) = info_pos {
                            meas.real_time = f64::from(parse_float(&line[ip..]).unwrap_or(0.0));
                        }
                    } else if istarts_with(&line, "Livetime")
                        || istarts_with(&line, "Liveime")
                        || istarts_with(&line, "Lifetime")
                    {
                        if let Some(ip) = info_pos {
                            meas.live_time = f64::from(parse_float(&line[ip..]).unwrap_or(0.0));
                        }
                    } else if istarts_with(&line, "Deadtime") || istarts_with(&line, "FastChannel")
                    {
                        // Ignored.
                    } else if istarts_with(&line, "Starttime") {
                        if let Some(ip) = info_pos {
                            meas.start_time = time_from_string(
                                line[ip..].to_owned(),
                                DateParseEndianType::MiddleEndianFirst,
                            );
                        }
                    } else if istarts_with(&line, "Stoptime") {
                        // Ignored.
                    } else if istarts_with(&line, "NeutronCounts")
                        || istarts_with(&line, "SumNeutrons")
                    {
                        let mut num_neut = 0.0_f64;
                        if let Some(ip) = info_pos {
                            num_neut = f64::from(parse_float(&line[ip..]).unwrap_or(0.0));
                            if meas.neutron_counts.is_empty() {
                                meas.neutron_counts.push(num_neut);
                            } else {
                                meas.neutron_counts[0] += num_neut;
                            }
                        }
                        meas.neutron_counts_sum += num_neut;
                        meas.contained_neutron = true;
                    } else if starts_with(&line, "CalibCoeff") {
                        let mut a = 0.0_f32;
                        let mut b = 0.0_f32;
                        let mut c = 0.0_f32;
                        let mut d = 0.0_f32;
                        let apos = line.find("a=");
                        let bpos = line.find("b=");
                        let cpos = line.find("c=");
                        let dpos = line.find("d=");
                        let limit = line.len().saturating_sub(2);
                        let have_a = apos.is_some_and(|p| p < limit);
                        let have_b = bpos.is_some_and(|p| p < limit);
                        let have_c = cpos.is_some_and(|p| p < limit);
                        let have_d = dpos.is_some_and(|p| p < limit);

                        if have_a && let Some(p) = apos {
                            a = parse_float(&line[p + 2..]).unwrap_or(0.0);
                        }
                        if have_b && let Some(p) = bpos {
                            b = parse_float(&line[p + 2..]).unwrap_or(0.0);
                        }
                        if have_c && let Some(p) = cpos {
                            c = parse_float(&line[p + 2..]).unwrap_or(0.0);
                        }
                        if have_d && let Some(p) = dpos {
                            d = parse_float(&line[p + 2..]).unwrap_or(0.0);
                        }

                        if have_c && have_d && (a != 0.0 || b != 0.0 || c != 0.0) {
                            calibcoeff_poly = vec![d, c, b, a];
                        } else if have_b && have_c && c != 0.0 {
                            calibcoeff_poly = vec![b, c];
                        }
                    } else if starts_with(&line, "caloff=")
                        || starts_with(&line, "calfact=")
                        || starts_with(&line, "calfact2=")
                        || starts_with(&line, "calfact3=")
                    {
                        if let Some(equal_pos) = line.find('=') {
                            let coef_order = if starts_with(&line, "calfact=") {
                                1usize
                            } else if starts_with(&line, "calfact2=") {
                                2usize
                            } else if starts_with(&line, "calfact3=") {
                                3usize
                            } else {
                                0usize
                            };
                            let val_str = trim_copy(&line[equal_pos + 1..]);
                            if let Some(val) = parse_float(&val_str) {
                                if calibcoeff_poly.len() <= coef_order {
                                    calibcoeff_poly.resize(coef_order + 1, 0.0);
                                }
                                if calibcoeff_poly[coef_order] == 0.0 {
                                    calibcoeff_poly[coef_order] = val;
                                }
                            }
                        }
                    } else if istarts_with(&line, "NuclideID1")
                        || istarts_with(&line, "NuclideID2")
                        || istarts_with(&line, "NuclideID3")
                        || istarts_with(&line, "NuclideID4")
                    {
                        if let Some(ip) = info_pos {
                            let ana = analysis.get_or_insert_with(DetectorAnalysis::new);
                            let mut res = DetectorAnalysisResult::new();
                            let raw_info = &line[ip..];
                            let mut info = raw_info.to_owned();
                            let delim = info.find(' ');
                            if delim == Some(1)
                                && let Some(&b0) = info.as_bytes().first()
                                && (b0.is_ascii_digit() || b0 == b'-')
                            {
                                res.id_confidence = info[..1].to_owned();
                                info = info[1..].to_owned();
                                trim(&mut info);

                                let d2 = info.find([' ', '.']);
                                let nuctype = match d2 {
                                    Some(d) => &info[..d],
                                    None => info.as_str(),
                                };
                                if istarts_with(nuctype, "Ann")
                                    || istarts_with(nuctype, "Nuc")
                                    || istarts_with(nuctype, "NORM")
                                    || istarts_with(nuctype, "Ind")
                                    || istarts_with(nuctype, "Cal")
                                    || istarts_with(nuctype, "x")
                                    || istarts_with(nuctype, "med")
                                    || istarts_with(nuctype, "cos")
                                    || istarts_with(nuctype, "bac")
                                    || istarts_with(nuctype, "TENORM")
                                    || istarts_with(nuctype, "bre")
                                {
                                    let Some(d) = d2 else {
                                        return Err(());
                                    };
                                    res.nuclide_type = nuctype.to_owned();
                                    res.nuclide = info[d..].to_owned();
                                    trim(&mut res.nuclide);
                                    if let Some(stripped) = res.nuclide.strip_prefix('.') {
                                        res.nuclide = stripped.to_owned();
                                        trim(&mut res.nuclide);
                                        res.nuclide_type.push('.');
                                    }
                                    res.remark = raw_info.to_owned();
                                } else {
                                    res.nuclide = raw_info.to_owned();
                                }
                            } else {
                                res.nuclide = raw_info.to_owned();
                            }
                            ana.results.push(res);
                        }
                    } else if istarts_with(&line, "IDLibrary") {
                        let Some(ip) = info_pos else {
                            return Err(());
                        };
                        let ana = analysis.get_or_insert_with(DetectorAnalysis::new);
                        ana.remarks.push(format!("Library: {}", &line[ip..]));
                    } else if istarts_with(&line, "SpectrumText") {
                        // Ignored.
                    } else if istarts_with(&line, "SerialNumber") {
                        if let Some(ip) = info_pos {
                            self.instrument_id = line[ip..].to_owned();
                        }
                    } else if istarts_with(&line, "UUID") {
                        if let Some(ip) = info_pos {
                            self.uuid = line[ip..].to_owned();
                        }
                    } else if istarts_with(&line, "Manufacturer") {
                        if let Some(ip) = info_pos {
                            self.manufacturer = line[ip..].to_owned();
                        }
                    } else if istarts_with(&line, "ModelNumber") {
                        if let Some(ip) = info_pos {
                            self.instrument_model = line[ip..].to_owned();
                        }
                    } else if istarts_with(&line, "OperatorInformation") {
                        let Some(ip) = info_pos else {
                            return Err(());
                        };
                        self.measurement_operator = line[ip..].to_owned();
                    } else if istarts_with(&line, "GPSValid") {
                        if icontains(&line, "no")
                            && let Some(existing) = &meas.location
                            && existing.geo_location.is_some()
                        {
                            if existing.speed.is_nan()
                                && existing.relative_location.is_none()
                                && existing.orientation.is_none()
                            {
                                meas.location = None;
                            } else {
                                let mut loc = (**existing).clone();
                                loc.geo_location = None;
                                meas.location = Some(Arc::new(loc));
                            }
                        }
                    } else if istarts_with(&line, "GPS") {
                        let Some(ip) = info_pos else {
                            return Err(());
                        };
                        let gps_sub = &line[ip..];
                        if let Some(pos) = gps_sub.find('/') {
                            // Keep '.' so decimal seconds (e.g., "19.3 N") reach the parser intact.
                            let cleaned: String = gps_sub
                                .bytes()
                                .map(|b| {
                                    if b.is_ascii_alphanumeric() || b == b'.' {
                                        b as char
                                    } else {
                                        ' '
                                    }
                                })
                                .collect();
                            let latstr = trim_copy(&cleaned[..pos]);
                            let lonstr = trim_copy(&cleaned[pos + 1..]);
                            if let Some((lat, lon)) =
                                conventional_lat_and_long_strs_to_flt(&latstr, &lonstr)
                            {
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
                                meas.location = Some(Arc::new(loc));
                            }
                        } else {
                            meas.parse_warnings
                                .push("Couldnt parse lat/lon.".to_owned());
                        }
                    } else if istarts_with(&line, "DeviceId") {
                        let Some(ip) = info_pos else {
                            return Err(());
                        };
                        self.instrument_id = line[ip..].to_owned();
                        trim(&mut self.instrument_id);
                    } else if istarts_with(&line, "DoseRate") || istarts_with(&line, "AvgDoseRate")
                    {
                        if let Some(ip) = info_pos {
                            let val = trim_copy(&line[ip..]);
                            if let Some((dose, units)) = parse_sstream_f32_and_units(&val) {
                                meas.dose_rate = f64::from(dose);
                                if !units.is_empty() {
                                    match dose_units_usv_per_h(units.as_bytes()) {
                                        Ok(factor) => meas.dose_rate *= factor,
                                        Err(_) => meas.parse_warnings.push(format!(
                                            "Failed to read dose units '{units}', assuming uSv/h"
                                        )),
                                    }
                                }
                            } else {
                                meas.parse_warnings
                                    .push(format!("Failed to read dose '{val}'"));
                            }
                        }
                    } else if istarts_with(&line, "Nuclide0")
                        || istarts_with(&line, "Nuclide1")
                        || istarts_with(&line, "Nuclide2")
                        || istarts_with(&line, "Nuclide3")
                    {
                        let currentpos = reader.stream_position().map_err(|_| ())?;
                        let (strengthline, classline, confidenceline) = {
                            let mut s_bytes = Vec::new();
                            let mut c_bytes = Vec::new();
                            let mut cf_bytes = Vec::new();
                            let _ = safe_get_line(&mut reader, &mut s_bytes, MAX_LEN);
                            let _ = safe_get_line(&mut reader, &mut c_bytes, MAX_LEN);
                            let _ = safe_get_line(&mut reader, &mut cf_bytes, MAX_LEN);
                            let s_line = bytes_to_lossy_string(&s_bytes);
                            let c_line = bytes_to_lossy_string(&c_bytes);
                            let cf_line = bytes_to_lossy_string(&cf_bytes);

                            let (_, s_ip) = find_colon_info_pos(&s_line);
                            let (_, c_ip) = find_colon_info_pos(&c_line);
                            let (_, cf_ip) = find_colon_info_pos(&cf_line);

                            if let (Some(sip), Some(cip), Some(cfip)) = (s_ip, c_ip, cf_ip)
                                && istarts_with(&s_line, "Strength")
                                && istarts_with(&c_line, "Class")
                                && istarts_with(&cf_line, "Confidence")
                            {
                                (
                                    s_line[sip..].to_owned(),
                                    c_line[cip..].to_owned(),
                                    cf_line[cfip..].to_owned(),
                                )
                            } else {
                                reader.seek(SeekFrom::Start(currentpos)).map_err(|_| ())?;
                                (String::new(), String::new(), String::new())
                            }
                        };

                        let Some(ip) = info_pos else {
                            return Err(());
                        };
                        let ana = analysis.get_or_insert_with(DetectorAnalysis::new);
                        let mut res = DetectorAnalysisResult::new();
                        res.nuclide = line[ip..].to_owned();
                        res.nuclide_type = classline;
                        res.id_confidence = confidenceline;
                        if !strengthline.is_empty() {
                            res.remark = format!("Strength {strengthline}");
                        }
                        ana.results.push(res);
                    } else if starts_with_number(&line) && (linenum - nnotrecognized) > 1 {
                        if channel_counts.as_ref().is_some_and(|c| !c.is_empty()) {
                            let warning = "Multiple spectra elements found in IAEA SPC file - combining into single spectrum.";
                            if !meas.parse_warnings.iter().any(|w| w == warning) {
                                meas.parse_warnings.push(warning.to_owned());
                            }
                        }

                        reader.seek(SeekFrom::Start(sol_pos)).map_err(|_| ())?;
                        let mut line_pos = sol_pos;

                        while safe_get_line(&mut reader, &mut line_bytes, 64 * 1024 * 16)
                            .map_err(|_| ())?
                        {
                            let mut num_line = bytes_to_lossy_string(&line_bytes);
                            trim(&mut num_line);

                            if num_line.is_empty()
                                && let Some(ref counts) = channel_counts
                                && length >= 0
                                && counts.len() == length as usize
                            {
                                // Skip trailing numeric lines (e.g. extra zeros after blank line)
                                // while preserving any subsequent non-numeric header lines.
                                if !reader.fill_buf().map_err(|_| ())?.is_empty() {
                                    let mut pos = reader.stream_position().map_err(|_| ())?;
                                    while safe_get_line(&mut reader, &mut line_bytes, 64 * 1024)
                                        .map_err(|_| ())?
                                    {
                                        let mut tail_line = bytes_to_lossy_string(&line_bytes);
                                        trim(&mut tail_line);
                                        if !tail_line.is_empty() && !starts_with_number(&tail_line)
                                        {
                                            reader.seek(SeekFrom::Start(pos)).map_err(|_| ())?;
                                            break;
                                        }
                                        pos = reader.stream_position().map_err(|_| ())?;
                                    }
                                }
                                break;
                            }

                            if !num_line.is_empty() && !starts_with_number(&num_line) {
                                reader.seek(SeekFrom::Start(line_pos)).map_err(|_| ())?;
                                break;
                            }

                            let mut linefloats = Vec::new();
                            split_to_floats(&num_line, &mut linefloats);
                            for f in &mut linefloats {
                                if !f.is_finite() {
                                    *f = 0.0;
                                }
                            }

                            match channel_counts {
                                None => channel_counts = Some(linefloats),
                                Some(ref mut existing) => existing.extend(linefloats),
                            }

                            if channel_counts
                                .as_ref()
                                .is_some_and(|c| c.len() > 64 * 1024 + 1)
                            {
                                return Err(());
                            }

                            let peek_buf = reader.fill_buf().map_err(|_| ())?;
                            if let Some(&next_b) = peek_buf.first()
                                && !next_b.is_ascii_digit()
                            {
                                line_pos = reader.stream_position().map_err(|_| ())?;
                            }
                        }

                        if length > 1
                            && let Some(ref mut counts) = channel_counts
                            && (length as usize) != counts.len()
                        {
                            let is_power_of_two = (length as u32).is_power_of_two();
                            if is_power_of_two && length >= 1024 && (length as usize) < counts.len()
                            {
                                meas.parse_warnings.push(format!(
                                    "Reducing channel counts in IAEA SPC file to specified length from {} read, to {length}",
                                    counts.len()
                                ));
                                counts.truncate(length as usize);
                            } else if length > 0 {
                                return Err(());
                            }
                        }
                    } else {
                        if linenum == 0
                            && !line.is_empty()
                            && line.as_bytes().iter().any(|&b| (b & 0x80) != 0)
                        {
                            return Err(());
                        }
                        if istarts_with(&line, "TSA,") {
                            return Err(());
                        }
                        if istarts_with(&line, "RADDATA://G0/") {
                            return Err(());
                        }
                        nnotrecognized += 1;
                        if nnotrecognized > 15 && nnotrecognized >= linenum {
                            return Err(());
                        }
                    }

                    linenum += 1;
                }

                if let Some(counts) = channel_counts {
                    meas.gamma_count_sum = counts.iter().map(|&a| f64::from(a)).sum();
                    meas.gamma_counts =
                        Some(Arc::new(counts.into_iter().map(f64::from).collect()));
                }

                if let Some(ref gc) = meas.gamma_counts
                    && gc.len() > 2
                    && !calibcoeff_poly.is_empty()
                {
                    let mut newcal = EnergyCalibration::new();
                    let calib_f64: Vec<f64> =
                        calibcoeff_poly.iter().map(|&c| f64::from(c)).collect();
                    match newcal.set_polynomial(gc.len(), &calib_f64, &[]) {
                        Ok(()) => meas.energy_calibration = Arc::new(newcal),
                        Err(e) => meas
                            .parse_warnings
                            .push(format!("Energy cal provided invalid: {e}")),
                    }
                }

                if !self.uuid.is_empty() && self.uuid.len() < 5 && !self.instrument_id.is_empty() {
                    self.uuid = format!("{}/{}", self.instrument_id, self.uuid);
                }

                if meas.gamma_counts.as_ref().is_none_or(|c| c.len() < 9) {
                    return Err(());
                }

                if meas.real_time > 0.0 && (meas.live_time <= 0.0 || !meas.live_time.is_finite()) {
                    meas.live_time = meas.real_time;
                }
                if meas.live_time > 0.0 && (meas.real_time <= 0.0 || !meas.real_time.is_finite()) {
                    meas.real_time = meas.live_time;
                }

                if self.detector_type == DetectorType::IdentiFinderUnknown {
                    if (icontains(&det_length, "51") && icontains(&det_diameter, "35"))
                        || (icontains(&gamma_det, "51") && icontains(&gamma_det, "35"))
                    {
                        self.detector_type = DetectorType::IdentiFinderNG;
                    } else if (icontains(&det_length, "38") && icontains(&det_diameter, "30"))
                        || (icontains(&gamma_det, "38") && icontains(&gamma_det, "30"))
                    {
                        self.detector_type = DetectorType::IdentiFinder;
                    } else if icontains(&det_length, "30") && icontains(&det_diameter, "30") {
                        self.detector_type = DetectorType::IdentiFinderLaBr3;
                    } else if icontains(&det_length, "21") && icontains(&det_diameter, "23") {
                        self.detector_type = DetectorType::IdentiFinderTungsten;
                    }
                }

                self.measurements.push(Arc::new(meas));
                self.detectors_analysis = analysis.map(Arc::new);
                self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                    .map_err(|_| ())?;
                Ok(())
            })()
        };

        if result.is_err() {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            return false;
        }

        true
    }

    /// Writes selected samples and detectors as an IAEA/identiFINDER ASCII SPC file.
    // Ported from: src/SpecFile_spc.cpp:SpecFile::write_ascii_spc
    pub fn write_ascii_spc<W: Write>(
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
        let Some(counts) = summed.gamma_counts() else {
            return false;
        };
        if counts.is_empty() {
            return false;
        }

        let write_res: std::io::Result<()> = (|| {
            let spec_name = if !summed.title().is_empty() {
                summed.title()
            } else {
                &self.filename
            };
            write!(output, "{}{spec_name}\r\n", pad_iaea_prefix("SpectrumName"))?;
            write!(output, "{}keV\r\n", pad_iaea_prefix("XUnit"))?;
            write!(output, "{}\r\n", pad_iaea_prefix("YUnit"))?;
            write!(output, "{}{}\r\n", pad_iaea_prefix("Length"), counts.len())?;
            write!(output, "{}1\r\n", pad_iaea_prefix("SubSpcNum"))?;
            write!(output, "{}0\r\n", pad_iaea_prefix("StartSubSpc"))?;
            write!(output, "{}0\r\n", pad_iaea_prefix("StopSubSpc"))?;

            let mut ncomment = 0usize;
            let mut printed_fwhm_coeff = false;
            for remark in &self.remarks {
                let mut used = false;
                for &label in NS_IAEA_COMMENT_LABELS {
                    let prefix = format!("{label} : ");
                    if istarts_with(remark, &prefix) {
                        write!(
                            output,
                            "{}{}\r\n",
                            pad_iaea_prefix(label),
                            &remark[prefix.len()..]
                        )?;
                        printed_fwhm_coeff |= iequals_ascii(label, "FWHMCCoeff");
                        used = true;
                        break;
                    }
                }
                if !used {
                    ncomment += 1;
                    write!(output, "{}{remark}\r\n", pad_iaea_prefix("Comment"))?;
                }
            }
            if ncomment == 0 {
                write!(output, "{}\r\n", pad_iaea_prefix("Comment"))?;
            }

            if summed.real_time > 0.0 {
                write!(
                    output,
                    "{}{:.3}\r\n",
                    pad_iaea_prefix("Realtime"),
                    summed.real_time
                )?;
            }
            if summed.live_time > 0.0 {
                write!(
                    output,
                    "{}{:.3}\r\n",
                    pad_iaea_prefix("Livetime"),
                    summed.live_time
                )?;
            }
            if summed.real_time > 0.0 && summed.live_time > 0.0 {
                write!(
                    output,
                    "{}{:.3}\r\n",
                    pad_iaea_prefix("Deadtime"),
                    summed.real_time - summed.live_time
                )?;
            }

            for (comp_name, comp_ver) in &self.component_versions {
                if NS_IAEA_VERSION_LABELS.contains(&comp_name.as_str()) {
                    write!(output, "{}{comp_ver}\r\n", pad_iaea_prefix(comp_name))?;
                }
            }

            if !is_special(summed.start_time) {
                write!(
                    output,
                    "{}{}\r\n",
                    pad_iaea_prefix("Starttime"),
                    print_to_iaea_datetime(summed.start_time)
                )?;

                if sample_nums_used.len() == 1 && det_nums.len() == 1 {
                    let intsec = summed.real_time.trunc();
                    let fracsec = summed.real_time - intsec;
                    let intsec_i = i64::from(float_to_i32(intsec));
                    let nmicro = (1.0e6_f64 * fracsec + 0.5_f64).floor();
                    let nmicro_i = float_to_i64(nmicro as f32);
                    let endtime = TimePoint(
                        summed
                            .start_time
                            .as_micros()
                            .saturating_add(intsec_i.saturating_mul(1_000_000))
                            .saturating_add(nmicro_i),
                    );
                    write!(
                        output,
                        "{}{}\r\n",
                        pad_iaea_prefix("StopTime"),
                        print_to_iaea_datetime(endtime)
                    )?;
                }
            }

            if summed.contained_neutron {
                let neut_sum_f = summed.neutron_counts_sum.round() as f32;
                let neut_sum_i = float_to_i64(neut_sum_f);
                write!(
                    output,
                    "{}{neut_sum_i}\r\n",
                    pad_iaea_prefix("NeutronCounts")
                )?;
            }

            let nchannel = counts.len();
            let calcoefs = match summed.energy_calibration.cal_type() {
                EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                    summed.energy_calibration.coefficients().to_vec()
                }
                EnergyCalType::FullRangeFraction => fullrangefraction_coef_to_polynomial(
                    summed.energy_calibration.coefficients(),
                    nchannel,
                ),
                EnergyCalType::LowerChannelEdge | EnergyCalType::InvalidEquationType => Vec::new(),
            };

            let a = calcoefs.get(3).copied().unwrap_or(0.0);
            let b = calcoefs.get(2).copied().unwrap_or(0.0);
            let c = calcoefs.get(1).copied().unwrap_or(0.0);
            let d = calcoefs.first().copied().unwrap_or(0.0);
            write!(
                output,
                "{}a={} b={} c={} d={}\r\n",
                pad_iaea_prefix("CalibCoeff"),
                format_c_sci_9(a as f32),
                format_c_sci_9(b as f32),
                format_c_sci_9(c as f32),
                format_c_sci_9(d as f32)
            )?;

            if !printed_fwhm_coeff {
                write!(
                    output,
                    "{}a=0.000000000E+000 b=0.000000000E+000 c=0.000000000E+000 d=0.000000000E+000\r\n",
                    pad_iaea_prefix("FWHMCCoeff")
                )?;
            }

            if !self.instrument_id.is_empty() {
                write!(
                    output,
                    "{}{}\r\n",
                    pad_iaea_prefix("SerialNumber"),
                    self.instrument_id
                )?;
                write!(
                    output,
                    "{}{}\r\n",
                    pad_iaea_prefix("DeviceId"),
                    self.instrument_id
                )?;
            }

            let mut uuid = self.uuid.as_str();
            if !self.instrument_id.is_empty() {
                let prefix = format!("{}/", self.instrument_id);
                if istarts_with(uuid, &prefix) {
                    uuid = &uuid[prefix.len()..];
                }
            }
            if !uuid.is_empty() {
                write!(output, "{}{uuid}\r\n", pad_iaea_prefix("UUID"))?;
            }

            if !self.manufacturer.is_empty() {
                write!(
                    output,
                    "{}{}\r\n",
                    pad_iaea_prefix("Manufacturer"),
                    self.manufacturer
                )?;
            }
            if !self.instrument_model.is_empty() {
                write!(
                    output,
                    "{}{}\r\n",
                    pad_iaea_prefix("ModelNumber"),
                    self.instrument_model
                )?;
            }
            if !self.measurement_operator.is_empty() {
                write!(
                    output,
                    "{}{}\r\n",
                    pad_iaea_prefix("OperatorInformation"),
                    self.measurement_operator
                )?;
            }

            if summed.has_gps_info() {
                write!(output, "{}yes\r\n", pad_iaea_prefix("GPSValid"))?;
                write!(
                    output,
                    "{}{},{}\r\n",
                    pad_iaea_prefix("GPS"),
                    summed.latitude(),
                    summed.longitude()
                )?;
            }

            if let Some(ref ana) = self.detectors_analysis
                && !ana.results.is_empty()
            {
                for (i, res) in ana.results.iter().enumerate() {
                    if !res.nuclide.is_empty() && !res.nuclide_type.is_empty() {
                        write!(
                            output,
                            "{}{}\r\n",
                            pad_iaea_prefix(&format!("Nuclide{i}")),
                            res.nuclide
                        )?;
                        if istarts_with(&res.remark, "Strength ") {
                            write!(
                                output,
                                "{}{}\r\n",
                                pad_iaea_prefix(&format!("Strength{i}")),
                                res.nuclide
                            )?;
                        } else {
                            write!(output, "{}\r\n", pad_iaea_prefix(&format!("Strength{i}")))?;
                        }
                        write!(
                            output,
                            "{}{}\r\n",
                            pad_iaea_prefix(&format!("Class{i}")),
                            res.nuclide_type
                        )?;
                        write!(
                            output,
                            "{}{}\r\n",
                            pad_iaea_prefix(&format!("Confidence{i}")),
                            res.id_confidence
                        )?;
                    } else if !res.nuclide.is_empty() {
                        write!(
                            output,
                            "{}{}\r\n",
                            pad_iaea_prefix(&format!("NuclideID{}", i + 1)),
                            res.nuclide
                        )?;
                    }
                }
            }

            write!(output, "{}\r\n", pad_iaea_prefix("SpectrumText"))?;

            write!(output, "{}", counts[0])?;
            for (i, &cnt) in counts.iter().enumerate().skip(1) {
                if i.is_multiple_of(8) {
                    write!(output, "\r\n{cnt}")?;
                } else {
                    write!(output, ",{cnt}")?;
                }
            }
            write!(output, "\r\n")?;
            Ok(())
        })();

        write_res.is_ok()
    }

    /// Writes selected samples and detectors as an ORTEC binary SPC file (integer or float).
    // Ported from: src/SpecFile_spc.cpp:SpecFile::write_binary_spc
    pub fn write_binary_spc<W: Write>(
        &self,
        ostr: &mut W,
        spc_type: SpcBinaryType,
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
        let Some(channel_data) = summed.gamma_counts() else {
            return false;
        };

        let n_channel = channel_data.len().min(usize::from(u16::MAX)) as u16;

        let write_res: std::io::Result<()> = (|| {
            let mut pos = 0usize;

            let w_inftyp: i16 = 1;
            let w_filtyp: i16 = match spc_type {
                SpcBinaryType::IntegerSpcType => 1,
                SpcBinaryType::FloatSpcType => 5,
            };
            let w_acqirp: i16 = 3;
            let w_samdrp: i16 = 4;
            let w_detdrp: i16 = 5;
            let w_caldes: i16 = 0;
            let w_calrp1: i16 = 6;
            let w_calrp2: i16 = 0;
            let w_effprp: i16 = 0;
            let w_roirp1: i16 = 0;
            let w_eprp: i16 = 0;
            let w_epn: i16 = 0;
            let w_effpnm: i16 = 0;

            let has_report = summed.contained_neutron()
                || summed.has_gps_info()
                || self
                    .detectors_analysis
                    .as_ref()
                    .is_some_and(|a| !a.results.is_empty());
            let (first_report_ptr, w_spctrp): (i16, i16) =
                if has_report { (9, 25) } else { (0, 9) };

            let w_spcrcn: i16 =
                ((n_channel / 32) + u16::from(!n_channel.is_multiple_of(32))) as i16;
            let w_abstchn: i16 = 0;

            let mut s_acqtim = 0.0_f32;
            let mut d_acqti8 = 0.0_f64;
            if !is_special(summed.start_time()) {
                // Match C++ DECDAY calculation identically.
                const DAYS_1970_TO_1979: i64 = 3287;
                const US_PER_DAY: i64 = 24 * 60 * 60 * 1_000_000;
                let start_us = summed.start_time().as_micros();
                let spc_epoch_us = DAYS_1970_TO_1979 * US_PER_DAY;
                let days_since_spc_epoch = (start_us - spc_epoch_us).div_euclid(US_PER_DAY);
                let time_of_day_us = start_us - days_since_spc_epoch * US_PER_DAY;
                let dayfrac = (time_of_day_us as f64) / (US_PER_DAY as f64);
                d_acqti8 = (days_since_spc_epoch as f64) + dayfrac;
                s_acqtim = d_acqti8 as f32;
            }

            let w_chnsrt: i16 = 0;
            let s_rltmdt = summed.real_time();
            let s_lvtmdt = summed.live_time();
            let expansion_header: i16 = 2;

            // Record 1: primary header (128 bytes)
            pos += write_le_i16(ostr, w_inftyp)?;
            pos += write_le_i16(ostr, w_filtyp)?;
            ostr.write_all(&[0u8; 4])?;
            pos += 4;
            pos += write_le_i16(ostr, w_acqirp)?;
            pos += write_le_i16(ostr, w_samdrp)?;
            pos += write_le_i16(ostr, w_detdrp)?;
            ostr.write_all(&[0u8; 18])?;
            pos += 18;
            pos += write_le_i16(ostr, w_caldes)?;
            pos += write_le_i16(ostr, w_calrp1)?;
            pos += write_le_i16(ostr, w_calrp2)?;
            pos += write_le_i16(ostr, w_effprp)?;
            pos += write_le_i16(ostr, w_roirp1)?;
            pos += write_le_i16(ostr, w_eprp)?;
            pos += write_le_i16(ostr, w_epn)?;
            ostr.write_all(&[0u8; 12])?;
            pos += 12;
            pos += write_le_i16(ostr, w_effpnm)?;
            pos += write_le_i16(ostr, w_spctrp)?;
            pos += write_le_i16(ostr, w_spcrcn)?;
            pos += write_le_u16(ostr, n_channel)?;
            pos += write_le_i16(ostr, w_abstchn)?;
            pos += write_le_f32(ostr, s_acqtim)?;
            pos += write_le_f64(ostr, d_acqti8)?;
            ostr.write_all(&[0u8; 8])?;
            pos += 8;
            pos += write_le_i16(ostr, w_chnsrt)?;
            pos += write_le_f32(ostr, s_rltmdt as f32)?;
            pos += write_le_f32(ostr, s_lvtmdt as f32)?;
            pos += write_le_i16(ostr, 0)?; // wSkip50
            pos += write_le_i16(ostr, 0)?; // framRecords
            pos += write_le_i16(ostr, 0)?; // TRIFID
            pos += write_le_i16(ostr, 0)?; // NaI
            pos += write_le_i16(ostr, 0)?; // Location
            pos += write_le_i16(ostr, 0)?; // MCSdata
            pos += write_le_i16(ostr, expansion_header)?;
            ostr.write_all(&[0u8; 10])?; // reserved[5]
            pos += 10;
            pos += write_le_f32(ostr, 0.0)?; // RRSFCT
            pos += write_le_i16(ostr, 0)?; // zeroword to reach 128 bytes

            // Record 2: expansion header
            write_zero_pad(ostr, &mut pos, (expansion_header as usize - 1) * 128)?;
            pos += write_le_i16(ostr, 111)?; // recordID
            pos += write_le_i16(ostr, 0)?; // gpsPointer
            pos += write_le_i16(ostr, first_report_ptr)?;

            // Record 3: acquisition information
            write_zero_pad(ostr, &mut pos, (w_acqirp as usize - 1) * 128)?;

            let defaultname: &[u8; 16] = match self.detector_type {
                DetectorType::DetectiveUnknown
                | DetectorType::DetectiveEx
                | DetectorType::DetectiveEx100
                | DetectorType::DetectiveEx200
                | DetectorType::MicroDetective
                | DetectorType::DetectiveX => b"DetectiveEX.SPC\0",
                _ => &[0u8; 16],
            };
            ostr.write_all(defaultname)?;
            pos += 16;

            let (datestr, hour, mins, secs) = if is_special(summed.start_time()) {
                ("01-Jan-001".to_owned(), 0u32, 0u32, 0u32)
            } else if let Some(dt) = summed.start_time().to_naive_datetime() {
                let month_s = match dt.month() {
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
                    _ => "\0\0\0",
                };
                let year = dt.year();
                let yearnum = year.rem_euclid(100);
                let ds = format!(
                    "{:02}-{month_s}-{yearnum:02}{}",
                    dt.day(),
                    if year > 1999 { "1" } else { "0" }
                );
                (ds, dt.hour(), dt.minute(), dt.second())
            } else {
                ("01-Jan-001".to_owned(), 0u32, 0u32, 0u32)
            };
            write_fixed_zero_padded(ostr, &mut pos, datestr.as_bytes(), 12)?;

            let timestr = format!("{hour:02}:{mins:02}:{secs:02}");
            write_fixed_zero_padded(ostr, &mut pos, timestr.as_bytes(), 10)?;

            let lt_int_str = format!("{}", float_to_i64(summed.live_time() as f32));
            let rt_int_str = format!("{}", float_to_i64(summed.real_time() as f32));
            write_fixed_zero_padded(ostr, &mut pos, lt_int_str.as_bytes(), 10)?;
            write_fixed_zero_padded(ostr, &mut pos, rt_int_str.as_bytes(), 10)?;

            ostr.write_all(&[0u8; 32])?;
            pos += 32;
            ostr.write_all(&[0u8; 12])?;
            pos += 12;
            ostr.write_all(b"10:59:03")?;
            pos += 8;
            ostr.write_all(b"25-JAN-081")?;
            pos += 10;
            ostr.write_all(b"10:59:03")?;
            pos += 8;

            // Record 4: sample description
            write_zero_pad(ostr, &mut pos, (w_samdrp as usize - 1) * 128)?;
            let mut sampledescrip = summed.title.clone();
            for s in &self.remarks {
                if starts_with(s, "Sample Description: ") {
                    sampledescrip = format!(" {}", &s[20..]);
                }
            }
            trim(&mut sampledescrip);
            write_fixed_zero_padded(ostr, &mut pos, sampledescrip.as_bytes(), 128)?;

            // Record 5: detector description
            write_zero_pad(ostr, &mut pos, (w_detdrp as usize - 1) * 128)?;
            write_fixed_zero_padded(ostr, &mut pos, self.instrument_id.as_bytes(), 128)?;

            // Record 6: first calibration data record
            write_zero_pad(ostr, &mut pos, (w_calrp1 as usize - 1) * 128)?;
            {
                let calib_coef = match summed.energy_calibration_model() {
                    EnergyCalType::Polynomial
                    | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                        summed.calibration_coeffs().to_vec()
                    }
                    EnergyCalType::FullRangeFraction => fullrangefraction_coef_to_polynomial(
                        summed.calibration_coeffs(),
                        usize::from(n_channel),
                    ),
                    EnergyCalType::LowerChannelEdge | EnergyCalType::InvalidEquationType => {
                        Vec::new()
                    }
                };

                let s_ec1 = calib_coef.first().copied().unwrap_or(0.0);
                let s_ec2 = calib_coef.get(1).copied().unwrap_or(0.0);
                let s_ec3 = calib_coef.get(2).copied().unwrap_or(0.0);

                pos += write_le_i16(ostr, 0)?; // wAFIT
                pos += write_le_i16(ostr, 0)?; // wBFIT
                pos += write_le_i16(ostr, 0)?; // wEFFPRS
                pos += write_le_i16(ostr, 0)?; // wNCH
                pos += write_le_f32(ostr, 0.0)?; // sKNEE
                pos += write_le_f32(ostr, 0.0)?; // sASIG
                pos += write_le_f32(ostr, 0.0)?; // sBSIG
                pos += write_le_f32(ostr, s_ec1 as f32)?;
                pos += write_le_f32(ostr, s_ec2 as f32)?;
                pos += write_le_f32(ostr, s_ec3 as f32)?;
                for _ in 0..9 {
                    pos += write_le_f32(ostr, 0.0)?; // sFC1..3, sPE1..3, sSE1..3
                }
                pos += write_le_i16(ostr, 0)?; // wFWHTYP
                pos += write_le_i16(ostr, 0)?; // wRES1
                pos += write_le_i16(ostr, 3)?; // wRES2
                pos += write_le_i16(ostr, 0)?; // wENGPRS
                pos += write_le_i16(ostr, 0)?; // wDETNUM
                pos += write_le_i16(ostr, 0)?; // wNBKNEE
                for _ in 0..9 {
                    pos += write_le_f32(ostr, 0.0)?; // sENA2..sR10
                }
            }

            // Optional report records (starting at record 9)
            if first_report_ptr > 0 {
                write_zero_pad(ostr, &mut pos, (first_report_ptr as usize - 1) * 128)?;

                let mut information: Vec<u8> = Vec::new();
                let mut nuclides = BTreeSet::new();
                let mut nuclide_types: BTreeMap<String, i32> = BTreeMap::new();
                if let Some(ref ana) = self.detectors_analysis
                    && !ana.results.is_empty()
                {
                    for res in &ana.results {
                        if !res.nuclide_type.is_empty() {
                            *nuclide_types.entry(res.nuclide_type.clone()).or_insert(0) += 1;
                        }
                        if !res.nuclide.is_empty() {
                            nuclides.insert(res.nuclide.clone());
                        }
                    }
                }

                if !nuclide_types.is_empty() {
                    information.extend_from_slice(b"Found: ");
                    for (idx, (nt, cnt)) in nuclide_types.iter().enumerate() {
                        if idx > 0 {
                            information.push(b'\t');
                        }
                        information.extend_from_slice(format!("{nt}({cnt})").as_bytes());
                    }
                    information.extend_from_slice(b"\r\n");
                    for n in &nuclides {
                        information.push(b'\t');
                        information.extend_from_slice(n.as_bytes());
                    }
                    information.extend_from_slice(b"\r\n\0");
                }

                if summed.has_gps_info() {
                    let to_dms = |coord: f64| -> (i32, i32, i32) {
                        let val = coord.abs();
                        let mut degrees = val.floor() as i32;
                        let val = 60.0 * (val - f64::from(degrees));
                        let mut minutes = val.floor() as i32;
                        let val = 60.0 * (val - f64::from(minutes));
                        let mut seconds = (val + 0.5).floor() as i32;
                        if seconds >= 60 {
                            seconds -= 60;
                            minutes += 1;
                        }
                        if minutes >= 60 {
                            minutes -= 60;
                            degrees += 1;
                        }
                        (degrees, minutes, seconds)
                    };

                    let lat = summed.latitude();
                    let (ld, lm, ls) = to_dms(lat);
                    let lat_dir = if lat > 0.0 { "N" } else { "S" };
                    information.extend_from_slice(
                        format!("Latitude {ld} {lm} {ls} {lat_dir}\n").as_bytes(),
                    );

                    let lon = summed.longitude();
                    let (od, om, os) = to_dms(lon);
                    let lon_dir = if lon > 0.0 { "E" } else { "W" };
                    information.extend_from_slice(
                        format!("Longitude {od} {om} {os} {lon_dir}\n").as_bytes(),
                    );
                }

                if summed.contained_neutron() {
                    let nneut = summed.neutron_counts_sum().round();
                    information.extend_from_slice(
                        format!("Total neutron counts = {nneut:.0}\n").as_bytes(),
                    );
                    if summed.neutron_live_time > 0.0 {
                        information.extend_from_slice(
                            format!(
                                "Total neutron count time = {:.6} seconds\n",
                                summed.neutron_live_time
                            )
                            .as_bytes(),
                        );
                    }
                }

                if nuclide_types.is_empty() && !nuclides.is_empty() {
                    information.extend_from_slice(b"Found Nuclides\0\r\n");
                    for nuc in &nuclides {
                        information.extend_from_slice(nuc.as_bytes());
                        information.extend_from_slice(b"\r\n");
                    }
                    information.push(0);
                }

                if information.len() > 2043 {
                    information.truncate(2043);
                }

                let ntxtbytes = (information.len() + 1) as u16;
                let sourcecode: u16 = 0;
                pos += write_le_u16(ostr, ntxtbytes)?;
                pos += write_le_u16(ostr, sourcecode)?;

                ostr.write_all(&information)?;
                ostr.write_all(&[0u8])?;
                pos += usize::from(ntxtbytes);

                let rem = pos % 128;
                if rem != 0 {
                    let target = pos + (128 - rem);
                    write_zero_pad(ostr, &mut pos, target)?;
                }
            }

            // Spectrum data records
            write_zero_pad(ostr, &mut pos, (w_spctrp as usize - 1) * 128)?;

            let nch = usize::from(n_channel);
            match spc_type {
                SpcBinaryType::IntegerSpcType => {
                    for &val in &channel_data[..nch] {
                        pos += write_le_u32(ostr, float_to_u32(val))?;
                    }
                }
                SpcBinaryType::FloatSpcType => {
                    for &val in &channel_data[..nch] {
                        pos += write_le_f32(ostr, val as f32)?;
                    }
                }
            }

            // Preserve C++ leftover zero-dword padding (`n_channel % 32`).
            let n_leftover = n_channel % 32;
            for _ in 0..n_leftover {
                pos += write_le_u32(ostr, 0)?;
            }

            let _ = pos;
            Ok(())
        })();

        write_res.is_ok()
    }

    /// Loads an ORTEC binary `.spc` (integer or float) spectrum from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_spc.cpp:SpecFile::load_from_binary_spc
    pub fn load_from_binary_spc<R: Read + Seek>(&mut self, input: &mut R) -> bool {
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

            let mut found_neutron_det = false;
            let mut latitude_str = String::new();
            let mut longitude_str = String::new();

            // Read primary 128-byte header record field-by-field.
            let w_inftyp = read_le_i16(input).map_err(|_| ())?;
            if w_inftyp != 1 {
                return Err(());
            }
            let w_filtyp = read_le_i16(input).map_err(|_| ())?;
            if w_filtyp != 1 && w_filtyp != 5 {
                return Err(());
            }

            let mut skip4 = [0u8; 4];
            input.read_exact(&mut skip4).map_err(|_| ())?;
            let w_acqirp = read_le_i16(input).map_err(|_| ())?;
            let w_samdrp = read_le_i16(input).map_err(|_| ())?;
            let w_detdrp = read_le_i16(input).map_err(|_| ())?;
            let mut skip18 = [0u8; 18];
            input.read_exact(&mut skip18).map_err(|_| ())?;
            let w_caldes = read_le_i16(input).map_err(|_| ())?;
            let w_calrp1 = read_le_i16(input).map_err(|_| ())?;
            let w_calrp2 = read_le_i16(input).map_err(|_| ())?;
            let _w_effprp = read_le_i16(input).map_err(|_| ())?;
            let _w_roirp1 = read_le_i16(input).map_err(|_| ())?;
            let _w_eprp = read_le_i16(input).map_err(|_| ())?;
            let _w_epn = read_le_i16(input).map_err(|_| ())?;
            let mut skip12 = [0u8; 12];
            input.read_exact(&mut skip12).map_err(|_| ())?;
            let _w_effpnm = read_le_i16(input).map_err(|_| ())?;
            let w_spctrp = read_le_i16(input).map_err(|_| ())?;
            let w_spcrcn = read_le_i16(input).map_err(|_| ())?;
            let n_channel = read_le_u16(input).map_err(|_| ())?;

            if w_spcrcn <= 0 {
                return Err(());
            }
            if 32u32 * (w_spcrcn as u32) < u32::from(n_channel) {
                return Err(());
            }
            if n_channel < 8 {
                return Err(());
            }

            let _w_abstchn = read_le_i16(input).map_err(|_| ())?;
            let _s_acqtim = read_le_f32(input).map_err(|_| ())?;
            let _d_acqti8 = read_le_f64(input).map_err(|_| ())?;
            let mut skip8 = [0u8; 8];
            input.read_exact(&mut skip8).map_err(|_| ())?;
            let _w_chnsrt = read_le_i16(input).map_err(|_| ())?;
            let s_rltmdt = read_le_f32(input).map_err(|_| ())?;
            let s_lvtmdt = read_le_f32(input).map_err(|_| ())?;
            let _w_skip50 = read_le_i16(input).map_err(|_| ())?;
            let _fram_records = read_le_i16(input).map_err(|_| ())?;
            let _trifid = read_le_i16(input).map_err(|_| ())?;
            let _nai = read_le_i16(input).map_err(|_| ())?;
            let _location = read_le_i16(input).map_err(|_| ())?;
            let _mcs_data = read_le_i16(input).map_err(|_| ())?;
            let expansion_header = read_le_i16(input).map_err(|_| ())?;
            let mut skip10 = [0u8; 10];
            input.read_exact(&mut skip10).map_err(|_| ())?;
            let mut skip_rrsfct = [0u8; 4];
            input.read_exact(&mut skip_rrsfct).map_err(|_| ())?;

            // Validate that a 1-based record pointer fits within file bounds.
            let validate_record_ptr = |ptr: i16| -> std::result::Result<u64, ()> {
                if ptr <= 0 {
                    return Err(());
                }
                let rec_offset = u64::from((ptr - 1) as u16) * 128;
                let abs_offset = orig_pos.checked_add(rec_offset).ok_or(())?;
                let end_offset = abs_offset.checked_add(128).ok_or(())?;
                if end_offset > eof_pos {
                    return Err(());
                }
                Ok(abs_offset)
            };

            // Calibration data record
            let mut calib_coefs = Vec::new();
            if w_calrp1 > 0 {
                let cal_off = validate_record_ptr(w_calrp1)?;
                input.seek(SeekFrom::Start(cal_off)).map_err(|_| ())?;

                let _w_afit = read_le_i16(input).map_err(|_| ())?;
                let _w_bfit = read_le_i16(input).map_err(|_| ())?;
                let _w_effprs = read_le_i16(input).map_err(|_| ())?;
                let _w_nch = read_le_i16(input).map_err(|_| ())?;
                let _s_knee = read_le_f32(input).map_err(|_| ())?;
                let _s_asig = read_le_f32(input).map_err(|_| ())?;
                let _s_bsig = read_le_f32(input).map_err(|_| ())?;
                let s_ec1 = read_le_f32(input).map_err(|_| ())?;
                let s_ec2 = read_le_f32(input).map_err(|_| ())?;
                let s_ec3 = read_le_f32(input).map_err(|_| ())?;
                // Consume remaining 84 bytes of calibration record to match C++ EOF checks.
                let mut rest_cal = [0u8; 84];
                input.read_exact(&mut rest_cal).map_err(|_| ())?;

                calib_coefs.push(s_ec1);
                calib_coefs.push(s_ec2);
                calib_coefs.push(s_ec3);
            }

            let mut instrument_id = String::new();
            let mut total_neutrons = 0.0_f64;
            let mut total_neutron_count_time = 0.0_f32;
            let mut parse_warnings: Vec<String> = Vec::new();
            let mut analysis: Option<DetectorAnalysis> = None;

            let mut meas_time = TimePoint::ZERO;
            let mut manufacturer = "Ortec".to_owned();
            let mut inst_model = "Detective".to_owned();
            let mut type_instrument = "RadionuclideIdentifier".to_owned();
            let mut type_detector = DetectorType::Unknown;

            // Acquisition information record
            if w_acqirp > 0 {
                let acq_off = validate_record_ptr(w_acqirp)?;
                input.seek(SeekFrom::Start(acq_off)).map_err(|_| ())?;

                let mut namedata = [0u8; 16];
                let mut datedata = [0u8; 18];
                datedata[9] = b' ';
                input.read_exact(&mut namedata).map_err(|_| ())?;
                input.read_exact(&mut datedata[0..9]).map_err(|_| ())?;
                input.seek(SeekFrom::Current(3)).map_err(|_| ())?;
                input.read_exact(&mut datedata[10..18]).map_err(|_| ())?;

                let mut name = bytes_to_lossy_string(&namedata);
                trim(&mut name);

                if istarts_with(&name, "Detective") {
                    type_instrument = "Radionuclide Identifier".to_owned();
                    manufacturer = "Ortec".to_owned();
                    type_detector = DetectorType::DetectiveUnknown;
                }

                let date_nul = datedata.iter().position(|&b| b == 0).unwrap_or(18);
                let date_str = bytes_to_lossy_string(&datedata[..date_nul]);
                meas_time = time_from_string(date_str, DateParseEndianType::MiddleEndianFirst);
            }

            // Expansion header & report records
            if expansion_header > 0 {
                let exp_off = validate_record_ptr(expansion_header)?;
                input.seek(SeekFrom::Start(exp_off)).map_err(|_| ())?;

                let record_id = read_le_i16(input).map_err(|_| ())?;
                let _gps_pointer = read_le_i16(input).map_err(|_| ())?;
                let mut first_report_ptr = read_le_i16(input).map_err(|_| ())?;

                if record_id != 111 {
                    first_report_ptr = 0;
                    parse_warnings.push("Binary SPC file has invalid expansion header".to_owned());
                }

                if first_report_ptr > 0 {
                    let curr_pos = validate_record_ptr(first_report_ptr)?;
                    input.seek(SeekFrom::Start(curr_pos)).map_err(|_| ())?;

                    let mut ntxtbytes = read_le_u16(input).map_err(|_| ())?;
                    let _sourcecode = read_le_u16(input).map_err(|_| ())?;

                    let avail = eof_pos.saturating_sub(curr_pos).saturating_sub(4);
                    if u64::from(ntxtbytes) > avail {
                        ntxtbytes = avail.min(u64::from(u16::MAX)) as u16;
                    }
                    if ntxtbytes > 2048 {
                        ntxtbytes = 0;
                    }

                    if ntxtbytes > 0 {
                        let mut data = vec![0u8; usize::from(ntxtbytes)];
                        input.read_exact(&mut data).map_err(|_| ())?;

                        // Neutrons (case-insensitive search)
                        {
                            let lower_data: Vec<u8> =
                                data.iter().map(u8::to_ascii_lowercase).collect();

                            let t1 = b"total neutron counts = ";
                            if let Some(p) = find_subslice(&lower_data, t1) {
                                found_neutron_det = true;
                                total_neutrons =
                                    parse_double_bytes(&lower_data[p + t1.len()..]).unwrap_or(0.0);
                            } else {
                                let t2 = b"neutron counts";
                                if let Some(p) = find_subslice(&lower_data, t2) {
                                    found_neutron_det = true;
                                    total_neutrons =
                                        parse_double_bytes(&lower_data[p + t2.len()..])
                                            .unwrap_or(0.0);
                                }
                            }

                            let t3 = b"total neutron count time = ";
                            if let Some(p) = find_subslice(&lower_data, t3) {
                                found_neutron_det = true;
                                total_neutron_count_time =
                                    parse_float_bytes(&lower_data[p + t3.len()..]).unwrap_or(0.0);
                            }
                        }

                        // Latitude
                        if let Some(p) = find_subslice(&data, b"Latitude") {
                            let mut idx = p + 8;
                            while idx < data.len() && !data[idx].is_ascii_digit() {
                                idx += 1;
                            }
                            let mut end = idx;
                            while end < data.len() && data[end] != b'\n' {
                                end += 1;
                            }
                            for &b in &data[idx..end] {
                                if is_ascii_alnum_space_or_period(b) {
                                    latitude_str.push(b as char);
                                }
                            }
                        }

                        // Longitude
                        if let Some(p) = find_subslice(&data, b"Longitude") {
                            let mut idx = p + 9;
                            while idx < data.len() && !data[idx].is_ascii_digit() {
                                idx += 1;
                            }
                            let mut end = idx;
                            while end < data.len() && data[end] != b'\n' {
                                end += 1;
                            }
                            for &b in &data[idx..end] {
                                if is_ascii_alnum_space_or_period(b) {
                                    longitude_str.push(b as char);
                                }
                            }
                        }

                        // Found Nuclides / Suspect Nuclides / Top Lines
                        let found_match = find_subslice(&data, b"Found Nuclides")
                            .map(|p| (p, 14usize))
                            .or_else(|| find_subslice(&data, b"Found:").map(|p| (p, 6usize)));

                        if let Some((nuc_pos, found_len)) = found_match {
                            let ana = analysis.get_or_insert_with(DetectorAnalysis::new);

                            let suspect_match =
                                find_subslice(&data[nuc_pos..], b"Suspect Nuclides")
                                    .map(|rel| (nuc_pos + rel, 16usize))
                                    .or_else(|| {
                                        find_subslice(&data[nuc_pos..], b"Suspect:")
                                            .map(|rel| (nuc_pos + rel, 8usize))
                                    });

                            let suspect_abs = suspect_match.map_or(data.len(), |(p, _)| p);

                            let found_block =
                                truncate_at_block_nul(&data[nuc_pos + found_len..suspect_abs]);
                            let found_str = bytes_to_lossy_string(found_block);
                            for raw_nuc in split(&found_str, "\t,\n\r") {
                                let mut nuc: String = raw_nuc
                                    .bytes()
                                    .filter(|&b| is_ascii_alnum_or_space(b))
                                    .map(|b| b as char)
                                    .collect();
                                trim(&mut nuc);
                                ireplace_all(&mut nuc, "  ", " ");
                                if icontains(&nuc, "keep counting") {
                                    self.remarks.push(nuc);
                                } else if !nuc.is_empty() {
                                    let mut res = DetectorAnalysisResult::new();
                                    res.remark = "Found".to_owned();
                                    res.nuclide = nuc;
                                    ana.results.push(res);
                                }
                            }

                            let lines_abs = find_subslice(&data[suspect_abs..], b"Top Lines")
                                .map_or(data.len(), |rel| suspect_abs + rel);

                            if let Some((susp_pos, susp_len)) = suspect_match {
                                let susp_block =
                                    truncate_at_block_nul(&data[susp_pos + susp_len..lines_abs]);
                                let susp_str = bytes_to_lossy_string(susp_block);
                                for raw_nuc in split(&susp_str, "\t,\n\r") {
                                    let mut nuc: String = raw_nuc
                                        .bytes()
                                        .filter(|&b| is_ascii_alnum_or_space(b))
                                        .map(|b| b as char)
                                        .collect();
                                    trim(&mut nuc);
                                    ireplace_all(&mut nuc, "  ", " ");
                                    if icontains(&nuc, "keep counting") {
                                        self.remarks.push(nuc);
                                    } else if !nuc.is_empty() {
                                        let mut res = DetectorAnalysisResult::new();
                                        res.remark = "Suspect".to_owned();
                                        res.nuclide = nuc;
                                        ana.results.push(res);
                                    }
                                }
                            }

                            const TOP_LINES_LEN: usize = 9;
                            if lines_abs < data.len() && (data.len() - lines_abs) > TOP_LINES_LEN {
                                let toplines =
                                    bytes_to_lossy_string(&data[lines_abs + TOP_LINES_LEN..]);
                                for (i, mut line) in
                                    split(&toplines, "\r\n").into_iter().enumerate()
                                {
                                    trim(&mut line);
                                    ireplace_all(&mut line, "  ", " ");
                                    ireplace_all(&mut line, "\t", "&#009;");
                                    if line.is_empty()
                                        || istarts_with(&line, "Longitude")
                                        || istarts_with(&line, "GPS")
                                    {
                                        break;
                                    }
                                    if let Some(nul) = line.find('\0') {
                                        line.truncate(nul);
                                    }
                                    let mut msg = format!("Top Line {i}: {line}");
                                    if msg.len() > 255 {
                                        let mut end = 255;
                                        while end > 0 && !msg.is_char_boundary(end) {
                                            end -= 1;
                                        }
                                        msg.truncate(end);
                                    }
                                    ana.remarks.push(msg);
                                }
                            }
                        }
                    }
                }
            }

            // Sample description record
            if w_samdrp > 0 {
                let sam_off = validate_record_ptr(w_samdrp)?;
                input.seek(SeekFrom::Start(sam_off)).map_err(|_| ())?;
                let mut data = [0u8; 128];
                input.read_exact(&mut data).map_err(|_| ())?;

                let mut remark: String = data
                    .iter()
                    .copied()
                    .filter(|&b| is_ascii_alnum_or_space(b))
                    .map(|b| b as char)
                    .collect();
                trim(&mut remark);
                if !remark.is_empty() {
                    self.remarks.push(format!("Sample Description: {remark}"));
                }
            }

            // Detector description record
            if w_detdrp > 0 {
                let det_off = validate_record_ptr(w_detdrp)?;
                input.seek(SeekFrom::Start(det_off)).map_err(|_| ())?;
                let mut data = [0u8; 128];
                input.read_exact(&mut data).map_err(|_| ())?;

                let filtered: Vec<u8> = data
                    .iter()
                    .copied()
                    .filter(|&b| is_ascii_alnum_or_space(b))
                    .collect();
                if !filtered.is_empty() {
                    instrument_id = filtered.iter().map(|&b| b as char).collect();
                    let end = instrument_id.trim_end_matches([' ', '\0', '\t']).len();
                    instrument_id.truncate(end);
                }
                trim(&mut instrument_id);
                ireplace_all(&mut instrument_id, "\n", " ");
                ireplace_all(&mut instrument_id, "\r", " ");
                ireplace_all(&mut instrument_id, "  ", " ");

                // Some Detective EX100 files store "SN:..." in a calibration record.
                let mut calibrationpos = Vec::with_capacity(3);
                if w_calrp1 > 0 {
                    calibrationpos.push(w_calrp1);
                }
                if w_calrp2 > 0 {
                    calibrationpos.push(w_calrp2);
                }
                if w_caldes > 0 {
                    calibrationpos.push(w_caldes);
                }
                for ptr in calibrationpos {
                    let rec_off = u64::from((ptr - 1) as u16) * 128;
                    let Some(abs_off) = orig_pos.checked_add(rec_off) else {
                        continue;
                    };
                    if abs_off.checked_add(128).is_none_or(|end| end > eof_pos) {
                        continue;
                    }
                    if input.seek(SeekFrom::Start(abs_off)).is_err() {
                        continue;
                    }
                    let mut cal_data = [0u8; 128];
                    if input.read_exact(&mut cal_data).is_err() {
                        continue;
                    }
                    let nul = cal_data.iter().position(|&b| b == 0).unwrap_or(128);
                    let strdata_raw = bytes_to_lossy_string(&cal_data[..nul]);
                    if let Some(sn_pos) = strdata_raw.find("SN:") {
                        let after = strdata_raw[sn_pos + 3..].trim_end_matches([' ', '\0', '\t']);
                        let mut sn: String = after
                            .bytes()
                            .filter(|&b| is_ascii_alnum_or_space(b))
                            .map(|b| b as char)
                            .collect();
                        ireplace_all(&mut sn, "\n", " ");
                        ireplace_all(&mut sn, "\r", " ");
                        ireplace_all(&mut sn, "  ", " ");
                        trim(&mut sn);
                        if !sn.is_empty() && !instrument_id.contains(&sn) {
                            if !instrument_id.is_empty() {
                                instrument_id.push(' ');
                            }
                            instrument_id.push_str(&sn);
                        }
                    }
                }

                let mut model = detective_model_from_serial(&instrument_id);
                if matches!(
                    model,
                    DetectorModel::UnknownSerialNumber
                        | DetectorModel::Unknown
                        | DetectorModel::NotInitialized
                ) {
                    model = guess_detective_model_from_serial(&instrument_id);
                }

                match model {
                    DetectorModel::Unknown
                    | DetectorModel::NotInitialized
                    | DetectorModel::UnknownSerialNumber => {
                        type_detector = DetectorType::DetectiveUnknown;
                        inst_model = "Detective".to_owned();
                    }
                    DetectorModel::MicroDetective => {
                        type_detector = DetectorType::MicroDetective;
                        inst_model = "MicroDetective".to_owned();
                    }
                    DetectorModel::DetectiveEx => {
                        type_detector = DetectorType::DetectiveEx;
                        inst_model = if found_neutron_det {
                            "DetectiveEX".to_owned()
                        } else {
                            "DetectiveDX".to_owned()
                        };
                    }
                    DetectorModel::DetectiveEx100 => {
                        type_detector = DetectorType::DetectiveEx100;
                        inst_model = if found_neutron_det {
                            "DetectiveEX100".to_owned()
                        } else {
                            "DetectiveDX100".to_owned()
                        };
                    }
                    DetectorModel::Detective200 => {
                        type_detector = DetectorType::DetectiveEx200;
                        inst_model = "Detective200".to_owned();
                    }
                    DetectorModel::DetectiveX => {
                        type_detector = DetectorType::DetectiveX;
                        inst_model = "Detective X".to_owned();
                    }
                }
            }

            // Channel data
            let spc_off = validate_record_ptr(w_spctrp)?;
            input.seek(SeekFrom::Start(spc_off)).map_err(|_| ())?;

            let nch = usize::from(n_channel);
            let last_expected = spc_off.checked_add(4u64 * u64::from(n_channel)).ok_or(())?;
            if last_expected > eof_pos.saturating_add(12) {
                return Err(());
            }

            let mut raw_chans = vec![0u8; 4 * nch];
            input.read_exact(&mut raw_chans).map_err(|_| ())?;

            let mut channel_data = vec![0.0_f32; nch];
            if w_filtyp == 1 {
                for (i, dst) in channel_data.iter_mut().enumerate() {
                    let b: [u8; 4] = raw_chans[4 * i..4 * i + 4].try_into().map_err(|_| ())?;
                    *dst = u32::from_le_bytes(b) as f32;
                }
            } else {
                for (i, dst) in channel_data.iter_mut().enumerate() {
                    let b: [u8; 4] = raw_chans[4 * i..4 * i + 4].try_into().map_err(|_| ())?;
                    let val = f32::from_le_bytes(b);
                    *dst = if val.is_finite() { val } else { 0.0 };
                }
            }

            // Check if values in first and last channels are reasonable; if not, zero them.
            if nch > 2 {
                let mut max_val = channel_data[1];
                for &v in &channel_data[2..nch - 1] {
                    if v > max_val {
                        max_val = v;
                    }
                }
                if channel_data[0].abs() > 10.0 * max_val {
                    channel_data[0] = 0.0;
                }
                if channel_data[nch - 1].abs() > 10.0 * max_val {
                    channel_data[nch - 1] = 0.0;
                }
            }

            let sum_gamma: f64 = channel_data.iter().map(|&v| f64::from(v)).sum();

            if s_lvtmdt < 0.0 || s_rltmdt < 0.0 {
                return Err(());
            }

            self.manufacturer = manufacturer;
            self.instrument_type = type_instrument;
            self.instrument_model = inst_model;
            self.detector_type = type_detector;
            self.detectors_analysis = analysis.map(Arc::new);
            self.instrument_id = instrument_id;

            let mut meas = Measurement::new();
            meas.live_time = f64::from(s_lvtmdt);
            meas.real_time = f64::from(s_rltmdt);
            meas.start_time = meas_time;
            meas.gamma_counts = Some(Arc::new(
                channel_data.into_iter().map(f64::from).collect(),
            ));
            meas.parse_warnings = parse_warnings;
            meas.gamma_count_sum = sum_gamma;

            if nch > 1 {
                let mut newcal = EnergyCalibration::new();
                let calib_f64: Vec<f64> = calib_coefs.iter().map(|&c| f64::from(c)).collect();
                match newcal.set_polynomial(nch, &calib_f64, &[]) {
                    Ok(()) => meas.energy_calibration = Arc::new(newcal),
                    Err(e) => meas
                        .parse_warnings
                        .push(format!("Invalid SPC energy cal provided: {e}")),
                }
            }

            meas.contained_neutron = found_neutron_det;
            meas.neutron_counts_sum = total_neutrons;
            if found_neutron_det || total_neutrons > 0.0 {
                meas.neutron_counts.push(total_neutrons);
            }
            if total_neutron_count_time > 0.0 {
                meas.neutron_live_time = f64::from(total_neutron_count_time);
            }

            if !longitude_str.is_empty()
                && !latitude_str.is_empty()
                && let Some((lat, lon)) =
                    conventional_lat_and_long_strs_to_flt(&latitude_str, &longitude_str)
            {
                let mut loc = match &meas.location {
                    Some(existing) => (**existing).clone(),
                    None => LocationState {
                        state_type: StateType::Instrument,
                        ..LocationState::default()
                    },
                };
                loc.geo_location = Some(Arc::new(GeographicPoint {
                    latitude: lat,
                    longitude: lon,
                    ..GeographicPoint::default()
                }));
                meas.location = Some(Arc::new(loc));
            }

            self.measurements.push(Arc::new(meas));
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .map_err(|_| ())?;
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
    use std::collections::BTreeSet;
    use std::io::{Cursor, Seek, SeekFrom};
    use std::sync::Arc;

    use crate::date_time::{TimePoint, to_extended_iso_string};
    use crate::energy_calibration::EnergyCalibration;
    use crate::spec_file::SpecFile;
    use crate::spec_file::analysis::{DetectorAnalysis, DetectorAnalysisResult};
    use crate::spec_file::enums::{DetectorType, SpcBinaryType};
    use crate::spec_file::measurement::Measurement;

    fn make_test_specfile() -> SpecFile {
        let mut sf = SpecFile::new();
        let mut meas = Measurement::new();
        let counts: Vec<f64> = (1..=64).map(|v| (v * 10) as f64).collect();
        meas.set_gamma_counts(Some(Arc::new(counts)), 90.0, 100.0);
        meas.set_neutron_counts(vec![25.0], 98.5);
        meas.set_start_time(TimePoint::from_ymd_hms_micro(2022, 5, 10, 8, 15, 30, 0).unwrap());
        meas.set_position(-106.5375, 35.2030555556, TimePoint::ZERO);
        meas.set_title("Sample Title");
        let mut cal = EnergyCalibration::new();
        cal.set_polynomial(64, &[-1.0, 2.5, 0.0005], &[]).unwrap();
        meas.set_energy_calibration(Arc::new(cal)).unwrap();
        sf.add_measurement(meas, true).unwrap();
        sf.set_detector_type(DetectorType::DetectiveEx100);
        sf.set_instrument_id("4512");
        sf.set_manufacturer("ORTEC");
        sf.set_instrument_model("Detective-EX100");
        let mut ana = DetectorAnalysis::new();
        let mut r = DetectorAnalysisResult::new();
        r.nuclide = "Cs137".to_owned();
        ana.results.push(r);
        sf.set_detectors_analysis(ana);
        sf
    }

    #[test]
    fn binary_spc_int_and_float_roundtrip() {
        let sf = make_test_specfile();
        let samples = sf.sample_numbers().clone();
        let dets: BTreeSet<i32> = sf.detector_numbers().iter().copied().collect();

        for spc_type in [SpcBinaryType::IntegerSpcType, SpcBinaryType::FloatSpcType] {
            let mut buf = Vec::new();
            assert!(sf.write_binary_spc(&mut buf, spc_type, &samples, &dets));

            let mut reloaded = SpecFile::new();
            let mut cur = Cursor::new(buf.as_slice());
            assert!(reloaded.load_from_binary_spc(&mut cur));
            assert_eq!(reloaded.num_measurements(), 1);
            assert_eq!(reloaded.gamma_live_time(), 90.0);
            assert_eq!(reloaded.gamma_real_time(), 100.0);
            assert_eq!(reloaded.neutron_counts_sum(), 25.0);
            assert!(reloaded.has_gps_info());
            assert!((reloaded.mean_latitude() - 35.2030555556).abs() < 1e-3);
            assert!((reloaded.mean_longitude() - (-106.5375)).abs() < 1e-3);
            assert_eq!(reloaded.detector_type(), DetectorType::DetectiveEx100);
            assert_eq!(reloaded.instrument_id(), "4512");
            let m = reloaded.measurement_at_index(0).unwrap();
            assert_eq!(
                to_extended_iso_string(m.start_time()),
                "2022-05-10T08:15:30"
            );
            assert_eq!(m.calibration_coeffs().len(), 3);
            assert!((m.calibration_coeffs()[0] - (-1.0)).abs() < 1e-6);
            assert!((m.calibration_coeffs()[1] - 2.5).abs() < 1e-6);
            assert!((m.calibration_coeffs()[2] - 0.0005).abs() < 1e-6);
            let ana = reloaded.detectors_analysis().unwrap();
            assert_eq!(ana.results.len(), 1);
            assert_eq!(ana.results[0].nuclide, "Cs137");
            assert_eq!(ana.results[0].remark, "Found");
        }
    }

    #[test]
    fn ascii_spc_roundtrip_and_variants() {
        let sf = make_test_specfile();
        let samples = sf.sample_numbers().clone();
        let dets: BTreeSet<i32> = sf.detector_numbers().iter().copied().collect();

        let mut buf = Vec::new();
        assert!(sf.write_ascii_spc(&mut buf, &samples, &dets));

        let mut reloaded = SpecFile::new();
        let mut cur = Cursor::new(buf.as_slice());
        assert!(reloaded.load_from_iaea_spc(&mut cur));
        assert_eq!(reloaded.gamma_live_time(), 90.0);
        assert_eq!(reloaded.gamma_real_time(), 100.0);
        assert_eq!(reloaded.neutron_counts_sum(), 25.0);
        assert_eq!(reloaded.instrument_id(), "4512");
        let m = reloaded.measurement_at_index(0).unwrap();
        assert_eq!(
            to_extended_iso_string(m.start_time()),
            "2022-05-10T08:15:30"
        );
        assert_eq!(m.num_gamma_channels(), 64);

        // Failure resets and rewinds both binary and ASCII loaders
        let junk = b"HEADER_JUNK_NOT_SPC_DATA_1234567890";
        let mut cur_b = Cursor::new(junk.as_slice());
        cur_b.seek(SeekFrom::Start(4)).unwrap();
        assert!(!reloaded.load_from_binary_spc(&mut cur_b));
        assert_eq!(cur_b.stream_position().unwrap(), 4);
        assert_eq!(reloaded.num_measurements(), 0);

        let mut cur_a = Cursor::new(junk.as_slice());
        cur_a.seek(SeekFrom::Start(4)).unwrap();
        assert!(!reloaded.load_from_iaea_spc(&mut cur_a));
        assert_eq!(cur_a.stream_position().unwrap(), 4);
        assert_eq!(reloaded.num_measurements(), 0);
    }
}
