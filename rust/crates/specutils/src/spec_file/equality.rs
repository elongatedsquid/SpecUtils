// Ported from: src/SpecFile.cpp (equal_enough implementations)

#![cfg(feature = "equality-checks")]

use std::cmp::Ordering;
use std::collections::BTreeSet;

use crate::date_time::to_iso_string;
use crate::energy_calibration::EnergyCalibration;
use crate::location::LocationState;
use crate::parse_utils::convert_n42_instrument_type_from_2006_to_2012;
use crate::spec_file::SpecFile;
use crate::spec_file::analysis::{DetectorAnalysis, DetectorAnalysisResult, MultimediaData};
use crate::spec_file::enums::{
    SourceType, derived_data_properties, detector_type_to_string, measurement_properties,
};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{ireplace_all, istarts_with, starts_with, trim, trim_copy};
use crate::{Result, SpecUtilsError};

fn compare_analysis_result(lhs: &DetectorAnalysisResult, rhs: &DetectorAnalysisResult) -> Ordering {
    lhs.remark
        .cmp(&rhs.remark)
        .then_with(|| lhs.nuclide.cmp(&rhs.nuclide))
        .then_with(|| lhs.activity.total_cmp(&rhs.activity))
        .then_with(|| lhs.nuclide_type.cmp(&rhs.nuclide_type))
        .then_with(|| lhs.id_confidence.cmp(&rhs.id_confidence))
        .then_with(|| lhs.distance.total_cmp(&rhs.distance))
        .then_with(|| lhs.dose_rate.total_cmp(&rhs.dose_rate))
        .then_with(|| lhs.real_time.total_cmp(&rhs.real_time))
        .then_with(|| lhs.detector.cmp(&rhs.detector))
}

impl DetectorAnalysisResult {
    /// Checks approximate equality between two [`DetectorAnalysisResult`] values.
    pub fn equal_enough(lhs: &Self, rhs: &Self) -> Result<()> {
        let mut issues = Vec::new();
        if lhs.remark != rhs.remark {
            issues.push(format!(
                "DetectorAnalysisResult remark for LHS ('{}') doesnt match RHS ('{}')",
                lhs.remark, rhs.remark
            ));
        }
        if lhs.nuclide != rhs.nuclide {
            issues.push(format!(
                "DetectorAnalysisResult nuclide for LHS ('{}') doesnt match RHS ('{}')",
                lhs.nuclide, rhs.nuclide
            ));
        }
        if lhs.nuclide_type != rhs.nuclide_type {
            issues.push(format!(
                "DetectorAnalysisResult nuclide type for LHS ('{}') doesnt match RHS ('{}')",
                lhs.nuclide_type, rhs.nuclide_type
            ));
        }
        if lhs.id_confidence != rhs.id_confidence {
            issues.push(format!(
                "DetectorAnalysisResult ID confidence for LHS ('{}') doesnt match RHS ('{}')",
                lhs.id_confidence, rhs.id_confidence
            ));
        }
        if lhs.detector != rhs.detector {
            issues.push(format!(
                "DetectorAnalysisResult detector for LHS ('{}') doesnt match RHS ('{}')",
                lhs.detector, rhs.detector
            ));
        }

        if f64::from((lhs.activity - rhs.activity).abs())
            > 0.0001 * f64::from(lhs.activity.abs().max(rhs.activity.abs()))
        {
            issues.push(format!(
                "DetectorAnalysisResult activity of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.activity, rhs.activity
            ));
        }

        let dist_diff = f64::from((lhs.distance - rhs.distance).abs());
        if dist_diff > 0.001
            && dist_diff > 1.0e-5 * f64::from(lhs.distance.abs().max(rhs.distance.abs()))
        {
            issues.push(format!(
                "DetectorAnalysisResult distance of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.distance, rhs.distance
            ));
        }

        if f64::from((lhs.dose_rate - rhs.dose_rate).abs()) > 0.001 {
            issues.push(format!(
                "DetectorAnalysisResult dose rate of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.dose_rate, rhs.dose_rate
            ));
        }

        if f64::from((lhs.real_time - rhs.real_time).abs()) > 0.001 {
            issues.push(format!(
                "DetectorAnalysisResult dose rate of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.real_time, rhs.real_time
            ));
        }

        if !issues.is_empty() {
            return Err(SpecUtilsError::EqualityCheck(issues.join("\n")));
        }
        Ok(())
    }
}

