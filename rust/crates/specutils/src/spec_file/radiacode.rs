// Ported from: src/SpecFile_radiacode.cpp

//! RadiaCode / BecqMoni XML and RadiaCode spectrogram spectrum file parsers.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::date_time::{DateParseEndianType, TimePoint, is_special, time_from_string};
use crate::energy_calibration::EnergyCalibration;
use crate::parse_utils::SafeLineReader;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{DetectorType, SourceType, cleanup_flags};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    icontains, is_c_space, parse_float, parse_int, split_to_floats_bytes, trim,
};
use crate::xml_dom::{XmlNode, unescape_xml};
use crate::{Result, SpecUtilsError};

/// Estimates RadiaCode-102 live time from real time and total counts assuming 5 us/pulse dead time.
// Ported from: src/SpecFile_radiacode.cpp:estimate_radiacode102_live_time
fn estimate_radiacode102_live_time(real_time: f32, total_counts: f64) -> f32 {
    if real_time <= 0.0_f32 || total_counts <= 0.0_f64 {
        return real_time;
    }

    let dead_time_pp: f64 = 5.0e-6;
    let detected_cps = total_counts / f64::from(real_time);
    if detected_cps > (1.0 / dead_time_pp) || detected_cps.is_nan() || detected_cps.is_infinite() {
        return real_time;
    }

    let estimated_true_cps = detected_cps / (1.0 - detected_cps * dead_time_pp);
    let live_time = f64::from(real_time) * (detected_cps / estimated_true_cps);
    live_time as f32
}

/// Populates detector metadata if `instrument_model` identifies a RadiaCode device.
// Ported from: src/SpecFile_radiacode.cpp:guess_detector_from_radiacode_model
fn guess_detector_from_radiacode_model(
    instrument_model: &str,
    instrument_type: &mut String,
    manufacturer: &mut String,
    detector_type: &mut DetectorType,
) -> bool {
    if icontains(instrument_model, "RadiaCode-103G") {
        *instrument_type = "Spectroscopic Personal Radiation Detector".to_owned();
        *manufacturer = "Scan-Electronics".to_owned();
        *detector_type = DetectorType::RadiaCodeGAGG10;
        true
    } else if icontains(instrument_model, "RadiaCode-110") {
        *instrument_type = "Spectroscopic Personal Radiation Detector".to_owned();
        *manufacturer = "Scan-Electronics".to_owned();
        *detector_type = DetectorType::RadiaCodeCsI14;
        true
    } else if icontains(instrument_model, "RadiaCode-") {
        *instrument_type = "Spectroscopic Personal Radiation Detector".to_owned();
        *manufacturer = "Scan-Electronics".to_owned();
        *detector_type = DetectorType::RadiaCodeCsI10;
        true
    } else {
        false
    }
}

