// Ported from: src/SpecFile_n42.cpp (N42-2012 decoding)

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use crate::async_pool::parallel_map;
use crate::date_time::{
    DateParseEndianType, TimePoint, is_special, time_duration_string_to_seconds, time_from_str,
};
use crate::energy_calibration::{EnergyCalType, SM_MAX_CHANNELS};
use crate::location::LocationState;
use crate::parse_utils::expand_counted_zeros_fast;
use crate::spec_file::SpecFile;
use crate::spec_file::analysis::{DetectorAnalysis, MultimediaData};
use crate::spec_file::enums::{
    DetectorType, OccupancyStatus, QualityStatus, SourceType, cleanup_flags,
    derived_data_properties, detector_type_to_string,
};
use crate::spec_file::measurement::Measurement;
use crate::spec_file::n42::analysis::set_analysis_info_from_n42_with_parent;
use crate::spec_file::n42::helpers::{
    MeasurementCalibInfo, S_ENERGY_CAL_NOT_AVAILABLE_REMARK, S_FRF_TO_POLY_REMARK,
    S_PARSER_WARN_PREFIX, S_UNNAMED_DET_PLACEHOLDER, abs_time_diff_us, parse_sscanf_prefixed_i32,
    pcf_tag_val_from_remark, set_multimedia_data_from_xml, trim_xml_ws, xml_value_to_flt,
};
use crate::string_algo::{
    contains, icontains, iends_with, iequals_ascii, ireplace_all, istarts_with, parse_int,
    split_to_floats_bytes, starts_with, trim, trim_copy,
};
use crate::xml_dom::{XmlElem, XmlNode};
use crate::{Result, SpecUtilsError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetectionType {
    Gamma,
    Neutron,
    GammaAndNeutron,
    Other,
}

type IdToDetectorType = BTreeMap<String, (DetectionType, String)>;
type DetectorToCalibInfo = BTreeMap<String, MeasurementCalibInfo>;

const ALL_KNOWN_DETECTOR_TYPES: [DetectorType; 50] = [
    DetectorType::Exploranium,
    DetectorType::IdentiFinder,
    DetectorType::IdentiFinderNG,
    DetectorType::IdentiFinderLaBr3,
    DetectorType::IdentiFinderTungsten,
    DetectorType::IdentiFinderR425NaI,
    DetectorType::IdentiFinderR425LaBr,
    DetectorType::IdentiFinderR500NaI,
    DetectorType::IdentiFinderR500LaBr,
    DetectorType::IdentiFinderUnknown,
    DetectorType::DetectiveUnknown,
    DetectorType::DetectiveEx,
    DetectorType::DetectiveEx100,
    DetectorType::DetectiveEx200,
    DetectorType::DetectiveX,
    DetectorType::SAIC8,
    DetectorType::Falcon5000,
    DetectorType::MicroDetective,
    DetectorType::MicroRaider,
    DetectorType::RadiaCodeCsI10,
    DetectorType::RadiaCodeCsI14,
    DetectorType::RadiaCodeGAGG10,
    DetectorType::Raysid,
    DetectorType::Interceptor,
    DetectorType::RadHunterNaI,
    DetectorType::RadHunterLaBr3,
    DetectorType::Rsi701,
    DetectorType::Rsi705,
    DetectorType::AvidRsi,
    DetectorType::OrtecRadEagleNai,
    DetectorType::OrtecRadEagleCeBr2Inch,
    DetectorType::OrtecRadEagleCeBr3Inch,
    DetectorType::OrtecRadEagleLaBr,
    DetectorType::Sam940LaBr3,
    DetectorType::Sam940,
    DetectorType::Sam945,
    DetectorType::Srpm210,
    DetectorType::RIIDEyeNaI,
    DetectorType::RIIDEyeLaBr,
    DetectorType::RadSeekerNaI,
    DetectorType::RadSeekerLaBr,
    DetectorType::VerifinderNaI,
    DetectorType::VerifinderLaBr,
    DetectorType::H3D400,
    DetectorType::KromekD3S,
    DetectorType::KromekD5,
    DetectorType::KromekGR1,
    DetectorType::Fulcrum,
    DetectorType::Fulcrum40h,
    DetectorType::Sam950,
];

/// Flattens nested `<RadInstrumentData>` tags found in SpirMobile files into a single
/// `<RadInstrumentData>` node. Returns `None` if no nested tags exist.
fn spir_mobile_2012_n42_hack<'a, N: XmlElem<'a>>(data_node: N) -> Option<XmlNode> {
    let mut num_recursive = 0usize;
    let mut cur = Some(data_node);
    while let Some(n) = cur {
        num_recursive += 1;
        cur = n.first_node("RadInstrumentData");
    }
    if num_recursive <= 1 {
        return None;
    }

    let mut flat = data_node.to_owned_xml_node();
    while let Some(pos) = flat
        .children
        .iter()
        .position(|c| c.name == "RadInstrumentData")
    {
        let nested = flat.children.remove(pos);
        flat.children.extend(nested.children);
    }
    Some(flat)
}

fn concat_2012_n42_characteristic_node<'a, N: XmlElem<'a>>(char_node: N) -> String {
    let date = char_node.first_attr("valueDateTime").unwrap_or("");
    let limits = char_node.first_attr("valueOutOfLimits").unwrap_or("");
    let remark_val = char_node
        .first_node("Remark")
        .map(|n| trim_xml_ws(n.value()))
        .unwrap_or("");
    let name_val = char_node
        .first_node("CharacteristicName")
        .map(|n| trim_xml_ws(n.value()))
        .unwrap_or("");
    let value_node = char_node.first_node("CharacteristicValue");
    let unit_node = char_node.first_node("CharacteristicValueUnits");

    let mut comment = String::new();
    if !name_val.is_empty() {
        comment.push_str(name_val);
    }

    if !date.is_empty() || !limits.is_empty() || !remark_val.is_empty() {
        comment.push('(');
        comment.push_str(date);
        if !limits.is_empty() {
            if !comment.ends_with('(') {
                comment.push_str(", ");
            }
            comment.push_str("value out of limits: ");
            comment.push_str(limits);
        }
        if !remark_val.is_empty() {
            if !comment.ends_with('(') {
                comment.push_str(", ");
            }
            comment.push_str("remark: ");
            comment.push_str(remark_val);
        }
        comment.push(')');
    }

    if let Some(vn) = value_node {
        comment.push(':');
        comment.push_str(trim_xml_ws(vn.value()));
    }

    if let Some(un) = unit_node {
        let uv = trim_xml_ws(un.value());
        if !iequals_ascii(uv, "unit-less") {
            comment.push(' ');
            comment.push_str(uv);
        }
    }

    comment
}

fn set_deriv_data(meas: &mut Measurement, dd_id: &str, spec_id: &str) {
    meas.derived_data_properties |= derived_data_properties::IS_DERIVED;

    let mut sum_dd_id = dd_id.to_owned();
    let mut sum_spec_id = spec_id.to_owned();
    ireplace_all(&mut sum_dd_id, "-DetSum", "");
    ireplace_all(&mut sum_spec_id, "-DetSum", "");

    if icontains(&sum_dd_id, "MeasureSum")
        || icontains(&sum_spec_id, "SumGamma")
        || icontains(&sum_dd_id, "SumData")
        || icontains(&sum_spec_id, "SumSpectrum")
    {
        meas.derived_data_properties |= derived_data_properties::ITEM_OF_INTEREST_SUM;
    }

    if meas.source_type == SourceType::Unknown {
        if icontains(spec_id, "BGGamma") || icontains(spec_id, "Background") {
            meas.source_type = SourceType::Background;
        } else if icontains(spec_id, "Foreground") {
            meas.source_type = SourceType::Foreground;
        }
    }

    if icontains(dd_id, "Analysis") || icontains(spec_id, "Analysis") {
        meas.derived_data_properties |= derived_data_properties::USED_FOR_ANALYSIS;
    }

    if !(icontains(dd_id, "raw") || icontains(spec_id, "raw"))
        && (icontains(dd_id, "Processed") || icontains(spec_id, "Processed"))
    {
        meas.derived_data_properties |= derived_data_properties::PROCESSED_FURTHER;
    }

    if icontains(dd_id, "BGSub") || icontains(spec_id, "BGSub") {
        meas.derived_data_properties |= derived_data_properties::BACKGROUND_SUBTRACTED;
    }

    if icontains(dd_id, "-DetSum") || icontains(spec_id, "-DetSum") {
        meas.derived_data_properties |= derived_data_properties::SUM_OF_OTHER_DETECTORS;
    }

    if (icontains(dd_id, "background")
        || icontains(spec_id, "background")
        || icontains(dd_id, "BGGamma")
        || icontains(spec_id, "BGGamma"))
        && !(icontains(dd_id, "sub") || icontains(spec_id, "sub"))
    {
        meas.derived_data_properties |= derived_data_properties::IS_BACKGROUND;
    }

    let is_specutils_id = || -> bool {
        let strip_suffixes = |mut id: String| -> String {
            for suffix in [
                "-DetSum",
                "-BGSub",
                "-Processed",
                "-Analysis",
                "-MeasureSum",
            ] {
                if iends_with(&id, suffix) {
                    id.truncate(id.len() - suffix.len());
                }
            }
            id
        };

        let base_dd_id = strip_suffixes(dd_id.to_owned());
        let base_spec_id = strip_suffixes(spec_id.to_owned());
        if !starts_with(&base_dd_id, "Sample") && !starts_with(&base_dd_id, "Survey") {
            return false;
        }

        let pos = 6usize;
        let rest = &base_dd_id[pos..];
        let ndigits_rel = rest.find(|c: char| !c.is_ascii_digit());
        if ndigits_rel == Some(0) || rest.is_empty() {
            return false;
        }
        if let Some(rel) = ndigits_rel {
            let after_digits = &rest[rel..];
            if !(starts_with(after_digits, "Det")
                && after_digits[3..].bytes().all(|b| b.is_ascii_digit()))
            {
                return false;
            }
        }
        starts_with(&base_spec_id, &base_dd_id) && iends_with(&base_spec_id, "Spectrum")
    };

    if !is_specutils_id()
        && !icontains(&meas.title, dd_id)
        && !icontains(&meas.title, spec_id)
        && !icontains(&meas.title, "Derived Spectrum:")
        && !icontains(&meas.title, "MeasureSum")
        && !contains(&meas.title, "MeasureSum")
        && !icontains(&meas.title, "Analysis")
        && !icontains(&meas.title, "Processed")
        && !icontains(&meas.title, "BGSub")
        && !icontains(&meas.title, "DetSum")
        && !icontains(&meas.title, "BackgroundMeasure")
        && !icontains(&meas.title, "Gamma StabMeasurement")
        && !icontains(&meas.title, "Gamma Foreground Sum")
        && !icontains(&meas.title, "Gamma Cal")
    {
        if !meas.title.is_empty() {
            meas.title.push(' ');
        }
        meas.title
            .push_str(&format!("Derived Spectrum: {dd_id} {spec_id}"));
    }
}

struct DetectorQualityNodes<N> {
    det_state_nodes: Vec<N>,
    extension_node: Option<N>,
}

fn get_detector_quality_nodes<'a, N: XmlElem<'a>>(meas_node: N) -> DetectorQualityNodes<N> {
    let det_state_nodes = meas_node.children_named("RadDetectorState").collect();
    let extension_node = meas_node.first_node("RadMeasurementExtension");
    DetectorQualityNodes {
        det_state_nodes,
        extension_node,
    }
}

fn decode_2012_n42_detector_quality<'a, N: XmlElem<'a>>(
    meas: &mut Measurement,
    nodes: &DetectorQualityNodes<N>,
) {
    meas.quality_status = QualityStatus::Good;

    for &det_state_node in &nodes.det_state_nodes {
        let mut name = det_state_node
            .first_iattr("radDetectorInformationReference")
            .unwrap_or("")
            .to_owned();
        if name == S_UNNAMED_DET_PLACEHOLDER {
            name.clear();
        }
        if name != meas.detector_name {
            continue;
        }

        let fault = det_state_node.first_node("Fault");
        let remark = det_state_node.first_node("Remark");

        if let Some(f) = fault
            && !trim_xml_ws(f.value()).is_empty()
        {
            let fv = trim_xml_ws(f.value());
            if iequals_ascii(fv, "Fatal") || iequals_ascii(fv, "Error") {
                meas.quality_status = QualityStatus::Bad;
            } else if iequals_ascii(fv, "Warning") {
                meas.quality_status = QualityStatus::Suspect;
            }
        } else if !det_state_node.has_children()
            || remark.is_some_and(|r| starts_with(trim_xml_ws(r.value()), "InterSpec could not"))
        {
            meas.quality_status = QualityStatus::Missing;
        }
        break;
    }

    if let Some(ext) = nodes.extension_node {
        if let Some(title_node) = ext.first_node("InterSpec:Title") {
            meas.title = trim_xml_ws(title_node.value()).to_owned();
        }
        if let Some(type_node) = ext.first_node("InterSpec:DetectorType") {
            meas.detector_description = trim_xml_ws(type_node.value()).to_owned();
        }
    }
}

fn parse_state_node<'a, N: XmlElem<'a>>(node: N) -> Option<Arc<LocationState>> {
    LocationState::from_n42_2012_elem(node).ok().map(Arc::new)
}

#[allow(clippy::too_many_arguments)]
fn decode_2012_n42_rad_measurement_node<'a, N: XmlElem<'a>>(
    measurements: &mut Vec<Measurement>,
    meas_node: N,
    rad_measurement_index: usize,
    id_to_dettype: &IdToDetectorType,
    calibrations: &RwLock<DetectorToCalibInfo>,
    manufacturer: &str,
    instrument_model: &str,
    specutils_vrsn: i32,
) {
    let mut remarks: Vec<String> = Vec::new();
    let mut meas_parse_warnings: Vec<String> = Vec::new();

    let mut inst_or_item_location: Option<Arc<LocationState>> = None;
    let mut det_location: BTreeMap<String, Arc<LocationState>> = BTreeMap::new();

    let mut real_time = 0.0_f32;
    let mut start_time = TimePoint::ZERO;
    let mut spectra_type = SourceType::Unknown;
    let mut occupied = OccupancyStatus::Unknown;

    let derived_data = meas_node.name_ieq("DerivedData");
    let meas_id_att_str = meas_node.first_iattr("id").unwrap_or("");

    let mut sample_num_from_meas_node: i32 = -999;
    if !meas_id_att_str.is_empty() {
        if icontains(meas_id_att_str, "background")
            && !icontains(meas_id_att_str, "Survey")
            && !icontains(meas_id_att_str, "Sample")
        {
            sample_num_from_meas_node = 0;
        } else if let Some(v) = parse_sscanf_prefixed_i32(meas_id_att_str, "Sample")
            .or_else(|| parse_sscanf_prefixed_i32(meas_id_att_str, "Survey "))
            .or_else(|| parse_sscanf_prefixed_i32(meas_id_att_str, "Survey_"))
            .or_else(|| parse_sscanf_prefixed_i32(meas_id_att_str, "Survey"))
        {
            sample_num_from_meas_node = v;
        }
    }

    for remark_node in meas_node.children_named("Remark") {
        let mut remark = trim_copy(remark_node.value());
        if starts_with(&remark, S_PARSER_WARN_PREFIX) {
            ireplace_all(&mut remark, S_PARSER_WARN_PREFIX, "");
            meas_parse_warnings.push(remark);
        } else if !remark.is_empty() {
            remarks.push(remark);
        }
    }

    if let Some(class_code_node) = meas_node.first_node("MeasurementClassCode") {
        let val = trim_xml_ws(class_code_node.value());
        if !val.is_empty() {
            if iequals_ascii(val, "Foreground") {
                spectra_type = SourceType::Foreground;
            } else if iequals_ascii(val, "Background") {
                spectra_type = SourceType::Background;
            } else if iequals_ascii(val, "Calibration") {
                spectra_type = SourceType::Calibration;
            } else if iequals_ascii(val, "IntrinsicActivity") {
                spectra_type = SourceType::IntrinsicActivity;
            } else if iequals_ascii(val, "NotSpecified") {
                spectra_type = SourceType::Unknown;
            }
        }
    }

    if spectra_type == SourceType::Unknown && iequals_ascii(meas_id_att_str, "Stabilization") {
        spectra_type = SourceType::IntrinsicActivity;
    }

    if let Some(time_node) = meas_node.first_node("StartDateTime") {
        let ts = trim_xml_ws(time_node.value());
        if !ts.is_empty() {
            start_time = time_from_str(ts, DateParseEndianType::MiddleEndianFirst);
        }
    }

    let real_time_node = meas_node
        .first_node("RealTimeDuration")
        .or_else(|| meas_node.first_node("RealTime"));
    if let Some(rtn) = real_time_node {
        let v = trim_xml_ws(rtn.value());
        if !v.is_empty() {
            real_time = time_duration_string_to_seconds(v);
        }
    }

    if let Some(occ_node) = meas_node.first_node("OccupancyIndicator") {
        let v = trim_xml_ws(occ_node.value());
        if !v.is_empty() {
            if iequals_ascii(v, "true") || iequals_ascii(v, "1") {
                occupied = OccupancyStatus::Occupied;
            } else if iequals_ascii(v, "false") || iequals_ascii(v, "0") {
                occupied = OccupancyStatus::NotOccupied;
            }
        }
    }

    for inst_state_node in meas_node.children_named("RadInstrumentState") {
        if inst_or_item_location.is_some() {
            break;
        }
        inst_or_item_location = parse_state_node(inst_state_node);
    }

    for item_state_node in meas_node.children_named("RadItemState") {
        if inst_or_item_location.is_some() {
            break;
        }
        inst_or_item_location = parse_state_node(item_state_node);
    }

    for det_state_node in meas_node.children_named("RadDetectorState") {
        if inst_or_item_location.is_some() {
            break;
        }
        let Some(info) = parse_state_node(det_state_node) else {
            continue;
        };
        let mut det_info_ref = det_state_node
            .first_iattr("radDetectorInformationReference")
            .unwrap_or("")
            .to_owned();
        if det_info_ref == S_UNNAMED_DET_PLACEHOLDER {
            det_info_ref.clear();
        }
        det_location.insert(det_info_ref, info);
    }

    let mut spectrum_meas: Vec<Option<Measurement>> = Vec::new();
    let mut neutron_meas: Vec<Option<Measurement>> = Vec::new();
    // Maps (index into spectrum_meas, calib_id)
    let mut spec_idx_to_cal_id: Vec<(usize, String)> = Vec::new();

    let det_quality_nodes = get_detector_quality_nodes(meas_node);

    for spectrum_node in meas_node.children_named("Spectrum") {
        let id_att = spectrum_node.first_iattr("id");
        let det_info_att = spectrum_node.first_iattr("radDetectorInformationReference");
        let calib_att = spectrum_node.first_iattr("energyCalibrationReference");

        let mut meas = Measurement::new();
        let mut det_type = DetectionType::Gamma;

        if let Some(dref) = det_info_att
            && !dref.is_empty()
        {
            meas.detector_name = dref.to_owned();
        } else if id_to_dettype.len() == 1 {
            if let Some((first_key, _)) = id_to_dettype.iter().next() {
                meas.detector_name = first_key.clone();
            }
        } else if meas.detector_name.is_empty() && id_to_dettype.len() > 1 {
            for (k, (dt, _)) in id_to_dettype {
                if !icontains(k, "neut") && *dt != DetectionType::Neutron {
                    if meas.detector_name.is_empty() {
                        meas.detector_name = k.clone();
                    } else {
                        meas.detector_name.clear();
                        break;
                    }
                }
            }
        }

        if meas.detector_name == S_UNNAMED_DET_PLACEHOLDER {
            meas.detector_name.clear();
        }

        if let Some((dt, desc)) = id_to_dettype.get(&meas.detector_name) {
            det_type = *dt;
            meas.detector_description = desc.clone();
        }

        let live_time_node = spectrum_node
            .first_node("LiveTimeDuration")
            .or_else(|| spectrum_node.first_node("LiveTime"))
            .or_else(|| meas_node.first_node("LiveTimeDuration"))
            .or_else(|| meas_node.first_node("LiveTime"));

        let channel_data_node = spectrum_node.first_node("ChannelData");

        meas.remarks.extend(remarks.iter().cloned());

        let mut use_remark_real_time = false;

        for remark_node in spectrum_node.children_named("Remark") {
            let mut remark = remark_node.value().to_owned();
            trim(&mut remark);
            if remark.is_empty() {
                continue;
            }
            if istarts_with(&remark, S_PARSER_WARN_PREFIX) {
                ireplace_all(&mut remark, S_PARSER_WARN_PREFIX, "");
                meas.parse_warnings.push(remark);
            } else if istarts_with(&remark, "RealTime:") {
                let rt_str = trim_copy(&remark[9..]);
                meas.real_time = time_duration_string_to_seconds(&rt_str);
                use_remark_real_time = meas.real_time > 0.0;
            } else if istarts_with(&remark, "Title:") {
                meas.title.push_str(&trim_copy(&remark[6..]));
            } else if istarts_with(&remark, "Tag:") {
                meas.pcf_tag = pcf_tag_val_from_remark(remark);
            } else if !remark.is_empty() {
                meas.remarks.push(remark);
            }
        }

        let samp_det_str = id_att.unwrap_or("");
        if !samp_det_str.is_empty() {
            if istarts_with(samp_det_str, "background") {
                meas.sample_number = 0;
            } else if let Some(v) = parse_sscanf_prefixed_i32(samp_det_str, "Sample")
                .or_else(|| parse_sscanf_prefixed_i32(samp_det_str, "Survey "))
                .or_else(|| parse_sscanf_prefixed_i32(samp_det_str, "Survey_"))
                .or_else(|| parse_sscanf_prefixed_i32(samp_det_str, "Survey"))
            {
                meas.sample_number = v;
            } else if sample_num_from_meas_node != -999 {
                meas.sample_number = sample_num_from_meas_node;
            } else {
                meas.sample_number = rad_measurement_index as i32;
            }
        } else if sample_num_from_meas_node != -999 {
            meas.sample_number = sample_num_from_meas_node;
        } else {
            meas.sample_number = rad_measurement_index as i32;
        }

        if !use_remark_real_time {
            meas.real_time = real_time;
        }

        if let Some(sym_rt_node) = spectrum_node.first_node("sym:RealTimeDuration") {
            let sym_rt = time_duration_string_to_seconds(trim_xml_ws(sym_rt_node.value()));
            if sym_rt > 0.0 {
                meas.real_time = sym_rt;
            }
        }

        if meas.real_time <= 0.0 || meas.real_time > meas.live_time {
            let spec_rt_node = spectrum_node
                .first_node("RealTimeDuration")
                .or_else(|| spectrum_node.first_node("RealTime"));
            if let Some(rtn) = spec_rt_node {
                meas.real_time = time_duration_string_to_seconds(trim_xml_ws(rtn.value()));
            }
        }

        meas.start_time = start_time;
        meas.source_type = spectra_type;

        if meas.source_type == SourceType::Unknown
            && iequals_ascii(&meas.detector_name, "intrinsicActivity")
        {
            meas.source_type = SourceType::IntrinsicActivity;
        }

        meas.occupied = occupied;

        if let Some(ltn) = live_time_node {
            let v = trim_xml_ws(ltn.value());
            if !v.is_empty() {
                meas.live_time = time_duration_string_to_seconds(v);
            }
        }

        let mut gamma_counts: Vec<f32> = Vec::new();
        let mut precomputed_sum: Option<f64> = None;
        if let Some(cdn) = channel_data_node {
            let raw_str = trim_xml_ws(cdn.value());
            if !raw_str.is_empty() {
                let comp_att = cdn
                    .first_iattr("compressionCode")
                    .or_else(|| cdn.first_iattr("Compression"));
                let compressed_zeros = comp_att.is_some_and(|c| icontains(c, "Counted"));
                let max_raw_floats = if compressed_zeros {
                    2 * SM_MAX_CHANNELS
                } else {
                    SM_MAX_CHANNELS
                };
                split_to_floats_bytes(raw_str.as_bytes(), &mut gamma_counts, max_raw_floats);
                if compressed_zeros {
                    match expand_counted_zeros_fast(&gamma_counts, false) {
                        Ok((expanded, sum)) => {
                            gamma_counts = expanded;
                            precomputed_sum = Some(sum);
                        }
                        Err(_) => return,
                    }
                }
            }
        }

        meas.gamma_count_sum =
            precomputed_sum.unwrap_or_else(|| gamma_counts.iter().map(|&a| f64::from(a)).sum());

        if let Some(loc) = &inst_or_item_location {
            meas.location = Some(Arc::clone(loc));
        } else if let Some(loc) = det_location.get(&meas.detector_name) {
            meas.location = Some(Arc::clone(loc));
        }

        if det_type == DetectionType::Other {
            continue;
        }

        let mut is_gamma = det_type == DetectionType::Gamma;
        if det_type == DetectionType::GammaAndNeutron {
            let id_val = id_att.unwrap_or("");
            is_gamma = !(icontains(id_val, "Neutron") || icontains(id_val, "Ntr"));
            if calib_att.is_none_or(str::is_empty) {
                is_gamma = false;
            }
        }

        let mut recorded_calib_id: Option<String> = None;

        if is_gamma && !gamma_counts.is_empty() {
            let nbin = gamma_counts.len();
            meas.gamma_counts = Some(Arc::new(gamma_counts));

            let calib_id = calib_att.unwrap_or("");
            let mut resolved = false;
            if let Ok(guard) = calibrations.read() {
                let cal_opt = guard.get(calib_id).or_else(|| {
                    if guard.len() == 1 {
                        guard.values().next()
                    } else {
                        None
                    }
                });
                if let Some(calib) = cal_opt
                    && let Some(ec) = calib.energy_cals.get(&nbin)
                {
                    meas.energy_calibration = Arc::clone(ec);
                    if !calib.energy_cal_error.is_empty() {
                        meas.parse_warnings.push(calib.energy_cal_error.clone());
                    }
                    if !calib.calib_id.is_empty() {
                        recorded_calib_id = Some(calib.calib_id.clone());
                    }
                    resolved = true;
                }
            }

            if !resolved && let Ok(mut guard) = calibrations.write() {
                let key_to_use = if guard.contains_key(calib_id) {
                    calib_id.to_owned()
                } else if guard.len() == 1 {
                    guard.keys().next().cloned().unwrap_or_default()
                } else {
                    let def_cal_name = format!("DidntHaveCalSoUsingDefCal_{nbin}");
                    if !guard.contains_key(&def_cal_name) {
                        let mut info = MeasurementCalibInfo::new();
                        info.equation_type = EnergyCalType::UnspecifiedUsingDefaultPolynomial;
                        let eff_nbin = nbin.max(2);
                        info.coefficients.push(0.0);
                        info.coefficients.push(3000.0 / ((eff_nbin - 1) as f32));
                        guard.insert(def_cal_name.clone(), info);
                    }
                    def_cal_name
                };

                if let Some(calib) = guard.get_mut(&key_to_use) {
                    calib.fill_binning(nbin);
                    if let Some(ec) = calib.energy_cals.get(&nbin) {
                        meas.energy_calibration = Arc::clone(ec);
                    }
                    if !calib.energy_cal_error.is_empty() {
                        meas.parse_warnings.push(calib.energy_cal_error.clone());
                    }
                    if !calib.calib_id.is_empty() {
                        recorded_calib_id = Some(calib.calib_id.clone());
                    }
                }
            }

            meas.contained_neutron = false;
        } else {
            // Note: upstream C++ `src/SpecFile_n42.cpp` checks
            // `else if (is_neutron && meas->gamma_counts_ && ...)` here, which is dead
            // because `meas->gamma_counts_` is only assigned in the `if (is_gamma)` arm
            // above; matching C++ means non-gamma `<Spectrum>` elements are skipped.
            continue;
        }

        decode_2012_n42_detector_quality(&mut meas, &det_quality_nodes);

        if derived_data {
            set_deriv_data(&mut meas, meas_id_att_str, samp_det_str);
        } else if iends_with(samp_det_str, "-DetSum") {
            meas.derived_data_properties |= derived_data_properties::IS_DERIVED
                | derived_data_properties::SUM_OF_OTHER_DETECTORS;
        }

        let spec_idx = spectrum_meas.len();
        spectrum_meas.push(Some(meas));
        if let Some(cid) = recorded_calib_id {
            spec_idx_to_cal_id.push((spec_idx, cid));
        }
    }

    // FLIR radHUNTER minimumNeutrons / maximumNeutrons / totalNeutrons handling
    let mut min_neut = false;
    let mut max_neut = false;
    let mut total_neut = false;
    let mut has_other = false;

    for node in meas_node.children_named("GrossCounts") {
        if let Some(att) = node.first_iattr("radDetectorInformationReference") {
            let is_min = iequals_ascii(att, "minimumNeutrons");
            let is_max = iequals_ascii(att, "maximumNeutrons");
            let is_total = iequals_ascii(att, "totalNeutrons");
            min_neut |= is_min;
            max_neut |= is_max;
            total_neut |= is_total;
            has_other |= !is_min && !is_max && !is_total;
        }
    }

    let has_min_max_total_neutron = min_neut && max_neut && total_neut && !has_other;

    if has_min_max_total_neutron
        && spectrum_meas.len() == 1
        && let Some(first_spec) = spectrum_meas[0].as_mut()
    {
        for node in meas_node.children_named("GrossCounts") {
            let ref_str = node
                .first_iattr("radDetectorInformationReference")
                .unwrap_or("");
            if let Some(count_node) = node.first_node("CountData")
                && (iequals_ascii(ref_str, "minimumNeutrons")
                    || iequals_ascii(ref_str, "maximumNeutrons"))
            {
                let mut value = count_node.value().to_owned();
                trim(&mut value);
                if !value.is_empty() {
                    first_spec
                        .remarks
                        .push(format!("{ref_str}: {value} counts"));
                }
            }
        }
    }

    for gross_counts_node in meas_node.children_named("GrossCounts") {
        let mut live_time_node = gross_counts_node
            .first_node("LiveTimeDuration")
            .or_else(|| gross_counts_node.first_node("RealTimeDuration"));

        let mut count_data_node = gross_counts_node.first_node("CountData");
        let det_info_ref = gross_counts_node
            .first_iattr("radDetectorInformationReference")
            .unwrap_or("");

        if det_info_ref.is_empty() {
            continue;
        }
        if has_min_max_total_neutron && !iequals_ascii(det_info_ref, "totalNeutrons") {
            continue;
        }

        let mut meas = Measurement::new();
        meas.detector_name = if det_info_ref == S_UNNAMED_DET_PLACEHOLDER {
            String::new()
        } else {
            det_info_ref.to_owned()
        };

        let mut det_type = match id_to_dettype.get(&meas.detector_name) {
            Some((dt, desc)) => {
                meas.detector_description = desc.clone();
                *dt
            }
            None => {
                if icontains(&meas.detector_name, "neut") || icontains(&meas.detector_name, "DetN")
                {
                    DetectionType::Neutron
                } else {
                    continue;
                }
            }
        };

        if icontains(det_info_ref, "Neutron") {
            det_type = DetectionType::Neutron;
        }

        if !matches!(
            det_type,
            DetectionType::Neutron | DetectionType::GammaAndNeutron
        ) {
            continue;
        }

        let sample_det_att = gross_counts_node.first_iattr("id").unwrap_or("");
        if !sample_det_att.is_empty() {
            if istarts_with(sample_det_att, "background") {
                meas.sample_number = 0;
            } else if let Some(v) = parse_sscanf_prefixed_i32(sample_det_att, "Sample")
                .or_else(|| parse_sscanf_prefixed_i32(sample_det_att, "Survey"))
                .or_else(|| parse_sscanf_prefixed_i32(sample_det_att, "Survey "))
                .or_else(|| parse_sscanf_prefixed_i32(sample_det_att, "Survey_"))
            {
                meas.sample_number = v;
            } else if sample_num_from_meas_node != -999 {
                meas.sample_number = sample_num_from_meas_node;
            } else {
                meas.sample_number = rad_measurement_index as i32;
            }
        } else if sample_num_from_meas_node != -999 {
            meas.sample_number = sample_num_from_meas_node;
        } else {
            meas.sample_number = rad_measurement_index as i32;
        }

        let mut use_remark_real_time = false;
        meas.remarks.extend(remarks.iter().cloned());

        for remark_node in gross_counts_node.children_named("Remark") {
            let remark = trim_copy(remark_node.value());
            if istarts_with(&remark, "RealTime:") {
                let rt_str = trim_copy(&remark[9..]);
                meas.real_time = time_duration_string_to_seconds(&rt_str);
                use_remark_real_time = meas.real_time > 0.0;
            } else if istarts_with(&remark, "Title:") {
                meas.title.push_str(&trim_copy(&remark[6..]));
            } else if istarts_with(&remark, "Tag:") {
                meas.pcf_tag = pcf_tag_val_from_remark(remark);
            } else if !remark.is_empty() {
                meas.remarks.push(remark);
            }
        }

        if !use_remark_real_time {
            meas.real_time = real_time;
        }
        meas.start_time = start_time;
        meas.source_type = spectra_type;
        meas.occupied = occupied;

        if live_time_node.is_some() && (1..=4).contains(&specutils_vrsn) {
            live_time_node = None;
        }

        if let Some(ltn) = live_time_node
            && !trim_xml_ws(ltn.value()).is_empty()
            && (!(1..=4).contains(&specutils_vrsn) || det_type != DetectionType::Neutron)
        {
            meas.live_time = time_duration_string_to_seconds(trim_xml_ws(ltn.value()));
            if matches!(
                det_type,
                DetectionType::Neutron | DetectionType::GammaAndNeutron
            ) {
                meas.neutron_live_time = meas.live_time;
            }

            if icontains(manufacturer, "ORTEC")
                && (icontains(instrument_model, "Detective X")
                    || icontains(instrument_model, "Detective-X")
                    || icontains(instrument_model, "DetectiveX"))
            {
                meas.neutron_live_time = 0.0;
                meas.live_time = meas.real_time;
            }

            if det_type == DetectionType::Neutron
                && !use_remark_real_time
                && meas.real_time > 0.1
                && meas.live_time > 0.1
                && (meas.live_time - meas.real_time).abs()
                    > 0.05 * meas.live_time.max(meas.real_time)
            {
                meas.real_time = meas.live_time;
            }
        } else if specutils_vrsn <= 4 {
            meas.live_time = meas.real_time;
        }

        if let Some(loc) = &inst_or_item_location {
            meas.location = Some(Arc::clone(loc));
        } else if let Some(loc) = det_location.get(&meas.detector_name) {
            meas.location = Some(Arc::clone(loc));
        }

        meas.contained_neutron = true;

        if count_data_node.is_none_or(|n| trim_xml_ws(n.value()).is_empty()) {
            count_data_node = gross_counts_node.first_node("GrossCountData");
        }
        let Some(cdn) = count_data_node else {
            continue;
        };
        let count_str = trim_xml_ws(cdn.value());
        if count_str.is_empty() {
            continue;
        }

        if icontains(count_str, "cps") {
            let mut countrate = 0.0_f32;
            if !xml_value_to_flt(Some(cdn), &mut countrate) {
                meas.parse_warnings
                    .push(format!("Could not interpret neutron counts: {count_str}"));
            } else {
                let lt = if meas.neutron_live_time > 0.0 {
                    meas.neutron_live_time
                } else {
                    meas.real_time
                };
                meas.neutron_counts.push(countrate * lt);
            }
        } else {
            split_to_floats_bytes(count_str.as_bytes(), &mut meas.neutron_counts, 4096);
        }

        meas.neutron_counts_sum = meas.neutron_counts.iter().map(|&v| f64::from(v)).sum();

        decode_2012_n42_detector_quality(&mut meas, &det_quality_nodes);

        if derived_data {
            set_deriv_data(&mut meas, meas_id_att_str, sample_det_att);
        }

        neutron_meas.push(Some(meas));
    }

    // Helper to locate a mutable measurement by detector name (searching spectrum_meas then neutron_meas)
    let find_meas_target = |det_name: &str,
                            spec_list: &[Option<Measurement>],
                            neut_list: &[Option<Measurement>]|
     -> Option<(bool, usize)> {
        for (i, opt) in spec_list.iter().enumerate() {
            if let Some(m) = opt
                && m.detector_name == det_name
            {
                return Some((true, i));
            }
        }
        for (i, opt) in neut_list.iter().enumerate() {
            if let Some(m) = opt
                && m.detector_name == det_name
            {
                return Some((false, i));
            }
        }
        None
    };

    for dose_node in meas_node.children_named("DoseRate") {
        let Some(det_attrib) = dose_node.first_attr("radDetectorInformationReference") else {
            continue;
        };
        let Some(value_node) = dose_node.first_node("DoseRateValue") else {
            continue;
        };
        let val_str = trim_xml_ws(value_node.value());
        if det_attrib.is_empty() || val_str.is_empty() {
            continue;
        }

        let units_attrib = value_node.first_iattr("units");
        if let Some(u) = units_attrib
            && iequals_ascii(u, "N/S/cm2")
        {
            continue;
        }

        let det_info_ref = if det_attrib == S_UNNAMED_DET_PLACEHOLDER {
            ""
        } else {
            det_attrib
        };

        let mut target = find_meas_target(det_info_ref, &spectrum_meas, &neutron_meas);
        if target.is_none()
            && spectrum_meas.len() == 1
            && let Some(first_spec) = spectrum_meas[0].as_mut()
        {
            if matches!(
                det_info_ref,
                "averageDoserate" | "minimumDoserate" | "maximumDoserate"
            ) {
                first_spec
                    .remarks
                    .push(format!("{det_info_ref}: {val_str} uSv/h"));
                if first_spec.dose_rate >= 0.0 || det_info_ref != "averageDoserate" {
                    continue;
                }
            }
            target = Some((true, 0));
        }

        let Some((is_spec, idx)) = target else {
            let idval = dose_node.first_attr("id").unwrap_or("");
            if !icontains(det_info_ref, "gmtu")
                && !icontains(det_info_ref, "geiger")
                && !icontains(idval, "gmtu")
                && !icontains(idval, "geiger")
            {
                let units = units_attrib.unwrap_or("uSv/h");
                meas_parse_warnings.push(format!(
                    "Unable to match dose rate ({val_str} {units}) for id='{det_info_ref}' to a detector."
                ));
            }
            continue;
        };

        let target_meas = if is_spec {
            spectrum_meas[idx].as_mut()
        } else {
            neutron_meas[idx].as_mut()
        };
        if let Some(m) = target_meas
            && !xml_value_to_flt(Some(value_node), &mut m.dose_rate)
        {
            m.dose_rate = -1.0;
            meas_parse_warnings.push(format!(
                "Invalid dose rate given for detector '{det_info_ref}'."
            ));
        }
    }

    for exposure_node in meas_node.children_named("ExposureRate") {
        let det_attrib = exposure_node.first_attr("radDetectorInformationReference");
        if spectrum_meas.len() != 1 && det_attrib.is_none_or(str::is_empty) {
            continue;
        }
        let Some(value_node) = exposure_node.first_node("ExposureRateValue") else {
            continue;
        };
        if trim_xml_ws(value_node.value()).is_empty() {
            continue;
        }

        let det_info_ref = match det_attrib {
            Some(s) if s == S_UNNAMED_DET_PLACEHOLDER => "",
            Some(s) => s,
            None => "",
        };

        let mut target = find_meas_target(det_info_ref, &spectrum_meas, &neutron_meas);
        if target.is_none()
            && spectrum_meas.len() == 1
            && det_info_ref.is_empty()
            && spectrum_meas[0].is_some()
        {
            target = Some((true, 0));
        }

        let Some((is_spec, idx)) = target else {
            meas_parse_warnings.push(format!(
                "Unable to match exposure rate for id='{det_info_ref}' to a detector."
            ));
            continue;
        };

        let target_meas = if is_spec {
            spectrum_meas[idx].as_mut()
        } else {
            neutron_meas[idx].as_mut()
        };
        if let Some(m) = target_meas
            && !xml_value_to_flt(Some(value_node), &mut m.exposure_rate)
        {
            m.exposure_rate = -1.0;
            meas_parse_warnings.push(format!(
                "Invalid exposure rate given for detector '{det_info_ref}'."
            ));
        }
    }

    // Track mapping from original spectrum_meas index -> index in meas_to_add
    let mut meas_to_add: Vec<Measurement> = Vec::new();
    let mut spec_to_added_idx: Vec<Option<usize>> = vec![None; spectrum_meas.len()];

    let merge_neutron_into_gamma =
        |gamma: &mut Measurement, neutron: &Measurement, add_lt: bool| {
            gamma.neutron_counts = neutron.neutron_counts.clone();
            gamma.neutron_counts_sum = neutron.neutron_counts_sum;
            if add_lt {
                if !gamma.contained_neutron {
                    gamma.neutron_live_time = 0.0;
                }
                gamma.contained_neutron = neutron.contained_neutron;
                if neutron.contained_neutron {
                    gamma.neutron_live_time += neutron.neutron_live_time();
                }
            } else {
                gamma.contained_neutron = neutron.contained_neutron;
                gamma.neutron_live_time = neutron.neutron_live_time();
            }

            for s in &neutron.remarks {
                if !gamma.remarks.contains(s) {
                    gamma.remarks.push(s.clone());
                }
            }

            if gamma.dose_rate >= 0.0 || neutron.dose_rate >= 0.0 {
                gamma.dose_rate = gamma.dose_rate.max(0.0) + neutron.dose_rate.max(0.0);
            }
            if gamma.exposure_rate >= 0.0 || neutron.exposure_rate >= 0.0 {
                gamma.exposure_rate = gamma.exposure_rate.max(0.0) + neutron.exposure_rate.max(0.0);
            }
        };

    if spectrum_meas.len() == neutron_meas.len() {
        for i in 0..spectrum_meas.len() {
            if let (Some(mut gamma), Some(neutron)) =
                (spectrum_meas[i].take(), neutron_meas[i].take())
            {
                merge_neutron_into_gamma(&mut gamma, &neutron, true);
                spec_to_added_idx[i] = Some(meas_to_add.len());
                meas_to_add.push(gamma);
            }
        }
    } else {
        let mut pairs: Vec<(usize, Measurement, Measurement)> = Vec::new();
        for (i, spec_opt) in spectrum_meas.iter_mut().enumerate() {
            let Some(g_ref) = spec_opt.as_ref() else {
                continue;
            };
            let gdetname = &g_ref.detector_name;
            if gdetname.len() < 2 {
                continue;
            }
            let mut matched_j = None;
            for (j, n_opt) in neutron_meas.iter().enumerate() {
                let Some(n_ref) = n_opt.as_ref() else {
                    continue;
                };
                let ndetname = &n_ref.detector_name;
                if ndetname.len() < 2 {
                    continue;
                }
                if gdetname == ndetname
                    || (istarts_with(ndetname, gdetname) && icontains(ndetname, "neut"))
                {
                    matched_j = Some(j);
                    break;
                }
            }
            if let Some(j) = matched_j
                && let (Some(g), Some(n)) = (spec_opt.take(), neutron_meas[j].take())
            {
                pairs.push((i, g, n));
            }
        }

        for (spec_i, mut gamma, neutron) in pairs {
            merge_neutron_into_gamma(&mut gamma, &neutron, false);
            spec_to_added_idx[spec_i] = Some(meas_to_add.len());
            meas_to_add.push(gamma);
        }

        for (i, opt) in spectrum_meas.into_iter().enumerate() {
            if let Some(g) = opt {
                spec_to_added_idx[i] = Some(meas_to_add.len());
                meas_to_add.push(g);
            }
        }
        for n in neutron_meas.into_iter().flatten() {
            meas_to_add.push(n);
        }
    }

    // Rename detectors with `_intercal_` when multiple spectra share detector, start/real/live
    // times but have different calibration IDs.
    let mut already_added = vec![false; spec_idx_to_cal_id.len()];
    let mut new_names: Vec<(usize, String)> = Vec::new();
    let mut earlier_by_det: BTreeMap<(String, TimePoint), Vec<usize>> = BTreeMap::new();

    for i in 0..spec_idx_to_cal_id.len() {
        let (spec_i, ref outer_cal_name) = spec_idx_to_cal_id[i];
        let Some(added_i) = spec_to_added_idx[spec_i] else {
            continue;
        };
        let meas_det = meas_to_add[added_i].detector_name.clone();
        let meas_start = meas_to_add[added_i].start_time;
        let meas_rt = meas_to_add[added_i].real_time;
        let meas_lt = meas_to_add[added_i].live_time;

        let earlier = earlier_by_det
            .entry((meas_det.clone(), meas_start))
            .or_default();

        const MAX_INTERCAL_COMPARE: usize = 64;
        if earlier.len() >= MAX_INTERCAL_COMPARE {
            continue;
        }

        for &j in earlier.iter() {
            let (spec_j, ref inner_cal_name) = spec_idx_to_cal_id[j];
            let Some(added_j) = spec_to_added_idx[spec_j] else {
                continue;
            };
            let inner = &meas_to_add[added_j];
            if inner.detector_name == meas_det
                && inner.start_time == meas_start
                && (f64::from(inner.real_time) - f64::from(meas_rt)).abs() < 0.01
                && (f64::from(inner.live_time) - f64::from(meas_lt)).abs() < 0.01
                && outer_cal_name != inner_cal_name
            {
                if !already_added[i] {
                    new_names.push((added_i, format!("{meas_det}_intercal_{outer_cal_name}")));
                    already_added[i] = true;
                }
                if !already_added[j] {
                    new_names.push((
                        added_j,
                        format!("{}_intercal_{inner_cal_name}", inner.detector_name),
                    ));
                    already_added[j] = true;
                }
            }
        }

        earlier.push(i);
    }

    for (added_idx, new_name) in new_names {
        meas_to_add[added_idx].detector_name = new_name;
    }

    if !meas_parse_warnings.is_empty() {
        for m in &mut meas_to_add {
            m.parse_warnings.extend(meas_parse_warnings.iter().cloned());
        }
    }

    measurements.extend(meas_to_add);
}

fn get_2012_n42_energy_calibrations<'a, N: XmlElem<'a>>(
    calibrations: &mut DetectorToCalibInfo,
    data_node: N,
    remarks: &mut Vec<String>,
    parse_warnings: &mut Vec<String>,
) -> Result<()> {
    for cal_node in data_node.children_named("EnergyCalibration") {
        let id_att = cal_node
            .first_iattr("id")
            .filter(|s| !s.is_empty())
            .or_else(|| cal_node.first_iattr("Reference").filter(|s| !s.is_empty()));
        let id = id_att.unwrap_or("").to_owned();

        let coef_val_node = cal_node
            .first_node("CoefficientValues")
            .or_else(|| cal_node.first_node("Coefficients"));
        let energy_boundary_node = cal_node.first_node("EnergyBoundaryValues");
        let date_node = cal_node.first_node("CalibrationDateTime");

        let mut info = MeasurementCalibInfo::new();

        for remark_node in cal_node.children_named("Remark") {
            let remark_value = trim_xml_ws(remark_node.value());
            if !icontains(remark_value, S_ENERGY_CAL_NOT_AVAILABLE_REMARK)
                && !icontains(remark_value, S_FRF_TO_POLY_REMARK)
            {
                remarks.push(format!("Calibration for {id} remark: {remark_value}"));
            }
        }

        if let Some(dn) = date_node {
            let dv = trim_xml_ws(dn.value());
            if !dv.is_empty() {
                remarks.push(format!("{id} calibrated {dv}"));
            }
        }

        if let Some(cvn) = coef_val_node
            && !trim_xml_ws(cvn.value()).is_empty()
        {
            info.equation_type = EnergyCalType::Polynomial;
            let data = trim_xml_ws(cvn.value());
            if !split_to_floats_bytes(data.as_bytes(), &mut info.coefficients, 20) {
                return Err(SpecUtilsError::SpecFile(format!(
                    "Invalid calibration value: {data}"
                )));
            }

            let nread_coeffs = info.coefficients.len();
            while info.coefficients.last() == Some(&0.0) {
                info.coefficients.pop();
            }

            if info.coefficients.len() < 2 {
                if info.coefficients.is_empty() && nread_coeffs >= 2 {
                    info.equation_type = EnergyCalType::InvalidEquationType;
                } else {
                    parse_warnings.push(format!(
                        "An invalid EnergyCalibration CoefficientValues was encountered with value '{data}', and wont be used"
                    ));
                    continue;
                }
            }

            info.calib_id = cvn
                .first_attr("id")
                .filter(|s| !s.is_empty())
                .or(id_att)
                .unwrap_or("")
                .to_owned();

            let energy_values_node = cal_node.first_node("EnergyValues");
            let energy_deviation_node = cal_node.first_node("EnergyDeviationValues");
            if let (Some(evn), Some(edn)) = (energy_values_node, energy_deviation_node) {
                let ev_str = trim_xml_ws(evn.value());
                let ed_str = trim_xml_ws(edn.value());
                if !ev_str.is_empty() && !ed_str.is_empty() {
                    let mut energies = Vec::new();
                    let mut deviations = Vec::new();
                    let ok = split_to_floats_bytes(
                        ev_str.as_bytes(),
                        &mut energies,
                        SM_MAX_CHANNELS + 1,
                    ) && split_to_floats_bytes(
                        ed_str.as_bytes(),
                        &mut deviations,
                        SM_MAX_CHANNELS + 1,
                    ) && energies.len() == deviations.len();
                    if ok {
                        let mut devpairs: Vec<(f32, f32)> =
                            energies.into_iter().zip(deviations).collect();
                        devpairs.sort_by(|a, b| a.0.total_cmp(&b.0));
                        info.deviation_pairs = devpairs;
                    } else {
                        parse_warnings.push(
                            "Deviation pairs from file appear to be invalid, not using".to_owned(),
                        );
                    }
                }
            }
        } else if let Some(ebn) = energy_boundary_node {
            info.equation_type = EnergyCalType::LowerChannelEdge;
            let data = trim_xml_ws(ebn.value());
            if !split_to_floats_bytes(data.as_bytes(), &mut info.coefficients, SM_MAX_CHANNELS + 1)
            {
                return Err(SpecUtilsError::SpecFile(
                    "Failed to parse lower channel energies".to_owned(),
                ));
            }
        } else {
            let msg = "Warning, found an invalid EnergyCalibration node";
            if !parse_warnings.iter().any(|w| w == msg) {
                parse_warnings.push(msg.to_owned());
            }
            continue;
        }

        if let Some(oldcal) = calibrations.get(&id) {
            if !oldcal.approx_eq(&info) {
                let msg = format!(
                    "Energy calibration with ID='{id}' was re-defined with different definition, which a file shouldnt do."
                );
                if !parse_warnings.iter().any(|w| w == &msg) {
                    parse_warnings.push(msg);
                }
            }
        } else {
            calibrations.insert(id, info);
        }
    }

    Ok(())
}

impl SpecFile {
    /// Populates instrument metadata from an N42-2012 `<RadInstrumentInformation>` node.
    // Ported from: src/SpecFile_n42.cpp:SpecFile::set_2012_N42_instrument_info
    pub(crate) fn set_2012_n42_instrument_info<'a, N: XmlElem<'a>>(
        &mut self,
        info_node: Option<N>,
    ) {
        let Some(info_node) = info_node else {
            return;
        };

        if let Some(remark_node) = info_node.first_node("Remark") {
            self.remarks
                .push(trim_xml_ws(remark_node.value()).to_owned());
        }

        if let Some(mfr_node) = info_node.first_node("RadInstrumentManufacturerName") {
            let v = trim_xml_ws(mfr_node.value());
            if v != "unknown" {
                self.manufacturer = v.to_owned();
            }
        }

        if let Some(id_node) = info_node.first_inode("RadInstrumentIdentifier") {
            let v = trim_xml_ws(id_node.value());
            if !v.is_empty() {
                self.instrument_id = v.to_owned();
            }
        }

        let model_node = info_node
            .first_node("RadInstrumentModelName")
            .or_else(|| info_node.first_node("RadInstrumentModel"));
        if let Some(mn) = model_node {
            let v = trim_xml_ws(mn.value());
            if v != "unknown" {
                self.instrument_model = v.to_owned();
            }
        }

        if let Some(desc_node) = info_node.first_node("RadInstrumentDescription") {
            let val = trim_xml_ws(desc_node.value());
            if !val.is_empty() {
                let mut lanepos = val.find("Lane ");
                if let Some(lp) = lanepos {
                    if let Some(ln) = parse_int(&val[lp + 5..]) {
                        self.lane_number = ln;
                    } else {
                        lanepos = None;
                    }
                }

                let mut locationpos = val.find("Location ");
                if let Some(locp) = locationpos {
                    self.measurement_location_name = val[locp + 9..].to_owned();
                } else if lanepos.is_none()
                    && let Some(atp) = val.find(" at ")
                {
                    locationpos = Some(atp);
                    self.measurement_location_name = val[atp + 4..].to_owned();
                }

                if let Some(insp_in_loc) = self.measurement_location_name.find("Inspection:") {
                    self.measurement_location_name.truncate(insp_in_loc);
                }

                if let Some(insp_pos) = val.find("Inspection: ") {
                    self.inspection = val[insp_pos + 12..].to_owned();
                }
                if let Some(loc_in_insp) = self.inspection.find("Location ") {
                    self.inspection.truncate(loc_in_insp);
                }

                trim(&mut self.inspection);
                trim(&mut self.measurement_location_name);

                if lanepos.is_none() && locationpos.is_none() && val.len() < 8 {
                    self.remarks.push(format!("Instrument Description: {val}"));
                }
            }
        }

        if let Some(ext_node) = info_node.first_node("RadInstrumentInformationExtension") {
            if let Some(insp_node) = ext_node.first_node("InterSpec:Inspection") {
                self.inspection = trim_xml_ws(insp_node.value()).to_owned();
            }
            if let Some(dt_node) = ext_node.first_node("InterSpec:DetectorType") {
                let type_str = trim_xml_ws(dt_node.value());
                for dt in ALL_KNOWN_DETECTOR_TYPES {
                    if detector_type_to_string(dt) == type_str {
                        self.detector_type = dt;
                        break;
                    }
                }
            }
        }

        if let Some(cc_node) = info_node.first_node("RadInstrumentClassCode") {
            let v = trim_xml_ws(cc_node.value());
            self.instrument_type = if iequals_ascii(v, "Other") {
                String::new()
            } else {
                v.to_owned()
            };
        } else {
            self.instrument_type.clear();
        }

        for version_node in info_node.children_named("RadInstrumentVersion") {
            let name = version_node.first_node("RadInstrumentComponentName");
            let version = version_node.first_node("RadInstrumentComponentVersion");
            let node_val = trim_xml_ws(version_node.value());

            if !node_val.is_empty() && node_val != "unknown" {
                self.component_versions
                    .push(("unknown".to_owned(), node_val.to_owned()));
            } else if let (Some(n), Some(v)) = (name, version) {
                let mut namestr = trim_xml_ws(n.value()).to_owned();
                if istarts_with(&namestr, "Original Software") {
                    namestr = namestr[9..].to_owned();
                }
                self.component_versions
                    .push((namestr, trim_xml_ws(v.value()).to_owned()));
            }
        }

        for charac_node in info_node.children_named("RadInstrumentCharacteristics") {
            if let Some(remark_node) = charac_node.first_node("Remark") {
                let mut remark = remark_node.value().to_owned();
                trim(&mut remark);
                if !remark.is_empty() {
                    self.remarks.push(remark);
                }
            }

            for char_node in charac_node.children_named("Characteristic") {
                let comment = concat_2012_n42_characteristic_node(char_node);
                if !comment.is_empty() {
                    self.remarks.push(comment);
                }
            }

            for group_node in charac_node.children_named("CharacteristicGroup") {
                let remark_node = group_node.first_node("Remark");
                let name_node = group_node.first_node("CharacteristicGroupName");
                let name_val = name_node.map(|n| trim_xml_ws(n.value())).unwrap_or("");
                let rem_val = remark_node.map(|n| trim_xml_ws(n.value())).unwrap_or("");

                let mut precursor = String::new();
                if !name_val.is_empty() || !rem_val.is_empty() {
                    precursor.push('[');
                    if !name_val.is_empty() {
                        precursor.push_str(name_val);
                    }
                    if remark_node.is_some() {
                        if precursor.len() > 1 {
                            precursor.push(' ');
                        }
                        precursor.push_str("(remark: ");
                        precursor.push_str(rem_val);
                        precursor.push(')');
                    }
                    precursor.push_str("] ");
                }

                for char_node in group_node.children_named("Characteristic") {
                    let cname = char_node.first_node("CharacteristicName");
                    if let Some(cn) = cname
                        && iequals_ascii(trim_xml_ws(cn.value()), "Operator Name")
                    {
                        self.measurement_operator = char_node
                            .first_node("CharacteristicValue")
                            .map(|n| trim_xml_ws(n.value()).to_owned())
                            .unwrap_or_default();
                    } else {
                        let comment = concat_2012_n42_characteristic_node(char_node);
                        if !comment.is_empty() {
                            self.remarks.push(format!("{precursor}{comment}"));
                        }
                    }
                }
            }
        }
    }

    /// Loads N42-2012 data from one or more `<RadInstrumentData>` XML roots.
    // Ported from: src/SpecFile_n42.cpp:SpecFile::load_2012_N42_from_doc
    pub(crate) fn load_2012_n42_from_docs<'a, N: XmlElem<'a>>(
        &mut self,
        data_nodes: &[N],
        extra_cleanup_flags: u32,
    ) -> Result<()> {
        let Some(&first_node) = data_nodes.first() else {
            return Err(SpecUtilsError::SpecFile(
                "load_2012_N42_from_doc: Invalid document node".to_owned(),
            ));
        };

        if !first_node.name_ieq("RadInstrumentData") {
            return Err(SpecUtilsError::SpecFile(
                "load_2012_N42_from_doc: Unable to get RadInstrumentData node".to_owned(),
            ));
        }

        // Apply SpirMobile nested <RadInstrumentData> flattening hack if needed (rare path).
        if let Some(flat_first) = spir_mobile_2012_n42_hack(first_node) {
            let owned_rest: Vec<XmlNode> = data_nodes[1..]
                .iter()
                .map(|n| n.to_owned_xml_node())
                .collect();
            let mut flat_refs: Vec<&XmlNode> = Vec::with_capacity(data_nodes.len());
            flat_refs.push(&flat_first);
            for r in &owned_rest {
                flat_refs.push(r);
            }
            return self.load_2012_n42_from_docs(&flat_refs, extra_cleanup_flags);
        }

        if let Some(uuid_att) = first_node.first_attr("n42DocUUID")
            && !uuid_att.is_empty()
        {
            self.uuid = uuid_att.to_owned();
            if istarts_with(&self.uuid, "d72b7fa7-4a20-43d4-b1b2-7e3b8c6620c1")
                || istarts_with(&self.uuid, "64a170f5-4c39-4bd8")
            {
                self.uuid.clear();
            }
        }

        let effective_nodes = data_nodes;
        let primary_node = effective_nodes[0];

        if let Some(creator_node) = primary_node.first_node("RadInstrumentDataCreatorName") {
            let v = trim_xml_ws(creator_node.value());
            if !v.is_empty() {
                self.remarks.push(format!("N42 file created by: {v}"));
            }
        }

        // Look for InterSpecN42Serialization version
        let mut specutils_vrsn: i32 = -1;
        if let Some(inst_info_node) = primary_node.first_node("RadInstrumentInformation") {
            for vrsn_node in inst_info_node.children_named("RadInstrumentVersion") {
                if let (Some(name_node), Some(ver_node)) = (
                    vrsn_node.first_node("RadInstrumentComponentName"),
                    vrsn_node.first_node("RadInstrumentComponentVersion"),
                ) && trim_xml_ws(name_node.value()) == "InterSpecN42Serialization"
                {
                    let vs = trim_xml_ws(ver_node.value());
                    if let Some(v) = parse_int(vs) {
                        specutils_vrsn = v;
                        break;
                    }
                }
            }
        }

        for remark_node in primary_node.children_named("Remark") {
            let mut remark = remark_node.value().to_owned();
            trim(&mut remark);
            if starts_with(&remark, S_PARSER_WARN_PREFIX) {
                ireplace_all(&mut remark, S_PARSER_WARN_PREFIX, "");
                self.parse_warnings.push(remark);
            } else if !remark.is_empty() {
                self.remarks.push(remark);
            }
        }

        let mut calibrations: DetectorToCalibInfo = BTreeMap::new();
        let mut id_to_dettype: IdToDetectorType = BTreeMap::new();

        for &rad_data_node in effective_nodes {
            if !rad_data_node.name_eq("RadInstrumentData")
                && !rad_data_node.name_ieq("RadInstrumentData")
            {
                continue;
            }
            self.set_2012_n42_instrument_info(rad_data_node.first_node("RadInstrumentInformation"));
            get_2012_n42_energy_calibrations(
                &mut calibrations,
                rad_data_node,
                &mut self.remarks,
                &mut self.parse_warnings,
            )?;

            for info_node in rad_data_node.children_named("RadDetectorInformation") {
                let id_att = info_node.first_iattr("id");
                let name_node = info_node.first_node("RadDetectorName");
                let category_node = info_node.first_node("RadDetectorCategoryCode");
                let kind_node = info_node.first_node("RadDetectorKindCode");
                let descrip_node = info_node.first_node("RadDetectorDescription");
                let length_node = info_node.first_node("RadDetectorLengthValue");
                let width_node = info_node.first_node("RadDetectorWidthValue");
                let depth_node = info_node.first_node("RadDetectorDepthValue");
                let diameter_node = info_node.first_node("RadDetectorDiameterValue");
                let volume_node = info_node.first_node("RadDetectorVolumeValue");
                let characteristics_node = info_node.first_node("RadDetectorCharacteristics");

                let mut name = id_att.unwrap_or("").to_owned();
                if name == S_UNNAMED_DET_PLACEHOLDER {
                    name.clear();
                } else {
                    if name.is_empty()
                        && let Some(nn) = name_node
                    {
                        name = trim_xml_ws(nn.value()).to_owned();
                    }
                    if name.is_empty()
                        && let Some(ra) = info_node.first_iattr("Reference")
                    {
                        name = ra.to_owned();
                    }
                }

                let mut det_type = DetectionType::Gamma;
                if let Some(cn) = category_node {
                    let cv = trim_xml_ws(cn.value());
                    if !cv.is_empty() {
                        if iequals_ascii(cv, "Gamma") {
                            det_type = DetectionType::Gamma;
                        } else if iequals_ascii(cv, "Neutron") {
                            det_type = DetectionType::Neutron;
                        } else {
                            det_type = DetectionType::Other;
                        }

                        if det_type == DetectionType::Gamma && iends_with(&name, "Ntr") {
                            det_type = DetectionType::Neutron;
                        }

                        let desc = descrip_node.map(|n| trim_xml_ws(n.value())).unwrap_or("");
                        if icontains(desc, "Gamma") && icontains(desc, "Neutron") {
                            det_type = DetectionType::GammaAndNeutron;
                        }

                        if det_type == DetectionType::Other {
                            let idval = id_att.unwrap_or("");
                            if icontains(idval, "gamma") {
                                det_type = DetectionType::Gamma;
                            } else if icontains(idval, "neut") || icontains(idval, "DetN") {
                                det_type = DetectionType::Neutron;
                            }
                        }
                    }
                }

                let mut descrip = descrip_node
                    .map(|n| trim_xml_ws(n.value()).to_owned())
                    .unwrap_or_default();
                ireplace_all(&mut descrip, ", Gamma and Neutron", "");
                ireplace_all(&mut descrip, "Gamma and Neutron", "");

                if let Some(kn) = kind_node
                    && !trim_xml_ws(kn.value()).is_empty()
                    && (length_node.is_some()
                        || width_node.is_some()
                        || diameter_node.is_some()
                        || depth_node.is_some()
                        || volume_node.is_some())
                {
                    let kind = trim_xml_ws(kn.value());
                    if !iequals_ascii(kind, "Other") && !istarts_with(kind, "Unk") {
                        if !descrip.is_empty() {
                            descrip.push_str(", ");
                        }
                        descrip.push_str("Kind: ");
                        descrip.push_str(kind);
                    }
                }

                let append_dim = |desc: &mut String, node: Option<N>, label: &str, unit: &str| {
                    if let Some(n) = node {
                        let v = trim_xml_ws(n.value());
                        if !v.is_empty() {
                            if !desc.is_empty() {
                                desc.push_str(", ");
                            }
                            desc.push_str(label);
                            desc.push_str(v);
                            desc.push_str(unit);
                        }
                    }
                };
                append_dim(&mut descrip, length_node, "Length: ", " cm");
                append_dim(&mut descrip, width_node, "Width: ", " cm");
                append_dim(&mut descrip, depth_node, "Depth: ", " cm");
                append_dim(&mut descrip, diameter_node, "Diameter: ", " cm");
                append_dim(&mut descrip, volume_node, "Volume: ", " cc");

                if let Some(chars) = characteristics_node {
                    for character in chars.children_named("Characteristic") {
                        let charac_str = concat_2012_n42_characteristic_node(character);
                        if !charac_str.is_empty() {
                            if !descrip.is_empty() {
                                descrip.push_str(", ");
                            }
                            descrip.push('{');
                            descrip.push_str(&charac_str);
                            descrip.push('}');
                        }
                        let cname = character
                            .first_node("CharacteristicName")
                            .map(|n| trim_xml_ws(n.value()))
                            .unwrap_or("");
                        let cval = character
                            .first_node("CharacteristicValue")
                            .map(|n| trim_xml_ws(n.value()))
                            .unwrap_or("");
                        if !cval.is_empty() {
                            match cname {
                                "Sensor Make" => self.manufacturer = cval.to_owned(),
                                "Sensor Model" => self.instrument_model = cval.to_owned(),
                                "Sensor Serial" => self.instrument_id = cval.to_owned(),
                                _ => {}
                            }
                        }
                    }
                }

                if matches!(
                    det_type,
                    DetectionType::Gamma | DetectionType::Neutron | DetectionType::GammaAndNeutron
                ) {
                    id_to_dettype.insert(name, (det_type, descrip));
                }
            }

            for analysis_node in rad_data_node.children_named("AnalysisResults") {
                let mut analysis_info = DetectorAnalysis::new();
                set_analysis_info_from_n42_with_parent(
                    analysis_node,
                    Some(rad_data_node),
                    &mut analysis_info,
                );

                if let Some(prev) = &self.detectors_analysis {
                    let append_ana_str = |prev_s: &str, cur_s: &mut String| {
                        if prev_s == cur_s.as_str() || prev_s.is_empty() || cur_s.is_empty() {
                            return;
                        }
                        *cur_s = format!("{prev_s}\n{cur_s}");
                    };

                    append_ana_str(&prev.algorithm_name, &mut analysis_info.algorithm_name);
                    append_ana_str(
                        &prev.algorithm_creator,
                        &mut analysis_info.algorithm_creator,
                    );
                    append_ana_str(
                        &prev.algorithm_description,
                        &mut analysis_info.algorithm_description,
                    );
                    append_ana_str(
                        &prev.algorithm_result_description,
                        &mut analysis_info.algorithm_result_description,
                    );

                    let mut merged_remarks = prev.remarks.clone();
                    merged_remarks.extend(analysis_info.remarks);
                    analysis_info.remarks = merged_remarks;

                    let mut merged_ver = prev.algorithm_component_versions.clone();
                    merged_ver.extend(analysis_info.algorithm_component_versions);
                    analysis_info.algorithm_component_versions = merged_ver;

                    if analysis_info.analysis_start_time == TimePoint::ZERO {
                        analysis_info.analysis_start_time = prev.analysis_start_time;
                    } else {
                        analysis_info.analysis_start_time = analysis_info
                            .analysis_start_time
                            .min(prev.analysis_start_time);
                    }
                    analysis_info.analysis_computation_duration +=
                        prev.analysis_computation_duration;

                    let mut merged_results = prev.results.clone();
                    merged_results.extend(analysis_info.results);
                    analysis_info.results = merged_results;
                }

                self.detectors_analysis = Some(Arc::new(analysis_info));
            }

            for multimedia_node in rad_data_node.children_named("MultimediaData") {
                let mut data = MultimediaData::default();
                if set_multimedia_data_from_xml(&mut data, multimedia_node) {
                    self.multimedia_data.push(Arc::new(data));
                }
            }
        }

        let is_symetrica = istarts_with(&self.manufacturer, "symetrica");
        let mut symetrica_special_indices: Vec<(usize, String, String)> = Vec::new();
        let mut rad_meas_jobs: Vec<(usize, N)> = Vec::new();
        let mut derived_jobs: Vec<(usize, N)> = Vec::new();

        let mut rad_meas_index = 1usize;

        for &rad_data_node in effective_nodes {
            if !rad_data_node.name_eq("RadInstrumentData")
                && !rad_data_node.name_ieq("RadInstrumentData")
            {
                continue;
            }

            for meas_node in rad_data_node.children_named("RadMeasurement") {
                let group_idx = rad_meas_jobs.len();
                rad_meas_jobs.push((rad_meas_index, meas_node));

                if is_symetrica {
                    let id_val_str = meas_node.first_attr("id").unwrap_or("");
                    if istarts_with(id_val_str, "ForegroundMeasureSum")
                        || istarts_with(id_val_str, "BackgroundMeasure")
                        || istarts_with(id_val_str, "StabMeasurement")
                        || istarts_with(id_val_str, "CalMeasurementGamma")
                    {
                        let spec_id = meas_node
                            .first_node("Spectrum")
                            .map(|n| trim_xml_ws(n.value()).to_owned())
                            .unwrap_or_default();
                        symetrica_special_indices.push((group_idx, id_val_str.to_owned(), spec_id));
                    }
                }

                rad_meas_index += 1;
            }

            for meas_node in rad_data_node.children_named("DerivedData") {
                derived_jobs.push((rad_meas_index, meas_node));
                rad_meas_index += 1;
            }
        }

        let calibrations_lock = RwLock::new(calibrations);
        let manufacturer_ref = self.manufacturer.as_str();
        let instrument_model_ref = self.instrument_model.as_str();

        let mut measurements_each_meas: Vec<Vec<Measurement>> =
            parallel_map(&rad_meas_jobs, 8, |&(idx, meas_node)| {
                let mut these_meas = Vec::new();
                decode_2012_n42_rad_measurement_node(
                    &mut these_meas,
                    meas_node,
                    idx,
                    &id_to_dettype,
                    &calibrations_lock,
                    manufacturer_ref,
                    instrument_model_ref,
                    specutils_vrsn,
                );
                these_meas
            });

        let measurements_each_derived: Vec<Vec<Measurement>> =
            parallel_map(&derived_jobs, 8, |&(idx, meas_node)| {
                let mut these_meas = Vec::new();
                decode_2012_n42_rad_measurement_node(
                    &mut these_meas,
                    meas_node,
                    idx,
                    &id_to_dettype,
                    &calibrations_lock,
                    manufacturer_ref,
                    instrument_model_ref,
                    specutils_vrsn,
                );
                these_meas
            });

        // Symetrica special measurement handling
        if !symetrica_special_indices.is_empty() {
            let mut single_gamma_neutron_back = true;
            let mut gamma_only_back: Option<(usize, usize)> = None;
            let mut neut_only_back: Option<(usize, usize)> = None;

            for (group_idx, dd_id, spec_id) in &symetrica_special_indices {
                if !single_gamma_neutron_back {
                    break;
                }
                for (m_idx, m) in measurements_each_meas[*group_idx].iter_mut().enumerate() {
                    set_deriv_data(m, dd_id, spec_id);
                    if m.source_type == SourceType::Background {
                        if m.num_gamma_channels() > 6 && !m.contained_neutron {
                            single_gamma_neutron_back =
                                single_gamma_neutron_back && gamma_only_back.is_none();
                            gamma_only_back = Some((*group_idx, m_idx));
                        } else if m.num_gamma_channels() == 0 && m.contained_neutron {
                            single_gamma_neutron_back =
                                single_gamma_neutron_back && neut_only_back.is_none();
                            neut_only_back = Some((*group_idx, m_idx));
                        }
                        if !single_gamma_neutron_back {
                            break;
                        }
                    }
                }
            }

            if single_gamma_neutron_back
                && let (Some((g_grp, g_idx)), Some((n_grp, n_idx))) =
                    (gamma_only_back, neut_only_back)
                && (g_grp != n_grp || g_idx != n_idx)
            {
                let gamma_rt = measurements_each_meas[g_grp][g_idx].real_time;
                let gamma_start = measurements_each_meas[g_grp][g_idx].start_time;
                let neut_rt = measurements_each_meas[n_grp][n_idx].real_time;
                let neut_start = measurements_each_meas[n_grp][n_idx].start_time;

                let same_start = (neut_start == gamma_start)
                    || (!is_special(neut_start)
                        && !is_special(gamma_start)
                        && abs_time_diff_us(neut_start, gamma_start) < 15_000_000);

                if same_start
                    && (f64::from(neut_rt) - f64::from(gamma_rt)).abs() < 0.01 * f64::from(gamma_rt)
                {
                    let neut = measurements_each_meas[n_grp].remove(n_idx);
                    let adj_g_idx = if n_grp == g_grp && n_idx < g_idx {
                        g_idx - 1
                    } else {
                        g_idx
                    };
                    let gamma = &mut measurements_each_meas[g_grp][adj_g_idx];
                    gamma.contained_neutron = true;
                    gamma.remarks.push(
                        "Neutron and gamma backgrounds have been combined into a single record."
                            .to_owned(),
                    );
                    gamma
                        .remarks
                        .push(format!("Neutron Real Time: PT{:.6}S", neut.real_time));
                    gamma
                        .remarks
                        .push(format!("Neutron Live Time: PT{:.6}S", neut.live_time));
                    gamma.neutron_counts = neut.neutron_counts;
                    gamma.neutron_counts_sum = neut.neutron_counts_sum;
                    gamma.neutron_live_time = neut.neutron_live_time;
                    if gamma.dose_rate >= 0.0 && neut.dose_rate >= 0.0 {
                        gamma.dose_rate += neut.dose_rate;
                    }
                    if gamma.exposure_rate >= 0.0 && neut.exposure_rate >= 0.0 {
                        gamma.exposure_rate += neut.exposure_rate;
                    }
                }
            }
        }

        for group in measurements_each_meas {
            for m in group {
                self.measurements.push(Arc::new(m));
            }
        }
        for group in measurements_each_derived {
            for m in group {
                self.measurements.push(Arc::new(m));
            }
        }

        // identiFINDER 2010 preliminary workaround
        if self.measurements.len() == 2
            && let Some(inst_info_node) = primary_node.first_node("RadInstrumentInformation")
            && inst_info_node.first_node("RadInstrumentModel").is_some()
        {
            let has_spectra = self.measurements[0].detector_name == "spectra"
                || self.measurements[1].detector_name == "spectra";
            let has_intrinsic = self.measurements[0].detector_name == "intrinsicActivity"
                || self.measurements[1].detector_name == "intrinsicActivity";
            if has_spectra && has_intrinsic {
                self.detector_names.clear();
                self.neutron_detector_names.clear();
                Arc::make_mut(&mut self.measurements[0])
                    .detector_name
                    .clear();
                Arc::make_mut(&mut self.measurements[1])
                    .detector_name
                    .clear();
            }
        }

        if self.measurements.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "No valid measurements in 2012 N42 file.".to_owned(),
            ));
        }

        let mut flags = cleanup_flags::STANDARD_CLEANUP;
        if self.measurements.len() > 10 && icontains(&self.manufacturer, "BTI") {
            flags = cleanup_flags::REORDER_SAMPLES_BY_TIME;
        }
        if (extra_cleanup_flags & cleanup_flags::DONT_CHANGE_OR_REORDER_SAMPLES) != 0 {
            flags &= !cleanup_flags::REORDER_SAMPLES_BY_TIME;
        }
        flags |= extra_cleanup_flags;

        self.cleanup_after_load(flags)?;
        self.mark_summed_detectors_as_derived(flags, &BTreeMap::new())?;

        Ok(())
    }

    /// Loads N42-2012 data from a single `<RadInstrumentData>` node.
    #[allow(dead_code)]
    pub(crate) fn load_2012_n42_from_doc(&mut self, data_node: &XmlNode) -> Result<()> {
        self.load_2012_n42_from_docs(&[data_node], 0)
    }
}
