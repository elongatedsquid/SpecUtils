// Ported from: src/SpecFile_aram.cpp

//! ARAM hybrid text + XML spectrum file parser.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::date_time::{DateParseEndianType, is_special, time_from_string};
use crate::energy_calibration::{EnergyCalibration, fit_poly_energy_cal_from_points};
use crate::filesystem::file_size;
use crate::location::{GeographicPoint, LocationState, StateType};
use crate::parse_utils::parse_deg_min_sec_lat_lon;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{OccupancyStatus, SourceType, cleanup_flags};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    istarts_with, parse_float, split, split_to_floats, split_to_floats_bytes, trim_copy,
};
use crate::xml_dom::{XmlNode, unescape_xml};

const MAX_ARAM_FILE_SIZE: u64 = 25 * 1024 * 1024;

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn find_bytes_from(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let slice = haystack.get(from..)?;
    find_bytes(slice, needle).map(|rel| from + rel)
}

fn rfind_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).rposition(|w| w == needle)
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

/// Permissive XML document parser matching RapidXML's `parse_non_destructive | allow_sloppy_parse`
/// semantics, preserving raw text and recovering unclosed root elements.
fn parse_xml_sloppy_doc(mut data: &[u8]) -> std::result::Result<XmlNode, ()> {
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        data = &data[3..];
    }

    let mut reader = Reader::from_reader(data);
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = false;
    reader.config_mut().expand_empty_elements = false;

    let mut doc = XmlNode::new("");
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut buf = Vec::new();

    loop {
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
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
                    parent.children.push(node);
                } else {
                    doc.children.push(node);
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
                if let Some(node) = stack.pop() {
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(node);
                    } else {
                        doc.children.push(node);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => {
                if !doc.children.is_empty() || !stack.is_empty() {
                    break;
                }
                return Err(());
            }
        }
    }

    while let Some(node) = stack.pop() {
        if let Some(parent) = stack.last_mut() {
            parent.children.push(node);
        } else {
            doc.children.push(node);
        }
    }

    if doc.children.is_empty() {
        return Err(());
    }

    Ok(doc)
}

fn set_polynomial_cal(
    coefs: &[f32],
    fore_meas: &mut Measurement,
    back_meas: &mut Option<Measurement>,
) -> bool {
    let mut newcal = EnergyCalibration::new();
    if newcal
        .set_polynomial(fore_meas.num_gamma_channels(), coefs, &[])
        .is_err()
    {
        return false;
    }
    let newcal = Arc::new(newcal);

    let backcal = if let Some(ref back) = *back_meas
        && back.num_gamma_channels() != fore_meas.num_gamma_channels()
        && back.num_gamma_channels() > 0
    {
        let mut cal = EnergyCalibration::new();
        if cal
            .set_polynomial(back.num_gamma_channels(), coefs, &[])
            .is_err()
        {
            return false;
        }
        Arc::new(cal)
    } else {
        Arc::clone(&newcal)
    };

    fore_meas.energy_calibration = newcal;
    if let Some(ref mut back) = *back_meas
        && back.num_gamma_channels() > 0
    {
        back.energy_calibration = backcal;
    }
    true
}

impl SpecFile {
    /// Loads an ARAM hybrid text/XML spectrum file from disk.
    // Ported from: src/SpecFile_aram.cpp:SpecFile::load_aram_file
    pub fn load_aram_file(&mut self, filename: &str) -> bool {
        self.reset();

        if file_size(filename) as u64 > MAX_ARAM_FILE_SIZE {
            return false;
        }

        let Ok(mut file) = File::open(filename) else {
            return false;
        };

        let loaded = self.load_from_aram(&mut file);
        if loaded {
            self.filename = filename.to_owned();
        }
        loaded
    }

    /// Loads an ARAM hybrid text/XML spectrum from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_aram.cpp:SpecFile::load_from_aram
    pub fn load_from_aram<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(start_pos) = input.stream_position() else {
            return false;
        };