/// Matches `^RC-(\d{3}G?)-\d{6}$`, returning the captured model suffix (e.g. `"102"`, `"103G"`).
fn match_radiacode_serial(serial: &str) -> Option<&str> {
    let rest = serial.strip_prefix("RC-")?;
    let bytes = rest.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    if !bytes[0].is_ascii_digit() || !bytes[1].is_ascii_digit() || !bytes[2].is_ascii_digit() {
        return None;
    }
    let (model_len, dash_idx) = if bytes[3] == b'G' {
        (4usize, 4usize)
    } else {
        (3usize, 3usize)
    };
    if bytes.len() != dash_idx + 1 + 6 || bytes[dash_idx] != b'-' {
        return None;
    }
    if !bytes[dash_idx + 1..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(&rest[..model_len])
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn trim_xml_ws(s: &str) -> &str {
    s.trim_matches([' ', '\t', '\r', '\n'])
}

fn decode_general_ref(entity: &[u8]) -> String {
    let name = String::from_utf8_lossy(entity);
    let decoded = match name.as_ref() {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        s if s.starts_with("#x") || s.starts_with("#X") => u32::from_str_radix(&s[2..], 16)
            .ok()
            .and_then(char::from_u32),
        s if s.starts_with('#') => s[1..].parse::<u32>().ok().and_then(char::from_u32),
        _ => None,
    };
    match decoded {
        Some(ch) => ch.to_string(),
        None => format!("&{name};"),
    }
}

/// Permissive XML parser matching RapidXML `parse_trim_whitespace | allow_sloppy_parse`.
fn parse_radiacode_xml_roots(mut data: &[u8]) -> Result<Vec<XmlNode>> {
    if let Some(nul_pos) = data.iter().position(|&b| b == 0) {
        data = &data[..nul_pos];
    }
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        data = &data[3..];
    }

    let mut reader = Reader::from_reader(data);
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = false;
    reader.config_mut().expand_empty_elements = false;

    let mut stack: Vec<XmlNode> = Vec::new();
    let mut roots: Vec<XmlNode> = Vec::new();
    let mut buf = Vec::new();

    loop {
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                if let Some(parent) = stack.last_mut()
                    && parent.children.is_empty()
                {
                    let trimmed = trim_xml_ws(&parent.value);
                    if trimmed.len() != parent.value.len() {
                        parent.value = trimmed.to_owned();
                    }
                }
                let mut node =
                    XmlNode::new(String::from_utf8_lossy(e.name().as_ref()).into_owned());
                for attr in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    let v = unescape_xml(attr.value.as_ref());
                    node.attributes.push((k, v));
                }
                stack.push(node);
            }
            Ok(Event::Empty(e)) => {
                let mut node =
                    XmlNode::new(String::from_utf8_lossy(e.name().as_ref()).into_owned());
                for attr in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    let v = unescape_xml(attr.value.as_ref());
                    node.attributes.push((k, v));
                }
                if let Some(parent) = stack.last_mut() {
                    if parent.children.is_empty() {
                        let trimmed = trim_xml_ws(&parent.value);
                        if trimmed.len() != parent.value.len() {
                            parent.value = trimmed.to_owned();
                        }
                    }
                    parent.children.push(node);
                } else {
                    roots.push(node);
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(cur) = stack.last_mut()
                    && cur.children.is_empty()
                {
                    cur.value.push_str(&unescape_xml(e.as_ref()));
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if let Some(cur) = stack.last_mut()
                    && cur.children.is_empty()
                {
                    cur.value.push_str(&decode_general_ref(e.as_ref()));
                }
            }
            Ok(Event::CData(e)) => {
                if let Some(cur) = stack.last_mut()
                    && cur.children.is_empty()
                {
                    cur.value.push_str(&String::from_utf8_lossy(e.as_ref()));
                }
            }
            Ok(Event::End(_)) => {
                if let Some(mut node) = stack.pop() {
                    let trimmed = trim_xml_ws(&node.value);
                    if trimmed.len() != node.value.len() {
                        node.value = trimmed.to_owned();
                    }
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(node);
                    } else {
                        roots.push(node);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => {
                if !roots.is_empty() {
                    break;
                }
                return Err(SpecUtilsError::Xml(format!("XML parse error: {err}")));
            }
        }
    }

    while let Some(mut node) = stack.pop() {
        let trimmed = trim_xml_ws(&node.value);
        if trimmed.len() != node.value.len() {
            node.value = trimmed.to_owned();
        }
        if let Some(parent) = stack.last_mut() {
            parent.children.push(node);
        } else {
            roots.push(node);
        }
    }

    if roots.is_empty() {
        return Err(SpecUtilsError::Xml("No root XML element found".to_owned()));
    }

    Ok(roots)
}

/// Parses a `u64` from the leading token of `s`, matching C++ `std::stringstream >> uint64_t`.
fn parse_sstream_u64(s: &str) -> Option<u64> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && is_c_space(bytes[i]) {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let neg = if bytes[i] == b'-' {
        i += 1;
        true
    } else if bytes[i] == b'+' {
        i += 1;
        false
    } else {
        false
    };
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return None;
    }
    let val: u64 = s[start..i].parse().ok()?;
    Some(if neg { val.wrapping_neg() } else { val })
}

/// Parses a `f32` from the leading token of `s`, matching C++ `std::stringstream >> float`.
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
        let mut exp_i = i + 1;
        if exp_i < bytes.len() && matches!(bytes[exp_i], b'+' | b'-') {
            exp_i += 1;
        }
        let exp_start = exp_i;
        while exp_i < bytes.len() && bytes[exp_i].is_ascii_digit() {
            exp_i += 1;
        }
        if exp_i > exp_start {
            i = exp_i;
        }
    }

    let val: f32 = s[start..i].parse().ok()?;
    if val.is_infinite() || (val == 0.0_f32 && has_nonzero) {
        return None;
    }
    Some(val)
}

/// Matches `static_cast<uint8_t>(strtoul(two_char_str, NULL, 16))` without panicking.
fn parse_hex_byte_strtoul(chunk: &[u8]) -> u8 {
    let mut i = 0usize;
    while i < chunk.len() && is_c_space(chunk[i]) {
        i += 1;
    }
    let mut val: u8 = 0;
    while i < chunk.len() {
        let digit = match chunk[i] {
            b'0'..=b'9' => chunk[i] - b'0',
            b'a'..=b'f' => chunk[i] - b'a' + 10,
            b'A'..=b'F' => chunk[i] - b'A' + 10,
            _ => break,
        };
        val = val.wrapping_mul(16).wrapping_add(digit);
        i += 1;
    }
    val
}

