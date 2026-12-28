// Ported from: src/SpecFile_n42.cpp (XML helpers, formatting, calibration info, multimedia)

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::date_time::{
    DateParseEndianType, TimePoint, is_special, time_from_str, to_extended_iso_string,
};
use crate::energy_calibration::{EnergyCalType, EnergyCalibration};
use crate::spec_file::SpecFile;
use crate::spec_file::analysis::{MultimediaData, MultimediaEncodingType};
use crate::spec_file::enums::{DetectorType, derived_data_properties};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{icontains, parse_float, parse_int, starts_with};
use crate::xml_dom::{XmlElem, XmlNode};

pub(crate) const S_PARSER_WARN_PREFIX: &str = "Parser Warning: ";
pub(crate) const S_UNNAMED_DET_PLACEHOLDER: &str = "unamed";
pub(crate) const S_ENERGY_CAL_NOT_AVAILABLE_REMARK: &str = "Energy calibration not available.";
pub(crate) const S_FRF_TO_POLY_REMARK: &str =
    "Energy calibration was originally specified as full-range-fraction.";

/// N42-2012 serialization version written by SpecUtils/InterSpec.
pub(crate) const SPEC_FILE_2012_N42_VERSION: i32 = 5;

/// Escapes `&`, `<`, `>`, `"`, and `'` for XML text or attributes.
pub(crate) fn xml_escape(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '"' => result.push_str("&quot;"),
            '\'' => result.push_str("&apos;"),
            _ => result.push(c),
        }
    }
    result
}

/// Trims leading and trailing ASCII XML whitespace (`' '`, `'\t'`, `'\r'`, `'\n'`).
#[inline]
pub(crate) fn trim_xml_ws(s: &str) -> &str {
    s.trim_matches([' ', '\t', '\r', '\n'])
}

/// Iterates over direct children matching the same tag name as the first node found by
/// `first_node_nso(parent, name, ns, true)` (mirroring RapidXML's
/// `for (n = xml_first_node_nso(parent, name, ns); n; n = XML_NEXT_TWIN(n))`).
pub(crate) fn children_twins_nso<'a, N: XmlElem<'a>>(
    parent: N,
    name: &str,
    ns: &str,
) -> impl Iterator<Item = N> + 'a {
    let target = parent
        .first_node_nso(name, ns, true)
        .map(|first| first.name());
    parent
        .children()
        .filter(move |c| target.is_some_and(|t| c.name() == t))
}

/// Parses a node's text value into an `f32`, setting `val = 0.0` on failure
/// (matching C++ `xml_value_to_flt`).
pub(crate) fn xml_value_to_flt<'a, N: XmlElem<'a>>(node: Option<N>, val: &mut f32) -> bool {
    *val = 0.0;
    let Some(n) = node else {
        return false;
    };
    let s = trim_xml_ws(n.value());
    if s.is_empty() {
        return false;
    }
    if let Some(v) = parse_float(s) {
        *val = v;
        true
    } else {
        false
    }
}

/// Parses a PCF tag character from a `"Tag: ..."` remark string.
pub(crate) fn pcf_tag_val_from_remark(mut remark: String) -> u8 {
    if crate::string_algo::istarts_with(&remark, "Tag:") {
        remark = remark[4..].to_owned();
    }
    let bytes = remark.as_bytes();
    if bytes.len() == 1 {
        return bytes[0];
    }
    if bytes.len() == 2 && bytes[0] == b' ' {
        return bytes[1];
    }
    crate::string_algo::trim(&mut remark);
    if remark.is_empty() {
        return 0;
    }
    let bytes = remark.as_bytes();
    if bytes.len() == 1 {
        return bytes[0];
    }
    if bytes.len() > 3 && bytes[0] == b'&' && bytes[1] == b'#' && bytes[bytes.len() - 1] == b';' {
        let num = &remark[2..remark.len() - 1];
        if let Some(val) = parse_int(num)
            && (0..=255).contains(&val)
        {
            return val as u8;
        }
    }
    0
}

/// Formats a PCF tag byte as a `"Tag: ..."` remark string.
pub(crate) fn remark_value_for_pcf_tag(tag: u8) -> String {
    if tag.is_ascii_alphanumeric() {
        format!("Tag: {}", tag as char)
    } else {
        format!("Tag: &#{tag};")
    }
}

