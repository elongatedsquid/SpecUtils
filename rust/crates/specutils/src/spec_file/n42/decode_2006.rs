// Ported from: src/SpecFile_n42.cpp (N42-2006 decoding)

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use crate::async_pool::parallel_map_with_init;
use crate::date_time::{
    DateParseEndianType, TimePoint, is_special, time_duration_string_to_seconds, time_from_str,
};
use crate::energy_calibration::{EnergyCalType, EnergyCalibration, SM_MAX_CHANNELS};
use crate::location::{GeographicPoint, LocationState, StateType};
use crate::parse_utils::{
    detector_name_from_remark, dose_units_usv_per_h, expand_counted_zeros_fast,
    sample_num_from_remark, speed_from_remark, valid_latitude, valid_longitude,
};
use crate::spec_file::SpecFile;
use crate::spec_file::analysis::DetectorAnalysis;
use crate::spec_file::enums::{DetectorType, OccupancyStatus, QualityStatus, SourceType};
use crate::spec_file::measurement::Measurement;
use crate::spec_file::n42::analysis::set_analysis_info_from_n42_with_parent;
use crate::spec_file::n42::helpers::{
    CalibKey, MeasurementCalibInfo, S_PARSER_WARN_PREFIX, abs_time_diff_us, children_twins_nso,
    get_n42_xmlns, parse_istream_f64, pcf_tag_val_from_remark, trim_xml_ws, xml_value_to_flt,
};
use crate::string_algo::{
    icontains, iends_with, iequals_ascii, ireplace_all, istarts_with, parse_float, parse_int,
    sequences_to_brief_string, split, split_to_floats_bytes, split_to_floats_delim,
    split_to_ints_bytes, to_lower_ascii, to_lower_ascii_copy, trim, trim_copy,
};
use crate::xml_dom::{XmlElem, XmlNode};
use crate::{Result, SpecUtilsError};

const FAILED_DECODE_TITLE: &str = "AUniqueStringToMarkThatThisDecodingFailed";

/// Determines if a 2006 N42 `<Spectrum>` node corresponds to a gamma or neutron detector.
fn is_gamma_spectrum<'a, N: XmlElem<'a>>(
    detector_attrib: Option<&str>,
    type_attrib: Option<&str>,
    det_type_node: Option<N>,
    spectrum_node: Option<N>,
    ancestors: &[N],
) -> bool {
    let mut is_gamma = false;
    let mut is_neutron = false;

    if let Some(dtn) = det_type_node {
        let det_type = trim_xml_ws(dtn.value());
        if !det_type.is_empty() {
            if icontains(det_type, "neutron") || icontains(det_type, "GMTube") {
                return false;
            }
            if icontains(det_type, "Gamma") {
                return true;
            }
        }
    }

    if let Some(det_attr) = detector_attrib {
        if icontains(det_attr, "neutron") {
            is_neutron = true;
        }
        if iends_with(det_attr, "1N")
            || iends_with(det_attr, "2N")
            || iends_with(det_attr, "3N")
            || iends_with(det_attr, "4N")
        {
            is_neutron = true;
        }
        if icontains(det_attr, "GMTube") {
            is_neutron = true;
        }
        if icontains(det_attr, "pha") || icontains(det_attr, "gamma") {
            is_gamma = true;
        }
        if iequals_ascii(det_attr, "tungsten") {
            return true;
        }

        if !is_neutron && !is_gamma {
            let bytes = det_attr.as_bytes();
            let len = bytes.len();
            let mut matches_convention = len >= 2;
            if len >= 1 {
                matches_convention |= matches!(bytes[0].to_ascii_lowercase(), b'a'..=b'd');
            }
            if len >= 2 {
                let b1 = bytes[1].to_ascii_lowercase();
                matches_convention |= b1.is_ascii_digit() || matches!(b1, b'a'..=b'd');
            }
            if len >= 3 {
                let b2 = bytes[2].to_ascii_lowercase();
                matches_convention |= b2.is_ascii_digit() || b2 == b'n';
            }
            if matches_convention {
                matches_convention = !icontains(det_attr, "Unknown");
            }
            if matches_convention && let Some(&last) = bytes.last() {
                let last_l = last.to_ascii_lowercase();
                is_neutron = last_l == b'n';
                is_gamma = last_l.is_ascii_digit();
            }
        }
    }

    if let Some(ta) = type_attrib
        && (icontains(ta, "pha") || icontains(ta, "Gamma"))
    {
        is_gamma = true;
    }

    if is_neutron == is_gamma {
        let mut check_nodes: Vec<N> = Vec::with_capacity(1 + ancestors.len());
        if let Some(sn) = spectrum_node {
            check_nodes.push(sn);
        }
        check_nodes.extend_from_slice(ancestors);
        for node in check_nodes {
            if let Some(textstr) = node.first_attr("DetectorType")
                && !textstr.is_empty()
            {
                is_gamma = icontains(textstr, "gamma")
                    || icontains(textstr, "LaBr")
                    || icontains(textstr, "NaI");
                is_neutron = icontains(textstr, "neutron");
                break;
            }
        }
    }

    if is_neutron == is_gamma
        && !is_gamma
        && let Some(sn) = spectrum_node
    {
        let node = sn.first_inode("ChannelData");
        is_gamma = node.is_some_and(|n| n.value().len() > 11);
    }

    !(is_neutron && !is_gamma)
}

fn parse_occupancy_status<'a, N: XmlElem<'a>>(occupied_node: Option<N>) -> OccupancyStatus {
    let Some(node) = occupied_node else {
        return OccupancyStatus::Unknown;
    };
    let val = trim_xml_ws(node.value());
    if val.is_empty() {
        return OccupancyStatus::Unknown;
    }
    if val.starts_with('0') {
        return OccupancyStatus::NotOccupied;
    }
    if val.starts_with('1') {
        return OccupancyStatus::Occupied;
    }
    if iequals_ascii(val, "true") {
        return OccupancyStatus::Occupied;
    }
    if iequals_ascii(val, "false") {
        return OccupancyStatus::NotOccupied;
    }
    OccupancyStatus::Unknown
}

fn find_detector_attribute<'a, N: XmlElem<'a>>(spectrum: N, ancestors: &[N]) -> Option<&'a str> {
    if let Some(attr) = spectrum.first_attr("Detector") {
        return Some(attr);
    }
    for &node in ancestors {
        if node.value_ieq("DetectorData") {
            break;
        }
        if let Some(attr) = node.first_attr("Detector") {
            return Some(attr);
        }
    }
    spectrum.first_attr("Sensor")
}

fn speed_from_node<'a, N: XmlElem<'a>>(speed_node: Option<N>) -> Result<f32> {
    let Some(node) = speed_node else {
        return Err(SpecUtilsError::SpecFile(
            "speed_from_node(...): NULL <Speed> node".to_owned(),
        ));
    };
    let val_str = trim_xml_ws(node.value());
    if val_str.is_empty() {
        return Err(SpecUtilsError::SpecFile(
            "speed_from_node(...): NULL <Speed> node".to_owned(),
        ));
    }
    let speed = parse_float(val_str).ok_or_else(|| {
        SpecUtilsError::SpecFile(format!("Unable to convert '{val_str}' to a float"))
    })?;
    if speed < 1.0e-8 {
        return Ok(0.0);
    }
    let Some(unit_attr) = node.first_attr("Units").filter(|s| !s.is_empty()) else {
        return Ok(speed);
    };
    let mut units = unit_attr.to_owned();
    trim(&mut units);
    to_lower_ascii(&mut units);
    if units == "mph" {
        Ok(0.44704 * speed)
    } else if units == "m/s" {
        Ok(speed)
    } else {
        Err(SpecUtilsError::SpecFile(format!(
            "Unknown speed units: '{units}' - please fix"
        )))
    }
}

/// Per-worker reusable scratch buffers & lock-free inline calibration cache.
type InlineCalKey<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str, &'a str, usize);

#[derive(Default)]
struct WorkerScratch<'a> {
    raw_floats: Vec<f32>,
    /// Keyed by `(coeff_val, subeqn, model, form, units, det_name, nchannels)`.
    inline_cals: Vec<(InlineCalKey<'a>, Arc<EnergyCalibration>)>,
}

struct SpectrumCalResult {
    det_name: String,
    nchannels: usize,
    energy_cal: Option<Arc<EnergyCalibration>>,
    error_message: String,
}

pub(crate) struct N42CalibrationCache2006 {
    cal_map: RwLock<BTreeMap<CalibKey, BTreeMap<usize, Arc<EnergyCalibration>>>>,
    id_fast_cache: RwLock<BTreeMap<(String, String, usize), Arc<EnergyCalibration>>>,
    det_to_devpair: BTreeMap<String, Vec<(f32, f32)>>,
    id_cal_raw: BTreeMap<String, (EnergyCalType, Vec<f32>)>,
    detname_to_cal: BTreeMap<String, BTreeMap<usize, Arc<EnergyCalibration>>>,
}

impl N42CalibrationCache2006 {
    pub fn new<'a, N: XmlElem<'a>>(doc_node: N, doc_parent: Option<N>) -> Self {
        let mut cache = Self {
            cal_map: RwLock::new(BTreeMap::new()),
            id_fast_cache: RwLock::new(BTreeMap::new()),
            det_to_devpair: BTreeMap::new(),
            id_cal_raw: BTreeMap::new(),
            detname_to_cal: BTreeMap::new(),
        };
        cache.parse_dev_pairs_from_xml(doc_node, doc_parent);
        cache.parse_cals_by_id_from_xml(doc_node, doc_parent);
        cache
    }

    fn find_n42_instrument_data_node<'a, N: XmlElem<'a>>(
        doc_node: N,
        doc_parent: Option<N>,
    ) -> Option<N> {
        let target_name = "N42InstrumentData";
        let xmlns = get_n42_xmlns(Some(doc_node), doc_parent, Some(doc_node));

        if icontains(doc_node.name(), target_name) {
            return Some(doc_node);
        }
        if let Some(n) = doc_node.first_node_nso(target_name, &xmlns, false) {
            return Some(n);
        }
        if let Some(eventnode) = doc_node.first_node_nso("Event", &xmlns, false)
            && let Some(n) = eventnode.first_node_nso(target_name, &xmlns, false)
        {
            return Some(n);
        }
        if let Some(parent) = doc_parent {
            if icontains(parent.name(), target_name) {
                return Some(parent);
            }
            for child in parent.children() {
                if icontains(child.name(), target_name) {
                    return Some(child);
                }
                if let Some(n) = child.first_node_nso(target_name, &xmlns, false) {
                    return Some(n);
                }
            }
        }
        for child in doc_node.children() {
            if let Some(n) = child.first_node_nso(target_name, &xmlns, false) {
                return Some(n);
            }
        }
        None
    }

    fn parse_dev_pairs_from_xml<'a, N: XmlElem<'a>>(&mut self, doc_node: N, doc_parent: Option<N>) {
        let Some(n42_data) = Self::find_n42_instrument_data_node(doc_node, doc_parent) else {
            return;
        };
        let xmlns = get_n42_xmlns(Some(n42_data), doc_parent, Some(doc_node));
        let mut parse_pairs = |info_node: Option<N>| -> bool {
            let Some(info_node) = info_node else {
                return false;
            };
            let mut local_found = false;
            for nl_corr_node in children_twins_nso(info_node, "NonlinearityCorrection", &xmlns) {
                let Some(det_name) = nl_corr_node.first_attr("Detector") else {
                    continue;
                };
                let mut dev_pairs: Vec<(f32, f32)> = Vec::new();
                for dev_node in children_twins_nso(nl_corr_node, "Deviation", &xmlns) {
                    let s = trim_xml_ws(dev_node.value());
                    if !s.is_empty() {
                        let mut pair = Vec::new();
                        let ok = split_to_floats_bytes(s.as_bytes(), &mut pair, 4);
                        if ok && pair.len() == 2 {
                            dev_pairs.push((pair[0], pair[1]));
                        }
                    }
                }
                local_found = !dev_pairs.is_empty();
                self.det_to_devpair.insert(det_name.to_owned(), dev_pairs);
            }
            local_found
        };

        let inst_info = n42_data.first_node_nso("InstrumentInformation", &xmlns, true);
        if parse_pairs(inst_info) {
            return;
        }

        for measurement in children_twins_nso(n42_data, "Measurement", &xmlns) {
            let ii = measurement.first_node_nso("InstrumentInformation", &xmlns, true);
            if parse_pairs(ii) {
                break;
            }
        }
    }

    fn parse_cals_by_id_from_xml<'a, N: XmlElem<'a>>(
        &mut self,
        doc_node: N,
        doc_parent: Option<N>,
    ) {
        let xmlns = get_n42_xmlns(Some(doc_node), doc_parent, Some(doc_node));
        let mut cal_nodes: Vec<(N, Option<N>)> = Vec::new();

        let n42_data = Self::find_n42_instrument_data_node(doc_node, doc_parent);

        fn collect<'a, N: XmlElem<'a>>(parent: N, xmlns: &str, out: &mut Vec<(N, Option<N>)>) {
            for node in children_twins_nso(parent, "Calibration", xmlns) {
                out.push((node, Some(parent)));
            }
        }

        if let Some(n42) = n42_data {
            collect(n42, &xmlns, &mut cal_nodes);
        }
        if let Some(par) = doc_parent {
            collect(par, &xmlns, &mut cal_nodes);
        }
        if n42_data.is_none_or(|n| n.node_id() != doc_node.node_id()) {
            collect(doc_node, &xmlns, &mut cal_nodes);
            for ii in children_twins_nso(doc_node, "InstrumentInformation", &xmlns) {
                collect(ii, &xmlns, &mut cal_nodes);
            }
        }
        if let Some(n42) = n42_data {
            for ii in children_twins_nso(n42, "InstrumentInformation", &xmlns) {
                collect(ii, &xmlns, &mut cal_nodes);
            }
            for meas in children_twins_nso(n42, "Measurement", &xmlns) {
                collect(meas, &xmlns, &mut cal_nodes);
                for ii in children_twins_nso(meas, "InstrumentInformation", &xmlns) {
                    collect(ii, &xmlns, &mut cal_nodes);
                }
            }
        }

        for (cal_node, cal_parent) in cal_nodes {
            let spec_id = cal_node.first_iattr("ID").unwrap_or("").to_owned();
            if let Some(type_att) = cal_node.first_attr("Type")
                && !iequals_ascii(type_att, "Energy")
            {
                continue;
            }
            if let Some((cal_type, coefs)) =
                Self::parse_calibration_node(cal_node, cal_parent, Some(doc_node), 0)
            {
                self.id_cal_raw.insert(spec_id, (cal_type, coefs));
            }
        }
    }