/// Parses an `<EnergySpectrum>` or `<BackgroundEnergySpectrum>` node from RadiaCode/BecqMoni XML.
fn parse_radiacode_meas(
    spectrum_node: &XmlNode,
    preceding_siblings: &[XmlNode],
    is_radiacode: bool,
) -> Result<Measurement> {
    let mut meas = Measurement::new();

    let real_time_node = spectrum_node.first_inode("MeasurementTime");
    let live_time_node = spectrum_node.first_inode("LiveTime");

    if let Some(rt_val) = real_time_node.and_then(|n| parse_float(&n.value)) {
        meas.real_time = rt_val;
    } else {
        meas.parse_warnings
            .push("Could not parse measurement duration.".to_owned());
    }
    meas.live_time = meas.real_time;

    if let Some(ltn) = live_time_node
        && !ltn.value.is_empty()
    {
        if let Some(lt_val) = parse_float(&ltn.value) {
            meas.live_time = lt_val;
        } else {
            meas.parse_warnings
                .push("Could not parse live-time.".to_owned());
        }
    }

    // Matches `spectrum_node->previous_sibling("StartTime")` (nearest preceding sibling).
    if let Some(st_node) = preceding_siblings
        .iter()
        .rev()
        .find(|n| n.name == "StartTime")
        && !st_node.value.is_empty()
    {
        meas.start_time = time_from_string(
            st_node.value.clone(),
            DateParseEndianType::LittleEndianFirst,
        );
    }

    if let Some(title_node) = spectrum_node.first_inode("SpectrumName") {
        meas.title = title_node.value.clone();
    }

    let channel_count_node = spectrum_node.first_inode("Spectrum").ok_or_else(|| {
        SpecUtilsError::SpecFile("No Spectrum node under the EnergySpectrum node".to_owned())
    })?;

    let mut num_exp_channels = 0usize;
    if let Some(nchan_node) = spectrum_node.first_inode("NumberOfChannels")
        && let Some(val) = parse_int(&nchan_node.value)
    {
        num_exp_channels = val.clamp(0, 4096) as usize;
    }

    let mut error_with_cc = false;
    let mut channel_counts = Vec::with_capacity(if num_exp_channels > 16 {
        num_exp_channels
    } else {
        1024
    });

    for dp in channel_count_node.children_named("DataPoint") {
        if channel_counts.len() > 65536 {
            return Err(SpecUtilsError::SpecFile(
                "Too many DataPoint entries".to_owned(),
            ));
        }
        let value = match parse_int(&dp.value) {
            Some(v) => v,
            None => {
                error_with_cc = true;
                0
            }
        };
        channel_counts.push(value as f32);
    }

    if error_with_cc {
        meas.parse_warnings
            .push("Some channel counts were not correctly parsed.".to_owned());
    }

    if num_exp_channels > 16 && num_exp_channels != channel_counts.len() {
        meas.parse_warnings.push(format!(
            "The number of parsed energy channels ({}) didn't match number of expected ({num_exp_channels}).",
            channel_counts.len()
        ));
    }

    let num_channels = channel_counts.len();
    if num_channels < 16 {
        return Err(SpecUtilsError::SpecFile(
            "Insufficient foreground spectrum channels.".to_owned(),
        ));
    }

    let gamma_sum: f64 = channel_counts.iter().map(|&v| f64::from(v)).sum();
    meas.gamma_counts = Some(Arc::new(channel_counts));

    let energy_cal_node = spectrum_node.first_inode("EnergyCalibration");
    if let Some(coeffs_node) = energy_cal_node.and_then(|n| n.first_inode("Coefficients")) {
        let mut cal_coefs = Vec::new();
        for coef_node in coeffs_node.children_named("Coefficient") {
            if let Some(coef_val) = parse_float(&coef_node.value) {
                cal_coefs.push(coef_val);
            } else {
                meas.parse_warnings
                    .push("Error parsing energy calibration coefficient to float.".to_owned());
            }
        }

        let mut newcal = EnergyCalibration::new();
        match newcal.set_polynomial(num_channels, &cal_coefs, &[]) {
            Ok(()) => {
                meas.energy_calibration = Arc::new(newcal);
            }
            Err(e) => {
                meas.parse_warnings
                    .push(format!("Error interpreting energy calibration: {e}"));
            }
        }
    }

    meas.gamma_count_sum = gamma_sum;
    meas.detector_name = "gamma".to_owned();
    meas.contained_neutron = false;

    if live_time_node.is_none_or(|n| n.value.is_empty()) && is_radiacode {
        meas.live_time = estimate_radiacode102_live_time(meas.real_time, meas.gamma_count_sum);
        if f64::from((meas.live_time - meas.real_time).abs()) > 0.001 * f64::from(meas.real_time) {
            meas.parse_warnings.push(
                "An estimated dead-time correction has been used to correct spectrum live-time."
                    .to_owned(),
            );
        }
    }

    Ok(meas)
}

