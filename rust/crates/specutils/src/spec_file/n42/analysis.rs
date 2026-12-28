// Ported from: src/SpecFile_n42.cpp (set_analysis_info_from_n42, add_analysis_results_to_2012_N42)

use crate::date_time::{
    DateParseEndianType, is_special, time_duration_string_to_seconds, time_from_str,
    to_extended_iso_string,
};
use crate::spec_file::analysis::{DetectorAnalysis, DetectorAnalysisResult};
use crate::spec_file::n42::helpers::{format_sci_1_8_upper, trim_xml_ws, xml_value_to_flt};
use crate::string_algo::{icontains, iequals_ascii, istarts_with, parse_float, starts_with, trim};
use crate::xml_dom::{XmlElem, XmlNode};

/// Populates `analysis` from an N42-2006 or N42-2012 `<AnalysisResults>` (or RadSeeker
/// `<RadiationDataAnalysis>`) XML node, optionally using `analysis_parent` to look up sibling
/// `<Algorithm>` metadata (RadSeeker).
pub(crate) fn set_analysis_info_from_n42_with_parent<'a, N: XmlElem<'a>>(
    analysis_node: N,
    analysis_parent: Option<N>,
    analysis: &mut DetectorAnalysis,
) {
    let mut nuc_ana_nodes: Vec<N> = Vec::new();
    if let Some(first) = analysis_node.first_node("NuclideAnalysis") {
        let target = first.name();
        nuc_ana_nodes.extend(analysis_node.children_named(target));
    } else if let Some(first) = analysis_node.first_node("NuclideAnalysisResults") {
        let target = first.name();
        nuc_ana_nodes.extend(analysis_node.children_named(target));
    } else if analysis_node.first_node("Nuclide").is_some() {
        // Special case for RadSeeker
        nuc_ana_nodes.push(analysis_node);
    }

    let first_nuc_ana = nuc_ana_nodes.first().copied();

    for remark_node in analysis_node.children_named("Remark") {
        let mut remark = remark_node.value().to_owned();
        trim(&mut remark);
        if !remark.is_empty() {
            analysis.remarks.push(remark);
        }
    }

    let algo_info_node = analysis_parent.and_then(|p| p.first_node("Algorithm"));

    let algo_name_node = analysis_node
        .first_node("AnalysisAlgorithmName")
        .or_else(|| algo_info_node.and_then(|a| a.first_node("AlgorithmName")));
    analysis.algorithm_name = algo_name_node
        .map(|n| trim_xml_ws(n.value()).to_owned())
        .unwrap_or_default();

    if analysis.algorithm_name.is_empty()
        && let Some(nuc_ana) = first_nuc_ana
        && let Some(att) = nuc_ana.first_attr("AlgorithmName")
    {
        analysis.algorithm_name = att.to_owned();
    }

    let algo_version_node = analysis_node
        .first_node("AnalysisAlgorithmVersion")
        .or_else(|| algo_info_node.and_then(|a| a.first_node("AlgorithmVersion")));
    if let Some(ver) = algo_version_node {
        let val = trim_xml_ws(ver.value());
        if !val.is_empty() {
            analysis
                .algorithm_component_versions
                .push(("main".to_owned(), val.to_owned()));
        }
    }

    // N42-2012 structured <AnalysisAlgorithmVersion> children
    for version_node in analysis_node.children_named("AnalysisAlgorithmVersion") {
        let name = version_node
            .first_node("AnalysisAlgorithmComponentName")
            .map(|n| trim_xml_ws(n.value()).to_owned())
            .unwrap_or_default();
        let version = version_node
            .first_node("AnalysisAlgorithmComponentVersion")
            .map(|n| trim_xml_ws(n.value()).to_owned())
            .unwrap_or_default();
        if !version.is_empty() {
            let final_name = if name.is_empty() {
                "main".to_owned()
            } else {
                name
            };
            analysis
                .algorithm_component_versions
                .push((final_name, version));
        }
    }

    if analysis.algorithm_component_versions.is_empty()
        && let Some(nuc_ana) = first_nuc_ana
        && let Some(ver_att) = nuc_ana.first_attr("AlgorithmVersion")
        && !ver_att.is_empty()
    {
        analysis
            .algorithm_component_versions
            .push(("main".to_owned(), ver_att.to_owned()));
    }

    for (k, v) in &mut analysis.algorithm_component_versions {
        trim(k);
        trim(v);
    }
    analysis
        .algorithm_component_versions
        .retain(|(_, v)| !v.is_empty());

    let algo_creator_node = analysis_node
        .first_node("AnalysisAlgorithmCreatorName")
        .or_else(|| algo_info_node.and_then(|a| a.first_node("AlgorithmVendor")));
    analysis.algorithm_creator = algo_creator_node
        .map(|n| trim_xml_ws(n.value()).to_owned())
        .unwrap_or_default();

    analysis.algorithm_description = analysis_node
        .first_node("AnalysisAlgorithmDescription")
        .map(|n| trim_xml_ws(n.value()).to_owned())
        .unwrap_or_default();

    if analysis.algorithm_description.is_empty()
        && let Some(algo_info) = algo_info_node
    {
        // RadSeeker specific
        let mut desc = String::new();
        if let Some(fw) = algo_info.first_node("FirmwareVersion") {
            let v = trim_xml_ws(fw.value());
            if !v.is_empty() {
                desc.push_str("FirmwareVersion: ");
                desc.push_str(v);
            }
        }
        if let Some(sw) = algo_info.first_node("SoftwareVersion") {
            let v = trim_xml_ws(sw.value());
            if !v.is_empty() {
                if !desc.is_empty() {
                    desc.push_str(", ");
                }
                desc.push_str("SoftwareVersion: ");
                desc.push_str(v);
            }
        }
        for params in algo_info.children_named("Parameters") {
            if let (Some(name), Some(value)) = (
                params.first_attr("ParameterName"),
                params.first_attr("ParameterValue"),
            ) && !name.is_empty()
                && !value.is_empty()
            {
                if !desc.is_empty() {
                    desc.push_str(", ");
                }
                desc.push_str(name);
                desc.push_str(": ");
                desc.push_str(value);
            }
        }
        analysis.algorithm_description = desc;
    }

    if let Some(start_node) = analysis_node.first_node("AnalysisStartDateTime") {
        let s = trim_xml_ws(start_node.value());
        analysis.analysis_start_time = time_from_str(s, DateParseEndianType::MiddleEndianFirst);
    }

    if let Some(dur_node) = analysis_node.first_node("AnalysisComputationDuration") {
        analysis.analysis_computation_duration =
            time_duration_string_to_seconds(trim_xml_ws(dur_node.value()));
    }

    let result_desc_node = analysis_node
        .first_node("AnalysisResultDescription")
        .or_else(|| analysis_node.first_node("ThreatDescription"));
    analysis.algorithm_result_description = result_desc_node
        .map(|n| trim_xml_ws(n.value()).to_owned())
        .unwrap_or_default();

    for nuc_ana_node in nuc_ana_nodes {
        for nuclide_node in nuc_ana_node.children_named("Nuclide") {
            let remark_node = nuclide_node.first_node("Remark");
            let nuclide_name_node = nuclide_node.first_node("NuclideName");
            let nuclide_type_node = nuclide_node.first_node("NuclideType");
            let confidence_node = nuclide_node
                .first_node("NuclideIDConfidenceIndication")
                .or_else(|| nuclide_node.first_node("NuclideIdentificationConfidence"))
                .or_else(|| nuclide_node.first_node("NuclideIDConfidence"))
                .or_else(|| nuclide_node.first_node("NuclideIDConfidenceValue"))
                .or_else(|| nuclide_node.first_node("NuclideIDConfidenceDescription"));
            let id_desc_node = nuclide_node.first_node("NuclideIDConfidenceDescription");
            let position_node = nuclide_node.first_node("SourcePosition");
            let id_indicator_node = nuclide_node.first_node("NuclideIdentifiedIndicator");
            let confidence_value_node = nuclide_node.first_node("NuclideIDConfidenceValue");
            let category_desc_node = nuclide_node.first_node("NuclideCategoryDescription");

            if let Some(ind) = id_indicator_node
                && iequals_ascii(trim_xml_ws(ind.value()), "false")
            {
                continue;
            }

            let mut result = DetectorAnalysisResult::new();
            if let Some(n) = remark_node {
                result.remark = trim_xml_ws(n.value()).to_owned();
            }
            if let Some(n) = nuclide_name_node {
                result.nuclide = trim_xml_ws(n.value()).to_owned();
            }

            if let Some(n) = nuclide_type_node
                && !trim_xml_ws(n.value()).is_empty()
            {
                result.nuclide_type = trim_xml_ws(n.value()).to_owned();
            } else if let Some(n) = category_desc_node
                && !trim_xml_ws(n.value()).is_empty()
            {
                result.nuclide_type = trim_xml_ws(n.value()).to_owned();
            }

            if let Some(n) = confidence_node
                && !trim_xml_ws(n.value()).is_empty()
            {
                result.id_confidence = trim_xml_ws(n.value()).to_owned();
            } else if let Some(n) = confidence_value_node
                && !trim_xml_ws(n.value()).is_empty()
            {
                result.id_confidence = trim_xml_ws(n.value()).to_owned();
            }

            if let Some(nuc_activity_node) = nuclide_node.first_node("NuclideActivityValue")
                && !trim_xml_ws(nuc_activity_node.value()).is_empty()
            {
                let mut activity_units = 1.0e+3_f64;
                if let Some(letters) = nuc_activity_node.first_attr("units")
                    && !letters.is_empty()
                {
                    if istarts_with(letters, "n") {
                        activity_units = 1.0e-9;
                    } else if istarts_with(letters, "u")
                        || istarts_with(letters, "micro")
                        || istarts_with(letters, "\u{00b5}")
                    {
                        activity_units = 1.0e-6;
                    } else if istarts_with(letters, "milli") {
                        activity_units = 1.0e-3;
                    } else if starts_with(letters, "M") || istarts_with(letters, "mega") {
                        activity_units = 1.0e+6;
                    } else if starts_with(letters, "m") {
                        activity_units = 1.0e-3;
                    } else if istarts_with(letters, "b") || istarts_with(letters, "c") {
                        activity_units = 1.0;
                    } else if istarts_with(letters, "k") {
                        activity_units = 1.0e+3;
                    } else if starts_with(letters, "G") || istarts_with(letters, "giga") {
                        activity_units = 1.0e+9;
                    } else {
                        activity_units = 0.0;
                    }

                    let has_b = icontains(letters, "b");
                    let has_c = icontains(letters, "c");
                    if has_c && !has_b {
                        activity_units *= 3.7e+10;
                    } else if !has_b || activity_units == 0.0 {
                        activity_units = 1.0e+3;
                    }
                }

                xml_value_to_flt(Some(nuc_activity_node), &mut result.activity);
                result.activity *= activity_units as f32;
            }

            if let Some(pos) = position_node
                && let Some(loc) = pos.first_node("RelativeLocation")
                && xml_value_to_flt(loc.first_node("DistanceValue"), &mut result.distance)
            {
                result.distance *= 1000.0;
            }

            if let Some(ext) = nuclide_node.first_node("NuclideExtension") {
                if let Some(srt) = ext.first_node("SampleRealTime") {
                    let s = trim_xml_ws(srt.value());
                    if !s.is_empty() {
                        result.real_time = time_duration_string_to_seconds(s);
                    }
                }
                if let Some(det) = ext.first_node("Detector") {
                    result.detector = trim_xml_ws(det.value()).to_owned();
                }
            }

            if let Some(id_desc) = id_desc_node
                && iequals_ascii(trim_xml_ws(id_desc.value()), "Not present")
            {
                continue;
            }

            if result.is_empty() {
                continue;
            }

            analysis.results.push(result);
        }
    }

    for dose_node in analysis_node.children_named("DoseAnalysisResults") {
        let remark_node = dose_node.first_node("Remark");
        let avrg_dose_node = dose_node.first_node("AverageDoseRateValue");
        let total_dose_node = dose_node.first_node("TotalDoseValue");
        let position_node = dose_node.first_node("SourcePosition");

        let mut result = DetectorAnalysisResult::new();
        if let Some(r) = remark_node {
            result.remark = trim_xml_ws(r.value()).to_owned();
        }

        xml_value_to_flt(avrg_dose_node, &mut result.dose_rate);

        if let Some(td_node) = total_dose_node {
            let mut total_dose = 0.0_f32;
            xml_value_to_flt(Some(td_node), &mut total_dose);
            if result.dose_rate > 0.0 && total_dose > 0.0 {
                result.real_time = 3600.0 * total_dose / result.dose_rate;
            } else if total_dose > 0.0 {
                result.dose_rate = total_dose;
            }
        }

        if let Some(pos) = position_node
            && let Some(loc) = pos.first_node("RelativeLocation")
            && xml_value_to_flt(loc.first_node("DistanceValue"), &mut result.distance)
        {
            result.distance *= 1000.0;
        }

        if !result.is_empty() {
            analysis.results.push(result);
        }
    }
}