    pub fn parse_calibration_node<'a, N: XmlElem<'a>>(
        calibration_node: N,
        cal_parent: Option<N>,
        doc_root: Option<N>,
        coefficients_index: usize,
    ) -> Option<(EnergyCalType, Vec<f32>)> {
        let xmlns = get_n42_xmlns(Some(calibration_node), cal_parent, doc_root);

        if let Some(type_att) = calibration_node.first_attr("Type")
            && !type_att.is_empty()
            && iequals_ascii(type_att, "FWHM")
        {
            return None;
        }

        let mut units = 1.0_f32;
        if let Some(unitstr) = calibration_node.first_attr("EnergyUnits") {
            if unitstr == "eV" {
                units = 0.001;
            } else if unitstr == "MeV" {
                units = 1000.0;
            }
        }

        if let Some(equation_node) = calibration_node.first_node_nso("Equation", &xmlns, true) {
            let coeff_node = children_twins_nso(equation_node, "Coefficients", &xmlns)
                .nth(coefficients_index)?;

            let mut coefs = Vec::new();
            let coeff_val = trim_xml_ws(coeff_node.value());
            if !coeff_val.is_empty() {
                split_to_floats_bytes(coeff_val.as_bytes(), &mut coefs, SM_MAX_CHANNELS + 1);
            } else if let Some(subeqn) = coeff_node.first_attr("Subequation")
                && !subeqn.is_empty()
            {
                split_to_floats_bytes(subeqn.as_bytes(), &mut coefs, SM_MAX_CHANNELS + 1);
            }

            while coefs.last() == Some(&0.0) {
                coefs.pop();
            }

            if units != 1.0 {
                for f in &mut coefs {
                    *f *= units;
                }
            }

            let modelstr = equation_node.first_attr("Model").unwrap_or("");
            let mut cal_type = if iequals_ascii(modelstr, "Polynomial") {
                EnergyCalType::Polynomial
            } else if iequals_ascii(modelstr, "FullRangeFraction") {
                EnergyCalType::FullRangeFraction
            } else if iequals_ascii(modelstr, "LowerChannelEdge")
                || iequals_ascii(modelstr, "LowerBinEdge")
            {
                EnergyCalType::LowerChannelEdge
            } else if modelstr == "Other" {
                let formstr = equation_node.first_attr("Form").unwrap_or("");
                if icontains(formstr, "Lower edge") {
                    EnergyCalType::LowerChannelEdge
                } else {
                    EnergyCalType::InvalidEquationType
                }
            } else {
                EnergyCalType::InvalidEquationType
            };

            if cal_type == EnergyCalType::InvalidEquationType
                && coefs.len() <= 5
                && coefs.len() > 1
                && coefs[0].abs() < 300.0
            {
                if f64::from(coefs[1]) < 100.0 {
                    cal_type = EnergyCalType::Polynomial;
                } else if f64::from(coefs[1]) > 1000.0 {
                    cal_type = EnergyCalType::FullRangeFraction;
                }
            }

            if cal_type == EnergyCalType::InvalidEquationType {
                coefs.clear();
            }
            if coefs.len() < 2 {
                cal_type = EnergyCalType::InvalidEquationType;
            }
            if cal_type != EnergyCalType::InvalidEquationType {
                return Some((cal_type, coefs));
            }
        }

        let array_node = calibration_node.first_node_nso("ArrayXY", &xmlns, true)?;
        let mut points: Vec<(f32, f32)> = Vec::new();
        for point_node in children_twins_nso(array_node, "PointXY", &xmlns) {
            let x_node = point_node.first_node_nso("X", &xmlns, true);
            let y_node = point_node.first_node_nso("Y", &xmlns, true);
            let mut xval = 0.0_f32;
            let mut yval = 0.0_f32;
            if xml_value_to_flt(x_node, &mut xval) && xml_value_to_flt(y_node, &mut yval) {
                points.push((xval, yval));
            }
        }

        let npoints = points.len();
        if npoints == 1 && (points[0].1 * units) > 0.0 && (points[0].1 * units) < 100.0 {
            return Some((EnergyCalType::Polynomial, vec![0.0, points[0].1 * units]));
        } else if npoints == 1 && (points[0].1 * units) > 100.0 {
            return Some((
                EnergyCalType::FullRangeFraction,
                vec![0.0, points[0].1 * units],
            ));
        } else if npoints > 6 {
            let mut increasing_bin = points[0].0.abs() < f32::EPSILON
                || (f64::from(points[1].0) - 1.0).abs() < f64::from(f32::EPSILON);
            for i in 1..npoints {
                if !increasing_bin {
                    break;
                }
                increasing_bin = (points[i].0 - points[i - 1].0 - 1.0).abs() < f32::EPSILON
                    && points[i].1 >= points[i - 1].1;
            }
            if increasing_bin {
                let coefs = points.into_iter().map(|(_, y)| y * units).collect();
                return Some((EnergyCalType::LowerChannelEdge, coefs));
            }
        }

        None
    }

    fn make_energy_cal(
        info: &MeasurementCalibInfo,
        nchannels: usize,
        error_message: &mut String,
    ) -> Option<Arc<EnergyCalibration>> {
        let mut cal = EnergyCalibration::new();
        let res = match info.equation_type {
            EnergyCalType::Polynomial => {
                cal.set_polynomial(nchannels, &info.coefficients, &info.deviation_pairs)
            }
            EnergyCalType::FullRangeFraction => {
                cal.set_full_range_fraction(nchannels, &info.coefficients, &info.deviation_pairs)
            }
            EnergyCalType::LowerChannelEdge => {
                cal.set_lower_channel_energy(nchannels, info.coefficients.clone())
            }
            EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                cal.set_default_polynomial(nchannels, &info.coefficients, &info.deviation_pairs)
            }
            EnergyCalType::InvalidEquationType => return None,
        };
        match res {
            Ok(()) => Some(Arc::new(cal)),
            Err(e) => {
                *error_message = e.to_string();
                None
            }
        }
    }

    fn get_or_insert_cal_map(
        &self,
        calinfo: &MeasurementCalibInfo,
        nchannels: usize,
        error_message: &mut String,
    ) -> Option<Arc<EnergyCalibration>> {
        let key = CalibKey(calinfo.clone());
        if let Ok(guard) = self.cal_map.read()
            && let Some(cached) = guard.get(&key).and_then(|m| m.get(&nchannels))
        {
            error_message.clear();
            return Some(Arc::clone(cached));
        }
        let energy_cal = Self::make_energy_cal(calinfo, nchannels, error_message)?;
        error_message.clear();
        if let Ok(mut guard) = self.cal_map.write() {
            let entry = guard.entry(key).or_default();
            return Some(Arc::clone(
                entry.entry(nchannels).or_insert_with(|| energy_cal),
            ));
        }
        Some(energy_cal)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn get_calibration_energy_cal<'a, N: XmlElem<'a>>(
        &mut self,
        cal_node: N,
        cal_parent: Option<N>,
        doc_root: Option<N>,
        nchannels: usize,
        det_name: &str,
        coefficients_index: usize,
        remember_for_detector: bool,
        error_message: &mut String,
    ) -> Option<Arc<EnergyCalibration>> {
        let (cal_type, coeffs) =
            Self::parse_calibration_node(cal_node, cal_parent, doc_root, coefficients_index)?;

        let mut calinfo = MeasurementCalibInfo::new();
        calinfo.equation_type = cal_type;
        calinfo.coefficients = coeffs;

        if let Some(dp) = self.det_to_devpair.get(det_name).or_else(|| {
            (!det_name.is_empty())
                .then(|| self.det_to_devpair.get(""))
                .flatten()
        }) {
            calinfo.deviation_pairs = dp.clone();
        }

        let energy_cal = self.get_or_insert_cal_map(&calinfo, nchannels, error_message)?;
        if remember_for_detector {
            self.detname_to_cal
                .entry(det_name.to_owned())
                .or_default()
                .insert(nchannels, Arc::clone(&energy_cal));
        }
        Some(energy_cal)
    }

    #[allow(clippy::too_many_arguments)]
    fn get_calibration_energy_cal_shared<'a, N: XmlElem<'a>>(
        &self,
        cal_node: N,
        cal_parent: Option<N>,
        doc_root: Option<N>,
        nchannels: usize,
        det_name: &str,
        coefficients_index: usize,
        error_message: &mut String,
    ) -> Option<Arc<EnergyCalibration>> {
        let (cal_type, coeffs) =
            Self::parse_calibration_node(cal_node, cal_parent, doc_root, coefficients_index)?;

        let mut calinfo = MeasurementCalibInfo::new();
        calinfo.equation_type = cal_type;
        calinfo.coefficients = coeffs;

        if let Some(dp) = self.det_to_devpair.get(det_name).or_else(|| {
            (!det_name.is_empty())
                .then(|| self.det_to_devpair.get(""))
                .flatten()
        }) {
            calinfo.deviation_pairs = dp.clone();
        }

        self.get_or_insert_cal_map(&calinfo, nchannels, error_message)
    }

    #[allow(clippy::too_many_arguments)]
    fn get_spectrum_energy_cal_shared<'a, N: XmlElem<'a>>(
        &self,
        spectrum_node: N,
        spec_parent: Option<N>,
        ancestors: &[N],
        doc_root: Option<N>,
        nchannels: usize,
        record_fallback: bool,
        scratch: &mut WorkerScratch<'a>,
        error_message: &mut String,
    ) -> (Option<Arc<EnergyCalibration>>, Option<SpectrumCalResult>) {
        error_message.clear();
        if nchannels == 0 {
            return (None, None);
        }

        let xmlns = get_n42_xmlns(Some(spectrum_node), spec_parent, doc_root);
        let det_name = find_detector_attribute(spectrum_node, ancestors).unwrap_or("");

        let make_rec = |ec: Option<Arc<EnergyCalibration>>, err_msg: &str| {
            record_fallback.then(|| SpectrumCalResult {
                det_name: det_name.to_owned(),
                nchannels,
                energy_cal: ec,
                error_message: err_msg.to_owned(),
            })
        };

        let mut had_inline_cal = false;
        for cal_node in children_twins_nso(spectrum_node, "Calibration", &xmlns) {
            had_inline_cal = true;
            if let Some(type_att) = cal_node.first_attr("Type")
                && !type_att.is_empty()
                && iequals_ascii(type_att, "FWHM")
            {
                continue;
            }

            // Lock-free per-worker fast cache for repeated inline <Equation><Coefficients> nodes
            let inline_key = cal_node
                .first_node_nso("Equation", &xmlns, true)
                .and_then(|eq| {
                    let cn = children_twins_nso(eq, "Coefficients", &xmlns).next()?;
                    Some((
                        trim_xml_ws(cn.value()),
                        cn.first_attr("Subequation").unwrap_or(""),
                        eq.first_attr("Model").unwrap_or(""),
                        eq.first_attr("Form").unwrap_or(""),
                        cal_node.first_attr("EnergyUnits").unwrap_or(""),
                        det_name,
                        nchannels,
                    ))
                });
            if let Some(key) = inline_key
                && let Some((_, cached)) = scratch.inline_cals.iter().find(|(k, _)| *k == key)
            {
                let ec = Arc::clone(cached);
                let rec = make_rec(Some(Arc::clone(&ec)), "");
                return (Some(ec), rec);
            }

            if let Some(ec) = self.get_calibration_energy_cal_shared(
                cal_node,
                Some(spectrum_node),
                doc_root,
                nchannels,
                det_name,
                0,
                error_message,
            ) {
                if let Some(key) = inline_key
                    && scratch.inline_cals.len() < 32
                {
                    scratch.inline_cals.push((key, Arc::clone(&ec)));
                }
                let rec = make_rec(Some(Arc::clone(&ec)), error_message);
                return (Some(ec), rec);
            }
        }

        let cal_ids_str = spectrum_node.first_attr("CalibrationIDs").unwrap_or("");
        if !had_inline_cal {
            let fast_key = (cal_ids_str.to_owned(), det_name.to_owned(), nchannels);
            if let Ok(guard) = self.id_fast_cache.read()
                && let Some(ec) = guard.get(&fast_key)
            {
                let ec = Arc::clone(ec);
                let rec = make_rec(Some(Arc::clone(&ec)), "");
                return (Some(ec), rec);
            }
        }

        let mut cal_ids = split(cal_ids_str, " \t");

        if self.id_cal_raw.len() == 1
            && let Some((only_key, _)) = self.id_cal_raw.iter().next()
            && (cal_ids.is_empty() || only_key.is_empty())
        {
            cal_ids.push(only_key.clone());
        }

        let is_match = cal_ids.iter().any(|id| self.id_cal_raw.contains_key(id));
        if !is_match {
            let mut extra = Vec::new();
            for have_id in self.id_cal_raw.keys() {
                let id_prefix: &str = if have_id.len() > 1 {
                    &have_id[..2]
                } else {
                    have_id.as_str()
                };
                let matched = cal_ids.iter().any(|cid| {
                    let cid_prefix = if cid.len() > 1 {
                        &cid[..2]
                    } else {
                        cid.as_str()
                    };
                    cid_prefix == id_prefix
                });
                if matched {
                    extra.push(have_id.clone());
                }
            }
            cal_ids.extend(extra);
        }

        for calid in &cal_ids {
            let Some((eq_type, raw_coefs)) = self.id_cal_raw.get(calid).cloned() else {
                continue;
            };
            let mut calinfo = MeasurementCalibInfo::new();
            calinfo.equation_type = eq_type;
            calinfo.coefficients = raw_coefs;

            if let Some(dp) = self.det_to_devpair.get(det_name).or_else(|| {
                (!det_name.is_empty())
                    .then(|| self.det_to_devpair.get(""))
                    .flatten()
            }) {
                calinfo.deviation_pairs = dp.clone();
            }

            if let Some(ec) = self.get_or_insert_cal_map(&calinfo, nchannels, error_message) {
                if !had_inline_cal && let Ok(mut guard) = self.id_fast_cache.write() {
                    guard.insert(
                        (cal_ids_str.to_owned(), det_name.to_owned(), nchannels),
                        Arc::clone(&ec),
                    );
                }
                let rec = make_rec(Some(Arc::clone(&ec)), error_message);
                return (Some(ec), rec);
            }
        }

        let rec = make_rec(None, error_message);
        (None, rec)
    }
}

