// Ported from: src/SpecFile_lzs.cpp

//! LabZY nanoMCA XML (`.lzs`) spectrum file parser.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::date_time::{DateParseEndianType, time_from_string};
use crate::energy_calibration::EnergyCalibration;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::cleanup_flags;
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    ireplace_all, istarts_with, parse_float, split, split_to_floats_delim, trim, trim_copy,
};
use crate::xml_dom::{XmlNode, unescape_xml};

const MIN_LZS_FILE_SIZE: u64 = 512;
const MAX_LZS_FILE_SIZE: u64 = 1024 * 1024;

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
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

/// Permissive multi-root XML parser matching RapidXML's `parse_non_destructive | allow_sloppy_parse`
/// semantics (handling both `<nanoMCA>`-wrapped files and unwrapped multi-root `<spectrum><time>...`
/// files, as well as mismatched closing tags such as `<slowadvc>...</slowadc>`).
fn parse_lzs_xml_doc(mut data: &[u8]) -> std::result::Result<XmlNode, ()> {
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

impl SpecFile {
    /// Loads a LabZY `.lzs` XML spectrum file from disk.
    // Ported from: src/SpecFile_lzs.cpp:SpecFile::load_lzs_file
    pub fn load_lzs_file(&mut self, filename: &str) -> bool {
        self.reset();

        let Ok(mut input) = File::open(filename) else {
            return false;
        };

        let success = self.load_from_lzs(&mut input);
        if success {
            self.filename = filename.to_owned();
        }
        success
    }

    /// Loads a LabZY `.lzs` XML spectrum from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_lzs.cpp:SpecFile::load_from_lzs
    pub fn load_from_lzs<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(start_pos) = input.stream_position() else {
            return false;
        };

        if self.load_from_lzs_inner(input, start_pos).is_ok() {
            true
        } else {
            self.reset();
            let _ = input.seek(SeekFrom::Start(start_pos));
            false
        }
    }

    fn load_from_lzs_inner<R: Read + Seek>(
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
        if !(MIN_LZS_FILE_SIZE..=MAX_LZS_FILE_SIZE).contains(&filesize_u64) {
            return Err(());
        }
        let filesize = usize::try_from(filesize_u64).map_err(|_| ())?;

        let mut filedata = vec![0u8; filesize];
        input.read_exact(&mut filedata).map_err(|_| ())?;

        let spectrum_marker = find_bytes(&filedata, b"spectrum").ok_or(())?;
        if spectrum_marker > 2048 {
            return Err(());
        }

        let data_marker = find_bytes(&filedata, b"data").ok_or(())?;
        if data_marker > 2048 {
            return Err(());
        }

        let doc = parse_lzs_xml_doc(&filedata)?;

        // Some files start with <spectrum> directly instead of nesting under <nanoMCA>.
        let nano_mca_node = doc.first_node("nanoMCA").unwrap_or(&doc);

        let spectrum_node = nano_mca_node.first_node("spectrum").ok_or(())?;
        let spec_data_node = spectrum_node.first_node("data").ok_or(())?;

        let mut spec = Vec::new();
        let _ = split_to_floats_delim(&spec_data_node.value, &mut spec, " \t\n\r", false, 0);
        if spec.is_empty() {
            return Err(());
        }

        let nchannel = spec.len();
        let mut meas = Measurement::new();
        meas.contained_neutron = false;
        meas.gamma_count_sum = spec.iter().map(|&v| f64::from(v)).sum();
        meas.gamma_counts = Some(Arc::new(spec));

        if let Some(time_node) = nano_mca_node.first_node("time") {
            if let Some(real_time_node) = time_node.first_node("real") {
                meas.real_time = parse_float(&real_time_node.value).unwrap_or(0.0);
            }
            if let Some(live_time_node) = time_node.first_node("live") {
                meas.live_time = parse_float(&live_time_node.value).unwrap_or(0.0);
            }
            if let Some(date_node) = time_node.first_node("date") {
                let mut datestr = date_node.value.clone();
                ireplace_all(&mut datestr, "@", " ");
                ireplace_all(&mut datestr, "  ", " ");
                meas.start_time = time_from_string(datestr, DateParseEndianType::LittleEndianFirst);
            }
        }

        if let Some(calibration_node) = nano_mca_node.first_node("calibration")
            && let (Some(ch_a_n), Some(en_a_n), Some(ch_b_n), Some(en_b_n)) = (
                calibration_node.first_node("channelA"),
                calibration_node.first_node("energyA"),
                calibration_node.first_node("channelB"),
                calibration_node.first_node("energyB"),
            )
            && let (Some(channel_a), Some(energy_a), Some(channel_b), Some(energy_b)) = (
                parse_float(&ch_a_n.value),
                parse_float(&en_a_n.value),
                parse_float(&ch_b_n.value),
                parse_float(&en_b_n.value),
            )
        {
            let gain = (energy_b - energy_a) / (channel_b - channel_a);
            let offset = energy_a - channel_a * gain;
            if !gain.is_nan()
                && !gain.is_infinite()
                && !offset.is_nan()
                && !offset.is_infinite()
                && gain > 0.0
                && offset.abs() < 350.0
            {
                let mut newcal = EnergyCalibration::new();
                match newcal.set_polynomial(nchannel, &[offset, gain], &[]) {
                    Ok(()) => meas.energy_calibration = Arc::new(newcal),
                    Err(e) => meas
                        .parse_warnings
                        .push(format!("Invalid energy calibration: {e}")),
                }
            }
        }

        if let Some(volatile_node) = nano_mca_node.first_node("volatile") {
            if let Some(firmware_node) = volatile_node.first_node("firmware") {
                self.component_versions
                    .push(("firmware".to_owned(), firmware_node.value.clone()));
            }
            if let Some(intemp_node) = volatile_node.first_node("intemp")
                && !intemp_node.value.is_empty()
            {
                meas.remarks
                    .push(format!("Internal Temperature: {}", intemp_node.value));
            }
            if let Some(adctemp_node) = volatile_node.first_node("adctemp")
                && !adctemp_node.value.is_empty()
            {
                meas.remarks
                    .push(format!("ADC Temperature: {}", adctemp_node.value));
            }
        }

        if let Some(serialnum_node) = nano_mca_node.first_node("serialnumber")
            && !serialnum_node.value.is_empty()
        {
            self.instrument_id = serialnum_node.value.clone();
        }

        let tag_node = spectrum_node
            .first_node("tag")
            .or_else(|| nano_mca_node.first_node("tag"));
        if let Some(tn) = tag_node
            && !tn.value.is_empty()
        {
            let value = tn.value.clone();
            self.remarks.push(value.clone());

            for mut field in split(&value, ",") {
                trim(&mut field);
                if istarts_with(&field, "SN") {
                    self.instrument_id = trim_copy(&field[2..]);
                } else if istarts_with(&field, "model") {
                    self.instrument_model = trim_copy(&field[5..]);
                }
            }
        }

        self.manufacturer = "labZY".to_owned();
        self.measurements.push(Arc::new(meas));

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
            .map_err(|_| ())?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date_time::to_iso_string;
    use std::fmt::Write as _;
    use std::io::Cursor;

    fn make_channels(n: usize) -> String {
        let mut s = String::new();
        for i in 0..n {
            let _ = write!(s, "{} ", i % 10);
        }
        s
    }

    #[test]
    fn lzs_parse_wrapped_nanomca_with_mismatched_tag() {
        let channels = make_channels(256);
        let content = format!(
            "<nanoMCA>\n\
               <serialnumber>28001</serialnumber>\n\
               <spectrum>\n\
                 <tag>nanoMCA with Ortec HPGE-TRP, Model GEM-10195-PLUS, SN 24-P-12RA, 3000V-PLUS</tag>\n\
                 <data>{channels}</data>\n\
               </spectrum>\n\
               <time>\n\
                 <real>  613.232</real>\n\
                 <live>  601.0000</live>\n\
                 <date>11/06/2019@20:19:15</date>\n\
               </time>\n\
               <calibration>\n\
                 <channelA>0.0</channelA>\n\
                 <energyA>0.0</energyA>\n\
                 <channelB>200.0</channelB>\n\
                 <energyB>1000.0</energyB>\n\
               </calibration>\n\
               <volatile>\n\
                 <firmware>30.20</firmware>\n\
                 <intemp>44</intemp>\n\
                 <adctemp>39</adctemp>\n\
                 <slowadvc> 0.82</slowadc>\n\
               </volatile>\n\
             </nanoMCA>\n"
        );

        let mut sf = SpecFile::new();
        assert!(sf.load_from_lzs(&mut Cursor::new(content.as_bytes())));
        assert_eq!(sf.manufacturer(), "labZY");
        assert_eq!(sf.instrument_model(), "GEM-10195-PLUS");
        assert_eq!(sf.instrument_id(), "24-P-12RA");
        assert_eq!(
            sf.component_versions(),
            &[("firmware".to_owned(), "30.20".to_owned())]
        );

        let Ok(m) = sf.measurement_at_index(0) else {
            return;
        };
        assert_eq!(m.num_gamma_channels(), 256);
        assert!((m.real_time() - 613.232).abs() < 1e-3);
        assert!((m.live_time() - 601.0).abs() < 1e-3);
        // LittleEndianFirst: 11/06/2019 -> 2019-06-11
        assert_eq!(to_iso_string(m.start_time()), "20190611T201915");
        assert!(m.energy_calibration().valid());
        assert!((m.calibration_coeffs()[1] - 5.0).abs() < 1e-4);
        assert!(m.remarks().iter().any(|r| r == "Internal Temperature: 44"));
        assert!(m.remarks().iter().any(|r| r == "ADC Temperature: 39"));
    }

    #[test]
    fn lzs_parse_unwrapped_multi_root_and_failure_rewinds() {
        let channels = make_channels(256);
        let content = format!(
            "<spectrum><data>{channels}</data></spectrum>\n\
             <time><real>12.5</real><live>11.5</live></time>\n\
             <serialnumber>55555</serialnumber>\n"
        );

        let mut sf = SpecFile::new();
        assert!(sf.load_from_lzs(&mut Cursor::new(content.as_bytes())));
        assert_eq!(sf.instrument_id(), "55555");
        if let Ok(m) = sf.measurement_at_index(0) {
            assert!((m.real_time() - 12.5).abs() < 1e-4);
            assert!((m.live_time() - 11.5).abs() < 1e-4);
        }

        // Failure resets self and rewinds stream.
        let mut bad = b"xxx<spectrum><data>not_numbers</data></spectrum>".to_vec();
        bad.resize(600, b' ');
        let mut cursor = Cursor::new(bad.as_slice());
        assert!(cursor.seek(SeekFrom::Start(3)).is_ok());
        sf.set_manufacturer("Previous");
        assert!(!sf.load_from_lzs(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(sf.num_measurements(), 0);
        assert_eq!(cursor.position(), 3);
    }
}