impl DetectorAnalysis {
    /// Checks approximate equality between two [`DetectorAnalysis`] values.
    pub fn equal_enough(lhs: &Self, rhs: &Self) -> Result<()> {
        let mut issues = Vec::new();
        let mut lhsremarks = Vec::new();
        for r in &lhs.remarks {
            let mut s = r.clone();
            trim(&mut s);
            ireplace_all(&mut s, "  ", " ");
            if !s.is_empty() {
                lhsremarks.push(s);
            }
        }
        let mut rhsremarks = Vec::new();
        for r in &rhs.remarks {
            let mut s = r.clone();
            trim(&mut s);
            ireplace_all(&mut s, "  ", " ");
            if !s.is_empty() {
                rhsremarks.push(s);
            }
        }
        lhsremarks.sort();
        rhsremarks.sort();

        if lhsremarks.len() != rhsremarks.len() {
            issues.push(format!(
                "Number of Analysis remarks for LHS ({}) doesnt match RHS {}",
                lhsremarks.len(),
                rhsremarks.len()
            ));
        }
        for (i, rhsr) in rhsremarks.iter().enumerate() {
            let lhsr = lhsremarks.get(i).map_or("", String::as_str);
            if lhsr != rhsr {
                issues.push(format!(
                    "Analysis remark {i} for LHS ('{lhsr}') doesnt match RHS ('{rhsr}')"
                ));
            }
        }

        let mut lhsap = lhs.algorithm_component_versions.clone();
        let mut rhsap = rhs.algorithm_component_versions.clone();
        if lhsap.len() != rhsap.len() {
            issues.push(format!(
                "Number of analysis algorithm versions for LHS ('{}') doesnt match RHS ('{}')",
                lhsap.len(),
                rhsap.len()
            ));
        } else {
            lhsap.sort();
            rhsap.sort();
            for (l, r) in lhsap.iter().zip(rhsap.iter()) {
                if l.0 != r.0 {
                    issues.push(format!(
                        "Analysis algorithm version component name for LHS ('{}') doesnt match RHS ('{}')",
                        l.0, r.0
                    ));
                }
                if l.1 != r.1 {
                    issues.push(format!(
                        "Analysis algorithm version component version for LHS ('{}') doesnt match RHS ('{}')",
                        l.1, r.1
                    ));
                }
            }
        }

        if lhs.algorithm_name != rhs.algorithm_name {
            issues.push(format!(
                "Analysis algorithm name for LHS ('{}') doesnt match RHS ('{}')",
                lhs.algorithm_name, rhs.algorithm_name
            ));
        }
        if lhs.algorithm_creator != rhs.algorithm_creator {
            issues.push(format!(
                "Analysis algorithm creator for LHS ('{}') doesnt match RHS ('{}')",
                lhs.algorithm_creator, rhs.algorithm_creator
            ));
        }
        if lhs.algorithm_description != rhs.algorithm_description {
            issues.push(format!(
                "Analysis algorithm description for LHS ('{}') doesnt match RHS ('{}')",
                lhs.algorithm_description, rhs.algorithm_description
            ));
        }
        if lhs.analysis_start_time != rhs.analysis_start_time {
            issues.push(format!(
                "Analysis start time for LHS ('{}') doesnt match RHS ('{}')",
                to_iso_string(lhs.analysis_start_time),
                to_iso_string(rhs.analysis_start_time)
            ));
        }
        if (lhs.analysis_computation_duration - rhs.analysis_computation_duration).abs()
            > f32::EPSILON
        {
            issues.push(format!(
                "Analysis duration time for LHS ('{}') doesnt match RHS ('{}')",
                lhs.analysis_computation_duration, rhs.analysis_computation_duration
            ));
        }
        if lhs.algorithm_result_description != rhs.algorithm_result_description {
            issues.push(format!(
                "Analysis algorithm result description for LHS ('{}') doesnt match RHS ('{}')",
                lhs.algorithm_result_description, rhs.algorithm_result_description
            ));
        }

        if lhs.results.len() != rhs.results.len() {
            issues.push(format!(
                "Different number of analysis results for LHS ({}) vs RHS ({})",
                lhs.results.len(),
                rhs.results.len()
            ));
        } else {
            let mut lhsres = lhs.results.clone();
            let mut rhsres = rhs.results.clone();
            lhsres.sort_by(compare_analysis_result);
            rhsres.sort_by(compare_analysis_result);
            for (l, r) in lhsres.iter().zip(rhsres.iter()) {
                if let Err(e) = DetectorAnalysisResult::equal_enough(l, r) {
                    issues.push(e.to_string());
                }
            }
        }

        if !issues.is_empty() {
            return Err(SpecUtilsError::EqualityCheck(issues.join("\n")));
        }
        Ok(())
    }
}

impl MultimediaData {
    /// Checks equality between two [`MultimediaData`] values.
    pub fn equal_enough(lhs: &Self, rhs: &Self) -> Result<()> {
        if lhs.remark != rhs.remark {
            return Err(SpecUtilsError::EqualityCheck(
                "MultimediaData: LHS remark doesnt match RHS".to_owned(),
            ));
        }
        if lhs.descriptions != rhs.descriptions {
            return Err(SpecUtilsError::EqualityCheck(
                "MultimediaData: LHS description doesnt match RHS".to_owned(),
            ));
        }
        if lhs.data != rhs.data {
            return Err(SpecUtilsError::EqualityCheck(
                "MultimediaData: LHS data doesnt match RHS".to_owned(),
            ));
        }
        if lhs.data_encoding != rhs.data_encoding {
            return Err(SpecUtilsError::EqualityCheck(
                "MultimediaData: LHS EncodingType doesnt match RHS".to_owned(),
            ));
        }
        if lhs.capture_start_time != rhs.capture_start_time {
            return Err(SpecUtilsError::EqualityCheck(
                "MultimediaData: LHS Capture Start Time doesnt match RHS".to_owned(),
            ));
        }
        if lhs.file_uri != rhs.file_uri {
            return Err(SpecUtilsError::EqualityCheck(
                "MultimediaData: LHS File URI doesnt match RHS".to_owned(),
            ));
        }
        if lhs.mime_type != rhs.mime_type {
            return Err(SpecUtilsError::EqualityCheck(
                "MultimediaData: LHS Myme Type doesnt match RHS".to_owned(),
            ));
        }
        Ok(())
    }
}