fn set_detector_fallback_cals(
    meass: &mut [(usize, Measurement)],
    cal_results: &mut [Option<SpectrumCalResult>],
    energy_cal_cache: &mut N42CalibrationCache2006,
) {
    for ((_, meas), cal_res_opt) in meass.iter_mut().zip(cal_results.iter_mut()) {
        let Some(result) = cal_res_opt.take() else {
            continue;
        };
        if let Some(ec) = result.energy_cal {
            energy_cal_cache
                .detname_to_cal
                .entry(result.det_name)
                .or_default()
                .insert(result.nchannels, ec);
            continue;
        }
        if meas.title == FAILED_DECODE_TITLE {
            continue;
        }
        let Some(energy_cal) = energy_cal_cache
            .detname_to_cal
            .get(&result.det_name)
            .and_then(|m| m.get(&result.nchannels))
            .cloned()
        else {
            continue;
        };
        meas.energy_calibration = energy_cal;
        if !result.error_message.is_empty()
            && let Some(pos) = meas
                .parse_warnings
                .iter()
                .rposition(|w| w == &result.error_message)
        {
            meas.parse_warnings.remove(pos);
        }
    }
}

fn filter_valid_measurements(meass: &mut Vec<(usize, Measurement)>) {
    meass.retain(|(_, m)| m.title != FAILED_DECODE_TITLE);
}

#[allow(clippy::too_many_arguments)]
fn decode_2006_n42_spectrum_node<'a, N: XmlElem<'a>>(
    spec_node: N,
    spec_parent: Option<N>,
    ancestors: &[N],
    doc_root: Option<N>,
    energy_cal_cache: &N42CalibrationCache2006,
    record_fallback: bool,
    scratch: &mut WorkerScratch<'a>,
    meas: &mut Measurement,
) -> Result<Option<SpectrumCalResult>> {
    let xmlns = get_n42_xmlns(Some(spec_node), spec_parent, doc_root);

    let mut location: Option<LocationState> = None;

    for remark_node in children_twins_nso(spec_node, "Remark", &xmlns) {
        let remark_lines = split(remark_node.value(), "\r\n");
        for mut remark in remark_lines {
            trim(&mut remark);
            if remark.is_empty() {
                continue;
            }
            if istarts_with(&remark, S_PARSER_WARN_PREFIX) {
                ireplace_all(&mut remark, S_PARSER_WARN_PREFIX, "");
                meas.parse_warnings.push(remark);
                continue;
            }
            if istarts_with(&remark, "Title:") {
                let mut t = remark[6..].to_owned();
                trim(&mut t);
                meas.title = t;
                continue;
            }
            if istarts_with(&remark, "Tag:") {
                meas.pcf_tag = pcf_tag_val_from_remark(remark);
                continue;
            }

            meas.remarks.push(remark);
            let last_rem = meas.remarks.last().map(String::as_str).unwrap_or("");

            if meas.sample_number < 0 {
                meas.sample_number = sample_num_from_remark(last_rem);
            } else {
                let samplen = sample_num_from_remark(last_rem);
                if samplen != meas.sample_number && samplen >= 0 {
                    meas.parse_warnings
                        .push("Multiple remarks provided different sample numbers".to_owned());
                }
            }

            if let Ok(thisspeed) = speed_from_remark(last_rem) {
                let loc = location.get_or_insert_with(|| LocationState {
                    state_type: StateType::Item,
                    ..LocationState::default()
                });
                loc.speed = thisspeed;
            }

            let found_detector_name = detector_name_from_remark(last_rem);
            if !found_detector_name.is_empty() && meas.detector_name.is_empty() {
                meas.detector_name = found_detector_name;
            } else if meas.detector_name != found_detector_name {
                meas.parse_warnings.push(format!(
                    "Found another detector name, '{found_detector_name}', for detector '{}'",
                    meas.detector_name
                ));
            }
        }
    }

    if let Some(loc) = location {
        meas.location = Some(Arc::new(loc));
    }

    if let Some(strvalue) = spec_node.first_attr("SampleNumber") {
        if let Some(samplenum) = parse_int(strvalue) {
            if meas.sample_number >= 2 {
                meas.parse_warnings.push(format!(
                    "Replaced sample number {} with SampleNumber attribute value {samplenum}",
                    meas.sample_number
                ));
            }
            meas.sample_number = samplenum;
        } else if !strvalue.is_empty() {
            meas.parse_warnings.push(format!(
                "Couldnt convert SampleNumber '{strvalue}' to an integer"
            ));
        }
    }

    if let Some(src_type_node) = spec_node.first_node_nso("SourceType", &xmlns, true) {
        let v = trim_xml_ws(src_type_node.value());
        if iequals_ascii(v, "Item") {
            meas.source_type = SourceType::Foreground;
        } else if iequals_ascii(v, "Background") {
            meas.source_type = SourceType::Background;
        } else if iequals_ascii(v, "Calibration") {
            meas.source_type = SourceType::Calibration;
        } else if iequals_ascii(v, "Stabilization") || iequals_ascii(v, "IntrinsicActivity") {
            meas.source_type = SourceType::IntrinsicActivity;
        } else {
            meas.source_type = SourceType::Unknown;
        }
    }

    if let Some(id_att) = spec_node.first_iattr("ID")
        && iequals_ascii(id_att, "intrinsicActivity")
    {
        meas.source_type = SourceType::IntrinsicActivity;
    }

    let occupied_node = spec_node.first_node_nso("Occupied", &xmlns, true);
    meas.occupied = parse_occupancy_status(occupied_node);

    let det_type_node = spec_node.first_node_nso("DetectorType", &xmlns, true);
    if let Some(dtn) = det_type_node
        && !trim_xml_ws(dtn.value()).is_empty()
    {
        meas.detector_description = trim_xml_ws(dtn.value()).to_owned();
    }

    meas.quality_status = QualityStatus::Good;
    if let Some(qa) = spec_node.first_attr("Quality")
        && !qa.is_empty()
    {
        if iequals_ascii(qa, "Good") {
            meas.quality_status = QualityStatus::Good;
        } else if iequals_ascii(qa, "Suspect") {
            meas.quality_status = QualityStatus::Suspect;
        } else if iequals_ascii(qa, "Bad") {
            meas.quality_status = QualityStatus::Bad;
        } else if iequals_ascii(qa, "Missing") || iequals_ascii(qa, "Unknown") {
            meas.quality_status = QualityStatus::Missing;
        } else {
            meas.parse_warnings
                .push(format!("Unknown quality status '{qa}'"));
        }
    }

    let detector_attrib = find_detector_attribute(spec_node, ancestors);
    if let Some(det_attr) = detector_attrib
        && !det_attr.is_empty()
    {
        if !meas.detector_name.is_empty() && det_attr != meas.detector_name {
            meas.parse_warnings.push(format!(
                "Replacing detector name '{}' with '{det_attr}'",
                meas.detector_name
            ));
        }
        meas.detector_name = det_attr.to_owned();
    }

    let live_time_node = spec_node.first_node_nso("LiveTime", &xmlns, true);
    let real_time_node = spec_node.first_node_nso("RealTime", &xmlns, true);
    let mut start_time_node = spec_node.first_node_nso("StartTime", &xmlns, true);

    if let Some(ltn) = live_time_node {
        meas.live_time = time_duration_string_to_seconds(trim_xml_ws(ltn.value()));
    }
    if let Some(rtn) = real_time_node {
        meas.real_time = time_duration_string_to_seconds(trim_xml_ws(rtn.value()));
    }

    if start_time_node.is_none()
        && let Some(sp) = spec_parent
    {
        start_time_node = sp.first_node_nso("StartTime", &xmlns, true);
    }
    if let Some(stn) = start_time_node {
        meas.start_time = time_from_str(
            trim_xml_ws(stn.value()),
            DateParseEndianType::MiddleEndianFirst,
        );
    }

    let mut channel_data_node = spec_node
        .first_node_nso("ChannelData", &xmlns, true)
        .ok_or_else(|| {
            SpecUtilsError::SpecFile("Error, didnt find <ChannelData> under <Spectrum>".to_owned())
        })?;

    let compress_type = channel_data_node
        .first_attr("Compression")
        .or_else(|| channel_data_node.first_iattr("compressionCode"))
        .unwrap_or("");

    if let Some(datanode) = channel_data_node.first_node_nso("Data", &xmlns, true)
        && !trim_xml_ws(datanode.value()).is_empty()
    {
        channel_data_node = datanode;
    }

    let compressed_zeros = icontains(compress_type, "Counted");
    let max_raw_floats = if compressed_zeros {
        2 * SM_MAX_CHANNELS
    } else {
        SM_MAX_CHANNELS
    };

    let mut precomputed_sum: Option<f64> = None;
    let contents: Vec<f32> = if compressed_zeros {
        split_to_floats_delim(
            trim_xml_ws(channel_data_node.value()),
            &mut scratch.raw_floats,
            " ,\r\n\t",
            true,
            max_raw_floats,
        );
        if scratch.raw_floats.len() > max_raw_floats {
            return Err(SpecUtilsError::SpecFile(
                "Error, max number of channels exceeded".to_owned(),
            ));
        }
        let (expanded, sum) = expand_counted_zeros_fast(&scratch.raw_floats, true)?;
        precomputed_sum = Some(sum);
        expanded
    } else {
        let mut v = Vec::new();
        split_to_floats_delim(
            trim_xml_ws(channel_data_node.value()),
            &mut v,
            " ,\r\n\t",
            false,
            max_raw_floats,
        );
        if v.len() > max_raw_floats {
            return Err(SpecUtilsError::SpecFile(
                "Error, max number of channels exceeded".to_owned(),
            ));
        }
        if !compress_type.is_empty() && v.len() > 2 && !icontains(compress_type, "Non") {
            meas.parse_warnings.push(format!(
                "Unknown spectrum Compression type: '{compress_type}', not applied."
            ));
        }
        v
    };

    let mut type_attrib = spec_node
        .first_attr("Type")
        .or_else(|| spec_node.first_attr("DetectorType"));
    if type_attrib.is_none()
        && let Some(sp) = spec_parent
    {
        type_attrib = sp.first_attr("DetectorType");
    }
    if type_attrib.is_none()
        && let Some(gp) = ancestors.get(1)
    {
        type_attrib = gp.first_attr("DetectorType");
    }

    let is_gamma = !contents.is_empty()
        && is_gamma_spectrum(
            detector_attrib,
            type_attrib,
            det_type_node,
            Some(spec_node),
            ancestors,
        );

    let mut cal_result: Option<SpectrumCalResult> = None;

    if is_gamma {
        let nchan = contents.len();
        meas.contained_neutron = false;
        meas.gamma_count_sum =
            precomputed_sum.unwrap_or_else(|| contents.iter().map(|&x| f64::from(x)).sum());
        meas.gamma_counts = Some(Arc::new(contents));

        if nchan > 1 {
            let mut cal_error_msg = String::new();
            let (ec_opt, rec) = energy_cal_cache.get_spectrum_energy_cal_shared(
                spec_node,
                spec_parent,
                ancestors,
                doc_root,
                nchan,
                record_fallback,
                scratch,
                &mut cal_error_msg,
            );
            cal_result = rec;
            if let Some(ec) = ec_opt {
                meas.energy_calibration = ec;
            } else if !cal_error_msg.is_empty() && !meas.parse_warnings.contains(&cal_error_msg) {
                meas.parse_warnings.push(cal_error_msg);
            }
        }

        if meas.gamma_count_sum <= f64::EPSILON && meas.quality_status == QualityStatus::Missing {
            return Err(SpecUtilsError::SpecFile(
                "Spectrum marked as missing, and all zeros".to_owned(),
            ));
        }
    } else {
        meas.contained_neutron = true;
        if real_time_node.is_some() && meas.real_time > 0.0 {
            meas.live_time = meas.real_time;
        }
        if meas.neutron_counts.len() < contents.len() {
            meas.neutron_counts.resize(contents.len(), 0.0);
        }
        for (i, &v) in contents.iter().enumerate() {
            meas.neutron_counts[i] += v;
            meas.neutron_counts_sum += f64::from(v);
        }
    }

    Ok(cal_result)
}

type AppliedDoseData = BTreeSet<(usize, usize)>;