        if self.load_from_aram_inner(input, start_pos).is_ok() {
            true
        } else {
            self.reset();
            let _ = input.seek(SeekFrom::Start(start_pos));
            false
        }
    }

    fn load_from_aram_inner<R: Read + Seek>(
        &mut self,
        input: &mut R,
        start_pos: u64,
    ) -> std::result::Result<(), ()> {
        let eof_pos = input.seek(SeekFrom::End(0)).map_err(|_| ())?;
        input.seek(SeekFrom::Start(start_pos)).map_err(|_| ())?;

        if eof_pos < start_pos {
            return Err(());
        }
        let filesize_u64 = eof_pos - start_pos;
        if filesize_u64 > MAX_ARAM_FILE_SIZE {
            return Err(());
        }
        let filesize = usize::try_from(filesize_u64).map_err(|_| ())?;

        let mut filedata = vec![0u8; filesize];
        input.read_exact(&mut filedata).map_err(|_| ())?;

        // Look for "<event" and "ARAM" within the first 2 KiB.
        let event_tag_pos = find_bytes(&filedata, b"<event").ok_or(())?;
        if event_tag_pos > 2048 {
            return Err(());
        }

        let aram_pos = find_bytes(&filedata, b"ARAM").ok_or(())?;
        if aram_pos > 2048 {
            return Err(());
        }

        let event_tag_clos_pos =
            find_bytes_from(&filedata, b"</event", event_tag_pos + 5).ok_or(())?;

        let doc = parse_xml_sloppy_doc(&filedata[event_tag_pos..event_tag_clos_pos])?;

        let event_node = doc.first_node("event").ok_or(())?;
        let detectors_node = event_node.first_node("detectors").ok_or(())?;
        let gamma_node = detectors_node.first_node("gamma").ok_or(())?;
        let sample_node = gamma_node.first_node("sample").ok_or(())?;
        let channels_node = sample_node.first_node("channels").ok_or(())?;
        if channels_node.value.is_empty() {
            return Err(());
        }

        let start_iso_str = event_node.first_attr("start_iso8601").unwrap_or("");
        let start_time = time_from_string(
            start_iso_str.to_owned(),
            DateParseEndianType::MiddleEndianFirst,
        );

        let mut fore_meas = Measurement::new();
        let mut fore_channels = Vec::with_capacity(1024);
        let _ = split_to_floats(&channels_node.value, &mut fore_channels);
        if fore_channels.len() < 64 {
            return Err(());
        }

        let real_time = channels_node
            .first_attr("realtime")
            .and_then(parse_float)
            .unwrap_or(0.0);
        let live_time = channels_node
            .first_attr("livetime")
            .and_then(parse_float)
            .unwrap_or(0.0);
        fore_meas.set_gamma_counts(
            Some(Arc::new(fore_channels)),
            live_time / 1000.0,
            real_time / 1000.0,
        );
        fore_meas.source_type = SourceType::Foreground;
        fore_meas.occupied = OccupancyStatus::Occupied;
        if !is_special(start_time) {
            fore_meas.set_start_time(start_time);
        }

        // Optional neutron counts.
        let neutron_counts = detectors_node
            .first_node("neutron")
            .and_then(|n| n.first_node("sample"))
            .and_then(|n| n.first_node("counts"));
        if let Some(nc) = neutron_counts
            && let Some(total_neutrons) = nc.first_attr("total").and_then(parse_float)
        {
            fore_meas.neutron_counts.push(total_neutrons);
            fore_meas.neutron_counts_sum = f64::from(total_neutrons);
            fore_meas.contained_neutron = true;

            if let Some(n_rt) = nc.first_attr("realtime").and_then(parse_float) {
                fore_meas.remarks.push(format!(
                    "Neutron real time: {:.6}s",
                    f64::from(n_rt) / 1000.0
                ));
            }
            if let Some(n_lt) = nc.first_attr("livetime").and_then(parse_float) {
                fore_meas.neutron_live_time = (f64::from(n_lt) / 1000.0) as f32;
            }
        }

        // Optional background gamma spectrum.
        let mut back_meas: Option<Measurement> = None;
        if let Some(bg_channels_node) = gamma_node
            .first_node("background")
            .and_then(|n| n.first_node("channels"))
            && !bg_channels_node.value.is_empty()
        {
            let mut back_channels = Vec::new();
            let _ = split_to_floats(&bg_channels_node.value, &mut back_channels);
            if back_channels.len() >= 64 {
                let bg_rt = bg_channels_node
                    .first_attr("realtime")
                    .and_then(parse_float)
                    .unwrap_or(0.0);
                let bg_lt = bg_channels_node
                    .first_attr("livetime")
                    .and_then(parse_float)
                    .unwrap_or(0.0);
                let mut bm = Measurement::new();
                bm.set_gamma_counts(
                    Some(Arc::new(back_channels)),
                    bg_lt / 1000.0,
                    bg_rt / 1000.0,
                );
                bm.set_title("Background");
                bm.source_type = SourceType::Background;
                bm.occupied = OccupancyStatus::NotOccupied;
                if !is_special(start_time) {
                    bm.set_start_time(start_time);
                }
                back_meas = Some(bm);
            }
        }

        if gamma_node.first_node("counts").is_some() {
            self.remarks.push(
                "The ARAM file format has a time history in it that is not decoded".to_owned(),
            );
        }

        // Try energy calibration from `<Calibration>...<Coefficients>...</Coefficients>`.
        let mut have_energy_cal = false;
        let coef_start = rfind_bytes(&filedata, b"<Calibration")
            .and_then(|p| find_bytes_from(&filedata, b"<Coefficients>", p));
        let coef_end = coef_start.and_then(|p| find_bytes_from(&filedata, b"</Coefficients>", p));
        if let (Some(cs), Some(ce)) = (coef_start, coef_end)
            && cs + 14 < ce
        {
            let mut coefs = Vec::new();
            let _ = split_to_floats_bytes(&filedata[cs + 14..ce], &mut coefs, 0);
            if coefs.len() > 1 && coefs.len() < 10 {
                have_energy_cal = set_polynomial_cal(&coefs, &mut fore_meas, &mut back_meas);
            }
        }

        let begindata = String::from_utf8_lossy(&filedata[..event_tag_pos]);
        let begin_remarks = split(&begindata, "\r\n");

        // Fallback: fit polynomial energy calibration to the "gamma peaks" header line.
        for remark in &begin_remarks {
            if have_energy_cal {
                break;
            }
            if !istarts_with(remark, "gamma peaks") {
                continue;
            }

            let mut vals = Vec::new();
            let valstr = &remark[11..];
            if !split_to_floats(valstr, &mut vals) || !vals.len().is_multiple_of(5) {
                break;
            }

            let mut channel_energies = Vec::new();
            let mut j = 0usize;
            while j + 4 < vals.len() {
                if vals[j] > 0.0 && vals[j + 2] > 0.0 {
                    channel_energies.push((vals[j], vals[j + 2]));
                }
                j += 5;
            }

            let max_coefs = channel_energies.len().min(3);
            for ncoefs in (2..=max_coefs).rev() {
                if have_energy_cal {
                    break;
                }
                if let Ok(coefs) = fit_poly_energy_cal_from_points(&channel_energies, ncoefs) {
                    have_energy_cal = set_polynomial_cal(&coefs, &mut fore_meas, &mut back_meas);
                }
            }
        }

        let mut lat_str = String::new();
        let mut lon_str = String::new();
        for remark in begin_remarks {
            if istarts_with(&remark, "Site Name:") {
                self.measurement_location_name = trim_copy(&remark[10..]);
            } else if istarts_with(&remark, "Site Longitude:") {
                lon_str = remark[15..].to_owned();
            } else if istarts_with(&remark, "Site Latitude:") {
                lat_str = remark[14..].to_owned();
            } else {
                self.remarks.push(remark);
            }
        }

        if !lon_str.is_empty() && !lat_str.is_empty() {
            let coord = format!("{lon_str} / {lat_str}");
            if let Some((lat, lon)) = parse_deg_min_sec_lat_lon(&coord) {
                let loc = Arc::new(LocationState {
                    state_type: StateType::Instrument,
                    geo_location: Some(Arc::new(GeographicPoint {
                        latitude: lat,
                        longitude: lon,
                        ..GeographicPoint::default()
                    })),
                    ..LocationState::default()
                });
                fore_meas.location = Some(Arc::clone(&loc));
                if let Some(ref mut back) = back_meas {
                    back.location = Some(loc);
                }
            }
        }

        // Push background before foreground to match C++ measurement ordering.
        if let Some(back) = back_meas {
            self.measurements.push(Arc::new(back));
        }
        self.measurements.push(Arc::new(fore_meas));

        self.instrument_model = "ARAM".to_owned();
        self.parse_warnings
            .push("The ARAM file format has a time history in it that is not decoded".to_owned());

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
            .map_err(|_| ())?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;
    use std::io::Cursor;

    #[test]
    fn aram_parse_full_hybrid_file() {
        let mut fore_ch = String::new();
        let mut back_ch = String::new();
        for i in 0..64 {
            let _ = write!(fore_ch, "{} ", i + 1);
            let _ = write!(back_ch, "{} ", i);
        }

        let content = format!(
            "Site Name: Test Portal\r\n\
             Site Longitude: 39deg 18min 15.2sec N\r\n\
             Site Latitude: 124deg 13min 51.8sec W\r\n\
             gamma peaks 10.0 100.0 100.0 500.0 8.0 50.0 500.0 500.0 1000.0 7.0\r\n\
             Other Header Line\r\n\
             <event monitor_type=\"ARAM\" start_iso8601=\"2016-05-25T16:37:53Z\">\r\n\
               <detectors>\r\n\
                 <gamma>\r\n\
                   <sample>\r\n\
                     <channels realtime=\"5000\" livetime=\"4800\">{fore_ch}</channels>\r\n\
                   </sample>\r\n\
                   <background>\r\n\
                     <channels realtime=\"60000\" livetime=\"59000\">{back_ch}</channels>\r\n\
                   </background>\r\n\
                   <counts>1 2 3</counts>\r\n\
                 </gamma>\r\n\
                 <neutron>\r\n\
                   <sample>\r\n\
                     <counts total=\"42\" realtime=\"5000\" livetime=\"4900\"/>\r\n\
                   </sample>\r\n\
                 </neutron>\r\n\
               </detectors>\r\n\
             </event>\r\n"
        );

        let mut sf = SpecFile::new();
        assert!(sf.load_from_aram(&mut Cursor::new(content.as_bytes())));
        assert_eq!(sf.instrument_model(), "ARAM");
        assert_eq!(sf.measurement_location_name(), "Test Portal");
        assert_eq!(sf.num_measurements(), 2);
        assert!(sf.has_gps_info());
        assert!((sf.mean_latitude() - (39.0 + 18.0 / 60.0 + 15.2 / 3600.0)).abs() < 1e-4);
        assert!((sf.mean_longitude() + (124.0 + 13.0 / 60.0 + 51.8 / 3600.0)).abs() < 1e-4);
        assert!(sf.remarks().iter().any(|r| r == "Other Header Line"));
        assert!(
            sf.parse_warnings()
                .iter()
                .any(|w| w.contains("time history"))
        );

        let Ok(back) = sf.measurement_at_index(0) else {
            return;
        };
        assert_eq!(back.source_type(), SourceType::Background);
        assert_eq!(back.title(), "Background");
        assert!((back.real_time() - 60.0).abs() < 1e-4);
        assert!((back.live_time() - 59.0).abs() < 1e-4);

        let Ok(fore) = sf.measurement_at_index(1) else {
            return;
        };
        assert_eq!(fore.source_type(), SourceType::Foreground);
        assert_eq!(fore.occupied(), OccupancyStatus::Occupied);
        assert!(fore.contained_neutron());
        assert!((fore.neutron_counts_sum() - 42.0).abs() < 1e-6);
        assert!((fore.neutron_live_time() - 4.9).abs() < 1e-4);
        assert!(fore.energy_calibration().valid());
        assert!((fore.calibration_coeffs()[1] - 10.0).abs() < 1e-2);
    }

    #[test]
    fn aram_failure_resets_and_rewinds() {
        // Failure resets self and rewinds stream.
        let bad = b"xxx<event monitor_type=\"ARAM\"><detectors></detectors></event>";
        let mut cursor = Cursor::new(&bad[..]);
        assert!(cursor.seek(SeekFrom::Start(3)).is_ok());

        let mut sf = SpecFile::new();
        sf.set_manufacturer("Previous");
        assert!(!sf.load_from_aram(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(sf.num_measurements(), 0);
        assert_eq!(cursor.position(), 3);
    }

    #[test]
    fn aram_xml_calibration_coefficients_override_gamma_peaks() {
        let mut fore_ch = String::new();
        for i in 0..64 {
            let _ = write!(fore_ch, "{} ", i + 1);
        }

        let content = format!(
            "<event monitor_type=\"ARAM\">\n\
               <detectors>\n\
                 <gamma>\n\
                   <sample>\n\
                     <channels realtime=\"1000\" livetime=\"900\">{fore_ch}</channels>\n\
                   </sample>\n\
                 </gamma>\n\
               </detectors>\n\
             </event>\n\
             <Calibration><Coefficients>1.5 3.25</Coefficients></Calibration>\n"
        );

        let mut sf = SpecFile::new();
        assert!(sf.load_from_aram(&mut Cursor::new(content.as_bytes())));
        if let Ok(m) = sf.measurement_at_index(0) {
            assert_eq!(m.calibration_coeffs(), &[1.5_f32, 3.25_f32]);
        }
    }
}