impl Measurement {
    /// Checks approximate equality between two [`Measurement`] objects.
    pub fn equal_enough(lhs: &Self, rhs: &Self) -> Result<()> {
        let mut issues = Vec::new();

        let lt_diff = (f64::from(lhs.live_time) - f64::from(rhs.live_time)).abs();
        if lt_diff > f64::from(lhs.live_time.max(rhs.live_time)) * 1.0e-5 && lt_diff > 1.0e-3 {
            issues.push(format!(
                "Measurement: Live time of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.live_time, rhs.live_time
            ));
        }

        let rt_diff = (f64::from(lhs.real_time) - f64::from(rhs.real_time)).abs();
        if rt_diff > f64::from(lhs.real_time.max(rhs.real_time)) * 1.0e-5 && rt_diff > 1.0e-3 {
            issues.push(format!(
                "Measurement: Real time of LHS ({:.8E}) doesnt match RHS ({:.8E}); diff={rt_diff}",
                lhs.real_time, rhs.real_time
            ));
        }

        if lhs.contained_neutron != rhs.contained_neutron {
            issues.push(format!(
                "Measurement: LHS {} contain neutrons while RHS {}",
                if lhs.contained_neutron {
                    "did"
                } else {
                    "did not"
                },
                if rhs.contained_neutron {
                    "did"
                } else {
                    "did not"
                }
            ));
        }

        if lhs.sample_number != rhs.sample_number {
            issues.push(
                "Measurement: LHS sample number some how didnt equal RHS sample number".to_owned(),
            );
        }

        if lhs.occupied != rhs.occupied {
            issues.push(format!(
                "Measurement: Occupied of LHS ({}) different form RHS ({})",
                lhs.occupied as i32, rhs.occupied as i32
            ));
        }

        if (lhs.gamma_count_sum - rhs.gamma_count_sum).abs()
            > 0.00001 * lhs.gamma_count_sum.abs().max(rhs.gamma_count_sum.abs())
        {
            issues.push(format!(
                "Measurement: Gamma count sum of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.gamma_count_sum, rhs.gamma_count_sum
            ));
        }

        let lhs_nlt = lhs.neutron_live_time();
        let rhs_nlt = rhs.neutron_live_time();
        if (lhs_nlt - rhs_nlt).abs() > 0.001 * lhs_nlt.abs().max(rhs_nlt.abs()) {
            issues.push(format!(
                "Measurement: Neutron live time of LHS ({lhs_nlt:.8E}) doesnt match RHS ({rhs_nlt:.8E})"
            ));
        }

        if (lhs.neutron_counts_sum - rhs.neutron_counts_sum).abs()
            > 0.00001
                * lhs
                    .neutron_counts_sum
                    .abs()
                    .max(rhs.neutron_counts_sum.abs())
        {
            issues.push(format!(
                "Measurement: Neutron count sum of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.neutron_counts_sum, rhs.neutron_counts_sum
            ));
        }

        if lhs.detector_name != rhs.detector_name {
            issues.push(format!(
                "Measurement: Detector name for LHS ('{}') doesnt match RHS ('{}')",
                lhs.detector_name, rhs.detector_name
            ));
        }

        let lhs_desc = trim_copy(&lhs.detector_description);
        let rhs_desc = trim_copy(&rhs.detector_description);
        if lhs_desc != rhs_desc
            && rhs.detector_description != "Gamma and Neutron"
            && format!("NaI, {lhs_desc}") != rhs_desc
            && format!("LaBr3, {lhs_desc}") != rhs_desc
            && format!("unknown, {lhs_desc}") != rhs_desc
        {
            issues.push(format!(
                "Measurement: Detector description for LHS ('{}') doesnt match RHS ('{}')",
                lhs.detector_description, rhs.detector_description
            ));
        }

        if lhs.quality_status != rhs.quality_status {
            issues.push(format!(
                "Measurement: Quality status of LHS ({}) different from RHS ({})",
                lhs.quality_status as i32, rhs.quality_status as i32
            ));
        }

        if lhs.source_type != rhs.source_type {
            issues.push(format!(
                "Measurement: Source type of LHS ({}) different from RHS ({})",
                lhs.source_type as i32, rhs.source_type as i32
            ));
        }

        EnergyCalibration::equal_enough(&lhs.energy_calibration, &rhs.energy_calibration)?;

        let nlhsremarks: BTreeSet<&str> = lhs.remarks.iter().map(String::as_str).collect();
        let nrhsremarks: BTreeSet<&str> = rhs.remarks.iter().map(String::as_str).collect();
        if nlhsremarks.len() != nrhsremarks.len() {
            issues.push(format!(
                "Measurement: Number of remarks in LHS ({}) doesnt match RHS ({}) for sample {}, det '{}'",
                nlhsremarks.len(),
                nrhsremarks.len(),
                lhs.sample_number,
                lhs.detector_name
            ));
        }
        for &r in &nrhsremarks {
            if !nlhsremarks.contains(r) {
                issues.push(format!("Measurement: Remark in RHS, but not LHS: {r}"));
            }
        }
        for &r in &nlhsremarks {
            if !nrhsremarks.contains(r) {
                issues.push(format!(
                    "Measurement: Remark in LHS, but not RHS: remark='{r}'"
                ));
            }
        }

        let lhswarns: BTreeSet<&str> = lhs.parse_warnings.iter().map(String::as_str).collect();
        let rhswarns: BTreeSet<&str> = rhs.parse_warnings.iter().map(String::as_str).collect();
        if lhswarns.len() != rhswarns.len() {
            issues.push(format!(
                "Measurement: Number of parse warnings in LHS ({}) doesnt match RHS ({})",
                lhswarns.len(),
                rhswarns.len()
            ));
        }
        for &w in &lhswarns {
            if !rhswarns.contains(w) {
                issues.push(format!(
                    "Measurement: Parse warning in LHS, but not RHS: {w}"
                ));
            }
        }
        for &w in &rhswarns {
            if !lhswarns.contains(w) {
                issues.push(format!(
                    "Measurement: Parse warning in RHS, but not LHS: {w}"
                ));
            }
        }

        if lhs.start_time != rhs.start_time {
            let tdiff = (lhs.start_time.0 as i128 - rhs.start_time.0 as i128).abs();
            if tdiff > 1_000_000 {
                issues.push(format!(
                    "Measurement: Start time for LHS ({}) doesnt match RHS ({})",
                    to_iso_string(lhs.start_time),
                    to_iso_string(rhs.start_time)
                ));
            }
        }

        match (&lhs.gamma_counts, &rhs.gamma_counts) {
            (Some(lgc), Some(rgc)) => {
                if lgc.len() != rgc.len() {
                    issues.push(format!(
                        "Measurement: Number of gamma channels of LHS ({}) doesnt match RHS ({})",
                        lgc.len(),
                        rgc.len()
                    ));
                } else {
                    let mut nwarn = 0usize;
                    for (i, (&a, &b)) in lgc.iter().zip(rgc.iter()).enumerate() {
                        if f64::from((a - b).abs()) > 1.0e-6 * f64::from(a.abs().max(b.abs())) {
                            nwarn += 1;
                            if nwarn == 5 {
                                issues.push(
                                    "Measurement: There are additional channel that doesnt match, but error messages will be suppressed."
                                        .to_owned(),
                                );
                                break;
                            } else if nwarn < 5 {
                                issues.push(format!(
                                    "Measurement: Counts in gamma channel {i} of LHS ({a:.8E}) doesnt match RHS ({b:.8E})"
                                ));
                            }
                        }
                    }
                }
            }
            (None, None) => {}
            (l, r) => {
                issues.push(format!(
                    "Measurement: Gamma counts availability for LHS ({}) doesnt match RHS ({})",
                    if l.is_none() { "missing" } else { "available" },
                    if r.is_none() { "missing" } else { "available" }
                ));
            }
        }

        if lhs.neutron_counts.len() != rhs.neutron_counts.len() {
            issues.push(format!(
                "Measurement: Number of neutron channels of LHS ({}) doesnt match RHS ({})",
                lhs.neutron_counts.len(),
                rhs.neutron_counts.len()
            ));
        } else {
            for (i, (&a, &b)) in lhs
                .neutron_counts
                .iter()
                .zip(rhs.neutron_counts.iter())
                .enumerate()
            {
                if f64::from((a - b).abs()) > 0.0001 * f64::from(a.abs().max(b.abs())) {
                    issues.push(format!(
                        "Measurement: Counts in neutron channel {i} of LHS ({a:.8E}) doesnt match RHS ({b:.8E})"
                    ));
                }
            }
        }

        if trim_copy(&lhs.title) != trim_copy(&rhs.title) {
            issues.push(format!(
                "Measurement: Title for LHS ('{}') doesnt match RHS ('{}')",
                lhs.title, rhs.title
            ));
        }

        let mut ldp = lhs.derived_data_properties;
        let mut rdp = rhs.derived_data_properties;
        if ldp != rdp {
            if rhs.source_type == SourceType::Background {
                rdp |= derived_data_properties::IS_BACKGROUND;
            }
            if lhs.source_type == SourceType::Background {
                ldp |= derived_data_properties::IS_BACKGROUND;
            }
        }
        if ldp != rdp {
            issues.push(format!(
                "Measurement: Derived data flags for LHS (0x{:x}) doesnt match RHS (0x{:x})",
                lhs.derived_data_properties, rhs.derived_data_properties
            ));
        }

        let max_dose = lhs.dose_rate.max(rhs.dose_rate);
        if (lhs.dose_rate >= 0.0) != (rhs.dose_rate >= 0.0)
            || (lhs.dose_rate >= 0.0
                && f64::from((lhs.dose_rate - rhs.dose_rate).abs()) > 1.0e-6 * f64::from(max_dose))
        {
            issues.push(format!(
                "Measurement: The dose rate of LHS is {} while RHS is {}",
                lhs.dose_rate, rhs.dose_rate
            ));
        }

        if (lhs.exposure_rate >= 0.0) != (rhs.exposure_rate >= 0.0)
            || (lhs.exposure_rate >= 0.0
                && f64::from((lhs.exposure_rate - rhs.exposure_rate).abs()) > 1.0e-5)
        {
            issues.push(format!(
                "Measurement: The exposure rate of LHS is {} while RHS is {}",
                lhs.exposure_rate, rhs.exposure_rate
            ));
        }

        if lhs.pcf_tag != rhs.pcf_tag {
            issues.push(format!(
                "Measurement: The PCF tag of LHS is '{}' while RHS is '{}'",
                lhs.pcf_tag as char, rhs.pcf_tag
            ));
        }

        match (&lhs.location, &rhs.location) {
            (Some(ll), Some(rl)) => {
                if let Err(e) = LocationState::equal_enough(ll, rl) {
                    issues.push(e.to_string());
                }
            }
            (None, None) => {}
            (Some(_), None) => {
                issues.push("Measurement: The LHS LocationState info, but RHS does not.".to_owned())
            }
            (None, Some(_)) => {
                issues.push("Measurement: The RHS LocationState info, but LHS does not.".to_owned())
            }
        }

        if !issues.is_empty() {
            return Err(SpecUtilsError::EqualityCheck(issues.join("\n")));
        }
        Ok(())
    }
}