/// Populates `analysis` from an N42 `<AnalysisResults>` node.
// Ported from: src/SpecFile_n42.cpp:set_analysis_info_from_n42
pub fn set_analysis_info_from_n42(analysis_node: &XmlNode, analysis: &mut DetectorAnalysis) {
    set_analysis_info_from_n42_with_parent(analysis_node, None, analysis);
}

/// Appends an N42-2012 `<AnalysisResults>` element representing `ana` to `rad_instrument_data`.
// Ported from: src/SpecFile_n42.cpp:add_analysis_results_to_2012_N42
pub fn add_analysis_results_to_2012_n42(ana: &DetectorAnalysis, rad_instrument_data: &mut XmlNode) {
    let mut analysis_results = XmlNode::new("AnalysisResults");

    for remark in &ana.remarks {
        if !remark.is_empty() {
            analysis_results.append_child(XmlNode::with_value("Remark", remark.clone()));
        }
    }

    if !is_special(ana.analysis_start_time) {
        let dt = format!("{}Z", to_extended_iso_string(ana.analysis_start_time));
        analysis_results.append_child(XmlNode::with_value("AnalysisStartDateTime", dt));
    }

    if ana.analysis_computation_duration > f32::EPSILON {
        let dur = format!("PT{:.6}S", ana.analysis_computation_duration);
        analysis_results.append_child(XmlNode::with_value("AnalysisComputationDuration", dur));
    }

    if !ana.algorithm_name.is_empty() {
        analysis_results.append_child(XmlNode::with_value(
            "AnalysisAlgorithmName",
            ana.algorithm_name.clone(),
        ));
    }

    if !ana.algorithm_creator.is_empty() {
        analysis_results.append_child(XmlNode::with_value(
            "AnalysisAlgorithmCreatorName",
            ana.algorithm_creator.clone(),
        ));
    }

    if !ana.algorithm_description.is_empty() {
        analysis_results.append_child(XmlNode::with_value(
            "AnalysisAlgorithmDescription",
            ana.algorithm_description.clone(),
        ));
    }

    for (comp_name, comp_version) in &ana.algorithm_component_versions {
        let mut version = XmlNode::new("AnalysisAlgorithmVersion");
        let name = if comp_name.is_empty() {
            "main".to_owned()
        } else {
            comp_name.clone()
        };
        version.append_child(XmlNode::with_value("AnalysisAlgorithmComponentName", name));
        version.append_child(XmlNode::with_value(
            "AnalysisAlgorithmComponentVersion",
            comp_version.clone(),
        ));
        analysis_results.append_child(version);
    }

    if !ana.algorithm_result_description.is_empty() {
        analysis_results.append_child(XmlNode::with_value(
            "AnalysisResultDescription",
            ana.algorithm_result_description.clone(),
        ));
    }

    let mut nuclide_results_idx: Option<usize> = None;

    for result in &ana.results {
        if !result.nuclide.is_empty() {
            let nr_idx = match nuclide_results_idx {
                Some(idx) => idx,
                None => {
                    analysis_results.append_child(XmlNode::new("NuclideAnalysisResults"));
                    let idx = analysis_results.children.len() - 1;
                    nuclide_results_idx = Some(idx);
                    idx
                }
            };

            let mut nuclide_node = XmlNode::new("Nuclide");
            if !result.remark.is_empty() {
                nuclide_node.append_child(XmlNode::with_value("Remark", result.remark.clone()));
            }
            nuclide_node.append_child(XmlNode::with_value("NuclideIdentifiedIndicator", "true"));
            nuclide_node.append_child(XmlNode::with_value("NuclideName", result.nuclide.clone()));

            if result.activity >= 0.0 {
                let mut act_node = XmlNode::with_value(
                    "NuclideActivityValue",
                    format_sci_1_8_upper(f64::from(result.activity / 1000.0)),
                );
                act_node.add_attr("units", "kBq");
                nuclide_node.append_child(act_node);
            }

            if !result.id_confidence.is_empty() {
                if let Some(dummy) = parse_float(&result.id_confidence)
                    && (0.0..=100.0).contains(&dummy)
                {
                    nuclide_node.append_child(XmlNode::with_value(
                        "NuclideIDConfidenceValue",
                        result.id_confidence.clone(),
                    ));
                } else {
                    nuclide_node.append_child(XmlNode::with_value(
                        "NuclideIDConfidenceDescription",
                        result.id_confidence.clone(),
                    ));
                }
            }

            if !result.nuclide_type.is_empty() {
                nuclide_node.append_child(XmlNode::with_value(
                    "NuclideCategoryDescription",
                    result.nuclide_type.clone(),
                ));
            }

            let mut ext_node: Option<XmlNode> = None;
            if result.real_time >= 0.0 {
                let mut ext = XmlNode::new("NuclideExtension");
                ext.append_child(XmlNode::with_value(
                    "SampleRealTime",
                    format!("PT{:.6}S", result.real_time),
                ));
                ext_node = Some(ext);
            }

            if result.distance >= 0.0 {
                let mut source_pos = XmlNode::new("SourcePosition");
                let mut rel_loc = XmlNode::new("RelativeLocation");
                let mut dist = XmlNode::with_value(
                    "DistanceValue",
                    format!("{:.6}", result.distance / 1000.0),
                );
                dist.add_attr("units", "m");
                rel_loc.append_child(dist);
                source_pos.append_child(rel_loc);
                nuclide_node.append_child(source_pos);
            }

            if !result.detector.is_empty() {
                let ext = ext_node.get_or_insert_with(|| XmlNode::new("NuclideExtension"));
                ext.append_child(XmlNode::with_value("Detector", result.detector.clone()));
            }

            if let Some(ext) = ext_node {
                nuclide_node.append_child(ext);
            }

            analysis_results.children[nr_idx].append_child(nuclide_node);
        }

        if result.dose_rate >= 0.0 {
            let mut dose_res = XmlNode::new("DoseAnalysisResults");
            if !result.remark.is_empty() {
                dose_res.append_child(XmlNode::with_value("Remark", result.remark.clone()));
            }
            let mut avg_dose = XmlNode::with_value(
                "AverageDoseRateValue",
                format_sci_1_8_upper(f64::from(result.dose_rate)),
            );
            avg_dose.add_attr("units", "\u{00b5}Sv/h");
            dose_res.append_child(avg_dose);

            if result.real_time > 0.0 {
                let total_dose = f64::from(result.dose_rate) * f64::from(result.real_time) / 3600.0;
                let mut total_node =
                    XmlNode::with_value("TotalDoseValue", format_sci_1_8_upper(total_dose));
                total_node.add_attr("units", "\u{00b5}Sv");
                dose_res.append_child(total_node);
            }

            if result.distance > 0.0 {
                let mut source_pos = XmlNode::new("SourcePosition");
                let mut rel_loc = XmlNode::new("RelativeLocation");
                let mut dist = XmlNode::with_value(
                    "DistanceValue",
                    format!("{:.6}", result.distance / 1000.0),
                );
                dist.add_attr("units", "m");
                rel_loc.append_child(dist);
                source_pos.append_child(rel_loc);
                dose_res.append_child(source_pos);
            }

            analysis_results.append_child(dose_res);
        }
    }

    rad_instrument_data.append_child(analysis_results);
}