impl SpecFile {
    /// Loads a RadiaCode/BecqMoni XML or RadiaCode spectrogram file from disk.
    // Ported from: src/SpecFile_radiacode.cpp:SpecFile::load_radiacode_file
    pub fn load_radiacode_file(&mut self, filename: &str) -> bool {
        let Ok(mut file) = File::open(filename) else {
            return false;
        };

        let mut success = self.load_from_radiacode(&mut file);
        if !success {
            let _ = file.seek(SeekFrom::Start(0));
            success = self.load_from_radiacode_spectrogram(&mut file);
        }

        if success {
            self.filename = filename.to_owned();
        }
        success
    }

    /// Parses a RadiaCode / BecqMoni XML file from a seekable reader.
    ///
    /// On failure, resets `self` and seeks `input` back to its original stream position.
    // Ported from: src/SpecFile_radiacode.cpp:SpecFile::load_from_radiacode
    pub fn load_from_radiacode<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(start_pos) = input.stream_position() else {
            return false;
        };

        if self.load_from_radiacode_inner(input, start_pos).is_err() {
            self.reset();
            let _ = input.seek(SeekFrom::Start(start_pos));
            return false;
        }
        true
    }

    fn load_from_radiacode_inner<R: Read + Seek>(
        &mut self,
        input: &mut R,
        start_pos: u64,
    ) -> Result<()> {
        let end_pos = input.seek(SeekFrom::End(0))?;
        input.seek(SeekFrom::Start(start_pos))?;

        let file_size = end_pos.saturating_sub(start_pos) as usize;
        if !(5 * 1024..=10 * 1024 * 1024).contains(&file_size) {
            return Err(SpecUtilsError::SpecFile(
                "RadiaCode XML file size out of expected bounds.".to_owned(),
            ));
        }

        let mut filedata = vec![0u8; file_size];
        input.read_exact(&mut filedata)?;

        const SIGNATURE_MAX_OFFSET: usize = 512;
        let fmtver_pos = find_bytes(&filedata, b"<FormatVersion>")
            .filter(|&p| p <= SIGNATURE_MAX_OFFSET)
            .ok_or_else(|| SpecUtilsError::SpecFile("Missing <FormatVersion>.".to_owned()))?;
        let _ = fmtver_pos;

        let dcr_pos = find_bytes(&filedata, b"<DeviceConfigReference>").ok_or_else(|| {
            SpecUtilsError::SpecFile("Missing <DeviceConfigReference>.".to_owned())
        })?;

        let energy_spectrum_pos = find_bytes(&filedata, b"<EnergySpectrum")
            .ok_or_else(|| SpecUtilsError::SpecFile("Missing <EnergySpectrum.".to_owned()))?;

        if energy_spectrum_pos < dcr_pos {
            return Err(SpecUtilsError::SpecFile(
                "<EnergySpectrum appears before <DeviceConfigReference>.".to_owned(),
            ));
        }

        let roots = parse_radiacode_xml_roots(&filedata)?;
        let base_node = roots
            .iter()
            .find(|n| n.name_ieq("ResultDataFile"))
            .ok_or_else(|| SpecUtilsError::SpecFile("Missing ResultDataFile node.".to_owned()))?;

        let data_list_node = base_node
            .first_inode("ResultDataList")
            .ok_or_else(|| SpecUtilsError::SpecFile("Missing ResultDataList node.".to_owned()))?;

        let mut is_radiacode = false;

        for n_root in data_list_node.children_named("ResultData") {
            if let Some(config_node) = n_root.first_inode("DeviceConfigReference")
                && let Some(name_node) = config_node.first_inode("Name")
                && !name_node.value.is_empty()
            {
                self.instrument_model = name_node.value.clone();
            }

            let (fg_idx, foreground_node) = n_root
                .children
                .iter()
                .enumerate()
                .find(|(_, c)| c.name_ieq("EnergySpectrum"))
                .ok_or_else(|| SpecUtilsError::SpecFile("No EnergySpectrum node.".to_owned()))?;

            if n_root.children[fg_idx + 1..]
                .iter()
                .any(|c| c.name == foreground_node.name)
            {
                return Err(SpecUtilsError::SpecFile(
                    "File contains more than one EnergySpectrum".to_owned(),
                ));
            }

            if let Some(serial_num_node) = foreground_node.first_inode("SerialNumber")
                && !serial_num_node.value.is_empty()
            {
                self.instrument_id = serial_num_node.value.clone();
                if let Some(model_suffix) = match_radiacode_serial(&self.instrument_id) {
                    let model_from_sn = format!("RadiaCode-{model_suffix}");
                    if !self.instrument_model.contains(&model_from_sn) {
                        self.instrument_model = model_from_sn;
                    }
                }
            }

            is_radiacode = is_radiacode || icontains(&self.instrument_model, "RadiaCode-");

            let mut fg_meas =
                parse_radiacode_meas(foreground_node, &n_root.children[..fg_idx], is_radiacode)?;
            fg_meas.source_type = SourceType::Foreground;
            let fg_nchan = fg_meas.num_gamma_channels();
            let fg_cal = Arc::clone(&fg_meas.energy_calibration);
            self.measurements.push(Arc::new(fg_meas));

            if let Some((bg_idx, background_node)) = n_root
                .children
                .iter()
                .enumerate()
                .find(|(_, c)| c.name_ieq("BackgroundEnergySpectrum"))
            {
                match parse_radiacode_meas(
                    background_node,
                    &n_root.children[..bg_idx],
                    is_radiacode,
                ) {
                    Ok(mut bg_meas) => {
                        bg_meas.source_type = SourceType::Background;
                        if !bg_meas.energy_calibration.valid()
                            && bg_meas.num_gamma_channels() == fg_nchan
                        {
                            bg_meas.energy_calibration = Arc::clone(&fg_cal);
                        }
                        self.measurements.push(Arc::new(bg_meas));
                    }
                    Err(e) => {
                        self.parse_warnings
                            .push(format!("Failed to parse background spectrum in file: {e}"));
                    }
                }
            }
        }

        guess_detector_from_radiacode_model(
            &self.instrument_model,
            &mut self.instrument_type,
            &mut self.manufacturer,
            &mut self.detector_type,
        );

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        Ok(())
    }

    /// Parses a RadiaCode tab-separated spectrogram file (`.rco`/`.rctrk`/etc.) from a seekable reader.
    ///
    /// On failure, resets `self` and seeks `input` back to its original stream position.
    // Ported from: src/SpecFile_radiacode.cpp:SpecFile::load_from_radiacode_spectrogram
    pub fn load_from_radiacode_spectrogram<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(start_pos) = input.stream_position() else {
            return false;
        };

        if self
            .load_from_radiacode_spectrogram_inner(input, start_pos)
            .is_err()
        {
            self.reset();
            let _ = input.seek(SeekFrom::Start(start_pos));
            return false;
        }
        true
    }

    fn load_from_radiacode_spectrogram_inner<R: Read + Seek>(
        &mut self,
        input: &mut R,
        start_pos: u64,
    ) -> Result<()> {
        let end_pos = input.seek(SeekFrom::End(0))?;
        input.seek(SeekFrom::Start(start_pos))?;

        let file_size = end_pos.saturating_sub(start_pos) as usize;
        if file_size < 1024 {
            return Err(SpecUtilsError::SpecFile(
                "File too small to be a RadiaCode spectrogram.".to_owned(),
            ));
        }

        const MAX_HEADER_LEN: usize = 512;
        let mut header_bytes = [0u8; MAX_HEADER_LEN];
        input.read_exact(&mut header_bytes)?;
        input.seek(SeekFrom::Start(start_pos))?;

        let headerdata = String::from_utf8_lossy(&header_bytes).into_owned();
        if !headerdata.contains("Spectrogram:")
            || !headerdata.contains("Accumulation time:")
            || !headerdata.contains("Timestamp:")
            || !headerdata.contains("Time:")
            || !headerdata.contains("Channels:")
        {
            return Err(SpecUtilsError::SpecFile(
                "Not a RadiaCode spectrogram header.".to_owned(),
            ));
        }

        let buf_reader = BufReader::new(input);
        let mut line_reader = SafeLineReader::new(buf_reader);

        // Consume initial empty lines and the header line.
        let mut header = String::new();
        while line_reader.next_line_str(&mut header, 10 * 1024)? && header.is_empty() {}

        let get_header_field_str = |field: &str, required: bool| -> Result<String> {
            let needle = format!("{field}:");
            let Some(pos) = headerdata.find(&needle) else {
                if required {
                    return Err(SpecUtilsError::SpecFile(format!(
                        "radiacode expected header field, '{field}', not found"
                    )));
                }
                return Ok(String::new());
            };
            let rest = &headerdata[pos + needle.len()..];
            let mut value = match rest.find('\t') {
                Some(tab_pos) => rest[..tab_pos].to_owned(),
                None => rest.to_owned(),
            };
            trim(&mut value);
            Ok(value)
        };

        let name = get_header_field_str("Spectrogram", true)?;
        let time_str = get_header_field_str("Time", true)?;
        let timestamp_str = get_header_field_str("Timestamp", true)?;
        let channels_str = get_header_field_str("Channels", true)?;
        let serial_num = get_header_field_str("Device serial", false)?;
        let _flags = get_header_field_str("Flags", false)?;
        let comment = get_header_field_str("Comment", false)?;

        let start_time = time_from_string(time_str, DateParseEndianType::MiddleEndianFirst);

        let timestamp = parse_sstream_u64(&timestamp_str)
            .ok_or_else(|| SpecUtilsError::SpecFile("Unexpected timestamp format".to_owned()))?;

        let num_channels_u64 = parse_sstream_u64(&channels_str)
            .ok_or_else(|| SpecUtilsError::SpecFile("Invalid 'Channels' field".to_owned()))?;
        if !(16..=4096).contains(&num_channels_u64) {
            return Err(SpecUtilsError::SpecFile(
                "Invalid 'Channels' field".to_owned(),
            ));
        }
        let num_channels = num_channels_u64 as usize;

        let mut warnings: Vec<String> = Vec::new();
        let add_file_warning = |warnings: &mut Vec<String>, msg: String| {
            if !warnings.contains(&msg) {
                warnings.push(msg);
            }
        };

        let mut meass: Vec<Arc<Measurement>> = Vec::new();
        let mut energy_cal = Arc::new(EnergyCalibration::new());

        const MAX_MEASUREMENTS: usize = 50_000;
        const MAX_TOTAL_CHANNELS: usize = 64 * 1024 * 1024;

        let mut sample_num = 0i32;
        let mut last_timestamp = timestamp;
        let mut skipped_lines = 0usize;
        let mut total_lines = 0usize;
        let mut line = String::new();
        let mut line_warning = true;

        while line_reader.next_line_str(&mut line, 64 * 1024)? {
            total_lines += 1;

            if line_warning
                && skipped_lines > 5
                && total_lines > 10
                && skipped_lines > (total_lines / 10)
            {
                add_file_warning(&mut warnings, "Many invalid lines detected".to_owned());
                line_warning = false;
            }

            trim(&mut line);
            if line.is_empty() {
                skipped_lines += 1;
                continue;
            }

            // Optional hex-encoded energy calibration on the first line after the header.
            const PFX: &str = "Spectrum: ";
            if let Some(pfx_pos) = line.find(PFX)
                && total_lines == 1
                && line.len() >= pfx_pos + PFX.len() + 47
            {
                let ds = pfx_pos + PFX.len();
                let line_bytes = line.as_bytes();
                let mut raw_bytes = [0u8; 16];
                for (i, slot) in raw_bytes.iter_mut().enumerate() {
                    let start = ds + i * 3;
                    *slot = parse_hex_byte_strtoul(&line_bytes[start..start + 2]);
                }

                let mut cal_coefs = Vec::with_capacity(3);
                for i in 0..3 {
                    let off = 4 * i + 4;
                    let tmp = f32::from_le_bytes([
                        raw_bytes[off],
                        raw_bytes[off + 1],
                        raw_bytes[off + 2],
                        raw_bytes[off + 3],
                    ]);
                    cal_coefs.push(tmp);
                }

                let mut new_cal = EnergyCalibration::new();
                match new_cal.set_polynomial(num_channels, &cal_coefs, &[]) {
                    Ok(()) => {
                        energy_cal = Arc::new(new_cal);
                    }
                    Err(e) => {
                        add_file_warning(
                            &mut warnings,
                            format!("Error interpreting energy calibration: {e}"),
                        );
                    }
                }
                continue;
            }

            if !line.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                skipped_lines += 1;
                continue;
            }

            let Some(end_timestamp_pos) = line.find('\t') else {
                skipped_lines += 1;
                continue;
            };

            let Some(this_timestamp) = parse_sstream_u64(&line[..end_timestamp_pos]) else {
                skipped_lines += 1;
                continue;
            };

            let Some(rel_end_nsecond) = line[end_timestamp_pos + 1..].find('\t') else {
                skipped_lines += 1;
                continue;
            };
            let end_nsecond = end_timestamp_pos + 1 + rel_end_nsecond;
            if end_nsecond + 4 > line.len() {
                skipped_lines += 1;
                continue;
            }

            let Some(num_seconds) = parse_sstream_f32(&line[end_timestamp_pos + 1..=end_nsecond])
            else {
                skipped_lines += 1;
                continue;
            };

            let counts_bytes = &line.as_bytes()[end_nsecond + 1..];
            let mut meas_warnings = Vec::new();
            let mut channel_counts = Vec::new();
            if !split_to_floats_bytes(counts_bytes, &mut channel_counts, 0) {
                meas_warnings.push("All channel counts may not have been read.".to_owned());
            }

            if channel_counts.len() < 2 {
                skipped_lines += 1;
                continue;
            }

            if channel_counts.len() > num_channels {
                return Err(SpecUtilsError::SpecFile(
                    "More channel counts than expected".to_owned(),
                ));
            }

            if meass.len() >= MAX_MEASUREMENTS
                || (meass.len() + 1).saturating_mul(num_channels) > MAX_TOTAL_CHANNELS
            {
                return Err(SpecUtilsError::SpecFile(
                    "Too many spectra in file".to_owned(),
                ));
            }

            channel_counts.resize(num_channels, 0.0_f32);

            let mut real_time = if last_timestamp <= this_timestamp {
                num_seconds
            } else {
                // Preserves C++ uint64_t wraparound subtraction behavior.
                let implied =
                    (1.0e-8_f64 * (this_timestamp.wrapping_sub(last_timestamp) as f64)) as f32;
                if f64::from((implied - num_seconds).abs()) > 1.5 {
                    meas_warnings.push(format!(
                        "Indeterminant real-time: timestamp implied {implied:.6} seconds"
                    ));
                    num_seconds
                } else {
                    implied
                }
            };

            if real_time < 0.0_f32 || real_time.is_infinite() || real_time.is_nan() {
                meas_warnings.push("Real-time was negative, setting to zero.".to_owned());
                real_time = 0.0_f32;
            }

            last_timestamp = this_timestamp;
            let gamma_sum: f64 = channel_counts.iter().map(|&v| f64::from(v)).sum();

            let mut meas = Measurement::new();
            meas.real_time = real_time;
            meas.live_time = estimate_radiacode102_live_time(real_time, gamma_sum);
            meas.gamma_counts = Some(Arc::new(channel_counts));
            meas.gamma_count_sum = gamma_sum;
            meas.parse_warnings = meas_warnings;
            meas.energy_calibration = Arc::clone(&energy_cal);
            meas.sample_number = sample_num;
            meas.detector_name = "gamma".to_owned();

            if !is_special(start_time) && this_timestamp > timestamp {
                let nticks = this_timestamp - timestamp;
                let delta_ms = (nticks / 10_000) as i64;
                let delta_us = delta_ms.saturating_mul(1_000);
                meas.start_time =
                    TimePoint::from_micros(start_time.as_micros().saturating_add(delta_us));
            }

            meass.push(Arc::new(meas));
            sample_num += 1;
        }

        if meass.is_empty() {
            return Err(SpecUtilsError::SpecFile("No measurements".to_owned()));
        }

        self.measurements = meass;
        self.instrument_id = serial_num;
        self.parse_warnings.extend(warnings);

        if !name.is_empty() {
            self.remarks.push(format!("Name: {name}"));
        }
        if !comment.is_empty() {
            self.remarks.push(format!("Comment: {comment}"));
        }

        guess_detector_from_radiacode_model(
            &self.instrument_model,
            &mut self.instrument_type,
            &mut self.manufacturer,
            &mut self.detector_type,
        );

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;
    use std::io::Cursor;

    #[test]
    fn radiacode_xml_fg_bg_and_serial_patch() {
        let mut xml = String::from(
            r#"<?xml version="1.0"?>
<ResultDataFile xmlns:xsd="http://www.w3.org/2001/XMLSchema">
  <FormatVersion>120920</FormatVersion>
  <ResultDataList>
    <ResultData>
      <DeviceConfigReference>
        <Name>RadiaCode-101</Name>
      </DeviceConfigReference>
      <StartTime>2023-08-15T10:00:00</StartTime>
      <EndTime>2023-08-15T10:05:00</EndTime>
      <EnergySpectrum>
        <NumberOfChannels>256</NumberOfChannels>
        <SpectrumName>FgSpec</SpectrumName>
        <SerialNumber>RC-103G-123456</SerialNumber>
        <EnergyCalibration>
          <PolynomialOrder>2</PolynomialOrder>
          <Coefficients>
            <Coefficient>1.5</Coefficient>
            <Coefficient>3.0</Coefficient>
            <Coefficient>0.001</Coefficient>
          </Coefficients>
        </EnergyCalibration>
        <MeasurementTime>300</MeasurementTime>
        <Spectrum>
"#,
        );
        for i in 0..256 {
            let _ = writeln!(xml, "          <DataPoint>{}</DataPoint>", i % 10 + 1);
        }
        xml.push_str(
            r#"        </Spectrum>
      </EnergySpectrum>
      <StartTime>2023-08-15T09:00:00</StartTime>
      <EndTime>2023-08-15T09:10:00</EndTime>
      <BackgroundEnergySpectrum>
        <NumberOfChannels>256</NumberOfChannels>
        <SpectrumName>BgSpec</SpectrumName>
        <MeasurementTime>600</MeasurementTime>
        <Spectrum>
"#,
        );
        for _ in 0..256 {
            xml.push_str("          <DataPoint>2</DataPoint>\n");
        }
        xml.push_str(
            r#"        </Spectrum>
      </BackgroundEnergySpectrum>
    </ResultData>
  </ResultDataList>
</ResultDataFile>
"#,
        );
        assert!(xml.len() >= 5 * 1024);

        let mut sf = SpecFile::new();
        let mut cursor = Cursor::new(xml.as_bytes());
        assert!(sf.load_from_radiacode(&mut cursor));
        assert_eq!(sf.num_measurements(), 2);
        assert_eq!(sf.instrument_id(), "RC-103G-123456");
        assert_eq!(sf.instrument_model(), "RadiaCode-103G");
        assert_eq!(sf.manufacturer(), "Scan-Electronics");
        assert_eq!(sf.detector_type(), DetectorType::RadiaCodeGAGG10);

        let fg = sf
            .measurements()
            .iter()
            .find(|m| m.source_type() == SourceType::Foreground);
        let bg = sf
            .measurements()
            .iter()
            .find(|m| m.source_type() == SourceType::Background);
        assert!(fg.is_some());
        assert!(bg.is_some());
        if let (Some(fg), Some(bg)) = (fg, bg) {
            assert_eq!(fg.title(), "FgSpec");
            assert_eq!(bg.title(), "BgSpec");
            assert_eq!(fg.num_gamma_channels(), 256);
            assert_eq!(bg.num_gamma_channels(), 256);
            assert!(fg.energy_calibration().valid());
            // Background had no calibration so it inherited foreground's.
            assert!(bg.energy_calibration().valid());
            // Background StartTime preceded BackgroundEnergySpectrum (09:00 vs 10:00).
            assert!(bg.start_time() < fg.start_time());
        }
    }

    #[test]
    fn radiacode_spectrogram_with_hex_cal() {
        let mut bytes = [0u8; 16];
        bytes[0..4].copy_from_slice(&100u32.to_le_bytes());
        bytes[4..8].copy_from_slice(&2.0_f32.to_le_bytes());
        bytes[8..12].copy_from_slice(&2.5_f32.to_le_bytes());
        bytes[12..16].copy_from_slice(&0.0005_f32.to_le_bytes());
        let hex: String = bytes
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");

        let mut txt = String::from(
            "Spectrogram: TestTrack\tTime: 2023-09-01 12:00:00\tTimestamp: 638291664000000000\tAccumulation time: 20\tChannels: 32\tDevice serial: RC-102-000123\tComment: Hello\tFlags: 0\n",
        );
        let _ = writeln!(txt, "Spectrum: {hex}");
        for i in 0..40u64 {
            let ts = 638_291_664_000_000_000u64 + (i + 1) * 10_000_000;
            let _ = writeln!(txt, "{ts}\t1\t0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15");
        }
        assert!(txt.len() >= 1024);

        let mut sf = SpecFile::new();
        let mut cursor = Cursor::new(txt.as_bytes());
        assert!(sf.load_from_radiacode_spectrogram(&mut cursor));
        assert_eq!(sf.num_measurements(), 40);
        assert_eq!(sf.instrument_id(), "RC-102-000123");
        assert!(sf.remarks().contains(&"Name: TestTrack".to_owned()));
        assert!(sf.remarks().contains(&"Comment: Hello".to_owned()));

        if let Ok(m) = sf.measurement_at_index(0) {
            assert_eq!(m.num_gamma_channels(), 32);
            assert!(m.energy_calibration().valid());
            assert!((m.calibration_coeffs()[0] - 2.0).abs() < 1e-4);
            assert!((m.calibration_coeffs()[1] - 2.5).abs() < 1e-4);
            assert!((m.gamma_count_sum() - 120.0).abs() < 1e-5);
            assert!(!is_special(m.start_time()));
        }
    }

    #[test]
    fn radiacode_failure_resets_and_rewinds() {
        let data = vec![b'x'; 6000];
        let mut cursor = Cursor::new(data.as_slice());
        assert!(cursor.seek(SeekFrom::Start(17)).is_ok());

        let mut sf = SpecFile::new();
        sf.set_manufacturer("Old");
        assert!(!sf.load_from_radiacode(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(cursor.position(), 17);

        sf.set_manufacturer("Old2");
        assert!(!sf.load_from_radiacode_spectrogram(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(cursor.position(), 17);
    }
}