#[allow(clippy::too_many_arguments)]
fn decode_2006_spectrum_worker<'a, N: XmlElem<'a>>(
    spec_node: N,
    spec_parent: Option<N>,
    ancestors: &[N],
    dose_data_parent: Option<N>,
    doc_root: Option<N>,
    energy_cal_cache: &N42CalibrationCache2006,
    meas_id: usize,
    applied_dose_data: Option<&mut AppliedDoseData>,
    scratch: &mut WorkerScratch<'a>,
) -> (Measurement, Option<SpectrumCalResult>) {
    let mut meas = Measurement::new();
    let cal_result = match decode_2006_n42_spectrum_node(
        spec_node,
        spec_parent,
        ancestors,
        doc_root,
        energy_cal_cache,
        true,
        scratch,
        &mut meas,
    ) {
        Ok(rec) => rec,
        Err(_) => {
            meas.reset();
            meas.title = FAILED_DECODE_TITLE.to_owned();
            return (meas, None);
        }
    };

    let xmlns = get_n42_xmlns(Some(spec_node), spec_parent, doc_root);

    if let Some(dd_parent) = dose_data_parent {
        let nspectra = spec_parent.map_or(0, |sp| {
            sp.children()
                .filter(|c| c.name() == spec_node.name())
                .count()
        });

        let mut applied_opt = applied_dose_data;

        for dose_data in children_twins_nso(dd_parent, "CountDoseData", &xmlns) {
            let mut should_apply = false;
            if nspectra < 2 {
                should_apply = true;
            } else if let Some(starttime) = dose_data.first_node("StartTime") {
                let startptime = time_from_str(
                    trim_xml_ws(starttime.value()),
                    DateParseEndianType::MiddleEndianFirst,
                );
                if !is_special(startptime)
                    && abs_time_diff_us(startptime, meas.start_time) < 10_000_000
                {
                    should_apply = true;
                }
            } else if let Some(name) = dose_data.first_attr("Detector")
                && (meas.detector_name == name
                    || istarts_with(&meas.detector_name, &format!("{name}_intercal_")))
            {
                should_apply = true;
            }

            if should_apply {
                meas.set_n42_2006_count_dose_data_info_ctx(dose_data, Some(dd_parent), doc_root);
                if let Some(applied) = applied_opt.as_deref_mut() {
                    applied.insert((dose_data.node_id(), meas_id));
                }
            }
        }
    }

    if let Some(sp) = spec_parent {
        for remark in children_twins_nso(sp, "Remark", &xmlns) {
            let mut remarkstr = remark.value().to_owned();
            trim(&mut remarkstr);
            if remarkstr.is_empty() {
                continue;
            }
            if istarts_with(&remarkstr, S_PARSER_WARN_PREFIX) {
                ireplace_all(&mut remarkstr, S_PARSER_WARN_PREFIX, "");
                meas.parse_warnings.push(remarkstr);
            } else {
                meas.remarks.push(remarkstr);
            }
        }

        if let Some(start_time) = sp.first_node_nso("StartTime", &xmlns, true)
            && !trim_xml_ws(start_time.value()).is_empty()
            && is_special(meas.start_time)
            && meas.source_type != SourceType::IntrinsicActivity
        {
            meas.start_time = time_from_str(
                trim_xml_ws(start_time.value()),
                DateParseEndianType::MiddleEndianFirst,
            );
        }
    }

    (meas, cal_result)
}

fn set_n42_2006_detector_data_node_info<'a, N: XmlElem<'a>>(
    det_data_node: N,
    det_data_parent: Option<N>,
    doc_root: Option<N>,
    measurs_to_update: &mut [(usize, Measurement)],
) {
    let xmlns = get_n42_xmlns(Some(det_data_node), det_data_parent, doc_root);

    let speed_node = det_data_node.first_node_nso("Speed", &xmlns, true);
    let occupancy_node = det_data_node.first_node_nso("Occupied", &xmlns, true);
    let start_time_node = det_data_node.first_node_nso("StartTime", &xmlns, true);
    let sample_real_time_node = det_data_node.first_node_nso("SampleRealTime", &xmlns, true);

    let real_time = sample_real_time_node
        .filter(|n| !trim_xml_ws(n.value()).is_empty())
        .map_or(0.0, |n| {
            time_duration_string_to_seconds(trim_xml_ws(n.value()))
        });

    let start_time = start_time_node.map_or(TimePoint::ZERO, |n| {
        time_from_str(
            trim_xml_ws(n.value()),
            DateParseEndianType::MiddleEndianFirst,
        )
    });

    let speed = speed_from_node(speed_node).unwrap_or(f32::NAN);
    let occupied = parse_occupancy_status(occupancy_node);

    let mut speed_loc: Option<Arc<LocationState>> = None;

    for (_, meas) in measurs_to_update.iter_mut() {
        if meas.occupied == OccupancyStatus::Unknown {
            meas.occupied = occupied;
        }

        if !speed.is_nan() {
            if let Some(existing) = &meas.location {
                if existing.speed.is_nan() {
                    let mut loc = (**existing).clone();
                    loc.speed = speed;
                    meas.location = Some(Arc::new(loc));
                }
            } else {
                let loc = speed_loc.get_or_insert_with(|| {
                    Arc::new(LocationState {
                        state_type: StateType::Item,
                        speed,
                        ..LocationState::default()
                    })
                });
                meas.location = Some(Arc::clone(loc));
            }
        }

        if is_special(meas.start_time) && meas.source_type != SourceType::IntrinsicActivity {
            meas.start_time = start_time;
        }

        if meas.real_time < 1.0e-6 {
            meas.real_time = real_time;
        }

        if meas.contained_neutron && meas.live_time < 1.0e-6 && meas.num_gamma_channels() == 0 {
            meas.live_time = meas.real_time;
        }
    }
}

impl Measurement {
    /// Applies an N42-2006 `<CountDoseData>` element to this measurement.
    // Ported from: src/SpecFile_n42.cpp:Measurement::set_n42_2006_count_dose_data_info
    pub fn set_n42_2006_count_dose_data_info(&mut self, dose_data: &XmlNode) {
        self.set_n42_2006_count_dose_data_info_ctx(dose_data, None, None);
    }

    pub(crate) fn set_n42_2006_count_dose_data_info_ctx<'a, N: XmlElem<'a>>(
        &mut self,
        dose_data: N,
        parent: Option<N>,
        doc_root: Option<N>,
    ) {
        let xmlns = get_n42_xmlns(Some(dose_data), parent, doc_root);

        let count_node = dose_data.first_node_nso("CountRate", &xmlns, true);
        let realtime_node = dose_data.first_node_nso("SampleRealTime", &xmlns, true);

        let det_type_val: Option<&str> = dose_data.first_attr("DetectorType").or_else(|| {
            dose_data
                .first_node("DetectorType")
                .map(|n| trim_xml_ws(n.value()))
        });

        let det_name_attrib = dose_data.first_attr("Detector");
        let is_gamma_count_data =
            det_type_val.is_none() && det_name_attrib.is_some_and(|n| iequals_ascii(n, "gamma"));

        if let Some(dose_node) = dose_data.first_node_nso("DoseRate", &xmlns, true)
            && !trim_xml_ws(dose_node.value()).is_empty()
        {
            let parse_res = (|| -> Result<()> {
                let units_str = dose_node
                    .first_attr("Units")
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| SpecUtilsError::SpecFile("No units for dose".to_owned()))?;
                let mut dose_rate = 0.0_f32;
                if xml_value_to_flt(Some(dose_node), &mut dose_rate) {
                    let factor = dose_units_usv_per_h(units_str.as_bytes()).or_else(|e| {
                        // Fallback if XML entity &#xB5; was unescaped to UTF-8 µ before "rem"
                        if icontains(units_str, "\u{00b5}") && icontains(units_str, "rem") {
                            Ok(0.01)
                        } else {
                            Err(e)
                        }
                    })?;
                    dose_rate *= factor;
                    if self.dose_rate >= 0.0 {
                        self.dose_rate += dose_rate;
                    } else {
                        self.dose_rate = dose_rate;
                    }
                }
                Ok(())
            })();
            if let Err(e) = parse_res {
                self.parse_warnings
                    .push(format!("Failed to parse dose rate: {e}"));
            }
        }

        if let Some(cn) = count_node
            && !trim_xml_ws(cn.value()).is_empty()
            && !is_gamma_count_data
            && det_type_val.is_none_or(|dt| iequals_ascii(dt, "Neutron"))
        {
            let parse_res = (|| -> Result<()> {
                let rtn = realtime_node
                    .filter(|n| !trim_xml_ws(n.value()).is_empty())
                    .ok_or_else(|| {
                        SpecUtilsError::SpecFile(
                            "Couldnt find realtime for neutron count rate".to_owned(),
                        )
                    })?;
                let realtime = time_duration_string_to_seconds(trim_xml_ws(rtn.value()));
                if realtime <= 0.0 {
                    return Err(SpecUtilsError::SpecFile("Couldnt read realtime".to_owned()));
                }
                if let Some(ua) = cn.first_attr("Units")
                    && !ua.is_empty()
                    && !icontains(ua, "CPS")
                {
                    return Err(SpecUtilsError::SpecFile(
                        "Neutron count rate not in CPS".to_owned(),
                    ));
                }
                let mut countrate = 0.0_f32;
                if !xml_value_to_flt(Some(cn), &mut countrate) {
                    return Err(SpecUtilsError::SpecFile(
                        "Neutron count rate is non-numeric".to_owned(),
                    ));
                }

                self.neutron_live_time = realtime;
                self.neutron_counts_sum = f64::from(countrate * realtime);
                self.neutron_counts = vec![countrate * realtime];
                self.contained_neutron = true;

                if self.real_time > f32::EPSILON
                    && (self.real_time - realtime).abs() > 0.1 * self.live_time
                {
                    let msg =
                        "Warning: The neutron live time may not correspond to the gamma live time.";
                    if !self.parse_warnings.iter().any(|w| w == msg) {
                        self.parse_warnings.push(msg.to_owned());
                    }
                }

                if let Some(stn) = dose_data.first_node("StartTime")
                    && !trim_xml_ws(stn.value()).is_empty()
                {
                    let starttime = time_from_str(
                        trim_xml_ws(stn.value()),
                        DateParseEndianType::MiddleEndianFirst,
                    );
                    if !is_special(starttime)
                        && !is_special(self.start_time)
                        && (starttime.as_micros() - self.start_time.as_micros()) > 60_000_000
                    {
                        let msg = "Warning: neutron start time doesnt match gamma start time!";
                        if !self.parse_warnings.iter().any(|w| w == msg) {
                            self.parse_warnings.push(msg.to_owned());
                        }
                    }
                }

                Ok(())
            })();
            if let Err(e) = parse_res {
                let msg = format!("Error decoding neutron count rate: {e}");
                if !self.parse_warnings.iter().any(|w| w == &msg) {
                    self.parse_warnings.push(msg);
                }
            }
        }

        let Some(dt_val) = det_type_val else {
            return;
        };

        if iequals_ascii(dt_val, "Neutron")
            && let Some(counts_node) = dose_data.first_node_nso("Counts", &xmlns, true)
            && !trim_xml_ws(counts_node.value()).is_empty()
        {
            if self.neutron_live_time < 0.0
                || self.neutron_live_time.is_infinite()
                || self.neutron_live_time.is_nan()
                || self.neutron_counts.is_empty()
                || !self.contained_neutron
            {
                self.neutron_live_time = 0.0;
            }

            let mut neut_counts = 0.0_f32;
            if xml_value_to_flt(Some(counts_node), &mut neut_counts) {
                self.neutron_counts_sum += f64::from(neut_counts);
                if self.neutron_counts.is_empty() {
                    self.neutron_counts.push(neut_counts);
                } else if self.neutron_counts.len() == 1 {
                    self.neutron_counts[0] += neut_counts;
                }

                let live_time_node = dose_data.first_node_nso("SampleLiveTime", &xmlns, true);
                let real_time_node = dose_data.first_node_nso("SampleRealTime", &xmlns, true);
                let neut_time_str = live_time_node
                    .map(|n| trim_xml_ws(n.value()))
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        real_time_node
                            .map(|n| trim_xml_ws(n.value()))
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or("");

                if !neut_time_str.is_empty() {
                    let neut_lt = time_duration_string_to_seconds(neut_time_str);
                    if neut_lt > 0.0 {
                        self.neutron_live_time += neut_lt;
                    } else {
                        self.parse_warnings.push(format!(
                            "Unable to parse Neutron Live Time: {neut_time_str}"
                        ));
                    }
                }

                if let Some(&first) = self.neutron_counts.first() {
                    self.contained_neutron |= first > 0.0;
                }
            } else {
                self.parse_warnings.push(format!(
                    "Error converting neutron counts '{}' to float",
                    trim_xml_ws(counts_node.value())
                ));
            }
        }
    }

    /// Applies an N42-2006 `<GrossCountMeasurement>` element to this measurement.
    // Ported from: src/SpecFile_n42.cpp:Measurement::set_n42_2006_gross_count_node_info
    pub fn set_n42_2006_gross_count_node_info(&mut self, gross_count_meas: &XmlNode) -> Result<()> {
        self.set_n42_2006_gross_count_node_info_ctx(gross_count_meas, &[], None)
    }

    pub(crate) fn set_n42_2006_gross_count_node_info_ctx<'a, N: XmlElem<'a>>(
        &mut self,
        gross_count_meas: N,
        ancestors: &[N],
        doc_root: Option<N>,
    ) -> Result<()> {
        let parent = ancestors.first().copied();
        let xmlns = get_n42_xmlns(Some(gross_count_meas), parent, doc_root);

        let mut is_neutron = self.contained_neutron;
        if !is_neutron {
            let det_type_attrib = gross_count_meas
                .first_attr("DetectorType")
                .or_else(|| parent.and_then(|p| p.first_attr("DetectorType")));
            if let Some(dta) = det_type_attrib {
                is_neutron = icontains(dta, "Neutron");
            }
        }
        if !is_neutron {
            return Err(SpecUtilsError::SpecFile("!is_neuteron".to_owned()));
        }
        if self.neutron_counts_sum > 0.0001 {
            return Err(SpecUtilsError::SpecFile(
                "m->totalNeutronCounts > 0.0001".to_owned(),
            ));
        }
        let nprev: f32 = self.neutron_counts.iter().copied().sum();
        if nprev > 0.0001 {
            return Err(SpecUtilsError::SpecFile("nprev > 0.0001".to_owned()));
        }

        self.contained_neutron = true;
        self.neutron_counts = vec![0.0];
        self.neutron_live_time = 0.0;

        if let Some(node) = gross_count_meas.first_node_nso("GrossCounts", &xmlns, true) {
            if split_to_floats_bytes(
                trim_xml_ws(node.value()).as_bytes(),
                &mut self.neutron_counts,
                4096,
            ) {
                let sum: f32 = self.neutron_counts.iter().copied().sum();
                self.neutron_counts_sum = f64::from(sum);
            } else {
                self.neutron_counts_sum = 0.0;
            }
        }

        if self.detector_name.is_empty() {
            let mut det_attr = gross_count_meas.first_attr("Detector");
            if det_attr.is_none() {
                for &anc in ancestors {
                    if let Some(a) = anc.first_attr("Detector") {
                        det_attr = Some(a);
                        break;
                    }
                }
            }
            if let Some(a) = det_attr {
                self.detector_name = a.to_owned();
            }
        }

        Ok(())
    }

    /// Decodes a standalone N42-2006 `<Spectrum>` node into this measurement.
    // Ported from: src/SpecFile_n42.cpp:Measurement::set_info_from_2006_N42_spectrum_node
    pub fn set_info_from_2006_n42_spectrum_node(&mut self, spectrum: &XmlNode) -> Result<()> {
        let energy_cal = N42CalibrationCache2006::new(spectrum, None);
        let mut scratch = WorkerScratch::default();
        let _ = decode_2006_n42_spectrum_node(
            spectrum,
            None,
            &[],
            Some(spectrum),
            &energy_cal,
            false,
            &mut scratch,
            self,
        )?;
        Ok(())
    }
}