/// Determines the XML namespace prefix (including trailing `:`) used in an N42-2006 document.
pub(crate) fn get_n42_xmlns<'a, N: XmlElem<'a>>(
    node: Option<N>,
    parent: Option<N>,
    doc_root: Option<N>,
) -> Cow<'a, str> {
    const DEFAULT_XMLNS: &str = "dndons:";

    let extract_prefix = |n: N| -> Option<&'a str> {
        let name = n.name();
        let pos = name.find(':')?;
        if pos > 0 && pos + 1 < name.len() {
            Some(&name[..=pos])
        } else {
            None
        }
    };

    let Some(node) = node else {
        return Cow::Borrowed(DEFAULT_XMLNS);
    };

    if let Some(p) = extract_prefix(node) {
        return Cow::Borrowed(p);
    }
    if let Some(par) = parent
        && let Some(p) = extract_prefix(par)
    {
        return Cow::Borrowed(p);
    }
    if let Some(first_child) = node.first_child() {
        if let Some(p) = extract_prefix(first_child) {
            return Cow::Borrowed(p);
        }
        if let Some(grandchild) = first_child.first_child()
            && let Some(p) = extract_prefix(grandchild)
        {
            return Cow::Borrowed(p);
        }
    }

    if let Some(docnode) = doc_root {
        for (name, _) in docnode.attrs() {
            if starts_with(name, "xmlns:") && (icontains(name, "n42") || icontains(name, "dndons"))
            {
                let prefix = &name[6..];
                if prefix == "dndons" {
                    return Cow::Borrowed(DEFAULT_XMLNS);
                }
                return Cow::Owned(format!("{prefix}:"));
            }
        }
    }

    Cow::Borrowed(DEFAULT_XMLNS)
}

/// Formats a float matching C `snprintf("%.*g" / "%.*G", sig_figs, val)`.
pub(crate) fn format_g(val: f64, sig_figs: usize, uppercase_e: bool) -> String {
    let e_char = if uppercase_e { 'E' } else { 'e' };
    if val.is_nan() {
        return if uppercase_e {
            "NAN".to_owned()
        } else {
            "nan".to_owned()
        };
    }
    if val.is_infinite() {
        let sign = if val.is_sign_negative() { "-" } else { "" };
        return if uppercase_e {
            format!("{sign}INF")
        } else {
            format!("{sign}inf")
        };
    }
    if val == 0.0 {
        return "0".to_owned();
    }

    let sig = sig_figs.max(1);
    let prec = sig - 1;
    let sci = format!("{val:.prec$e}");
    let Some(e_pos) = sci.find('e') else {
        return sci;
    };
    let mantissa = &sci[..e_pos];
    let exp: i32 = sci[e_pos + 1..].parse().unwrap_or(0);

    if exp < -4 || exp >= sig as i32 {
        let mut m = mantissa.to_owned();
        if m.contains('.') {
            while m.ends_with('0') {
                m.pop();
            }
            if m.ends_with('.') {
                m.pop();
            }
        }
        let exp_sign = if exp < 0 { '-' } else { '+' };
        let exp_abs = exp.unsigned_abs();
        format!("{m}{e_char}{exp_sign}{exp_abs:02}")
    } else {
        let frac_digits = (sig as i32 - 1 - exp).max(0) as usize;
        let mut fixed = format!("{val:.frac_digits$}");
        if fixed.contains('.') {
            while fixed.ends_with('0') {
                fixed.pop();
            }
            if fixed.ends_with('.') {
                fixed.pop();
            }
        }
        fixed
    }
}

/// Formats a float matching C `snprintf("%1.8E", val)`.
pub(crate) fn format_sci_1_8_upper(val: f64) -> String {
    if val.is_nan() {
        return "NAN".to_owned();
    }
    if val.is_infinite() {
        return if val.is_sign_negative() {
            "-INF".to_owned()
        } else {
            "INF".to_owned()
        };
    }
    let sci = format!("{val:.8E}");
    let Some(e_pos) = sci.find('E') else {
        return sci;
    };
    let mantissa = &sci[..e_pos];
    let exp: i32 = sci[e_pos + 1..].parse().unwrap_or(0);
    let exp_sign = if exp < 0 { '-' } else { '+' };
    let exp_abs = exp.unsigned_abs();
    format!("{mantissa}E{exp_sign}{exp_abs:02}")
}

/// Matches C `sscanf(s, "<prefix>%i", &out) == 1`.
pub(crate) fn parse_sscanf_prefixed_i32(s: &str, prefix: &str) -> Option<i32> {
    let rest = s.strip_prefix(prefix)?;
    parse_c_percent_i(rest)
}