impl SpecFile {
    /// Checks approximate equality between two [`SpecFile`] instances.
    pub fn equal_enough(lhs: &Self, rhs: &Self) -> Result<()> {
        let mut issues = Vec::new();

        let lt_diff = (f64::from(lhs.gamma_live_time) - f64::from(rhs.gamma_live_time)).abs();
        if lt_diff > f64::from(lhs.gamma_live_time.max(rhs.gamma_live_time)) * 1.0e-5
            && lt_diff > 1.0e-3
        {
            issues.push(format!(
                "SpecFile: Live time of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.gamma_live_time, rhs.gamma_live_time
            ));
        }

        let rt_diff = (f64::from(lhs.gamma_real_time) - f64::from(rhs.gamma_real_time)).abs();
        if rt_diff > f64::from(lhs.gamma_real_time.max(rhs.gamma_real_time)) * 1.0e-5
            && rt_diff > 1.0e-3
        {
            issues.push(format!(
                "SpecFile: Real time of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.gamma_real_time, rhs.gamma_real_time
            ));
        }

        let gsum_diff = (lhs.gamma_count_sum - rhs.gamma_count_sum).abs();
        let max_gsum = lhs.gamma_count_sum.abs().max(rhs.gamma_count_sum.abs());
        if gsum_diff > 0.1 || gsum_diff > 1.0e-6 * max_gsum {
            issues.push(format!(
                "SpecFile: Gamma sum of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.gamma_count_sum, rhs.gamma_count_sum
            ));
        }

        if (lhs.neutron_counts_sum - rhs.neutron_counts_sum).abs() > 0.01 {
            issues.push(format!(
                "SpecFile: Neutron sum of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.neutron_counts_sum, rhs.neutron_counts_sum
            ));
        }

        if lhs.filename != rhs.filename {
            issues.push(format!(
                "SpecFile: Filename of LHS ({}) doenst match RHS ({})",
                lhs.filename, rhs.filename
            ));
        }

        if lhs.detector_names.len() != rhs.detector_names.len() {
            issues.push(format!(
                "SpecFile: Number of detector names of LHS ({}: {:?}) doesnt match RHS ({}: {:?})",
                lhs.detector_names.len(),
                lhs.detector_names,
                rhs.detector_names.len(),
                rhs.detector_names
            ));
        } else {
            let lset: BTreeSet<&str> = lhs.detector_names.iter().map(String::as_str).collect();
            let rset: BTreeSet<&str> = rhs.detector_names.iter().map(String::as_str).collect();
            if lset != rset {
                issues.push(format!(
                    "SpecFile: Detector names do not match for LHS ({lset:?}) and RHS ({rset:?})"
                ));
            }
        }

        if lhs.detector_numbers.len() != rhs.detector_numbers.len()
            || lhs.detector_numbers.len() != lhs.detector_names.len()
        {
            issues.push("SpecFile: Improper number of detector numbers - wtf".to_owned());
        }

        if lhs.gamma_detector_names.len() != rhs.gamma_detector_names.len() {
            issues.push(format!(
                "SpecFile: Number of gamma detector names of LHS ({}) doesnt match RHS ({})",
                lhs.gamma_detector_names.len(),
                rhs.gamma_detector_names.len()
            ));
        } else {
            let lset: BTreeSet<&str> = lhs
                .gamma_detector_names
                .iter()
                .map(String::as_str)
                .collect();
            let rset: BTreeSet<&str> = rhs
                .gamma_detector_names
                .iter()
                .map(String::as_str)
                .collect();
            if lset != rset {
                issues.push("SpecFile: Gamma detector names dont match for LHS and RHS".to_owned());
            }
        }

        if lhs.neutron_detector_names.len() != rhs.neutron_detector_names.len() {
            issues.push(format!(
                "SpecFile: Number of neutron detector names of LHS ({}) doesnt match RHS ({})",
                lhs.neutron_detector_names.len(),
                rhs.neutron_detector_names.len()
            ));
        } else {
            let lset: BTreeSet<&str> = lhs
                .neutron_detector_names
                .iter()
                .map(String::as_str)
                .collect();
            let rset: BTreeSet<&str> = rhs
                .neutron_detector_names
                .iter()
                .map(String::as_str)
                .collect();
            if lset != rset {
                issues
                    .push("SpecFile: Neutron detector names dont match for LHS and RHS".to_owned());
            }
        }

        if lhs.lane_number != rhs.lane_number {
            issues.push(format!(
                "SpecFile: Lane number of LHS ({}) doesnt match RHS ({})",
                lhs.lane_number, rhs.lane_number
            ));
        }

        if lhs.measurement_location_name != rhs.measurement_location_name {
            issues.push(format!(
                "SpecFile: Measurement location name of LHS ('{}') doesnt match RHS ('{}')",
                lhs.measurement_location_name, rhs.measurement_location_name
            ));
        }

        if lhs.inspection != rhs.inspection {
            issues.push(format!(
                "SpecFile: Inspection of LHS ('{}') doesnt match RHS ('{}')",
                lhs.inspection, rhs.inspection
            ));
        }

        let mut left_op = lhs.measurement_operator.clone();
        let mut right_op = rhs.measurement_operator.clone();
        ireplace_all(&mut left_op, "\t", " ");
        ireplace_all(&mut left_op, "  ", " ");
        trim(&mut left_op);
        ireplace_all(&mut right_op, "\t", " ");
        ireplace_all(&mut right_op, "  ", " ");
        trim(&mut right_op);
        if left_op != right_op {
            issues.push(format!(
                "SpecFile: Measurement operator of LHS ('{}') doesnt match RHS ('{}')",
                lhs.measurement_operator, rhs.measurement_operator
            ));
        }

        if lhs.sample_numbers != rhs.sample_numbers {
            issues.push(format!(
                "SpecFile: Sample numbers of LHS ({:?}) and RHS ({:?}) doesnt match",
                lhs.sample_numbers, rhs.sample_numbers
            ));
        }

        if lhs.detector_type != rhs.detector_type {
            issues.push(format!(
                "SpecFile: LHS detector type ({} - {}) doesnt match RHS ({} - {})",
                lhs.detector_type as i32,
                detector_type_to_string(lhs.detector_type),
                rhs.detector_type as i32,
                detector_type_to_string(rhs.detector_type)
            ));
        }

        if convert_n42_instrument_type_from_2006_to_2012(&lhs.instrument_type)
            != convert_n42_instrument_type_from_2006_to_2012(&rhs.instrument_type)
        {
            issues.push(format!(
                "SpecFile: Instrument type of LHS ('{}') doesnt match RHS ('{}')",
                lhs.instrument_type, rhs.instrument_type
            ));
        }

        if lhs.manufacturer != rhs.manufacturer {
            issues.push(format!(
                "SpecFile: Manufacturer of LHS ('{}') doesnt match RHS ('{}')",
                lhs.manufacturer, rhs.manufacturer
            ));
        }
        if lhs.instrument_model != rhs.instrument_model {
            issues.push(format!(
                "SpecFile: Instrument model of LHS ('{}') doesnt match RHS ('{}')",
                lhs.instrument_model, rhs.instrument_model
            ));
        }
        if lhs.instrument_id != rhs.instrument_id {
            issues.push(format!(
                "SpecFile: Instrument ID model of LHS ('{}') doesnt match RHS ('{}')",
                lhs.instrument_id, rhs.instrument_id
            ));
        }

        if (lhs.mean_latitude - rhs.mean_latitude).abs() > 1.0e-6 {
            issues.push(format!(
                "SpecFile: Mean latitude of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.mean_latitude, rhs.mean_latitude
            ));
        }
        if (lhs.mean_longitude - rhs.mean_longitude).abs() > 1.0e-6 {
            issues.push(format!(
                "SpecFile: Mean longitude of LHS ({:.8E}) doesnt match RHS ({:.8E})",
                lhs.mean_longitude, rhs.mean_longitude
            ));
        }

        if lhs.properties_flags != rhs.properties_flags {
            let mut bits = Vec::new();
            for (flag, label) in [
                (
                    measurement_properties::PASSTHROUGH_OR_SEARCH_MODE,
                    "kPassthroughOrSearchMode",
                ),
                (
                    measurement_properties::HAS_COMMON_BINNING,
                    "kHasCommonBinning",
                ),
                (
                    measurement_properties::REBINNED_TO_COMMON_BINNING,
                    "kRebinnedToCommonBinning",
                ),
                (
                    measurement_properties::ALL_SPECTRA_SAME_NUMBER_CHANNELS,
                    "kAllSpectraSameNumberChannels",
                ),
                (
                    measurement_properties::NOT_TIME_SORTED_ORDER,
                    "kNotTimeSortedOrder",
                ),
                (
                    measurement_properties::NOT_SAMPLE_DETECTOR_TIME_SORTED,
                    "kNotSampleDetectorTimeSorted",
                ),
                (
                    measurement_properties::NOT_UNIQUE_SAMPLE_DETECTOR_NUMBERS,
                    "kNotUniqueSampleDetectorNumbers",
                ),
            ] {
                if (lhs.properties_flags & flag) != (rhs.properties_flags & flag) {
                    let side = if (lhs.properties_flags & flag) != 0 {
                        "LHS"
                    } else {
                        "RHS"
                    };
                    bits.push(format!("{side} has {label}"));
                }
            }
            issues.push(format!(
                "SpecFile: Properties flags of LHS ({:x}) doesnt match RHS ({:x}) (Failing bits: {})",
                lhs.properties_flags,
                rhs.properties_flags,
                bits.join(", ")
            ));
        }

        for &sample in &lhs.sample_numbers {
            for detname in &lhs.detector_names {
                let lptr = lhs.measurement(sample, detname);
                let rptr = rhs.measurement(sample, detname);
                match (lptr, rptr) {
                    (Some(lm), Some(rm)) => {
                        if let Err(e) = Measurement::equal_enough(lm, rm) {
                            for line in e.to_string().lines() {
                                issues.push(format!(
                                    "SpecFile: Sample {sample}, Detector name {detname}: {line}"
                                ));
                            }
                        }
                    }
                    (None, None) => {}
                    (l, r) => {
                        issues.push(format!(
                            "SpecFile: Measurement availability for LHS ({}) doesnt match RHS ({}) for sample {sample} and detector name {detname}",
                            if l.is_none() { "missing" } else { "available" },
                            if r.is_none() { "missing" } else { "available" }
                        ));
                    }
                }
            }
        }

        if lhs.detectors_analysis.is_some() != rhs.detectors_analysis.is_some() {
            issues.push(format!(
                "SpecFile: Detector analysis avaialblity for LHS ({}) doesnt match RHS ({})",
                if lhs.detectors_analysis.is_none() {
                    "missing"
                } else {
                    "available"
                },
                if rhs.detectors_analysis.is_none() {
                    "missing"
                } else {
                    "available"
                }
            ));
        }

        let norm_remarks = |list: &[String]| -> Vec<String> {
            let mut out = Vec::new();
            for r in list {
                let mut s = r.clone();
                while s.contains("  ") {
                    ireplace_all(&mut s, "  ", " ");
                }
                if !starts_with(&s, "N42 file created by") {
                    out.push(trim_copy(&s));
                }
            }
            out
        };
        let lrems = norm_remarks(&lhs.remarks);
        let rrems = norm_remarks(&rhs.remarks);
        for rem in &rrems {
            if !lrems.contains(rem) {
                issues.push(format!("SpecFile: RHS contains remark LHS doesnt: '{rem}'"));
            }
        }
        for rem in &lrems {
            if !rrems.contains(rem) {
                issues.push(format!("SpecFile: LHS contains remark RHS doesnt: '{rem}'"));
            }
        }

        let norm_warns = |list: &[String]| -> Vec<String> {
            list.iter()
                .map(|r| {
                    let mut s = r.clone();
                    while s.contains("  ") {
                        ireplace_all(&mut s, "  ", " ");
                    }
                    s
                })
                .collect()
        };
        let lwarns = norm_warns(&lhs.parse_warnings);
        let rwarns = norm_warns(&rhs.parse_warnings);
        for w in &rwarns {
            if !lwarns.contains(w) {
                issues.push(format!(
                    "SpecFile: RHS contains parse warning LHS doesnt: {w}"
                ));
            }
        }
        for w in &lwarns {
            if !rwarns.contains(w) {
                issues.push(format!(
                    "SpecFile: LHS contains parse warning RHS doesnt: {w}"
                ));
            }
        }

        let norm_comp = |list: &[(String, String)]| -> Vec<(String, String)> {
            list.iter()
                .filter(|(n, _)| {
                    n != "InterSpec"
                        && n != "InterSpecN42Serialization"
                        && n != "Software"
                        && !istarts_with(n, "Original Software")
                })
                .map(|(n, v)| (trim_copy(n), trim_copy(v)))
                .collect()
        };
        let lcomp = norm_comp(&lhs.component_versions);
        let rcomp = norm_comp(&rhs.component_versions);
        for c in &rcomp {
            if !lcomp.contains(c) {
                issues.push(format!(
                    "SpecFile: RHS contains component LHS doesnt: {{'{}', '{}'}}",
                    c.0, c.1
                ));
            }
        }
        for c in &lcomp {
            if !rcomp.contains(c) {
                issues.push(format!(
                    "SpecFile: LHS contains component RHS doesnt: {{'{}', '{}'}}",
                    c.0, c.1
                ));
            }
        }

        if let (Some(la), Some(ra)) = (&lhs.detectors_analysis, &rhs.detectors_analysis)
            && let Err(e) = DetectorAnalysis::equal_enough(la, ra)
        {
            issues.push(e.to_string());
        }

        if lhs.multimedia_data.len() != rhs.multimedia_data.len() {
            issues.push(format!(
                "LHS has {} multimedia entries, but RHS has {}",
                lhs.multimedia_data.len(),
                rhs.multimedia_data.len()
            ));
        } else {
            for (i, (lm, rm)) in lhs
                .multimedia_data
                .iter()
                .zip(rhs.multimedia_data.iter())
                .enumerate()
            {
                if let Err(e) = MultimediaData::equal_enough(lm, rm) {
                    issues.push(format!(
                        "Mulimedia entry {i} does not match between LHS and RHS: {e}"
                    ));
                }
            }
        }

        if !issues.is_empty() {
            return Err(SpecUtilsError::EqualityCheck(issues.join("\n")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Arc;

    use crate::date_time::TimePoint;
    use crate::spec_file::SpecFile;
    use crate::spec_file::analysis::{
        DetectorAnalysis, DetectorAnalysisResult, MultimediaData, MultimediaEncodingType,
    };
    use crate::spec_file::enums::ParserType;
    use crate::spec_file::measurement::Measurement;

    #[test]
    fn equal_enough_specfile_and_mutated_diffs() -> crate::Result<()> {
        let mut a = SpecFile::new();
        assert!(a.load_file(
            "/home/malte/SpecUtils/unit_tests/test_data/spectra/Mn56_DetX_Shielded.n42",
            ParserType::Auto,
            "Mn56_DetX_Shielded.n42",
        ));

        let mut buf = Vec::new();
        assert!(a.write_2012_n42(&mut buf));
        let mut b = SpecFile::new();
        assert!(b.load_from_n42(&mut Cursor::new(buf.as_slice())));
        b.set_filename(a.filename().to_owned());

        // Equal after N42-2012 round-trip
        SpecFile::equal_enough(&a, &b)?;

        // Mutated manufacturer is caught
        let mut c = b.clone();
        c.set_manufacturer("OtherVendor");
        assert!(SpecFile::equal_enough(&a, &c).is_err());

        // Mutated measurement counts are caught
        let mut m1 = a.measurement_at_index(0)?.as_ref().clone();
        let mut m2 = m1.clone();
        Measurement::equal_enough(&m1, &m2)?;
        let mut counts = m1
            .gamma_counts()
            .map(|c| c.as_ref().clone())
            .unwrap_or_default();
        if let Some(first) = counts.first_mut() {
            *first += 500.0;
        }
        m2.set_gamma_counts(Some(Arc::new(counts)), m1.live_time(), m1.real_time());
        assert!(Measurement::equal_enough(&m1, &m2).is_err());
        m1.set_title("DifferentTitle");
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        Ok(())
    }

    #[test]
    fn equal_enough_analysis_and_multimedia() -> crate::Result<()> {
        let mut r1 = DetectorAnalysisResult::new();
        r1.nuclide = "Cs137".to_owned();
        r1.nuclide_type = "Industrial".to_owned();
        r1.id_confidence = "High".to_owned();
        r1.detector = "Det1".to_owned();
        r1.remark = "ok".to_owned();
        r1.activity = 100.0;
        r1.distance = 2.0;
        r1.dose_rate = 0.5;
        r1.real_time = 60.0;

        let mut r2 = r1.clone();
        DetectorAnalysisResult::equal_enough(&r1, &r2)?;
        r2.activity = 150.0;
        r2.nuclide = "Co60".to_owned();
        assert!(DetectorAnalysisResult::equal_enough(&r1, &r2).is_err());

        let mut a1 = DetectorAnalysis::new();
        a1.algorithm_name = "Algo".to_owned();
        a1.algorithm_creator = "Vendor".to_owned();
        a1.algorithm_description = "Desc".to_owned();
        a1.remarks.push("hello  world".to_owned());
        a1.results.push(r1);
        let mut a2 = a1.clone();
        DetectorAnalysis::equal_enough(&a1, &a2)?;
        a2.algorithm_name = "Other".to_owned();
        assert!(DetectorAnalysis::equal_enough(&a1, &a2).is_err());

        let mm1 = MultimediaData {
            remark: "ok".to_owned(),
            descriptions: "photo".to_owned(),
            data: vec![1, 2, 3, 4],
            data_encoding: MultimediaEncodingType::BinaryBase64,
            capture_start_time: TimePoint::from_micros(1_000_000),
            file_uri: "img.jpg".to_owned(),
            mime_type: "image/jpeg".to_owned(),
        };
        let mut mm2 = mm1.clone();
        MultimediaData::equal_enough(&mm1, &mm2)?;
        mm2.mime_type = "image/png".to_owned();
        assert!(MultimediaData::equal_enough(&mm1, &mm2).is_err());

        Ok(())
    }
}
