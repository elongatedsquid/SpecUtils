// Ported from: src/SpecFile_xml_other.cpp

//! ScanData XML (SAIC RPM8 portal monitor) and CAEN Hexagon GXML spectrum file parsers.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::date_time::{DateParseEndianType, TimePoint, time_from_string};
use crate::energy_calibration::{EnergyCalibration, SM_MAX_CHANNELS, SM_MIN_CHANNELS};
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{DetectorType, OccupancyStatus, SourceType, cleanup_flags};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{parse_float, parse_int, split_to_floats_bytes};
use crate::xml_dom::{XmlNode, unescape_xml};
use crate::{Result, SpecUtilsError};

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
fn parse_other_xml_roots(mut data: &[u8]) -> Result<Vec<XmlNode>> {
    while data.last() == Some(&0) {
        data = &data[..data.len() - 1];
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

// Ported from: src/SpecFile_xml_other.cpp:is_candidate_scan_data
fn is_candidate_scan_data<R: Read + Seek>(input: &mut R) -> bool {
    let Ok(start_pos) = input.stream_position() else {
        return false;
    };
    let mut buffer = [0u8; 256];
    let ok = input.read_exact(&mut buffer).is_ok();
    let _ = input.seek(SeekFrom::Start(start_pos));
    if !ok {
        return false;
    }

    let nlength = buffer.iter().filter(|&&b| b != 0).count();
    if nlength + 8 < 256 {
        return false;
    }

    let nul_pos = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
    find_bytes(&buffer[..nul_pos], b"<scanData>").is_some()
}

/// Maps RSP number (`1..=8`) to N42 panel name (`Aa1`..`Da2`).
// Ported from: src/SpecFile_xml_other.cpp:rsp_name
fn rsp_name(name: &str) -> String {
    const RSPM_NAMES: [&str; 8] = ["Aa1", "Aa2", "Ba1", "Ba2", "Ca1", "Ca2", "Da1", "Da2"];
    if let Some(rsp_num) = parse_int(name)
        && (1..=8).contains(&rsp_num)
    {
        return RSPM_NAMES[(rsp_num - 1) as usize].to_owned();
    }
    name.to_owned()
}

// Ported from: src/SpecFile_xml_other.cpp:is_candidate_gxml
fn is_candidate_gxml<R: Read + Seek>(input: &mut R) -> bool {
    let Ok(start_pos) = input.stream_position() else {
        return false;
    };
    let mut buffer = [0u8; 256];
    let ok = input.read_exact(&mut buffer).is_ok();
    let _ = input.seek(SeekFrom::Start(start_pos));
    if !ok {
        return false;
    }

    let nul_pos = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
    let head = &buffer[..nul_pos];
    find_bytes(head, b"<BGAMMA>").is_some() || find_bytes(head, b"<bgamma>").is_some()
}

fn get_or_create_scan_energy_cal(
    energy_cals: &mut BTreeMap<usize, Arc<EnergyCalibration>>,
    nchannel: usize,
) -> Result<Arc<EnergyCalibration>> {
    if let Some(existing) = energy_cals.get(&nchannel) {
        return Ok(Arc::clone(existing));
    }

    let mut cal = EnergyCalibration::new();
    if nchannel == 9 {
        let edges = vec![
            0.0_f32, 109.0, 167.6, 284.8, 519.1, 987.9, 1163.7, 1456.6, 2862.9, 3027.0,
        ];
        cal.set_lower_channel_energy(9, edges)?;
    } else if nchannel >= SM_MIN_CHANNELS {
        if nchannel >= SM_MAX_CHANNELS {
            return Err(SpecUtilsError::SpecFile(
                "Too many channels in ScanData XML".to_owned(),
            ));
        }
        cal.set_default_polynomial(nchannel, &[0.0_f32, 3000.0_f32 / (nchannel as f32)], &[])?;
    }

    let shared = Arc::new(cal);
    energy_cals.insert(nchannel, Arc::clone(&shared));
    Ok(shared)
}

impl SpecFile {
    /// Loads a ScanData XML portal monitor file from disk.
    // Ported from: src/SpecFile_xml_other.cpp:SpecFile::load_xml_scan_data_file
    pub fn load_xml_scan_data_file(&mut self, filename: &str) -> bool {
        let Ok(mut file) = File::open(filename) else {
            return false;
        };

        let success = self.load_from_xml_scan_data(&mut file);
        if success {
            self.filename = filename.to_owned();
        }
        success
    }

    /// Parses a ScanData XML portal monitor file from a seekable reader.
    ///
    /// On failure, resets `self` and seeks `input` back to its original stream position.
    // Ported from: src/SpecFile_xml_other.cpp:SpecFile::load_from_xml_scan_data
    pub fn load_from_xml_scan_data<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(start_pos) = input.stream_position() else {
            return false;
        };

        if self
            .load_from_xml_scan_data_inner(input, start_pos)
            .is_err()
        {
            let _ = input.seek(SeekFrom::Start(start_pos));
            self.reset();
            return false;
        }
        true
    }

    fn load_from_xml_scan_data_inner<R: Read + Seek>(
        &mut self,
        input: &mut R,
        start_pos: u64,
    ) -> Result<()> {
        if !is_candidate_scan_data(input) {
            return Err(SpecUtilsError::SpecFile(
                "Not ScanData XML file candidate.".to_owned(),
            ));
        }

        let cur_pos = input.stream_position()?;
        let end_pos = input.seek(SeekFrom::End(0))?;
        let file_size = end_pos.saturating_sub(start_pos) as usize;
        input.seek(SeekFrom::Start(cur_pos))?;
        if file_size > 100 * 1024 * 1024 {
            return Err(SpecUtilsError::SpecFile(
                "ScanData XML file too large.".to_owned(),
            ));
        }

        let mut data = Vec::with_capacity(file_size);
        input.read_to_end(&mut data)?;

        let roots = parse_other_xml_roots(&data)?;
        let scan_data = roots
            .iter()
            .find(|n| n.name == "scanData")
            .ok_or_else(|| SpecUtilsError::SpecFile("No scanData element".to_owned()))?;

        let mut energy_cals: BTreeMap<usize, Arc<EnergyCalibration>> = BTreeMap::new();

        for segment_results in scan_data.children_named("SegmentResults") {
            let rsp_id_str = segment_results
                .first_node("RspId")
                .map_or("", |n| n.value.as_str());
            if rsp_id_str.is_empty() {
                return Err(SpecUtilsError::SpecFile(
                    "Empty or missing RspId under SegmentResults.".to_owned(),
                ));
            }
            if rsp_id_str == "17" {
                continue;
            }

            let time_str = segment_results
                .first_node("GammaLastBackgroundTime")
                .map_or("", |n| n.value.as_str());

            let mut gamma_counts = Vec::new();
            for gb in segment_results.children_named("GammaBackground") {
                let val = parse_float(&gb.value).ok_or_else(|| {
                    SpecUtilsError::SpecFile("Failed to parse GammaBackground float".to_owned())
                })?;
                gamma_counts.push(val);
            }

            let mut neutron_counts: Vec<f32> = Vec::new();
            for i in 1..=4usize {
                let name = format!("NeutronBackground{i}");
                if let Some(el) = segment_results.first_node(&name) {
                    if neutron_counts.len() < i {
                        neutron_counts.resize(i, 0.0_f32);
                    }
                    let val = parse_float(&el.value).ok_or_else(|| {
                        SpecUtilsError::SpecFile(
                            "Failed to parse NeutronBackground float".to_owned(),
                        )
                    })?;
                    neutron_counts[i - 1] = val;
                }
            }

            if gamma_counts.is_empty() && neutron_counts.is_empty() {
                continue;
            }

            if gamma_counts.len() == 10 {
                gamma_counts.remove(0);
            }

            if !gamma_counts.is_empty() {
                let mut meas = Measurement::new();
                meas.detector_name = rsp_name(rsp_id_str);
                meas.energy_calibration =
                    get_or_create_scan_energy_cal(&mut energy_cals, gamma_counts.len())?;
                meas.contained_neutron = false;
                meas.gamma_count_sum = gamma_counts.iter().map(|&v| f64::from(v)).sum();
                meas.gamma_counts = Some(Arc::new(gamma_counts));
                meas.start_time =
                    time_from_string(time_str.to_owned(), DateParseEndianType::MiddleEndianFirst);
                meas.source_type = SourceType::Background;
                meas.occupied = OccupancyStatus::NotOccupied;
                meas.sample_number = 0;
                meas.live_time = 1.0_f32;
                meas.real_time = 1.0_f32;
                self.measurements.push(Arc::new(meas));
            }

            if !neutron_counts.is_empty() {
                let mut meas = Measurement::new();
                meas.detector_name = format!("{}N", rsp_name(rsp_id_str));
                meas.contained_neutron = true;
                meas.neutron_counts_sum = neutron_counts.iter().map(|&v| f64::from(v)).sum();
                meas.neutron_counts = neutron_counts;
                meas.start_time =
                    time_from_string(time_str.to_owned(), DateParseEndianType::MiddleEndianFirst);
                meas.source_type = SourceType::Background;
                meas.occupied = OccupancyStatus::NotOccupied;
                meas.sample_number = 0;
                meas.live_time = 1.0_f32;
                meas.real_time = 1.0_f32;
                self.measurements.push(Arc::new(meas));
            }
        }

        let mut panel_num = 0i32;
        for panel_data_list in scan_data.children_named("PanelDataList") {
            panel_num += 1;

            for item in panel_data_list.children_named("item") {
                let sample_date_time = item.first_node("SampleDateTime");
                let sample_id = item.first_node("SampleId");

                let mut gamma_counts = Vec::new();
                for gd in item.children_named("GammaData") {
                    let val = parse_float(&gd.value).ok_or_else(|| {
                        SpecUtilsError::SpecFile("Failed to parse GammaData float".to_owned())
                    })?;
                    gamma_counts.push(val);
                }

                let mut neutron_counts = Vec::new();
                for nd in item.children_named("NeutronData") {
                    let val = parse_float(&nd.value).ok_or_else(|| {
                        SpecUtilsError::SpecFile("Failed to parse NeutronData float".to_owned())
                    })?;
                    neutron_counts.push(val);
                }

                let rsp_id_str = panel_num.to_string();
                let time_str = sample_date_time.map_or("", |n| n.value.as_str());
                let sample_num = sample_id.and_then(|n| parse_int(&n.value)).unwrap_or(-1);

                if !gamma_counts.is_empty() {
                    let mut meas = Measurement::new();
                    meas.detector_name = rsp_name(&rsp_id_str);
                    meas.energy_calibration =
                        get_or_create_scan_energy_cal(&mut energy_cals, gamma_counts.len())?;
                    meas.contained_neutron = false;
                    meas.gamma_count_sum = gamma_counts.iter().map(|&v| f64::from(v)).sum();
                    meas.gamma_counts = Some(Arc::new(gamma_counts));
                    meas.start_time = time_from_string(
                        time_str.to_owned(),
                        DateParseEndianType::MiddleEndianFirst,
                    );
                    meas.source_type = SourceType::Foreground;
                    meas.occupied = OccupancyStatus::Occupied;
                    meas.sample_number = sample_num;
                    meas.live_time = 0.1_f32;
                    meas.real_time = 0.1_f32;
                    self.measurements.push(Arc::new(meas));
                }

                if !neutron_counts.is_empty() {
                    let mut meas = Measurement::new();
                    meas.detector_name = format!("{}N", rsp_name(&rsp_id_str));
                    meas.contained_neutron = true;
                    meas.neutron_counts_sum = neutron_counts.iter().map(|&v| f64::from(v)).sum();
                    meas.neutron_counts = neutron_counts;
                    meas.start_time = time_from_string(
                        time_str.to_owned(),
                        DateParseEndianType::MiddleEndianFirst,
                    );
                    meas.source_type = SourceType::Foreground;
                    meas.occupied = OccupancyStatus::Occupied;
                    meas.sample_number = sample_num;
                    meas.live_time = 0.1_f32;
                    meas.real_time = 0.1_f32;
                    self.measurements.push(Arc::new(meas));
                }
            }
        }

        if self.measurements.is_empty() {
            return Err(SpecUtilsError::SpecFile("No measurements".to_owned()));
        }

        self.instrument_type = "Portal Monitor".to_owned();
        if energy_cals.contains_key(&9) {
            self.detector_type = DetectorType::SAIC8;
            self.manufacturer = "SAIC".to_owned();
            self.instrument_model = "RPM8".to_owned();
        }

        if let Some(n) = scan_data.first_node("RpmID")
            && !n.value.is_empty()
        {
            self.instrument_id = n.value.clone();
        }
        if let Some(n) = scan_data.first_node("ScanId")
            && !n.value.is_empty()
        {
            self.uuid = n.value.clone();
        }

        if let Some(lane) = scan_data.first_node("LaneDescription") {
            if let Some(n) = lane.first_node("type") {
                self.remarks.push(format!("Lane Type: {}", n.value));
            }
            if let Some(n) = lane.first_node("vector") {
                self.remarks.push(format!("Lane Vector: {}", n.value));
            }
            if let Some(n) = lane.first_node("conveyance") {
                self.remarks.push(format!("Lane Conveyance: {}", n.value));
            }
            if let Some(n) = lane.first_node("width") {
                self.remarks.push(format!("Lane Width: {}", n.value));
            }
        }

        if let Some(seg) = scan_data.first_node("SegmentDescription") {
            if let Some(n) = seg.first_node("DataSourceId") {
                self.remarks.push(format!("DataSourceId: {}", n.value));
            }
            if let Some(n) = seg.first_node("VehicleId") {
                self.remarks.push(format!("VehicleId: {}", n.value));
            }
            // Preserves exact C++ SpecFile_xml_other.cpp:470 remark prefix ("VehicleId: ") for AlarmVehicle.
            if let Some(n) = seg.first_node("AlarmVehicle") {
                self.remarks.push(format!("VehicleId: {}", n.value));
            }
        }

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        Ok(())
    }

    /// Loads a CAEN Hexagon GXML spectrum file from disk.
    // Ported from: src/SpecFile_xml_other.cpp:SpecFile::load_caen_gxml_file
    pub fn load_caen_gxml_file(&mut self, filename: &str) -> bool {
        let Ok(mut file) = File::open(filename) else {
            return false;
        };

        let success = self.load_from_caen_gxml(&mut file);
        if success {
            self.filename = filename.to_owned();
        }
        success
    }

    /// Parses a CAEN Hexagon GXML spectrum file from a seekable reader.
    ///
    /// On failure, resets `self` and seeks `input` back to its original stream position.
    // Ported from: src/SpecFile_xml_other.cpp:SpecFile::load_from_caen_gxml
    pub fn load_from_caen_gxml<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(start_pos) = input.stream_position() else {
            return false;
        };

        if self.load_from_caen_gxml_inner(input, start_pos).is_err() {
            let _ = input.seek(SeekFrom::Start(start_pos));
            self.reset();
            return false;
        }
        true
    }

    fn load_from_caen_gxml_inner<R: Read + Seek>(
        &mut self,
        input: &mut R,
        start_pos: u64,
    ) -> Result<()> {
        if !is_candidate_gxml(input) {
            return Err(SpecUtilsError::SpecFile(
                "Not GXML file candidate.".to_owned(),
            ));
        }

        let cur_pos = input.stream_position()?;
        let end_pos = input.seek(SeekFrom::End(0))?;
        let gxml_file_size = end_pos.saturating_sub(start_pos) as usize;
        input.seek(SeekFrom::Start(cur_pos))?;
        if gxml_file_size > 10 * 1024 * 1024 {
            return Err(SpecUtilsError::SpecFile("GXML file too large.".to_owned()));
        }

        let mut data = Vec::with_capacity(gxml_file_size);
        input.read_to_end(&mut data)?;

        let roots = parse_other_xml_roots(&data)?;
        let bgamma_node = roots
            .iter()
            .find(|n| n.name_ieq("BGAMMA"))
            .ok_or_else(|| SpecUtilsError::SpecFile("No BGAMMA element".to_owned()))?;

        let spectrum_node = bgamma_node
            .first_inode("SPECTRUM")
            .ok_or_else(|| SpecUtilsError::SpecFile("No SPECTRUM element".to_owned()))?;

        let data_node = spectrum_node
            .first_inode("DATA")
            .filter(|n| n.value.len() >= 16)
            .ok_or_else(|| SpecUtilsError::SpecFile("No spectrum DATA element".to_owned()))?;

        let mut warnings = Vec::new();
        let mut remarks = Vec::new();
        let mut counts = Vec::new();
        if !split_to_floats_bytes(data_node.value.as_bytes(), &mut counts, SM_MAX_CHANNELS + 1) {
            warnings.push("May not have read in all channel counts.".to_owned());
        }

        if counts.len() < 16 {
            return Err(SpecUtilsError::SpecFile("No channel counts".to_owned()));
        }

        let mut live_time = 0.0_f32;
        if let Some(lt) = spectrum_node
            .first_inode("ELT")
            .filter(|n| !n.value.is_empty())
            .and_then(|n| parse_float(&n.value))
        {
            live_time = lt;
        } else {
            warnings.push("Unable to parse live time.".to_owned());
        }

        let mut real_time = 0.0_f32;
        if let Some(rt) = spectrum_node
            .first_inode("ERT")
            .filter(|n| !n.value.is_empty())
            .and_then(|n| parse_float(&n.value))
        {
            real_time = rt;
        } else {
            warnings.push("Unable to parse real time.".to_owned());
        }

        let mut start_time = TimePoint::ZERO;
        if let Some(meas_node) = bgamma_node.first_inode("MEASUREMENT") {
            let operator_node = meas_node.first_inode("OPERATOR");
            let start_node = meas_node.first_inode("START");
            let comments_node = meas_node.first_inode("COMMENTS");
            let tags_node = meas_node.first_inode("TAGS");

            if let Some(n) = start_node
                && !n.value.is_empty()
            {
                start_time =
                    time_from_string(n.value.clone(), DateParseEndianType::MiddleEndianFirst);
            }
            if let Some(n) = comments_node
                && !n.value.is_empty()
            {
                remarks.push(n.value.clone());
            }
            if let Some(n) = tags_node
                && !n.value.is_empty()
            {
                remarks.push(format!("TAGS: {}", n.value));
            }
            if let Some(n) = operator_node
                && !n.value.is_empty()
            {
                remarks.push(format!("Operator: {}", n.value));
            }
        }

        if let Some(ch_start_node) = spectrum_node.first_inode("CHNNLSTART")
            && ch_start_node.value != "0"
        {
            warnings.push(format!(
                "File defined a channel start of '{}' - which is not handled.",
                ch_start_node.value
            ));
        }

        if let Some(ch_end_node) = spectrum_node.first_inode("CHNNLEND") {
            let val = parse_int(&ch_end_node.value).unwrap_or(0);
            if val != (counts.len() - 1) as i32 {
                warnings.push(format!(
                    "File defined a channel end of '{}' - which is not handled.",
                    ch_end_node.value
                ));
            }
        }

        let gamma_sum: f64 = counts.iter().map(|&v| f64::from(v)).sum();
        let mut meas = Measurement::new();
        meas.gamma_counts = Some(Arc::new(counts));
        meas.start_time = start_time;
        meas.real_time = real_time;
        meas.live_time = live_time;
        meas.gamma_count_sum = gamma_sum;

        self.measurements.push(Arc::new(meas));
        self.parse_warnings = warnings;
        self.remarks = remarks;
        self.manufacturer = "CAEN".to_owned();
        self.instrument_model = "Hexagon".to_owned();
        self.instrument_type = String::new();
        self.detector_type = DetectorType::Unknown;

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date_time::is_special;
    use std::io::Cursor;

    #[test]
    fn scan_data_xml_parse() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<scanData>
  <RpmID>RPM-007</RpmID>
  <ScanId>SCAN-999</ScanId>
  <LaneDescription>
    <type>Cargo</type>
    <vector>North</vector>
    <conveyance>Truck</conveyance>
    <width>4.5</width>
  </LaneDescription>
  <SegmentDescription>
    <DataSourceId>DS1</DataSourceId>
    <VehicleId>VEH-1</VehicleId>
    <AlarmVehicle>true</AlarmVehicle>
  </SegmentDescription>
  <SegmentResults>
    <RspId>17</RspId>
    <GammaBackground>999</GammaBackground>
  </SegmentResults>
  <SegmentResults>
    <RspId>1</RspId>
    <GammaLastBackgroundTime>2021-06-01T08:00:00</GammaLastBackgroundTime>
    <GammaBackground>5</GammaBackground>
    <GammaBackground>10</GammaBackground>
    <GammaBackground>20</GammaBackground>
    <GammaBackground>30</GammaBackground>
    <GammaBackground>40</GammaBackground>
    <GammaBackground>50</GammaBackground>
    <GammaBackground>60</GammaBackground>
    <GammaBackground>70</GammaBackground>
    <GammaBackground>80</GammaBackground>
    <GammaBackground>90</GammaBackground>
    <NeutronBackground2>3</NeutronBackground2>
  </SegmentResults>
  <PanelDataList>
    <item>
      <SampleDateTime>2021-06-01T08:01:00</SampleDateTime>
      <SampleId>1</SampleId>
      <GammaData>11</GammaData>
      <GammaData>21</GammaData>
      <GammaData>31</GammaData>
      <GammaData>41</GammaData>
      <GammaData>51</GammaData>
      <GammaData>61</GammaData>
      <GammaData>71</GammaData>
      <GammaData>81</GammaData>
      <GammaData>91</GammaData>
      <NeutronData>4</NeutronData>
    </item>
  </PanelDataList>
</scanData>
"#;
        assert!(xml.len() >= 256);

        let mut sf = SpecFile::new();
        let mut cursor = Cursor::new(xml.as_bytes());
        assert!(sf.load_from_xml_scan_data(&mut cursor));
        assert_eq!(sf.instrument_type(), "Portal Monitor");
        assert_eq!(sf.detector_type(), DetectorType::SAIC8);
        assert_eq!(sf.manufacturer(), "SAIC");
        assert_eq!(sf.instrument_model(), "RPM8");
        assert_eq!(sf.instrument_id(), "RPM-007");
        assert_eq!(sf.uuid(), "SCAN-999");
        assert!(sf.remarks().contains(&"Lane Type: Cargo".to_owned()));
        assert!(sf.remarks().contains(&"VehicleId: VEH-1".to_owned()));
        assert!(sf.remarks().contains(&"VehicleId: true".to_owned()));
        assert!(sf.contained_neutron());
        assert_eq!(sf.num_gamma_channels(), 9);
    }

    #[test]
    fn caen_gxml_parse() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<BGAMMA>
  <MEASUREMENT>
    <OPERATOR>Alice</OPERATOR>
    <START>2022-03-10 14:20:30</START>
    <COMMENTS>Lab check</COMMENTS>
    <TAGS>Co60</TAGS>
  </MEASUREMENT>
  <SPECTRUM>
    <ELT>118.5</ELT>
    <ERT>120.0</ERT>
    <CHNNLSTART>0</CHNNLSTART>
    <CHNNLEND>15</CHNNLEND>
    <DATA>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16</DATA>
  </SPECTRUM>
</BGAMMA>
"#;
        assert!(xml.len() >= 256);

        let mut sf = SpecFile::new();
        let mut cursor = Cursor::new(xml.as_bytes());
        assert!(sf.load_from_caen_gxml(&mut cursor));
        assert_eq!(sf.num_measurements(), 1);
        assert_eq!(sf.manufacturer(), "CAEN");
        assert_eq!(sf.instrument_model(), "Hexagon");
        assert!(sf.parse_warnings().is_empty());
        assert_eq!(
            sf.remarks(),
            &[
                "Lab check".to_owned(),
                "TAGS: Co60".to_owned(),
                "Operator: Alice".to_owned(),
            ]
        );
        if let Ok(m) = sf.measurement_at_index(0) {
            assert_eq!(m.num_gamma_channels(), 16);
            assert!((m.live_time() - 118.5).abs() < 1e-4);
            assert!((m.real_time() - 120.0).abs() < 1e-4);
            assert!((m.gamma_count_sum() - 136.0).abs() < 1e-5);
            assert!(!is_special(m.start_time()));
        }
    }

    #[test]
    fn caen_gxml_channel_bounds_warnings() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<bgamma>
  <spectrum>
    <elt>10.0</elt>
    <ert>12.0</ert>
    <chnnlstart>1</chnnlstart>
    <chnnlend>99</chnnlend>
    <data>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16</data>
  </spectrum>
</bgamma>
<!-- padding to exceed 256 byte candidate check -->
"#;
        assert!(xml.len() >= 256);

        let mut sf = SpecFile::new();
        let mut cursor = Cursor::new(xml.as_bytes());
        assert!(sf.load_from_caen_gxml(&mut cursor));
        assert!(
            sf.parse_warnings()
                .iter()
                .any(|w| w.contains("channel start of '1'"))
        );
        assert!(
            sf.parse_warnings()
                .iter()
                .any(|w| w.contains("channel end of '99'"))
        );
    }

    #[test]
    fn xml_other_failure_resets_and_rewinds() {
        let data = vec![b'z'; 512];
        let mut cursor = Cursor::new(data.as_slice());
        assert!(cursor.seek(SeekFrom::Start(9)).is_ok());

        let mut sf = SpecFile::new();
        sf.set_manufacturer("Prev");
        assert!(!sf.load_from_xml_scan_data(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(cursor.position(), 9);

        sf.set_manufacturer("Prev2");
        assert!(!sf.load_from_caen_gxml(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(cursor.position(), 9);
    }
}