/// Matches C `sscanf(s, "%i", &out) == 1` (decimal, `0x` hex, or leading `0` octal).
pub(crate) fn parse_c_percent_i(s: &str) -> Option<i32> {
    let s = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut i = 0usize;
    let neg = match bytes[i] {
        b'-' => {
            i += 1;
            true
        }
        b'+' => {
            i += 1;
            false
        }
        _ => false,
    };
    if i >= bytes.len() {
        return None;
    }

    let (radix, start) = if bytes[i] == b'0' {
        if i + 2 < bytes.len()
            && matches!(bytes[i + 1], b'x' | b'X')
            && bytes[i + 2].is_ascii_hexdigit()
        {
            (16u32, i + 2)
        } else {
            (8u32, i)
        }
    } else {
        (10u32, i)
    };

    let mut end = start;
    while end < bytes.len() {
        let valid = match radix {
            16 => bytes[end].is_ascii_hexdigit(),
            8 => matches!(bytes[end], b'0'..=b'7'),
            _ => bytes[end].is_ascii_digit(),
        };
        if !valid {
            break;
        }
        end += 1;
    }
    if end == start {
        return None;
    }

    let num_str = &s[start..end];
    let val_i64 = i64::from_str_radix(num_str, radix).ok()?;
    let signed = if neg { -val_i64 } else { val_i64 };
    i32::try_from(signed).ok()
}

/// Parses a C++ `std::istringstream >> f64` token (leading ASCII whitespace, then float literal),
/// returning `(value, remaining_str)`.
pub(crate) fn parse_istream_f64(s: &str) -> Option<(f64, &str)> {
    let s = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut i = 0usize;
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
    let val: f64 = s[..i].parse().ok()?;
    Some((val, &s[i..]))
}

/// Internal calibration info struct matching C++ `MeasurementCalibInfo` in `SpecFile_n42.cpp`.
#[derive(Debug, Clone)]
pub(crate) struct MeasurementCalibInfo {
    pub equation_type: EnergyCalType,
    pub coefficients: Vec<f32>,
    pub deviation_pairs: Vec<(f32, f32)>,
    pub energy_cals: BTreeMap<usize, Arc<EnergyCalibration>>,
    pub energy_cal_error: String,
    pub calib_id: String,
}

impl Default for MeasurementCalibInfo {
    fn default() -> Self {
        Self::new()
    }
}

impl MeasurementCalibInfo {
    pub fn new() -> Self {
        Self {
            equation_type: EnergyCalType::InvalidEquationType,
            coefficients: Vec::new(),
            deviation_pairs: Vec::new(),
            energy_cals: BTreeMap::new(),
            energy_cal_error: String::new(),
            calib_id: String::new(),
        }
    }

    pub fn fill_binning(&mut self, nbin: usize) {
        if self.energy_cals.contains_key(&nbin) {
            return;
        }

        let mut cal = EnergyCalibration::new();
        if nbin >= 2 {
            let res = match self.equation_type {
                EnergyCalType::Polynomial => {
                    cal.set_polynomial(nbin, &self.coefficients, &self.deviation_pairs)
                }
                EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                    cal.set_default_polynomial(nbin, &self.coefficients, &self.deviation_pairs)
                }
                EnergyCalType::FullRangeFraction => {
                    cal.set_full_range_fraction(nbin, &self.coefficients, &self.deviation_pairs)
                }
                EnergyCalType::LowerChannelEdge => {
                    cal.set_lower_channel_energy(nbin, self.coefficients.clone())
                }
                EnergyCalType::InvalidEquationType => Ok(()),
            };
            if let Err(e) = res {
                self.energy_cal_error = format!("An invalid energy calibration was found: {e}");
            }
        }
        self.energy_cals.insert(nbin, Arc::new(cal));
    }

    /// Exact C++ `MeasurementCalibInfo::operator<` ordering.
    pub fn cpp_less_than(&self, rhs: &Self) -> bool {
        if self.equation_type != rhs.equation_type {
            return self.equation_type < rhs.equation_type;
        }
        if self.coefficients.len() != rhs.coefficients.len() {
            return self.coefficients.len() < rhs.coefficients.len();
        }
        for (&leftcoef, &rightcoef) in self.coefficients.iter().zip(rhs.coefficients.iter()) {
            let maxcoef = f64::from(leftcoef.abs().max(rightcoef.abs()));
            if f64::from((leftcoef - rightcoef).abs()) > (1.0e-5 * maxcoef) {
                return leftcoef < rightcoef;
            }
        }
        if self.deviation_pairs.len() != rhs.deviation_pairs.len() {
            return self.deviation_pairs.len() < rhs.deviation_pairs.len();
        }
        for (&lv, &rv) in self.deviation_pairs.iter().zip(rhs.deviation_pairs.iter()) {
            let maxenergy = lv.0.abs().max(rv.0.abs());
            let epsilon = 1.0e-5_f32;
            if (lv.0 - rv.0).abs() > (epsilon * maxenergy) {
                return lv.0 < rv.0;
            }
            let maxdeviation = lv.1.abs().max(rv.1.abs());
            if (lv.1 - rv.1).abs() > (epsilon * maxdeviation) {
                return lv.1 < rv.1;
            }
        }
        false
    }

    pub fn approx_eq(&self, rhs: &Self) -> bool {
        !self.cpp_less_than(rhs) && !rhs.cpp_less_than(self)
    }
}