impl SpecFile {
    /// Populates instrument metadata from an N42-2006 `<InstrumentInformation>` node.
    // Ported from: src/SpecFile_n42.cpp:SpecFile::set_n42_2006_instrument_info_node_info
    pub(crate) fn set_n42_2006_instrument_info_node_info<'a, N: XmlElem<'a>>(
        &mut self,
        info_node: Option<N>,
        parent: Option<N>,
        doc_root: Option<N>,
    ) {
        let Some(info_node) = info_node else {
            return;
        };
        let xmlns = get_n42_xmlns(Some(info_node), parent, doc_root);

        if let Some(type_node) = info_node.first_node_nso("InstrumentType", &xmlns, true) {
            let v = trim_xml_ws(type_node.value());
            if v != "unknown" && !iequals_ascii(v, "Other") {
                self.instrument_type = v.to_owned();
            }
        }
        if let Some(mfr_node) = info_node.first_node_nso("Manufacturer", &xmlns, true) {
            let v = trim_xml_ws(mfr_node.value());
            if v != "unknown" {
                self.manufacturer = v.to_owned();
            }
        }
        if let Some(model_node) = info_node.first_node_nso("InstrumentModel", &xmlns, true) {
            let v = trim_xml_ws(model_node.value());
            if v != "unknown" {
                self.instrument_model = v.to_owned();
            }
        }
        if let Some(id_node) = info_node.first_node_nso("InstrumentID", &xmlns, true) {
            let v = trim_xml_ws(id_node.value());
            if v != "unknown" {
                self.instrument_id = v.to_owned();
            }
        }

        if let Some(probe_node) = info_node.first_node_nso("ProbeType", &xmlns, true) {
            let val = trim_xml_ws(probe_node.value());
            if val != "unknown" {
                for mut field in split(val, ",") {
                    trim(&mut field);
                    if istarts_with(&field, "Serial") {
                        self.instrument_id.push_str(", Probe ");
                        self.instrument_id.push_str(&field);
                        continue;
                    }
                    if istarts_with(&field, "Type") {
                        self.instrument_model.push(',');
                        self.instrument_model.push_str(&field[4..]);
                        continue;
                    }

                    let lowered = to_lower_ascii_copy(&field);
                    let gamma_pos = lowered
                        .find("gamma detector:")
                        .or_else(|| lowered.find("gamma:"));
                    let neut_pos = lowered
                        .find("neutron detector:")
                        .or_else(|| lowered.find("neutron:"));
                    let gm_pos = lowered.find("gm tube:");

                    let mut posvec: Vec<usize> = Vec::new();
                    if let Some(p) = gamma_pos {
                        posvec.push(p);
                    }
                    if let Some(p) = neut_pos {
                        posvec.push(p);
                    }
                    if let Some(p) = gm_pos {
                        posvec.push(p);
                    }
                    posvec.sort();

                    if posvec.is_empty() {
                        self.remarks.push(field);
                    } else {
                        for i in 0..posvec.len() {
                            let start = posvec[i];
                            let end = posvec.get(i + 1).copied().unwrap_or(field.len());
                            if start <= end
                                && end <= field.len()
                                && field.is_char_boundary(start)
                                && field.is_char_boundary(end)
                            {
                                self.remarks.push(trim_copy(&field[start..end]));
                            }
                        }
                    }
                }
            }
        }

        if let Some(ln_node) = info_node.first_node_nso("LaneNumber", &xmlns, true) {
            let lanestr = trim_xml_ws(ln_node.value());
            if let Some(val) = parse_int(lanestr) {
                self.lane_number = val;
            }
        }

        if let Some(inst_version) = info_node.first_node_nso("InstrumentVersion", &xmlns, true) {
            let value = trim_xml_ws(inst_version.value());
            if !value.is_empty() {
                let ntab = value.bytes().filter(|&b| b == b'\t').count();
                let nsemi = value.bytes().filter(|&b| b == b':').count();
                let mut hassub = false;
                if nsemi == ntab + 1 {
                    hassub = true;
                    for f in split(value, "\t") {
                        if split(&f, ":").len() != 2 {
                            hassub = false;
                            break;
                        }
                    }
                }
                if !hassub {
                    let fields = split(value, " \t:");
                    if !fields.is_empty() {
                        if !fields.len().is_multiple_of(2) {
                            self.component_versions
                                .push(("System".to_owned(), value.to_owned()));
                        } else {
                            for pair in fields.as_chunks::<2>().0 {
                                let mut name = pair[0].clone();
                                let mut ver = pair[1].clone();
                                trim(&mut name);
                                trim(&mut ver);
                                ireplace_all(&mut name, ":", "");
                                self.component_versions.push((name, ver));
                            }
                        }
                    }
                }
            }
        }

        if let Some(canb_ver) = info_node.first_node("Canberra:Version") {
            let v = trim_xml_ws(canb_ver.value());
            if !v.is_empty() {
                self.component_versions
                    .push(("CanberraVersion".to_owned(), v.to_owned()));
            }
        }

        if let Some(det_setup) = info_node.first_node_nso("DetectorSetup", "sym:", true) {
            for det in det_setup.children_named("Detector") {
                if det
                    .first_attr("Type")
                    .is_none_or(|t| !iequals_ascii(t, "MCA"))
                {
                    continue;
                }
                let Some(id_settings) = det.first_node("IdentificationSettings") else {
                    continue;
                };
                let mat = id_settings.first_attr("Material");
                let size = id_settings.first_attr("Size");
                let name = id_settings.first_attr("Name");
                if mat.is_some() || size.is_some() || name.is_some() {
                    let mut val = format!(
                        "{} {} {}",
                        mat.unwrap_or(""),
                        size.unwrap_or(""),
                        name.unwrap_or("")
                    );
                    trim(&mut val);
                    ireplace_all(&mut val, "  ", " ");
                    if !self.instrument_model.is_empty() {
                        self.instrument_model.push(' ');
                    }
                    self.instrument_model.push_str(&val);
                }
            }
        }
    }

    /// Populates GPS / location / operator metadata from an N42-2006 `<MeasuredItemInformation>`
    /// or `<InstrumentLocation>` node, applying GPS coordinates to `measurement_indices`.
    // Ported from: src/SpecFile_n42.cpp:SpecFile::set_n42_2006_measurement_location_information
    pub(crate) fn set_n42_2006_measurement_location_information<'a, N: XmlElem<'a>>(
        &mut self,
        measured_item_info_node: Option<N>,
        parent: Option<N>,
        doc_root: Option<N>,
        measurement_indices: &[usize],
    ) {
        let Some(info_node) = measured_item_info_node else {
            return;
        };
        let xmlns = get_n42_xmlns(Some(info_node), parent, doc_root);

        for remark_node in children_twins_nso(info_node, "Remark", &xmlns) {
            let mut remark = remark_node.value().to_owned();
            trim(&mut remark);
            if !remark.is_empty() {
                self.remarks.push(remark);
            }
        }

        let mut speed = f32::NAN;
        for &idx in measurement_indices {
            if let Some(m) = self.measurements.get(idx)
                && let Some(loc) = &m.location
                && !loc.speed.is_nan()
            {
                speed = loc.speed;
            }
        }

        let mut latitude = -999.9_f64;
        let mut longitude = -999.9_f64;
        let mut position_time = TimePoint::ZERO;

        let mut meas_loc_name: Option<N> = None;
        let mut meas_loc = info_node
            .first_node_nso("MeasurementLocation", &xmlns, true)
            .or_else(|| info_node.first_node_nso("InstrumentLocation", &xmlns, true));
        if meas_loc.is_none() && info_node.name_ieq("InstrumentLocation") {
            meas_loc = Some(info_node);
        }

        if let Some(ml) = meas_loc {
            meas_loc_name = ml.first_node_nso("MeasurementLocationName", &xmlns, true);
            if let Some(coord_node) = ml.first_node_nso("Coordinates", &xmlns, true) {
                let cstr = trim_xml_ws(coord_node.value());
                let parsed = parse_istream_f64(cstr).and_then(|(lat, rest)| {
                    // C++ `stringstream >> latitude >> longitude` requires whitespace or valid start
                    let (lon, _) = parse_istream_f64(rest)?;
                    Some((lat, lon))
                });
                if let Some((lat, lon)) = parsed {
                    latitude = lat;
                    longitude = lon;
                    let time_str = coord_node.first_attr("Time").or_else(|| {
                        ml.first_node_nso("GPSDateTime", "ray:", true)
                            .map(|n| trim_xml_ws(n.value()))
                    });
                    if let Some(ts) = time_str {
                        position_time = time_from_str(ts, DateParseEndianType::MiddleEndianFirst);
                    }
                } else {
                    latitude = -999.9;
                    longitude = -999.9;
                }
            }
        }

        // Detective-EX100 ddmm.mmmm format conversion
        let ddmm_minutes_valid =
            |v: f64| -> bool { (v.abs() - 100.0 * (v.abs() / 100.0).floor()) < 60.0 };
        if latitude.abs() >= 1000.0
            && longitude.abs() <= 18000.0
            && ddmm_minutes_valid(latitude)
            && ddmm_minutes_valid(longitude)
        {
            let mut lat_deg = (latitude.abs() / 100.0).floor();
            let mut lon_deg = (longitude.abs() / 100.0).floor();
            lat_deg += (latitude.abs() - 100.0 * lat_deg) / 60.0;
            lon_deg += (longitude.abs() - 100.0 * lon_deg) / 60.0;
            if latitude < 0.0 {
                lat_deg = -lat_deg;
            }
            if longitude < 0.0 {
                lon_deg = -lon_deg;
            }
            if valid_latitude(lat_deg) && valid_longitude(lon_deg) {
                latitude = lat_deg;
                longitude = lon_deg;
            }
        }

        if valid_latitude(latitude) && valid_longitude(longitude) {
            let geo_point = Arc::new(GeographicPoint {
                latitude,
                longitude,
                position_time,
                ..GeographicPoint::default()
            });
            let loc = Arc::new(LocationState {
                state_type: StateType::Instrument,
                speed,
                geo_location: Some(geo_point),
                relative_location: None,
                orientation: None,
            });
            for &idx in measurement_indices {
                if let Some(m) = self.measurements.get_mut(idx) {
                    Arc::make_mut(m).location = Some(Arc::clone(&loc));
                }
            }
        }

        if meas_loc_name.is_none() {
            meas_loc_name = info_node.first_node_nso("MeasurementLocationName", &xmlns, true);
        }
        if let Some(mln) = meas_loc_name {
            self.measurement_location_name = trim_xml_ws(mln.value()).to_owned();
        } else {
            self.measurement_location_name.clear();
        }

        self.measurement_operator = info_node
            .first_node_nso("MeasurementOperator", &xmlns, true)
            .map(|n| trim_xml_ws(n.value()).to_owned())
            .unwrap_or_default();
    }

