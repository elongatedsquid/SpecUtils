// Ported from: src/SpecFile_uraider.cpp

//! ICx Radiation MicroRaider XML spectrum file parser.

use std::fs::File;
use std::io::Read;
use std::sync::Arc;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::date_time::{DateParseEndianType, time_duration_string_to_seconds, time_from_string};
use crate::energy_calibration::SM_MAX_CHANNELS;
use crate::location::{GeographicPoint, LocationState, StateType};
use crate::parse_utils::{dose_units_usv_per_h, parse_deg_min_sec_lat_lon};
use crate::spec_file::SpecFile;
use crate::spec_file::analysis::{DetectorAnalysis, DetectorAnalysisResult};
use crate::spec_file::enums::{DetectorType, cleanup_flags};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{iequals_ascii, parse_float, split_to_floats_bytes};
use crate::xml_dom::XmlNode;
use crate::{Result, SpecUtilsError};

/// Permissive XML parser matching RapidXML's `parse_non_destructive | allow_sloppy_parse`
/// semantics used by `SpecFile_uraider.cpp`: entities are NOT translated (preserving e.g.
/// `&#xB5;Rem/h` for `dose_units_usv_per_h`), whitespace is NOT trimmed, and truncated/mismatched
/// closing tags are tolerated.
fn parse_uraider_xml_roots(mut data: &[u8]) -> Result<Vec<XmlNode>> {
    // C++ takes `const char *data`, so parsing stops at the first NUL byte.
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
                let mut node =
                    XmlNode::new(String::from_utf8_lossy(e.name().as_ref()).into_owned());
                for attr in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    let v = String::from_utf8_lossy(attr.value.as_ref()).into_owned();
                    node.attributes.push((k, v));
                }
                stack.push(node);
            }
            Ok(Event::Empty(e)) => {
                let mut node =
                    XmlNode::new(String::from_utf8_lossy(e.name().as_ref()).into_owned());
                for attr in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    let v = String::from_utf8_lossy(attr.value.as_ref()).into_owned();
                    node.attributes.push((k, v));
                }
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else {
                    roots.push(node);
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(cur) = stack.last_mut()
                    && cur.children.is_empty()
                {
                    cur.value.push_str(&String::from_utf8_lossy(e.as_ref()));
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if let Some(cur) = stack.last_mut()
                    && cur.children.is_empty()
                {
                    cur.value.push('&');
                    cur.value.push_str(&String::from_utf8_lossy(e.as_ref()));
                    cur.value.push(';');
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
                if let Some(node) = stack.pop() {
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

    while let Some(node) = stack.pop() {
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

impl SpecFile {
    /// Loads a MicroRaider XML spectrum file from disk.
    // Ported from: src/SpecFile_uraider.cpp:SpecFile::load_micro_raider_file
    pub fn load_micro_raider_file(&mut self, filename: &str) -> bool {
        let Ok(mut file) = File::open(filename) else {
            return false;
        };

        self.reset();

        let mut data = Vec::new();
        if file.read_to_end(&mut data).is_err() {
            self.reset();
            return false;
        }

        let success = self.load_from_micro_raider_from_data(&data);
        if success {
            self.filename = filename.to_owned();
        } else {
            self.reset();
        }
        success
    }

    /// Parses a MicroRaider XML document from raw bytes.
    // Ported from: src/SpecFile_uraider.cpp:SpecFile::load_from_micro_raider_from_data
    pub fn load_from_micro_raider_from_data(&mut self, data: &[u8]) -> bool {
        self.reset();

        if self.load_from_micro_raider_inner(data).is_err() {
            self.reset();
            return false;
        }
        true
    }

    fn load_from_micro_raider_inner(&mut self, data: &[u8]) -> Result<()> {
        let roots = parse_uraider_xml_roots(data)?;
        let id_result = roots.iter().find(|n| n.name == "IdResult").ok_or_else(|| {
            SpecUtilsError::SpecFile("Invalid Micro Raider XML document".to_owned())
        })?;

        let device_id = id_result.first_node("DeviceId");
        let survey_id = id_result.first_node("SurveyId");
        let uuid_node = id_result.first_node("UUID");
        let event_number = id_result.first_node("EventNumber");
        let crystal_type = id_result.first_node("CrystalType");
        let user_mode = id_result.first_node("UserMode");
        let start_time_node = id_result.first_node("StartTime");
        let gps_node = id_result.first_node("GPS");
        let real_time_node = id_result.first_node("RealTime");
        let live_time_node = id_result.first_node("LiveTime");
        let dose_rate_node = id_result.first_node("DoseRate");
        let neutron_count_rate_node = id_result.first_node("NeutronCountRate");
        let voice_recording = id_result.first_node("VoiceRecording");
        let spectrum = id_result.first_node("Spectrum");

        let spectrum = spectrum
            .filter(|n| !n.value.is_empty())
            .ok_or_else(|| SpecUtilsError::SpecFile("No Spectrum Node".to_owned()))?;

        let mut channel_counts = Vec::new();
        let valid_channel = split_to_floats_bytes(
            spectrum.value.as_bytes(),
            &mut channel_counts,
            SM_MAX_CHANNELS + 1,
        );
        if !valid_channel || channel_counts.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "Couldnt parse channel counts".to_owned(),
            ));
        }

        let mut meas = Measurement::new();
        let gamma_sum: f64 = channel_counts.iter().map(|&c| f64::from(c)).sum();
        meas.gamma_counts = Some(Arc::new(channel_counts));
        meas.gamma_count_sum = gamma_sum;

        self.instrument_id = device_id.map_or_else(String::new, |n| n.value.clone());
        if let Some(n) = survey_id {
            self.remarks.push(format!("Survey ID: {}", n.value));
        }
        self.uuid = uuid_node.map_or_else(String::new, |n| n.value.clone());
        if let Some(n) = event_number {
            self.remarks.push(format!("EventNumber: {}", n.value));
        }
        if let Some(n) = crystal_type {
            self.remarks.push(format!("CrystalType: {}", n.value));
        }
        // Preserves exact C++ SpecFile_uraider.cpp:147 remark prefix ("CrystalType: ") for UserMode.
        if let Some(n) = user_mode {
            self.remarks.push(format!("CrystalType: {}", n.value));
        }

        let start_time_str = start_time_node.map_or_else(String::new, |n| n.value.clone());
        meas.start_time = time_from_string(start_time_str, DateParseEndianType::MiddleEndianFirst);

        if let Some(gps) = gps_node
            && !gps.value.is_empty()
        {
            let valid_attr = gps.first_attr("Valid");
            if valid_attr.is_none_or(|v| iequals_ascii(v, "True"))
                && let Some((latitude, longitude)) = parse_deg_min_sec_lat_lon(&gps.value)
            {
                let geo = GeographicPoint {
                    latitude,
                    longitude,
                    ..GeographicPoint::default()
                };
                let loc = LocationState {
                    state_type: StateType::Instrument,
                    geo_location: Some(Arc::new(geo)),
                    ..LocationState::default()
                };
                meas.location = Some(Arc::new(loc));
            }
        }

        if let Some(rt) = real_time_node
            && !rt.value.is_empty()
        {
            meas.real_time = time_duration_string_to_seconds(&rt.value);
        }
        if let Some(lt) = live_time_node
            && !lt.value.is_empty()
        {
            meas.live_time = time_duration_string_to_seconds(&lt.value);
        }

        if let Some(dr) = dose_rate_node
            && !dr.value.is_empty()
        {
            match dose_units_usv_per_h(dr.value.as_bytes()) {
                Ok(doseunit) => match parse_float(&dr.value) {
                    Some(dose_rate) => {
                        meas.dose_rate = dose_rate * doseunit;
                    }
                    None => {
                        self.parse_warnings.push(format!(
                            "Error decoding dose: Dose value of '{}' not a valid number.",
                            dr.value
                        ));
                    }
                },
                Err(e) => {
                    self.parse_warnings
                        .push(format!("Error decoding dose: {e}"));
                }
            }
        }

        if let Some(ncr) = neutron_count_rate_node
            && !ncr.value.is_empty()
        {
            let neutron_count_str = &ncr.value;
            meas.neutron_counts = vec![0.0_f32];

            if let Some(mut neutrons) = parse_float(neutron_count_str) {
                if meas.real_time > 0.0_f32 {
                    neutrons *= meas.real_time;
                } else if meas.live_time > 0.0_f32 {
                    neutrons *= meas.live_time;
                } else {
                    meas.remarks.push(format!(
                        "NeutronCountRate: {neutron_count_str} (error computing gross count)"
                    ));
                }

                meas.neutron_counts_sum = f64::from(neutrons);
                meas.neutron_counts[0] = neutrons;
                meas.contained_neutron = true;
            } else {
                meas.remarks
                    .push(format!("NeutronCountRate: {neutron_count_str}"));
            }
        }

        let mut detana: Option<DetectorAnalysis> = None;
        for nuclide in id_result.children_named("Nuclide") {
            let mut res = DetectorAnalysisResult::new();

            if let Some(n) = nuclide.first_node("NuclideName") {
                res.nuclide = n.value.clone();
            }
            if let Some(n) = nuclide.first_node("NuclideType") {
                res.nuclide_type = n.value.clone();
            }
            if let Some(n) = nuclide.first_node("NuclideIDConfidenceIndication") {
                res.id_confidence = n.value.clone();
            }
            if let Some(n) = nuclide.first_node("NuclideIDStrengthIndication")
                && !n.value.is_empty()
            {
                res.remark.push_str("strength: ");
                res.remark.push_str(&n.value);
            }
            if let Some(n) = nuclide.first_node("NuclideHPRDSType")
                && !n.value.is_empty()
            {
                if !res.remark.is_empty() {
                    res.remark.push_str(". ");
                }
                res.remark.push_str(&n.value);
            }
            if let Some(n) = nuclide.first_node("NuclideDescription")
                && !n.value.is_empty()
            {
                if !res.remark.is_empty() {
                    res.remark.push_str(". ");
                }
                res.remark.push_str(&n.value);
            }

            detana
                .get_or_insert_with(DetectorAnalysis::new)
                .results
                .push(res);
        }

        // Matches C++ `while( Image && Image->value_size() )` (stops at first empty <Image>).
        for image in id_result.children_named("Image") {
            if image.value.is_empty() {
                break;
            }
            self.remarks.push(format!("Image: {}", image.value));
        }

        if let Some(vr) = voice_recording
            && !vr.value.is_empty()
        {
            self.remarks.push(format!("VoiceRecording: {}", vr.value));
        }

        self.detectors_analysis = detana.map(Arc::new);

        // Following values taken from a Micro Raider ICD1 N42 2006 file.
        self.manufacturer = "ICx Radiation".to_owned();
        self.instrument_model = "Raider".to_owned();
        self.instrument_type = "Radionuclide Identifier".to_owned();
        self.detector_type = DetectorType::MicroRaider;

        self.measurements.push(Arc::new(meas));
        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date_time::is_special;

    #[test]
    fn uraider_full_document_parse() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<IdResult>
  <DeviceId>MR-00123</DeviceId>
  <SurveyId>SRV-42</SurveyId>
  <UUID>11111111-2222-3333-4444-555555555555</UUID>
  <EventNumber>7</EventNumber>
  <CrystalType>CZT</CrystalType>
  <UserMode>Expert</UserMode>
  <StartTime>2020-05-14T12:34:56</StartTime>
  <GPS Valid="True">37°46"30.0' N / 122°25"12.0' W</GPS>
  <RealTime>PT60S</RealTime>
  <LiveTime>PT58.5S</LiveTime>
  <DoseRate>12.5 &#xB5;Rem/h</DoseRate>
  <NeutronCountRate>2.5</NeutronCountRate>
  <Nuclide>
    <NuclideName>Cs137</NuclideName>
    <NuclideType>Industrial</NuclideType>
    <NuclideIDConfidenceIndication>High</NuclideIDConfidenceIndication>
    <NuclideIDStrengthIndication>Strong</NuclideIDStrengthIndication>
    <NuclideHPRDSType>IND</NuclideHPRDSType>
    <NuclideDescription>Cesium-137</NuclideDescription>
  </Nuclide>
  <Image>img1.jpg</Image>
  <Image>img2.jpg</Image>
  <VoiceRecording>rec1.wav</VoiceRecording>
  <Spectrum>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16</Spectrum>
</IdResult>"#
            .as_bytes();

        let mut sf = SpecFile::new();
        assert!(sf.load_from_micro_raider_from_data(xml));
        assert_eq!(sf.num_measurements(), 1);
        assert_eq!(sf.manufacturer(), "ICx Radiation");
        assert_eq!(sf.instrument_model(), "Raider");
        assert_eq!(sf.instrument_type(), "Radionuclide Identifier");
        assert_eq!(sf.detector_type(), DetectorType::MicroRaider);
        assert_eq!(sf.instrument_id(), "MR-00123");
        assert_eq!(sf.uuid(), "11111111-2222-3333-4444-555555555555");
        assert!(sf.remarks().contains(&"Survey ID: SRV-42".to_owned()));
        assert!(sf.remarks().contains(&"EventNumber: 7".to_owned()));
        assert!(sf.remarks().contains(&"CrystalType: CZT".to_owned()));
        assert!(sf.remarks().contains(&"CrystalType: Expert".to_owned()));
        assert!(sf.remarks().contains(&"Image: img1.jpg".to_owned()));
        assert!(sf.remarks().contains(&"Image: img2.jpg".to_owned()));
        assert!(
            sf.remarks()
                .contains(&"VoiceRecording: rec1.wav".to_owned())
        );

        if let Ok(m) = sf.measurement_at_index(0) {
            assert_eq!(m.num_gamma_channels(), 16);
            assert!((m.gamma_count_sum() - 136.0).abs() < 1e-6);
            assert!((m.real_time() - 60.0).abs() < 1e-4);
            assert!((m.live_time() - 58.5).abs() < 1e-4);
            assert!(!is_special(m.start_time()));
            assert!(m.has_gps_info());
            assert!((m.latitude() - 37.775).abs() < 1e-3);
            assert!((m.longitude() + 122.42).abs() < 1e-3);
            assert!((m.dose_rate() - 0.125).abs() < 1e-5);
            assert!(m.contained_neutron());
            assert!((m.neutron_counts_sum() - 150.0).abs() < 1e-4);
        }

        if let Some(ana) = sf.detectors_analysis() {
            assert_eq!(ana.results.len(), 1);
            assert_eq!(ana.results[0].nuclide, "Cs137");
            assert_eq!(ana.results[0].nuclide_type, "Industrial");
            assert_eq!(ana.results[0].id_confidence, "High");
            assert_eq!(ana.results[0].remark, "strength: Strong. IND. Cesium-137");
        } else {
            assert!(sf.detectors_analysis().is_some());
        }
    }

    #[test]
    fn uraider_edge_cases_gps_false_empty_image_dose_warn() {
        let xml = r#"<IdResult>
  <GPS Valid="False">37°46"30.0' N / 122°25"12.0' W</GPS>
  <DoseRate>bad uSv/h</DoseRate>
  <NeutronCountRate>3.0</NeutronCountRate>
  <Image>first.jpg</Image>
  <Image></Image>
  <Image>after_empty.jpg</Image>
  <Spectrum>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16</Spectrum>
</IdResult>"#
            .as_bytes();

        let mut sf = SpecFile::new();
        assert!(sf.load_from_micro_raider_from_data(xml));
        assert!(sf.remarks().contains(&"Image: first.jpg".to_owned()));
        assert!(!sf.remarks().contains(&"Image: after_empty.jpg".to_owned()));
        assert!(
            sf.parse_warnings()
                .iter()
                .any(|w| w.contains("Error decoding dose:"))
        );
        if let Ok(m) = sf.measurement_at_index(0) {
            assert!(!m.has_gps_info());
            assert!(m.contained_neutron());
            assert!((m.neutron_counts_sum() - 3.0).abs() < 1e-5);
            assert!(
                m.remarks()
                    .iter()
                    .any(|r| r.contains("error computing gross count"))
            );
        }
    }

    #[test]
    fn uraider_rejects_invalid_and_resets() {
        let mut sf = SpecFile::new();
        sf.set_manufacturer("Previous");
        assert!(!sf.load_from_micro_raider_from_data(b"<Other><Spectrum>1 2 3</Spectrum></Other>"));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(sf.num_measurements(), 0);
    }
}