/// Wrapper key for ordering `MeasurementCalibInfo` in a `BTreeMap` using `cpp_less_than`.
#[derive(Debug, Clone)]
pub(crate) struct CalibKey(pub MeasurementCalibInfo);

impl PartialEq for CalibKey {
    fn eq(&self, other: &Self) -> bool {
        self.0.approx_eq(&other.0)
    }
}

impl Eq for CalibKey {}

impl PartialOrd for CalibKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CalibKey {
    fn cmp(&self, other: &Self) -> Ordering {
        if self.0.cpp_less_than(&other.0) {
            Ordering::Less
        } else if other.0.cpp_less_than(&self.0) {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    }
}

/// Returns true if `m` should be written under `<RadMeasurement>` rather than `<DerivedData>`.
pub(crate) fn is_written_as_rad_measurement(m: &Measurement) -> bool {
    let det_sum =
        derived_data_properties::IS_DERIVED | derived_data_properties::SUM_OF_OTHER_DETECTORS;
    let props = m.derived_data_properties;
    props == 0 || props == det_sum
}

/// Determines the N42-2012 `<RadDetectorKindCode>` for the gamma detector.
pub(crate) fn determine_gamma_detector_kind_code(sf: &SpecFile) -> &'static str {
    match sf.detector_type() {
        DetectorType::DetectiveUnknown
        | DetectorType::DetectiveEx
        | DetectorType::DetectiveEx100
        | DetectorType::DetectiveEx200
        | DetectorType::Falcon5000
        | DetectorType::MicroDetective
        | DetectorType::DetectiveX
        | DetectorType::Fulcrum40h
        | DetectorType::Fulcrum => "HPGe",

        DetectorType::Exploranium
        | DetectorType::IdentiFinder
        | DetectorType::IdentiFinderNG
        | DetectorType::IdentiFinderUnknown
        | DetectorType::IdentiFinderTungsten
        | DetectorType::IdentiFinderR500NaI
        | DetectorType::RadHunterNaI
        | DetectorType::Rsi701
        | DetectorType::Rsi705
        | DetectorType::AvidRsi
        | DetectorType::OrtecRadEagleNai
        | DetectorType::Sam940
        | DetectorType::Sam945
        | DetectorType::RIIDEyeNaI
        | DetectorType::RadSeekerNaI
        | DetectorType::VerifinderNaI
        | DetectorType::IdentiFinderR425NaI
        | DetectorType::Sam950 => "NaI",

        DetectorType::IdentiFinderLaBr3
        | DetectorType::IdentiFinderR425LaBr
        | DetectorType::IdentiFinderR500LaBr
        | DetectorType::RadHunterLaBr3
        | DetectorType::Sam940LaBr3
        | DetectorType::OrtecRadEagleLaBr
        | DetectorType::RIIDEyeLaBr
        | DetectorType::RadSeekerLaBr
        | DetectorType::VerifinderLaBr => "LaBr3",

        DetectorType::OrtecRadEagleCeBr2Inch | DetectorType::OrtecRadEagleCeBr3Inch => "CeBr3",

        DetectorType::SAIC8 | DetectorType::Srpm210 => "PVT",

        DetectorType::MicroRaider
        | DetectorType::Interceptor
        | DetectorType::KromekGR1
        | DetectorType::H3D400 => "CZT",

        DetectorType::KromekD3S
        | DetectorType::RadiaCodeCsI10
        | DetectorType::RadiaCodeCsI14
        | DetectorType::Raysid => "CsI",

        DetectorType::RadiaCodeGAGG10 => "GAGG",

        DetectorType::KromekD5 => "CLLBC",

        DetectorType::Unknown => {
            let manufacturer = sf.manufacturer();
            let model = sf.instrument_model();
            if (manufacturer == "Raytheon" && icontains(model, "Variant"))
                || (manufacturer == "Mirion Technologies" && icontains(model, "Pedestrian"))
            {
                "NaI"
            } else if manufacturer == "Nucsafe" && icontains(model, "Predator") {
                "PVT"
            } else {
                "Other"
            }
        }
    }
}