    /// Loads an N42-2006 document node (usually `<N42InstrumentData>`).
    // Ported from: src/SpecFile_n42.cpp:SpecFile::load_2006_N42_from_doc
    pub(crate) fn load_2006_n42_from_doc<'a, N: XmlElem<'a>>(
        &mut self,
        document_node: N,
        doc_parent: Option<N>,
        doc_root: N,
        extra_cleanup_flags: u32,
    ) -> Result<()> {
        let firstmeas = document_node.first_node("Measurement");
        let is_spectrometer = firstmeas.is_some_and(|m| m.first_node("Spectrum").is_some());

        let mut analysis_info = DetectorAnalysis::new();
        let mut energy_cal = N42CalibrationCache2006::new(doc_root, doc_parent);
        let xmlns = get_n42_xmlns(Some(document_node), doc_parent, Some(doc_root));
        let mut next_meas_id: usize = 1;

        if is_spectrometer {
            let mut countdose_nodes: Vec<(N, N)> = Vec::new();
            let mut location_nodes: Vec<(Option<N>, Option<N>)> = Vec::new();
            let mut applied_dose_data: AppliedDoseData = BTreeSet::new();
            let mut decoded: Vec<(usize, Measurement)> = Vec::new();
            let mut decoded_cals: Vec<Option<SpectrumCalResult>> = Vec::new();

            let mut scratch = WorkerScratch::default();
            for measurement in children_twins_nso(document_node, "Measurement", &xmlns) {
                let mut ancestors: Vec<N> = vec![measurement, document_node];
                if let Some(dp) = doc_parent {
                    ancestors.push(dp);
                }

                for spectrum in children_twins_nso(measurement, "Spectrum", &xmlns) {
                    let mid = next_meas_id;
                    next_meas_id += 1;
                    let (m, cal_res) = decode_2006_spectrum_worker(
                        spectrum,
                        Some(measurement),
                        &ancestors,
                        Some(measurement),
                        Some(doc_root),
                        &energy_cal,
                        mid,
                        Some(&mut applied_dose_data),
                        &mut scratch,
                    );
                    decoded.push((mid, m));
                    decoded_cals.push(cal_res);
                }

                for dose in children_twins_nso(measurement, "CountDoseData", &xmlns) {
                    countdose_nodes.push((dose, measurement));
                }

                let inst_info = measurement.first_node_nso("InstrumentInformation", &xmlns, true);
                self.set_n42_2006_instrument_info_node_info(
                    inst_info,
                    Some(measurement),
                    Some(doc_root),
                );

                if let Some(analysis_node) =
                    measurement.first_node_nso("AnalysisResults", &xmlns, true)
                {
                    set_analysis_info_from_n42_with_parent(
                        analysis_node,
                        Some(measurement),
                        &mut analysis_info,
                    );
                }

                let (item_info_node, item_info_parent) = if let Some(n) =
                    measurement.first_node_nso("MeasuredItemInformation", &xmlns, true)
                {
                    (Some(n), Some(measurement))
                } else if let Some(ii) = inst_info
                    && let Some(n) = ii.first_node_nso("MeasuredItemInformation", &xmlns, true)
                {
                    (Some(n), Some(ii))
                } else if let Some(n) =
                    measurement.first_node_nso("InstrumentLocation", &xmlns, true)
                {
                    (Some(n), Some(measurement))
                } else {
                    (None, None)
                };
                location_nodes.push((item_info_node, item_info_parent));
            }

            set_detector_fallback_cals(&mut decoded, &mut decoded_cals, &mut energy_cal);
            filter_valid_measurements(&mut decoded);

            for (dose, dose_parent) in countdose_nodes {
                if let Some(dettype) = dose.first_attr("DetectorType")
                    && !iequals_ascii(dettype, "Neutron")
                {
                    continue;
                }
                let dose_ptr = dose.node_id();

                if decoded.len() == 1 {
                    let (mid, ref mut m0) = decoded[0];
                    if !applied_dose_data.contains(&(dose_ptr, mid)) {
                        m0.set_n42_2006_count_dose_data_info_ctx(
                            dose,
                            Some(dose_parent),
                            Some(doc_root),
                        );
                    }
                } else if !decoded.is_empty()
                    && let Some(starttime_node) = dose.first_node_nso("StartTime", &xmlns, true)
                    && !trim_xml_ws(starttime_node.value()).is_empty()
                {
                    let starttime = time_from_str(
                        trim_xml_ws(starttime_node.value()),
                        DateParseEndianType::MiddleEndianFirst,
                    );
                    if !is_special(starttime) {
                        let mut nearest_idx: Option<usize> = None;
                        let mut smallest_delta = i128::MAX;
                        for (j, (_, m)) in decoded.iter().enumerate() {
                            let d = abs_time_diff_us(m.start_time, starttime);
                            if d < smallest_delta {
                                smallest_delta = d;
                                nearest_idx = Some(j);
                            }
                        }

                        if let Some(ni) = nearest_idx
                            && smallest_delta < 60_000_000
                        {
                            let (mid, ref mut target) = decoded[ni];
                            if !target.contained_neutron
                                && !applied_dose_data.contains(&(dose_ptr, mid))
                            {
                                target.set_n42_2006_count_dose_data_info_ctx(
                                    dose,
                                    Some(dose_parent),
                                    Some(doc_root),
                                );
                            }

                            if decoded.len() == 2 {
                                let other_idx = if ni == 0 { 1 } else { 0 };
                                if decoded[ni].1.source_type == SourceType::Foreground
                                    && decoded[other_idx].1.source_type == SourceType::Background
                                {
                                    let det_attrib = dose.first_attr("DetectorType");
                                    let backrate_node =
                                        dose.first_node_nso("BackgroundRate", "Nucsafe:", true);
                                    if !decoded[other_idx].1.contained_neutron
                                        && det_attrib.is_some_and(|a| iequals_ascii(a, "Neutron"))
                                        && let Some(brn) = backrate_node
                                    {
                                        let mut rate = 0.0_f32;
                                        if xml_value_to_flt(Some(brn), &mut rate) {
                                            let back = &mut decoded[other_idx].1;
                                            rate *= back.real_time;
                                            back.contained_neutron = true;
                                            back.neutron_counts = vec![rate];
                                            back.neutron_counts_sum = f64::from(rate);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let base_idx = self.measurements.len();
            for (_, m) in decoded {
                self.measurements.push(Arc::new(m));
            }

            for (i, (loc_node, loc_parent)) in location_nodes.into_iter().enumerate() {
                if loc_node.is_some() && base_idx + i < self.measurements.len() {
                    self.set_n42_2006_measurement_location_information(
                        loc_node,
                        loc_parent,
                        Some(doc_root),
                        &[base_idx + i],
                    );
                }
            }
        } else {
            // Non-spectrometer (portal / HPRDS / ICD1 / ICD2) path
            let mut multical_name_append: BTreeMap<usize, String> = BTreeMap::new();

            for measurement in children_twins_nso(document_node, "Measurement", &xmlns) {
                if let Some(uuid_attrib) = measurement.first_attr("UUID")
                    && !uuid_attrib.is_empty()
                {
                    let thisuuid = trim_copy(uuid_attrib);
                    if self.uuid.is_empty() {
                        self.uuid = thisuuid;
                    } else if self.uuid.len() < 32 && !thisuuid.is_empty() {
                        self.uuid.push(' ');
                        self.uuid.push_str(&thisuuid);
                    }
                }

                for remark in children_twins_nso(measurement, "Remark", &xmlns) {
                    let mut s = remark.value().to_owned();
                    trim(&mut s);
                    if istarts_with(&s, S_PARSER_WARN_PREFIX) {
                        ireplace_all(&mut s, S_PARSER_WARN_PREFIX, "");
                        self.parse_warnings.push(s);
                    } else if !s.is_empty() {
                        self.remarks.push(s);
                    }
                }

                self.inspection = measurement
                    .first_attr("dndons:Inspection")
                    .unwrap_or("")
                    .to_owned();

                let mut added_meas_indices: Vec<usize> = Vec::new();

                // Direct <SpectrumMeasurement> under <Measurement> (Avid Annotated Spectrum)
                if measurement.first_node("SpectrumMeasurement").is_some() {
                    let mut decoded_node: Vec<(usize, Measurement)> = Vec::new();
                    let mut decoded_cals: Vec<Option<SpectrumCalResult>> = Vec::new();
                    let mut scratch = WorkerScratch::default();
                    for spec_meas_node in
                        children_twins_nso(measurement, "SpectrumMeasurement", &xmlns)
                    {
                        let mut ancestors = vec![spec_meas_node, measurement, document_node];
                        if let Some(dp) = doc_parent {
                            ancestors.push(dp);
                        }
                        for spectrum in children_twins_nso(spec_meas_node, "Spectrum", &xmlns) {
                            let mid = next_meas_id;
                            next_meas_id += 1;
                            let (m, cal_res) = decode_2006_spectrum_worker(
                                spectrum,
                                Some(spec_meas_node),
                                &ancestors,
                                None,
                                Some(doc_root),
                                &energy_cal,
                                mid,
                                None,
                                &mut scratch,
                            );
                            decoded_node.push((mid, m));
                            decoded_cals.push(cal_res);
                        }
                    }
                    set_detector_fallback_cals(
                        &mut decoded_node,
                        &mut decoded_cals,
                        &mut energy_cal,
                    );
                    filter_valid_measurements(&mut decoded_node);
                    for (_, m) in decoded_node {
                        let idx = self.measurements.len();
                        self.measurements.push(Arc::new(m));
                        added_meas_indices.push(idx);
                    }
                }

                // <DetectorData> timeslices — collect spectrum jobs and decode in parallel
                struct DetDataSpecJob<N> {
                    mid: usize,
                    spec_node: N,
                    spec_parent: Option<N>,
                    ancestors: [N; 6],
                    ancestors_len: usize,
                    dose_data_parent: Option<N>,
                }

                struct DetDataPlan<N> {
                    det_data_node: N,
                    job_start: usize,
                    job_end: usize,
                    gross_counts: Vec<Option<Measurement>>,
                    meas_id_to_spec_node: Vec<(usize, N)>,
                    multiple_cals: Vec<(usize, N, N, N)>,
                    is_ortec_portal: bool,
                }

                let mut all_spec_jobs: Vec<DetDataSpecJob<N>> = Vec::new();
                let mut det_data_plans: Vec<DetDataPlan<N>> = Vec::new();

                for det_data_node in children_twins_nso(measurement, "DetectorData", &xmlns) {
                    let job_start = all_spec_jobs.len();
                    let mut gross_counts_this_node: Vec<Option<Measurement>> = Vec::new();
                    let mut meas_id_to_spec_node: Vec<(usize, N)> = Vec::new();
                    let mut multiple_cals: Vec<(usize, N, N, N)> = Vec::new();
                    let mut is_ortec_portal = false;

                    let dose_data_parent = det_data_node
                        .first_node("CountDoseData")
                        .map(|_| det_data_node);

                    let (det_anc, det_anc_len) = match doc_parent {
                        Some(dp) => ([det_data_node, measurement, document_node, dp, dp, dp], 4),
                        None => (
                            [
                                det_data_node,
                                measurement,
                                document_node,
                                document_node,
                                document_node,
                                document_node,
                            ],
                            3,
                        ),
                    };

                    for spectrum in children_twins_nso(det_data_node, "Spectrum", &xmlns) {
                        let mid = next_meas_id;
                        next_meas_id += 1;
                        all_spec_jobs.push(DetDataSpecJob {
                            mid,
                            spec_node: spectrum,
                            spec_parent: Some(det_data_node),
                            ancestors: det_anc,
                            ancestors_len: det_anc_len,
                            dose_data_parent,
                        });
                        if spectrum.first_attr("CalibrationIDs").is_some() {
                            meas_id_to_spec_node.push((mid, spectrum));
                        }
                    }

                    for det_meas_node in
                        children_twins_nso(det_data_node, "DetectorMeasurement", &xmlns)
                    {
                        for spec_meas_node in
                            children_twins_nso(det_meas_node, "SpectrumMeasurement", &xmlns)
                        {
                            let (spec_anc, spec_anc_len) = match doc_parent {
                                Some(dp) => (
                                    [
                                        spec_meas_node,
                                        det_meas_node,
                                        det_data_node,
                                        measurement,
                                        document_node,
                                        dp,
                                    ],
                                    6,
                                ),
                                None => (
                                    [
                                        spec_meas_node,
                                        det_meas_node,
                                        det_data_node,
                                        measurement,
                                        document_node,
                                        document_node,
                                    ],
                                    5,
                                ),
                            };

                            for spectrum in children_twins_nso(spec_meas_node, "Spectrum", &xmlns) {
                                let mid = next_meas_id;
                                next_meas_id += 1;
                                all_spec_jobs.push(DetDataSpecJob {
                                    mid,
                                    spec_node: spectrum,
                                    spec_parent: Some(spec_meas_node),
                                    ancestors: spec_anc,
                                    ancestors_len: spec_anc_len,
                                    dose_data_parent: Some(det_meas_node),
                                });
                                if spectrum.first_attr("CalibrationIDs").is_some() {
                                    meas_id_to_spec_node.push((mid, spectrum));
                                }

                                // Raytheon <ray:SpectrumSize> dual-calibration check
                                if let Some(ray_specsize) = spectrum.first_node("ray:SpectrumSize")
                                    && let Some(firstcal) = spectrum.first_node("Calibration")
                                    && let Some(firsteqn) = firstcal.first_node("Equation")
                                {
                                    let coefs: Vec<N> =
                                        firsteqn.children_named("Coefficients").collect();
                                    if let Some(secondcoef) = coefs.get(1)
                                        && !trim_xml_ws(secondcoef.value()).is_empty()
                                    {
                                        multiple_cals.push((mid, spectrum, firstcal, ray_specsize));
                                    }
                                }
                            }
                        }

                        for gross_count_meas in
                            children_twins_nso(det_meas_node, "GrossCountMeasurement", &xmlns)
                        {
                            let mut ancestors =
                                vec![det_meas_node, det_data_node, measurement, document_node];
                            if let Some(dp) = doc_parent {
                                ancestors.push(dp);
                            }
                            let mut gm = Measurement::new();
                            if gm
                                .set_n42_2006_gross_count_node_info_ctx(
                                    gross_count_meas,
                                    &ancestors,
                                    Some(doc_root),
                                )
                                .is_err()
                            {
                                gm.reset();
                            }
                            gross_counts_this_node.push(Some(gm));
                        }

                        if let Some(det_attr) = det_meas_node.first_attr("Detector")
                            && iequals_ascii(det_attr, "ORTEC Portal")
                        {
                            is_ortec_portal = true;
                        }
                    }

                    let job_end = all_spec_jobs.len();
                    det_data_plans.push(DetDataPlan {
                        det_data_node,
                        job_start,
                        job_end,
                        gross_counts: gross_counts_this_node,
                        meas_id_to_spec_node,
                        multiple_cals,
                        is_ortec_portal,
                    });
                }

                // Decode all collected <Spectrum> jobs in parallel with per-worker scratch state
                let mut decoded_jobs: Vec<Option<(usize, Measurement, Option<SpectrumCalResult>)>> =
                    parallel_map_with_init(
                        &all_spec_jobs,
                        16,
                        WorkerScratch::default,
                        |scratch, job| {
                            let (m, cal_res) = decode_2006_spectrum_worker(
                                job.spec_node,
                                job.spec_parent,
                                &job.ancestors[..job.ancestors_len],
                                job.dose_data_parent,
                                Some(doc_root),
                                &energy_cal,
                                job.mid,
                                None,
                                scratch,
                            );
                            Some((job.mid, m, cal_res))
                        },
                    );

                for plan in det_data_plans {
                    let det_data_node = plan.det_data_node;
                    let mut gross_counts_this_node = plan.gross_counts;
                    let meas_id_to_spec_node = plan.meas_id_to_spec_node;
                    let multiple_cals = plan.multiple_cals;
                    if plan.is_ortec_portal {
                        self.detector_type = DetectorType::DetectiveEx200;
                    }

                    let count = plan.job_end - plan.job_start;
                    let mut measurements_this_node: Vec<(usize, Measurement)> =
                        Vec::with_capacity(count);
                    let mut cal_results_this_node: Vec<Option<SpectrumCalResult>> =
                        Vec::with_capacity(count);
                    for slot in &mut decoded_jobs[plan.job_start..plan.job_end] {
                        if let Some((mid, m, cal_res)) = slot.take() {
                            measurements_this_node.push((mid, m));
                            cal_results_this_node.push(cal_res);
                        }
                    }

                    set_detector_fallback_cals(
                        &mut measurements_this_node,
                        &mut cal_results_this_node,
                        &mut energy_cal,
                    );

                    // Avid 1-to-1 gross count pairing before filtering
                    if measurements_this_node.len() == gross_counts_this_node.len() {
                        for i in 0..measurements_this_node.len() {
                            if let Some(rhs) = gross_counts_this_node[i].as_ref()
                                && (rhs.detector_name.is_empty()
                                    || measurements_this_node[i].1.detector_name
                                        == rhs.detector_name)
                            {
                                let lhs = &mut measurements_this_node[i].1;
                                lhs.neutron_counts = rhs.neutron_counts.clone();
                                lhs.contained_neutron = rhs.contained_neutron;
                                lhs.neutron_counts_sum = rhs.neutron_counts_sum;
                                lhs.neutron_live_time = rhs.neutron_live_time();
                                gross_counts_this_node[i] = None;
                            }
                        }
                    }

                    filter_valid_measurements(&mut measurements_this_node);

                    // Combine neutron-only spectrum measurements into matching gamma measurements
                    let mut remove_flags = vec![false; measurements_this_node.len()];
                    for ni in 0..measurements_this_node.len() {
                        let is_neut_only = {
                            let n = &measurements_this_node[ni].1;
                            n.contained_neutron && n.num_gamma_channels() == 0
                        };
                        if !is_neut_only {
                            continue;
                        }

                        let neut_det = measurements_this_node[ni].1.detector_name.clone();
                        let neut_rt = measurements_this_node[ni].1.real_time;
                        let neut_start = measurements_this_node[ni].1.start_time;
                        let neut_intrinsic = measurements_this_node[ni].1.source_type
                            == SourceType::IntrinsicActivity;

                        let mut best_gam_idx: Option<usize> = None;
                        let mut best_rt_diff = f32::MAX;

                        for (gi, (_, gam)) in measurements_this_node.iter().enumerate() {
                            if gi == ni || remove_flags[gi] || gam.contained_neutron {
                                continue;
                            }
                            if neut_intrinsic != (gam.source_type == SourceType::IntrinsicActivity)
                            {
                                continue;
                            }

                            let mut gamdetname = gam.detector_name.clone();
                            if let Some(pos) = gamdetname.find("_intercal_") {
                                gamdetname.truncate(pos);
                            }

                            let mut gamma_matches_neutron =
                                gamdetname == neut_det || format!("{gamdetname}N") == neut_det;
                            if !gamma_matches_neutron
                                && icontains(&gamdetname, "Gamma")
                                && icontains(&neut_det, "Neutron")
                            {
                                ireplace_all(&mut gamdetname, "Gamma", "Neutron");
                                gamma_matches_neutron = iequals_ascii(&gamdetname, &neut_det);
                            }
                            if !gamma_matches_neutron {
                                continue;
                            }

                            let rt_diff = (neut_rt - gam.real_time).abs();
                            let rt_tol = 1.0_f32.max(0.05 * neut_rt.abs().max(gam.real_time.abs()));
                            if neut_rt > 0.0 && rt_diff > rt_tol {
                                continue;
                            }
                            if !is_special(neut_start)
                                && !is_special(gam.start_time)
                                && neut_start != gam.start_time
                            {
                                continue;
                            }
                            if best_gam_idx.is_none() || rt_diff < best_rt_diff {
                                best_gam_idx = Some(gi);
                                best_rt_diff = rt_diff;
                            }
                        }

                        if let Some(gi) = best_gam_idx {
                            let neut_counts = measurements_this_node[ni].1.neutron_counts.clone();
                            let neut_contained = measurements_this_node[ni].1.contained_neutron;
                            let neut_sum = measurements_this_node[ni].1.neutron_counts_sum;
                            let neut_lt = measurements_this_node[ni].1.neutron_live_time();
                            let gam_rt = measurements_this_node[gi].1.real_time;

                            let gam = &mut measurements_this_node[gi].1;
                            gam.neutron_counts = neut_counts;
                            gam.contained_neutron = neut_contained;
                            gam.neutron_counts_sum = neut_sum;
                            gam.neutron_live_time = neut_lt;

                            let max_rt = neut_rt.abs().max(gam_rt.abs());
                            if best_rt_diff > 0.01 * max_rt {
                                gam.remarks
                                    .push(format!("Neutron Real Time: {neut_rt:.5} s"));
                            }
                            remove_flags[ni] = true;
                        }
                    }

                    if remove_flags.iter().any(|&r| r) {
                        let mut keep_idx = 0usize;
                        measurements_this_node.retain(|_| {
                            let keep = !remove_flags[keep_idx];
                            keep_idx += 1;
                            keep
                        });
                    }

                    // Merge remaining gross_counts_this_node
                    if !gross_counts_this_node.is_empty() {
                        for gross_opt in &mut gross_counts_this_node {
                            let Some(gross) = gross_opt.as_ref() else {
                                continue;
                            };
                            if !gross.contained_neutron || gross.gamma_count_sum > 1.0e-6 {
                                continue;
                            }
                            let mut gross_used = false;
                            for (_, spec) in &mut measurements_this_node {
                                let mut gamma_matches_neutron = spec.detector_name
                                    == gross.detector_name
                                    || format!("{}N", spec.detector_name) == gross.detector_name;
                                if !gamma_matches_neutron
                                    && icontains(&spec.detector_name, "Gamma")
                                    && icontains(&gross.detector_name, "Neutron")
                                {
                                    let mut gamdetname = spec.detector_name.clone();
                                    ireplace_all(&mut gamdetname, "Gamma", "Neutron");
                                    gamma_matches_neutron =
                                        iequals_ascii(&gamdetname, &gross.detector_name);
                                }
                                if !gamma_matches_neutron {
                                    continue;
                                }
                                if spec.contained_neutron
                                    && spec.neutron_counts != gross.neutron_counts
                                {
                                    continue;
                                }
                                spec.neutron_counts = gross.neutron_counts.clone();
                                spec.contained_neutron = gross.contained_neutron;
                                spec.neutron_counts_sum = gross.neutron_counts_sum;
                                spec.neutron_live_time = gross.neutron_live_time();
                                gross_used = true;
                            }
                            if gross_used {
                                *gross_opt = None;
                            }
                        }

                        for gross in gross_counts_this_node.into_iter().flatten() {
                            let mid = next_meas_id;
                            next_meas_id += 1;
                            measurements_this_node.push((mid, gross));
                        }
                    }

                    set_n42_2006_detector_data_node_info(
                        det_data_node,
                        Some(measurement),
                        Some(doc_root),
                        &mut measurements_this_node,
                    );

                    // Raytheon dual-calibration channel splitting
                    for (mid, spec_node, cal_node, ray_size) in multiple_cals {
                        let Some(pos) =
                            measurements_this_node.iter().position(|(id, _)| *id == mid)
                        else {
                            continue;
                        };
                        let mut num_lower_bins = 1024usize;
                        let ray_size_str = trim_xml_ws(ray_size.value());
                        if let Some(v) = parse_int(ray_size_str)
                            && v > 0
                        {
                            num_lower_bins = v as usize;
                        }
                        let norig_channel = measurements_this_node[pos].1.num_gamma_channels();
                        if norig_channel != 0 && norig_channel != 2 * num_lower_bins {
                            continue;
                        }
                        if num_lower_bins + 1 >= norig_channel {
                            continue;
                        }
                        let Some(oldcounts) = measurements_this_node[pos].1.gamma_counts.clone()
                        else {
                            continue;
                        };
                        let lowerbins: Vec<f32> = oldcounts[..num_lower_bins].to_vec();
                        let upperbins: Vec<f32> = oldcounts[num_lower_bins..].to_vec();
                        let upper_len = upperbins.len();

                        let mut newmeas = measurements_this_node[pos].1.clone();
                        let det_name_clone = newmeas.detector_name.clone();

                        {
                            let meas = &mut measurements_this_node[pos].1;
                            meas.gamma_count_sum = lowerbins.iter().map(|&a| f64::from(a)).sum();
                            meas.gamma_counts = Some(Arc::new(lowerbins));
                        }
                        newmeas.gamma_count_sum = upperbins.iter().map(|&a| f64::from(a)).sum();
                        newmeas.gamma_counts = Some(Arc::new(upperbins));

                        let mut lower_err = String::new();
                        let mut upper_err = String::new();
                        let lower_cal = energy_cal.get_calibration_energy_cal(
                            cal_node,
                            Some(spec_node),
                            Some(doc_root),
                            num_lower_bins,
                            &det_name_clone,
                            0,
                            true,
                            &mut lower_err,
                        );
                        let upper_cal = energy_cal.get_calibration_energy_cal(
                            cal_node,
                            Some(spec_node),
                            Some(doc_root),
                            upper_len,
                            &det_name_clone,
                            1,
                            true,
                            &mut upper_err,
                        );

                        {
                            let meas = &mut measurements_this_node[pos].1;
                            if let Some(lc) = lower_cal {
                                meas.energy_calibration = lc;
                            } else {
                                meas.energy_calibration = Arc::new(EnergyCalibration::new());
                                if !lower_err.is_empty() {
                                    meas.parse_warnings.push(lower_err);
                                }
                            }
                        }
                        if let Some(uc) = upper_cal {
                            newmeas.energy_calibration = uc;
                        } else {
                            newmeas.energy_calibration = Arc::new(EnergyCalibration::new());
                            if !upper_err.is_empty() {
                                newmeas.parse_warnings.push(upper_err);
                            }
                        }

                        let make_mev_name = |cal: &EnergyCalibration| -> String {
                            if cal.cal_type() == EnergyCalType::InvalidEquationType {
                                return String::new();
                            }
                            let Some(energy) =
                                cal.channel_energies().and_then(|ce| ce.last().copied())
                            else {
                                return String::new();
                            };
                            let e = f64::from(energy);
                            let mut newname = if e > 4000.0 {
                                format!("{:.6}", (e / 1000.0).round())
                            } else {
                                format!("{:.6}", (e / 500.0).round() / 2.0)
                            };
                            while newname.ends_with('0') || newname.ends_with('.') {
                                newname.pop();
                            }
                            if !newname.is_empty() {
                                format!("{newname}MeV")
                            } else {
                                String::new()
                            }
                        };

                        if multical_name_append.get(&0).is_none_or(String::is_empty) {
                            let n0 =
                                make_mev_name(&measurements_this_node[pos].1.energy_calibration);
                            multical_name_append.insert(0, n0);
                        }
                        if multical_name_append.get(&1).is_none_or(String::is_empty) {
                            let n1 = make_mev_name(&newmeas.energy_calibration);
                            multical_name_append.insert(1, n1);
                        }
                        if multical_name_append.get(&0) == multical_name_append.get(&1) {
                            multical_name_append.insert(0, "a".to_owned());
                            multical_name_append.insert(1, "b".to_owned());
                        }

                        let s0 = multical_name_append.get(&0).cloned().unwrap_or_default();
                        let s1 = multical_name_append.get(&1).cloned().unwrap_or_default();
                        measurements_this_node[pos]
                            .1
                            .detector_name
                            .push_str(&format!("_intercal_{s0}"));
                        newmeas.detector_name.push_str(&format!("_intercal_{s1}"));

                        let new_mid = next_meas_id;
                        next_meas_id += 1;
                        measurements_this_node.push((new_mid, newmeas));
                    }

                    // Propagate SourceType across measurements_this_node
                    let mut sourcetype = SourceType::Unknown;
                    for (_, m) in &measurements_this_node {
                        if sourcetype == SourceType::Unknown {
                            sourcetype = m.source_type;
                        } else if m.source_type != SourceType::Unknown {
                            sourcetype = sourcetype.max(m.source_type);
                        }
                    }
                    for (_, m) in &mut measurements_this_node {
                        if m.source_type == SourceType::Unknown {
                            m.source_type = sourcetype;
                        }
                    }

                    // `_intercal_` renaming for duplicate CalibrationIDs on same detector/time
                    for i in 1..meas_id_to_spec_node.len() {
                        let (mid_i, spec_i) = meas_id_to_spec_node[i];
                        let Some(pos_i) = measurements_this_node
                            .iter()
                            .position(|(id, _)| *id == mid_i)
                        else {
                            continue;
                        };
                        let det_i = measurements_this_node[pos_i].1.detector_name.clone();
                        let start_i = measurements_this_node[pos_i].1.start_time;
                        let rt_i = measurements_this_node[pos_i].1.real_time;
                        let lt_i = measurements_this_node[pos_i].1.live_time;

                        let mut samenames: Vec<(usize, N)> = Vec::new();
                        for &(mid_j, spec_j) in &meas_id_to_spec_node[..i] {
                            let Some(pos_j) = measurements_this_node
                                .iter()
                                .position(|(id, _)| *id == mid_j)
                            else {
                                continue;
                            };
                            let inner = &measurements_this_node[pos_j].1;
                            if inner.detector_name == det_i
                                && inner.start_time == start_i
                                && (f64::from(inner.real_time) - f64::from(rt_i)).abs() < 0.001
                                && (f64::from(inner.live_time) - f64::from(lt_i)).abs() < 0.001
                            {
                                samenames.push((pos_j, spec_j));
                            }
                        }

                        if !samenames.is_empty() {
                            let cal_i = spec_i.first_attr("CalibrationIDs").unwrap_or("");
                            measurements_this_node[pos_i]
                                .1
                                .detector_name
                                .push_str(&format!("_intercal_{cal_i}"));
                            for (pos_j, spec_j) in samenames {
                                let cal_j = spec_j.first_attr("CalibrationIDs").unwrap_or("");
                                measurements_this_node[pos_j]
                                    .1
                                    .detector_name
                                    .push_str(&format!("_intercal_{cal_j}"));
                            }
                        }
                    }

                    for (_, m) in measurements_this_node {
                        let idx = self.measurements.len();
                        self.measurements.push(Arc::new(m));
                        added_meas_indices.push(idx);
                    }
                }

                // ICD2 `dndoarns:AnalysisResults` -> `AnalyzedGammaData`
                for icd2_ana_res in children_twins_nso(measurement, "AnalysisResults", "dndoarns:")
                {
                    for gamma_data in
                        children_twins_nso(icd2_ana_res, "AnalyzedGammaData", "dndoarns:")
                    {
                        let mut decoded_icd2: Vec<(usize, Measurement)> = Vec::new();
                        let mut decoded_icd2_cals: Vec<Option<SpectrumCalResult>> = Vec::new();
                        let mut spec_nodes: Vec<N> = Vec::new();
                        let mut scratch = WorkerScratch::default();
                        let mut ancestors =
                            vec![gamma_data, icd2_ana_res, measurement, document_node];
                        if let Some(dp) = doc_parent {
                            ancestors.push(dp);
                        }

                        if let Some(bg_node) =
                            gamma_data.first_node_nso("BackgroundSpectrum", "dndoarns:", true)
                        {
                            let mid = next_meas_id;
                            next_meas_id += 1;
                            let (m, cal_res) = decode_2006_spectrum_worker(
                                bg_node,
                                Some(gamma_data),
                                &ancestors,
                                None,
                                Some(doc_root),
                                &energy_cal,
                                mid,
                                None,
                                &mut scratch,
                            );
                            spec_nodes.push(bg_node);
                            decoded_icd2.push((mid, m));
                            decoded_icd2_cals.push(cal_res);
                        }

                        for sum_node in
                            children_twins_nso(gamma_data, "SpectrumSummed", "dndoarns:")
                        {
                            let mid = next_meas_id;
                            next_meas_id += 1;
                            let (m, cal_res) = decode_2006_spectrum_worker(
                                sum_node,
                                Some(gamma_data),
                                &ancestors,
                                None,
                                Some(doc_root),
                                &energy_cal,
                                mid,
                                None,
                                &mut scratch,
                            );
                            spec_nodes.push(sum_node);
                            decoded_icd2.push((mid, m));
                            decoded_icd2_cals.push(cal_res);
                        }

                        set_detector_fallback_cals(
                            &mut decoded_icd2,
                            &mut decoded_icd2_cals,
                            &mut energy_cal,
                        );

                        for i in 0..decoded_icd2.len() {
                            if decoded_icd2[i].1.title == FAILED_DECODE_TITLE {
                                continue;
                            }

                            let sn = spec_nodes[i];
                            let is_bg = icontains(sn.name(), "BackgroundSpectrum");

                            let fallback_cal = if is_bg
                                && decoded_icd2[i].1.energy_calibration.cal_type()
                                    == EnergyCalType::InvalidEquationType
                                && i + 1 < decoded_icd2.len()
                                && decoded_icd2[i].1.num_gamma_channels() > 0
                                && decoded_icd2[i + 1].1.num_gamma_channels()
                                    == decoded_icd2[i].1.num_gamma_channels()
                                && decoded_icd2[i + 1].1.energy_calibration.cal_type()
                                    != EnergyCalType::InvalidEquationType
                            {
                                Some(Arc::clone(&decoded_icd2[i + 1].1.energy_calibration))
                            } else {
                                None
                            };

                            let meas = &mut decoded_icd2[i].1;
                            if is_bg {
                                meas.title.push_str(" Background");
                                if let Some(fc) = fallback_cal {
                                    meas.energy_calibration = fc;
                                }
                            }

                            if let Some(nucstr) = sn.first_attr("dndoarns:NuclidesIdentified")
                                && !nucstr.is_empty()
                            {
                                meas.title
                                    .push_str(&format!(" Nuclides Reported: {nucstr}."));
                            }

                            let mut detectors = String::new();
                            let mut det_to_sequence: BTreeMap<String, String> = BTreeMap::new();
                            for subset in children_twins_nso(sn, "SubsetSampleList", "dndoarns:") {
                                let detname = subset.first_attr("Detector").unwrap_or("");
                                if !detname.is_empty() {
                                    if !detectors.is_empty() {
                                        detectors.push_str(", ");
                                    }
                                    detectors.push_str(detname);
                                }
                                let val_str = trim_xml_ws(subset.value());
                                if !val_str.is_empty() {
                                    let mut samples = Vec::new();
                                    if split_to_ints_bytes(val_str.as_bytes(), &mut samples) {
                                        let sset: BTreeSet<i32> = samples.into_iter().collect();
                                        let seq = sequences_to_brief_string(&sset);
                                        if !seq.is_empty() {
                                            det_to_sequence.insert(detname.to_owned(), seq);
                                        }
                                    } else {
                                        det_to_sequence
                                            .insert(detname.to_owned(), val_str.to_owned());
                                    }
                                }
                            }

                            let first_seq = det_to_sequence.values().next().cloned();
                            let all_same = first_seq
                                .as_ref()
                                .is_some_and(|fs| det_to_sequence.values().all(|v| v == fs));

                            if all_same && let Some(fs) = first_seq {
                                meas.remarks.push(format!("SampleNumbers: {fs}"));
                            } else {
                                for (dn, seq) in &det_to_sequence {
                                    meas.remarks
                                        .push(format!("Detector {dn} SampleNumbers: {seq}"));
                                }
                            }

                            if !detectors.is_empty() {
                                meas.title.push_str(&format!(" Detectors: {detectors}. "));
                            }
                            trim(&mut meas.title);

                            let idx = self.measurements.len();
                            self.measurements.push(Arc::new(meas.clone()));
                            added_meas_indices.push(idx);
                        }
                    }
                }

                let info_node = measurement.first_node_nso("InstrumentInformation", &xmlns, true);
                self.set_n42_2006_instrument_info_node_info(
                    info_node,
                    Some(measurement),
                    Some(doc_root),
                );

                let (item_info_node, item_info_parent) = if let Some(n) =
                    measurement.first_node_nso("MeasuredItemInformation", &xmlns, true)
                {
                    (Some(n), Some(measurement))
                } else if let Some(ii) = info_node
                    && let Some(n) = ii.first_node_nso("MeasuredItemInformation", &xmlns, true)
                {
                    (Some(n), Some(ii))
                } else if let Some(n) =
                    measurement.first_node_nso("InstrumentLocation", &xmlns, true)
                {
                    (Some(n), Some(measurement))
                } else {
                    (None, None)
                };
                self.set_n42_2006_measurement_location_information(
                    item_info_node,
                    item_info_parent,
                    Some(doc_root),
                    &added_meas_indices,
                );

                let mut analysis_node = measurement.first_node_nso("AnalysisResults", &xmlns, true);
                let mut analysis_parent: Option<N> = Some(measurement);

                if analysis_node.is_none()
                    && let Some(det_data) = measurement.first_node_nso("DetectorData", &xmlns, true)
                    && let Some(spec) = det_data.first_node_nso("Spectrum", &xmlns, true)
                    && let Some(spec_id_attr) = spec.first_attr("SpectrumID")
                    && !spec_id_attr.is_empty()
                    && let Some(dp) = doc_parent
                    && let Some(ar) = dp.first_node_nso("AnalysisResults", &xmlns, true)
                    && let Some(rda) = ar.first_node_nso("RadiationDataAnalysis", &xmlns, true)
                {
                    for sid in children_twins_nso(rda, "SpectrumID", &xmlns) {
                        if iequals_ascii(trim_xml_ws(sid.value()), spec_id_attr) {
                            analysis_node = Some(rda);
                            analysis_parent = Some(ar);
                            break;
                        }
                    }
                }

                if let Some(an) = analysis_node {
                    set_analysis_info_from_n42_with_parent(an, analysis_parent, &mut analysis_info);
                }

                // identiFINDER / RadEagle <CountDoseData DetectorType="Neutron"> under <Measurement>
                let mut have_used_neut_meas = false;
                for count_dose_node in children_twins_nso(measurement, "CountDoseData", &xmlns) {
                    if count_dose_node
                        .first_attr("DetectorType")
                        .is_none_or(|dt| !iequals_ascii(dt, "Neutron"))
                    {
                        continue;
                    }
                    let starttime_node = count_dose_node.first_node_nso("StartTime", &xmlns, true);
                    let realtime_node =
                        count_dose_node.first_node_nso("SampleRealTime", &xmlns, true);
                    let counts_node = count_dose_node.first_node_nso("Counts", &xmlns, true);
                    let count_rate_node = count_dose_node.first_node_nso("CountRate", &xmlns, true);
                    let remark_node = count_dose_node.first_node_nso("Remark", &xmlns, true);

                    let has_counts =
                        counts_node.is_some_and(|n| !trim_xml_ws(n.value()).is_empty());
                    let has_count_rate =
                        count_rate_node.is_some_and(|n| !trim_xml_ws(n.value()).is_empty());

                    let (Some(stn), Some(rtn)) = (starttime_node, realtime_node) else {
                        continue;
                    };
                    if trim_xml_ws(stn.value()).is_empty()
                        || trim_xml_ws(rtn.value()).is_empty()
                        || !(has_counts || has_count_rate)
                    {
                        continue;
                    }

                    if let Some(rn) = remark_node {
                        let rv = trim_xml_ws(rn.value());
                        if iequals_ascii(rv, "Minimum") {
                            continue;
                        }
                        if iequals_ascii(rv, "Maximum") {
                            if !has_count_rate {
                                continue;
                            }
                            let units = count_rate_node
                                .and_then(|n| n.first_iattr("Units"))
                                .unwrap_or("");
                            if have_used_neut_meas || units != "CPS" {
                                continue;
                            }
                        }
                    }

                    let mut counts = 0.0_f32;
                    let ok = if has_counts {
                        xml_value_to_flt(counts_node, &mut counts)
                    } else {
                        xml_value_to_flt(count_rate_node, &mut counts)
                    };
                    if !ok {
                        continue;
                    }

                    let start_time = time_from_str(
                        trim_xml_ws(stn.value()),
                        DateParseEndianType::MiddleEndianFirst,
                    );
                    if is_special(start_time) {
                        let nspectra = added_meas_indices
                            .iter()
                            .filter(|&&idx| {
                                let m = &self.measurements[idx];
                                m.source_type != SourceType::IntrinsicActivity
                                    && is_special(m.start_time)
                            })
                            .count();
                        if nspectra != 1 {
                            continue;
                        }
                    }

                    let realtimesec = time_duration_string_to_seconds(trim_xml_ws(rtn.value()));
                    if !has_counts && realtimesec > 0.0 {
                        counts *= realtimesec;
                    }

                    for &idx in &added_meas_indices {
                        let m_ref = &self.measurements[idx];
                        if m_ref.contained_neutron
                            || m_ref.start_time != start_time
                            || (f64::from(realtimesec) - f64::from(m_ref.real_time)).abs() >= 1.0
                        {
                            continue;
                        }
                        let m = Arc::make_mut(&mut self.measurements[idx]);
                        have_used_neut_meas = true;
                        m.contained_neutron = true;
                        m.neutron_counts = vec![counts];
                        m.neutron_counts_sum = f64::from(counts);
                        if realtimesec > 0.0 {
                            m.neutron_live_time = realtimesec;
                        }
                        break;
                    }
                }
            }
        }

        // HPRDS top-level InstrumentInformation under document_node
        if let Some(info_node) = document_node.first_node_nso("InstrumentInformation", &xmlns, true)
        {
            self.set_n42_2006_instrument_info_node_info(
                Some(info_node),
                Some(document_node),
                Some(doc_root),
            );
        }

        for remark in children_twins_nso(document_node, "Remark", &xmlns) {
            let mut s = remark.value().to_owned();
            trim(&mut s);
            if istarts_with(&s, S_PARSER_WARN_PREFIX) {
                ireplace_all(&mut s, S_PARSER_WARN_PREFIX, "");
                self.parse_warnings.push(s);
            } else if !s.is_empty() {
                self.remarks.push(s);
            }
        }

        if !analysis_info.results.is_empty() {
            self.detectors_analysis = Some(Arc::new(analysis_info));
        }

        // SSC Pacific MPS Pod CPS -> counts fix
        if icontains(&self.instrument_type, "SpecPortal")
            && icontains(&self.manufacturer, "SSC Pacific")
            && icontains(&self.instrument_model, "MPS Pod")
        {
            for m_arc in &mut self.measurements {
                if m_arc.live_time < 1.0 {
                    continue;
                }
                let m = Arc::make_mut(m_arc);
                let lt = m.live_time;
                if m.contained_neutron {
                    for f in &mut m.neutron_counts {
                        *f *= lt;
                    }
                    m.neutron_counts_sum *= f64::from(lt);
                }
                let has_gamma = m.gamma_counts.is_some();
                if let Some(gc_arc) = &mut m.gamma_counts {
                    let gc = Arc::make_mut(gc_arc);
                    m.gamma_count_sum = 0.0;
                    for f in gc.iter_mut() {
                        *f *= lt;
                        m.gamma_count_sum += f64::from(*f);
                    }
                }
                if has_gamma || m.contained_neutron {
                    m.remarks.push(
                        "Gamma/Neutron counts have been mutliplied by live time, to account for observed shortcommings of this detectors N42-2006 format."
                            .to_owned(),
                    );
                }
            }
        }

        if self.measurements.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "No Measurements found inside ICD1/XML file".to_owned(),
            ));
        }

        self.cleanup_after_load(extra_cleanup_flags)?;
        self.mark_summed_detectors_as_derived(extra_cleanup_flags, &BTreeMap::new())?;

        Ok(())
    }
}