/// Appends `<MultimediaData>` elements to `<RadInstrumentData>`.
pub(crate) fn add_multimedia_data_to_2012_n42(
    multimedia_data: &[Arc<MultimediaData>],
    rad_instrument_data: &mut XmlNode,
) {
    for data in multimedia_data {
        let mut mm_node = XmlNode::new("MultimediaData");

        if !data.remark.is_empty() {
            mm_node.append_child(XmlNode::with_value("Remark", data.remark.clone()));
        }
        if !data.descriptions.is_empty() {
            mm_node.append_child(XmlNode::with_value(
                "MultimediaDataDescription",
                data.descriptions.clone(),
            ));
        }
        if !data.data.is_empty() {
            let node_name = match data.data_encoding {
                MultimediaEncodingType::BinaryUTF8 => "BinaryUTF8Object",
                MultimediaEncodingType::BinaryHex => "BinaryHexObject",
                MultimediaEncodingType::BinaryBase64 => "BinaryBase64Object",
            };
            let val = String::from_utf8_lossy(&data.data).into_owned();
            mm_node.append_child(XmlNode::with_value(node_name, val));
        }
        if !is_special(data.capture_start_time) {
            let dt = format!("{}Z", to_extended_iso_string(data.capture_start_time));
            mm_node.append_child(XmlNode::with_value("MultimediaCaptureStartDateTime", dt));
        }
        if !data.file_uri.is_empty() {
            mm_node.append_child(XmlNode::with_value(
                "MultimediaFileURI",
                data.file_uri.clone(),
            ));
        }
        if !data.mime_type.is_empty() {
            mm_node.append_child(XmlNode::with_value(
                "MultimediaDataMIMEKind",
                data.mime_type.clone(),
            ));
        }

        rad_instrument_data.append_child(mm_node);
    }
}

/// Populates a [`MultimediaData`] from an N42-2012 `<MultimediaData>` element.
pub(crate) fn set_multimedia_data_from_xml<'a, N: XmlElem<'a>>(
    data: &mut MultimediaData,
    multimedia_node: N,
) -> bool {
    if let Some(node) = multimedia_node.first_inode("Remark") {
        data.remark = trim_xml_ws(node.value()).to_owned();
    }
    if let Some(node) = multimedia_node.first_inode("MultimediaDataDescription") {
        data.descriptions = trim_xml_ws(node.value()).to_owned();
    }

    data.data.clear();
    data.data_encoding = MultimediaEncodingType::BinaryHex;
    if let Some(node) = multimedia_node.first_inode("BinaryUTF8Object") {
        data.data_encoding = MultimediaEncodingType::BinaryUTF8;
        data.data
            .extend_from_slice(trim_xml_ws(node.value()).as_bytes());
    } else if let Some(node) = multimedia_node.first_inode("BinaryHexObject") {
        data.data_encoding = MultimediaEncodingType::BinaryHex;
        data.data
            .extend_from_slice(trim_xml_ws(node.value()).as_bytes());
    } else if let Some(node) = multimedia_node.first_inode("BinaryBase64Object") {
        data.data_encoding = MultimediaEncodingType::BinaryBase64;
        data.data
            .extend_from_slice(trim_xml_ws(node.value()).as_bytes());
    }

    if let Some(node) = multimedia_node.first_inode("MultimediaCaptureStartDateTime") {
        let capture_time_str = trim_xml_ws(node.value());
        if !capture_time_str.is_empty() {
            data.capture_start_time =
                time_from_str(capture_time_str, DateParseEndianType::MiddleEndianFirst);
        }
    }

    if let Some(node) = multimedia_node.first_inode("MultimediaFileURI") {
        data.file_uri = trim_xml_ws(node.value()).to_owned();
    }
    if let Some(node) = multimedia_node.first_inode("MultimediaDataMIMEKind") {
        data.mime_type = trim_xml_ws(node.value()).to_owned();
    }

    !(data.file_uri.is_empty() && data.data.is_empty())
}

/// Checks if a [`TimePoint`] is unset/special; helper for duration arithmetic.
pub(crate) fn abs_time_diff_us(a: TimePoint, b: TimePoint) -> i128 {
    (i128::from(a.as_micros()) - i128::from(b.as_micros())).abs()
}
