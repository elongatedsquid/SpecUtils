// Ported from: src/SpecFile.cpp (cleanup, sample numbering, detector type, UUID, summing)

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Seek, SeekFrom};
use std::sync::Arc;

use crate::date_time::{
    DateParseEndianType, TimePoint, is_special, time_from_string, to_iso_string,
};
use crate::energy_calibration::{
    EnergyCalType, EnergyCalibration, energy_cal_from_calp_file, rebin_by_lower_edge,
};
use crate::parse_utils::{valid_latitude, valid_longitude};
use crate::spec_file::SpecFile;
use crate::spec_file::analysis::DetectorAnalysisResult;
use crate::spec_file::boost_hash::hash_combine;
use crate::spec_file::enums::{
    DetectorType, SourceType, cleanup_flags, derived_data_properties, measurement_properties,
};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    contains, icontains, iends_with, iequals_ascii, ireplace_all, istarts_with,
    levenshtein_distance, trim,
};
use crate::{Result, SpecUtilsError};

pub(crate) fn is_sum_of_other_detectors_only(m: &Measurement) -> bool {
    m.derived_data_properties
        == (derived_data_properties::IS_DERIVED | derived_data_properties::SUM_OF_OTHER_DETECTORS)
}

pub(crate) fn compare_by_derived_sample_det_time(lhs: &Measurement, rhs: &Measurement) -> Ordering {
    let lhs_not_derived = lhs.derived_data_properties == 0;
    let rhs_not_derived = rhs.derived_data_properties == 0;
    if lhs_not_derived != rhs_not_derived {
        // Non-derived sorts before derived (lhs_not_derived > rhs_not_derived)
        return if lhs_not_derived {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    lhs.sample_number
        .cmp(&rhs.sample_number)
        .then_with(|| lhs.detector_number.cmp(&rhs.detector_number))
        .then_with(|| lhs.start_time.cmp(&rhs.start_time))
        .then_with(|| lhs.source_type.cmp(&rhs.source_type))
}

fn comp_by_start_time_source(lhs: &Measurement, rhs: &Measurement) -> Ordering {
    let left = lhs.start_time;
    let right = rhs.start_time;
    if left == right {
        return lhs.source_type.cmp(&rhs.source_type);
    }
    let left_special = is_special(left);
    let right_special = is_special(right);
    if left_special != right_special {
        return if left_special {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    left.cmp(&right)
}

impl SpecFile {
    /// Checks if the combination of sample number and detector-number uniquely specifies a
    /// measurement and all measurements sharing a sample number have the same start time.
    pub fn has_unique_sample_and_detector_numbers(&self) -> bool {
        let mut sample_to_dets: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
        let mut sample_to_times: BTreeMap<i32, BTreeSet<TimePoint>> = BTreeMap::new();
        for m in &self.measurements {
            let dets = sample_to_dets.entry(m.sample_number).or_default();
            if dets.contains(&m.detector_number) {
                return false;
            }
            dets.push(m.detector_number);

            let times = sample_to_times.entry(m.sample_number).or_default();
            if !is_special(m.start_time) {
                times.insert(m.start_time);
            }
            if times.len() > 1 {
                return false;
            }
        }
        true
    }

    /// Assigns sample numbers based on measurement start times.
    pub fn set_sample_numbers_by_time_stamp(
        &mut self,
        sort_meas_types_separately: bool,
        force_unique: bool,
    ) {
        if self.measurements.is_empty() {
            return;
        }

        if self.measurements.len() > 500 || force_unique {
            let mut sorted_calibration: Vec<usize> = Vec::new();
            let mut sorted_background: Vec<usize> = Vec::new();
            let mut sorted_foreground: Vec<usize> = Vec::new();
            let mut sorted_derived: Vec<usize> = Vec::new();

            for (idx, m) in self.measurements.iter().enumerate() {
                if m.derived_data_properties != 0 && !is_sum_of_other_detectors_only(m) {
                    sorted_derived.push(idx);
                    continue;
                }
                if !sort_meas_types_separately {
                    sorted_foreground.push(idx);
                    continue;
                }
                match m.source_type {
                    SourceType::IntrinsicActivity | SourceType::Calibration => {
                        sorted_calibration.push(idx);
                    }
                    SourceType::Background => sorted_background.push(idx),
                    SourceType::Foreground | SourceType::Unknown => sorted_foreground.push(idx),
                }
            }

            let cmp = |&a: &usize, &b: &usize| {
                comp_by_start_time_source(&self.measurements[a], &self.measurements[b])
            };
            sorted_calibration.sort_by(cmp);
            sorted_background.sort_by(cmp);
            sorted_foreground.sort_by(cmp);
            sorted_derived.sort_by(cmp);

            let mut sorted_indices = Vec::with_capacity(self.measurements.len());
            sorted_indices.extend(sorted_calibration);
            sorted_indices.extend(sorted_background);
            sorted_indices.extend(sorted_foreground);
            sorted_indices.extend(sorted_derived);

            let mut sample_num = 1i32;
            let mut start = 0usize;
            while start < sorted_indices.len() {
                let start_time = self.measurements[sorted_indices[start]].start_time;
                let start_occ = self.measurements[sorted_indices[start]].occupied;
                let mut end = start;
                while end < sorted_indices.len()
                    && self.measurements[sorted_indices[end]].start_time == start_time
                    && self.measurements[sorted_indices[end]].occupied == start_occ
                {
                    end += 1;
                }

                let mut detectors: BTreeMap<String, i32> = BTreeMap::new();
                for &idx in &sorted_indices[start..end] {
                    let det_name = self.measurements[idx].detector_name.clone();
                    let delta = match detectors.get_mut(&det_name) {
                        Some(d) => {
                            *d += 1;
                            *d
                        }
                        None => {
                            detectors.insert(det_name, 0);
                            0
                        }
                    };
                    Arc::make_mut(&mut self.measurements[idx]).sample_number = sample_num + delta;
                }

                let largest_delta = detectors.values().copied().max().unwrap_or(0);
                sample_num += largest_delta + 1;
                start = end;
            }
        } else {
            let mut time_meas_map: BTreeMap<TimePoint, BTreeMap<i32, Vec<usize>>> = BTreeMap::new();
            let mut intrinsics: BTreeMap<i32, Vec<usize>> = BTreeMap::new();
            let mut derived_data: BTreeMap<i32, Vec<usize>> = BTreeMap::new();
            let mut invalid_times: BTreeMap<i32, Vec<usize>> = BTreeMap::new();

            for (idx, m) in self.measurements.iter().enumerate() {
                let detnum = m.detector_number;
                if m.derived_data_properties != 0 && !is_sum_of_other_detectors_only(m) {
                    derived_data.entry(detnum).or_default().push(idx);
                } else if !sort_meas_types_separately {
                    if is_special(m.start_time) {
                        invalid_times.entry(detnum).or_default().push(idx);
                    } else {
                        time_meas_map
                            .entry(m.start_time)
                            .or_default()
                            .entry(detnum)
                            .or_default()
                            .push(idx);
                    }
                } else if m.source_type == SourceType::IntrinsicActivity {
                    intrinsics.entry(detnum).or_default().push(idx);
                } else if is_special(m.start_time) {
                    invalid_times.entry(detnum).or_default().push(idx);
                } else {
                    time_meas_map
                        .entry(m.start_time)
                        .or_default()
                        .entry(detnum)
                        .or_default()
                        .push(idx);
                }
            }

            let year_us: i64 = 365 * 24 * 60 * 60 * 1_000_000;
            let first_t = time_meas_map.keys().next().copied().unwrap_or_default().0;
            let last_t = time_meas_map
                .keys()
                .next_back()
                .copied()
                .unwrap_or_default()
                .0;

            let intrinsics_time = TimePoint(first_t.saturating_sub(year_us));
            let invalids_time = TimePoint(last_t.saturating_add(year_us));
            let derived_time = TimePoint(last_t.saturating_add(2 * year_us));

            for (det, vec) in intrinsics {
                time_meas_map
                    .entry(intrinsics_time)
                    .or_default()
                    .entry(det)
                    .or_default()
                    .extend(vec);
            }
            for (det, vec) in invalid_times {
                time_meas_map
                    .entry(invalids_time)
                    .or_default()
                    .entry(det)
                    .or_default()
                    .extend(vec);
            }
            for (det, vec) in derived_data {
                time_meas_map
                    .entry(derived_time)
                    .or_default()
                    .entry(det)
                    .or_default()
                    .extend(vec);
            }

            let mut sample = 1i32;
            for measmap in time_meas_map.values() {
                let nsamples = measmap.values().map(Vec::len).max().unwrap_or(0);
                for i in 0..nsamples {
                    for indices in measmap.values() {
                        if let Some(&idx) = indices.get(i) {
                            Arc::make_mut(&mut self.measurements[idx]).sample_number = sample;
                        }
                    }
                    sample += 1;
                }
            }
        }

        self.measurements
            .sort_by(|a, b| compare_by_derived_sample_det_time(a, b));
    }

    /// Ensures unique `(sample_number, detector_name)` combinations and normalizes sample numbers.
    pub fn ensure_unique_sample_numbers(&mut self) {
        if self.has_unique_sample_and_detector_numbers() {
            self.measurements
                .sort_by(|a, b| compare_by_derived_sample_det_time(a, b));
        } else {
            self.set_sample_numbers_by_time_stamp(true, false);
        }

        let mut sample_numbers = BTreeSet::new();
        for m in &self.measurements {
            if sample_numbers.len() >= 3 {
                break;
            }
            sample_numbers.insert(m.sample_number);
        }

        if sample_numbers.is_empty() {
            return;
        }

        if sample_numbers.len() == 1 {
            for m in &mut self.measurements {
                Arc::make_mut(m).sample_number = 1;
            }
            return;
        }

        let mut iter = sample_numbers.iter().copied();
        let Some(orig_first) = iter.next() else {
            return;
        };
        let Some(second_sample_val) = iter.next() else {
            return;
        };
        let mut first_sample_val = orig_first;
        if first_sample_val + 1 != second_sample_val {
            first_sample_val = second_sample_val - 1;
        }

        if second_sample_val != 2 {
            for m in &self.measurements {
                sample_numbers.insert(m.sample_number);
            }
            let sn_vec: Vec<i32> = sample_numbers.into_iter().collect();
            for m in &mut self.measurements {
                let pos = sn_vec.partition_point(|&s| s < m.sample_number);
                Arc::make_mut(m).sample_number = (pos as i32) + 1;
            }
            return;
        }

        if first_sample_val != orig_first {
            for m in &mut self.measurements {
                if m.sample_number == second_sample_val {
                    break;
                }
                if m.sample_number == orig_first {
                    Arc::make_mut(m).sample_number = first_sample_val;
                }
            }
        }
    }

    /// Marks detectors that are channel-by-channel sums of two or more other detectors as derived.
    pub fn mark_summed_detectors_as_derived(
        &mut self,
        cleanup_flag_bits: u32,
        num_physical_dets: &BTreeMap<String, f64>,
    ) -> Result<bool> {
        if (self.properties_flags & measurement_properties::NOT_UNIQUE_SAMPLE_DETECTOR_NUMBERS) != 0
        {
            return Ok(false);
        }

        let is_derived = derived_data_properties::IS_DERIVED;
        let is_det_sum = derived_data_properties::SUM_OF_OTHER_DETECTORS;

        struct DetInfo {
            name: String,
            samples: BTreeMap<i32, usize>,
            total: f64,
        }

        let mut num_channels = 0u64;
        let mut det_infos: BTreeMap<String, DetInfo> = BTreeMap::new();
        for (idx, m) in self.measurements.iter().enumerate() {
            if (m.derived_data_properties & is_derived) != 0 {
                continue;
            }
            let Some(gc) = &m.gamma_counts else {
                continue;
            };
            if gc.len() < 16 {
                continue;
            }
            let entry = det_infos
                .entry(m.detector_name.clone())
                .or_insert_with(|| DetInfo {
                    name: m.detector_name.clone(),
                    samples: BTreeMap::new(),
                    total: 0.0,
                });
            entry.samples.insert(m.sample_number, idx);
            entry.total += m.gamma_count_sum;
            num_channels += gc.len() as u64;
        }

        if det_infos.len() < 3 {
            return Ok(false);
        }

        let det_vec: Vec<DetInfo> = det_infos.into_values().collect();
        let mut order: Vec<usize> = (0..det_vec.len()).collect();
        order.sort_by(|&a, &b| det_vec[a].total.total_cmp(&det_vec[b].total));

        let num_dets =
            |info: &DetInfo| -> f64 { num_physical_dets.get(&info.name).copied().unwrap_or(-1.0) };

        let min_sum_counts = 100.0_f64;
        let max_work: u64 = (1u64 << 27) + 100 * num_channels;
        let mut work: u64 = 0;

        let mut marked_any = false;
        let mut parts: Vec<usize> = Vec::new();
        let mut to_mark: Vec<(Vec<usize>, String)> = Vec::new();

        for &info_idx in &order {
            let info = &det_vec[info_idx];
            if info.total <= 0.0 {
                continue;
            }
            if matches!(
                info.total.partial_cmp(&min_sum_counts),
                None | Some(Ordering::Less)
            ) {
                parts.push(info_idx);
                continue;
            }

            const MAX_CANDIDATES: usize = 20;
            let mut candidates: Vec<usize> = Vec::new();
            for &part_idx in parts.iter().rev() {
                if candidates.len() >= MAX_CANDIDATES || work > max_work {
                    break;
                }
                let part = &det_vec[part_idx];
                let mut fits = part.samples.len() == info.samples.len();
                work += 1;
                if fits {
                    for (&sample_num, &sum_meas_idx) in &info.samples {
                        let Some(&part_meas_idx) = part.samples.get(&sample_num) else {
                            fits = false;
                            break;
                        };
                        let sum_m = &self.measurements[sum_meas_idx];
                        let part_m = &self.measurements[part_meas_idx];
                        fits = Arc::ptr_eq(&sum_m.energy_calibration, &part_m.energy_calibration)
                            || *sum_m.energy_calibration == *part_m.energy_calibration;
                        if !fits {
                            break;
                        }
                        let (Some(sc), Some(pc)) = (&sum_m.gamma_counts, &part_m.gamma_counts)
                        else {
                            fits = false;
                            break;
                        };
                        work += sc.len() as u64;
                        if sc.len() != pc.len() {
                            fits = false;
                            break;
                        }
                        for (&pv, &sv) in pc.iter().zip(sc.iter()) {
                            if pv > sv {
                                fits = false;
                                break;
                            }
                        }
                        if !fits {
                            break;
                        }
                    }
                }
                if fits {
                    candidates.push(part_idx);
                }
            }

            candidates.reverse();
            let ncandidates = candidates.len();
            let mut prev_totals = vec![0.0_f64; ncandidates + 1];
            for i in 0..ncandidates {
                prev_totals[i + 1] = prev_totals[i] + det_vec[candidates[i]].total;
            }

            let mut found_subset: u32 = 0;
            let end_subset: u32 = 1u32 << ncandidates;
            let this_num_dets = num_dets(info);
            let margin = 1.0 + 1.0e-12 * info.total;

            let mut subset: u32 = 1;
            while found_subset == 0 && subset < end_subset && work <= max_work {
                let mut sum = 0.0_f64;
                let mut lowest = ncandidates;
                for i in (0..ncandidates).rev() {
                    if (subset & (1u32 << i)) != 0 {
                        sum += det_vec[candidates[i]].total;
                        lowest = i;
                    }
                }
                work += ncandidates as u64;

                if sum > info.total + margin || (sum + prev_totals[lowest]) < info.total - margin {
                    subset += 1u32 << lowest;
                    continue;
                }

                let this_subset = subset;
                subset += 1;

                if (this_subset & (this_subset - 1)) == 0 || sum < info.total - margin {
                    continue;
                }

                let mut subset_parts = Vec::new();
                for (i, &cand) in candidates.iter().enumerate().skip(lowest) {
                    if (this_subset & (1u32 << i)) != 0 {
                        subset_parts.push(cand);
                    }
                }

                let mut total_sum = 0.0_f64;
                let mut sum_num_dets = 0.0_f64;
                for &pidx in &subset_parts {
                    total_sum += det_vec[pidx].total;
                    sum_num_dets += num_dets(&det_vec[pidx]);
                }

                if (total_sum - info.total).abs() > 0.5 {
                    continue;
                }
                if this_num_dets > 0.0 && (sum_num_dets - this_num_dets).abs() > 0.5 {
                    continue;
                }

                let mut all_match = true;
                for (&sample_num, &sum_meas_idx) in &info.samples {
                    let Some(sum_counts) = self.measurements[sum_meas_idx].gamma_counts.as_ref()
                    else {
                        all_match = false;
                        break;
                    };
                    let mut part_slices = Vec::with_capacity(subset_parts.len());
                    for &pidx in &subset_parts {
                        if let Some(&pm_idx) = det_vec[pidx].samples.get(&sample_num)
                            && let Some(pc) = self.measurements[pm_idx].gamma_counts.as_ref()
                        {
                            part_slices.push(pc.as_slice());
                        } else {
                            all_match = false;
                            break;
                        }
                    }
                    if !all_match {
                        break;
                    }
                    work += (part_slices.len() * sum_counts.len()) as u64;
                    for (ch, &sc) in sum_counts.iter().enumerate() {
                        let mut ch_sum = 0.0_f32;
                        for pc in &part_slices {
                            ch_sum += pc[ch];
                        }
                        if ch_sum != sc {
                            all_match = false;
                            break;
                        }
                    }
                    if !all_match {
                        break;
                    }
                }

                if all_match {
                    found_subset = this_subset;
                }
            }

            if found_subset == 0 && work > max_work {
                let warning = "There are too many similar detectors to fully check if any of them are the sum of other detectors.";
                if !self.parse_warnings.iter().any(|w| w == warning) {
                    self.parse_warnings.push(warning.to_owned());
                }
                break;
            }

            if found_subset == 0 {
                parts.push(info_idx);
                continue;
            }

            let mut part_names: Vec<String> = Vec::new();
            for (i, &cand) in candidates.iter().enumerate() {
                if (found_subset & (1u32 << i)) != 0 {
                    part_names.push(det_vec[cand].name.clone());
                }
            }
            part_names.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));

            let remark = format!(
                "Sum of {} (determined from channel counts).",
                part_names.join(" + ")
            );
            let meas_indices: Vec<usize> = info.samples.values().copied().collect();
            to_mark.push((meas_indices, remark));
            marked_any = true;
        }

        for (indices, remark) in to_mark {
            for idx in indices {
                let m = Arc::make_mut(&mut self.measurements[idx]);
                m.derived_data_properties |= is_derived | is_det_sum;
                m.remarks.push(remark.clone());
            }
        }

        if marked_any {
            self.cleanup_after_load(cleanup_flag_bits)?;
        }

        Ok(marked_any)
    }

    /// Post-load normalization: detector numbers, energy calibration sharing/defaults,
    /// GPS averages, sample numbering, neutron merging, passthrough detection, UUID, totals.
    pub fn cleanup_after_load(&mut self, flags: u32) -> Result<()> {
        let rebin_to_common = (flags & cleanup_flags::REBIN_TO_COMMON_BINNING) != 0;
        let dont_reorder = (flags & cleanup_flags::DONT_CHANGE_OR_REORDER_SAMPLES) != 0;
        let reorder_by_time = (flags & cleanup_flags::REORDER_SAMPLES_BY_TIME) != 0;

        if dont_reorder && reorder_by_time {
            return Err(SpecUtilsError::SpecFile(format!(
                "SpecFile::cleanup_after_load: you may only specify one ordering; options received={flags}"
            )));
        }

        let mut default_energy_cal: BTreeMap<usize, Arc<EnergyCalibration>> = BTreeMap::new();
        let det_names: BTreeSet<&str> = self
            .measurements
            .iter()
            .map(|m| m.detector_name.as_str())
            .collect();

        let mut n_gps_coords = 0usize;
        self.mean_latitude = 0.0;
        self.mean_longitude = 0.0;
        self.properties_flags = 0;

        let names: Vec<String> = det_names.into_iter().map(str::to_owned).collect();
        let mut det_seen = vec![false; names.len()];
        let mut det_has_gamma = vec![false; names.len()];
        let mut det_has_neut = vec![false; names.len()];
        let mut missing_cal_fixes: BTreeMap<String, BTreeMap<usize, Arc<EnergyCalibration>>> =
            BTreeMap::new();
        let mut unique_cals: Vec<Arc<EnergyCalibration>> = Vec::new();

        let mut neutron_meas_do_not_have_gamma = true;
        let mut have_neutrons = false;
        let mut have_gammas = false;

        trim(&mut self.instrument_id);

        let n_meas_initial = self.measurements.len();
        for meas_index in 0..n_meas_initial {
            let det_pos = names
                .binary_search_by(|n| {
                    n.as_str()
                        .cmp(self.measurements[meas_index].detector_name.as_str())
                })
                .ok();
            if let Some(pos) = det_pos {
                Arc::make_mut(&mut self.measurements[meas_index]).detector_number = pos as i32;
                det_seen[pos] = true;
            }

            let this_has_gamma = self.measurements[meas_index]
                .gamma_counts
                .as_ref()
                .is_some_and(|c| !c.is_empty());
            let this_has_neutron = self.measurements[meas_index].contained_neutron;

            if let Some(pos) = det_pos {
                if this_has_gamma {
                    det_has_gamma[pos] = true;
                }
                if this_has_neutron {
                    det_has_neut[pos] = true;
                }
            }

            have_gammas |= this_has_gamma;
            have_neutrons |= this_has_neutron;
            if this_has_neutron && this_has_gamma {
                neutron_meas_do_not_have_gamma = false;
            }

            let non_derived = self.measurements[meas_index].derived_data_properties == 0;
            self.properties_flags |= if non_derived {
                measurement_properties::NON_DERIVED_DATA_MEASUREMENTS
            } else {
                measurement_properties::DERIVED_DATA_MEASUREMENTS
            };

            let nchannel = self.measurements[meas_index].num_gamma_channels();
            if nchannel >= 2 {
                let cal_type = self.measurements[meas_index].energy_calibration.cal_type();
                let cal_nch = self.measurements[meas_index]
                    .energy_calibration
                    .num_channels();
                if cal_type != EnergyCalType::InvalidEquationType
                    && (cal_nch == 0 || cal_nch != nchannel)
                {
                    Arc::make_mut(&mut self.measurements[meas_index]).energy_calibration =
                        Arc::new(EnergyCalibration::new());
                }

                if self.measurements[meas_index].energy_calibration.cal_type()
                    == EnergyCalType::InvalidEquationType
                {
                    let det_name_clone = self.measurements[meas_index].detector_name.clone();
                    let mut fix_cal = missing_cal_fixes
                        .get(&det_name_clone)
                        .and_then(|m| m.get(&nchannel))
                        .cloned();

                    if fix_cal.is_none() {
                        for other_index in 0..n_meas_initial {
                            if other_index == meas_index {
                                continue;
                            }
                            if Arc::ptr_eq(
                                &self.measurements[other_index].energy_calibration,
                                &self.measurements[meas_index].energy_calibration,
                            ) {
                                continue;
                            }
                            if self.measurements[other_index].energy_calibration.cal_type()
                                == EnergyCalType::InvalidEquationType
                            {
                                let shared =
                                    Arc::clone(&self.measurements[other_index].energy_calibration);
                                Arc::make_mut(&mut self.measurements[meas_index])
                                    .energy_calibration = shared;
                                continue;
                            }
                            if self.measurements[other_index].detector_name != det_name_clone {
                                continue;
                            }

                            let other_cal = &self.measurements[other_index].energy_calibration;
                            if other_cal.num_channels() != nchannel {
                                let mut newcal = EnergyCalibration::new();
                                let res = match other_cal.cal_type() {
                                    EnergyCalType::Polynomial => newcal.set_polynomial(
                                        nchannel,
                                        other_cal.coefficients(),
                                        other_cal.deviation_pairs(),
                                    ),
                                    EnergyCalType::UnspecifiedUsingDefaultPolynomial => newcal
                                        .set_default_polynomial(
                                            nchannel,
                                            other_cal.coefficients(),
                                            other_cal.deviation_pairs(),
                                        ),
                                    EnergyCalType::FullRangeFraction => newcal
                                        .set_full_range_fraction(
                                            nchannel,
                                            other_cal.coefficients(),
                                            other_cal.deviation_pairs(),
                                        ),
                                    EnergyCalType::LowerChannelEdge => {
                                        if other_cal.num_channels() < nchannel {
                                            Err(SpecUtilsError::EnergyCalibration(String::new()))
                                        } else if let Some(ce) = other_cal.channel_energies() {
                                            newcal.set_lower_channel_energy(
                                                nchannel,
                                                ce.as_ref().clone(),
                                            )
                                        } else {
                                            Err(SpecUtilsError::EnergyCalibration(String::new()))
                                        }
                                    }
                                    EnergyCalType::InvalidEquationType => {
                                        Err(SpecUtilsError::EnergyCalibration(String::new()))
                                    }
                                };
                                if res.is_ok() {
                                    fix_cal = Some(Arc::new(newcal));
                                    break;
                                }
                            } else {
                                fix_cal = Some(Arc::clone(other_cal));
                                break;
                            }
                        }
                    }

                    if let Some(fc) = fix_cal {
                        missing_cal_fixes
                            .entry(det_name_clone.clone())
                            .or_default()
                            .insert(nchannel, Arc::clone(&fc));
                        let fc_type = fc.cal_type();
                        let m = Arc::make_mut(&mut self.measurements[meas_index]);
                        m.energy_calibration = fc;
                        if fc_type != EnergyCalType::InvalidEquationType
                            && fc_type != EnergyCalType::UnspecifiedUsingDefaultPolynomial
                        {
                            m.parse_warnings.push(
                                "Energy calibration was not specified for this record, so using calibration from another record for this detector"
                                    .to_owned(),
                            );
                        }
                    } else {
                        let cur = Arc::clone(&self.measurements[meas_index].energy_calibration);
                        missing_cal_fixes
                            .entry(det_name_clone.clone())
                            .or_default()
                            .insert(nchannel, cur);
                    }
                }

                if self.measurements[meas_index].energy_calibration.cal_type()
                    == EnergyCalType::InvalidEquationType
                {
                    let det_name_clone = self.measurements[meas_index].detector_name.clone();
                    let def_cal = if let Some(existing) = default_energy_cal.get(&nchannel) {
                        Arc::clone(existing)
                    } else {
                        let nbinf = if nchannel > 1 {
                            (nchannel - 1) as f32
                        } else {
                            1.0_f32
                        };
                        let mut c = EnergyCalibration::new();
                        c.set_default_polynomial(nchannel, &[0.0, 3000.0 / nbinf], &[])?;
                        let arc = Arc::new(c);
                        default_energy_cal.insert(nchannel, Arc::clone(&arc));
                        arc
                    };
                    Arc::make_mut(&mut self.measurements[meas_index]).energy_calibration =
                        Arc::clone(&def_cal);
                    missing_cal_fixes
                        .entry(det_name_clone)
                        .or_default()
                        .insert(nchannel, def_cal);
                }

                // Deduplicate equivalent EnergyCalibrations so Measurements share Arc pointers
                let cur_cal = &self.measurements[meas_index].energy_calibration;
                if unique_cals.iter().any(|c| Arc::ptr_eq(c, cur_cal)) {
                    // Already pointing to a canonical Arc
                } else if let Some(existing) = unique_cals.iter().find(|c| ***c == **cur_cal) {
                    let shared = Arc::clone(existing);
                    Arc::make_mut(&mut self.measurements[meas_index]).energy_calibration = shared;
                } else {
                    unique_cals.push(Arc::clone(cur_cal));
                }
            }

            if self.measurements[meas_index].has_gps_info() {
                let is_zero_gps = self.measurements[meas_index]
                    .location
                    .as_ref()
                    .and_then(|l| l.geo_location.as_ref())
                    .is_some_and(|g| {
                        (g.latitude.is_nan() || g.latitude.abs() < 1.0e-6)
                            && (g.longitude.is_nan() || g.longitude.abs() < 1.0e-6)
                    });
                if is_zero_gps {
                    let m = Arc::make_mut(&mut self.measurements[meas_index]);
                    if let Some(loc_arc) = &m.location {
                        let mut loc = (**loc_arc).clone();
                        loc.geo_location = None;
                        if loc.speed.is_nan()
                            && loc.relative_location.is_none()
                            && loc.orientation.is_none()
                        {
                            m.location = None;
                        } else {
                            m.location = Some(Arc::new(loc));
                        }
                    }
                } else {
                    n_gps_coords += 1;
                    self.mean_latitude += self.measurements[meas_index].latitude();
                    self.mean_longitude += self.measurements[meas_index].longitude();
                }
            }

            let m = Arc::make_mut(&mut self.measurements[meas_index]);
            m.contained_neutron |= m.neutron_counts_sum > 0.0 || !m.neutron_counts.is_empty();
            if !m.contained_neutron && m.neutron_live_time > 0.0 {
                m.neutron_live_time = 0.0;
            }
        }

        if n_gps_coords == 0
            || (self.mean_latitude.abs() < 1.0e-6 && self.mean_longitude.abs() < 1.0e-6)
        {
            self.mean_latitude = -999.9;
            self.mean_longitude = -999.9;
        } else {
            self.mean_latitude /= n_gps_coords as f64;
            self.mean_longitude /= n_gps_coords as f64;
        }
        if !valid_longitude(self.mean_longitude) || !valid_latitude(self.mean_latitude) {
            self.mean_latitude = -999.9;
            self.mean_longitude = -999.9;
        }

        if reorder_by_time {
            self.set_sample_numbers_by_time_stamp(false, true);
        } else if dont_reorder {
            if !self.has_unique_sample_and_detector_numbers() {
                self.properties_flags |= measurement_properties::NOT_UNIQUE_SAMPLE_DETECTOR_NUMBERS;
            }
            for i in 1..self.measurements.len() {
                if compare_by_derived_sample_det_time(
                    &self.measurements[i - 1],
                    &self.measurements[i],
                ) != Ordering::Less
                {
                    self.properties_flags |=
                        measurement_properties::NOT_SAMPLE_DETECTOR_TIME_SORTED;
                }
                if !is_special(self.measurements[i - 1].start_time)
                    && !is_special(self.measurements[i].start_time)
                    && self.measurements[i - 1].start_time > self.measurements[i].start_time
                {
                    self.properties_flags |= measurement_properties::NOT_TIME_SORTED_ORDER;
                }
            }
        } else {
            self.ensure_unique_sample_numbers();
            for i in 1..self.measurements.len() {
                if !is_special(self.measurements[i - 1].start_time)
                    && !is_special(self.measurements[i].start_time)
                    && self.measurements[i - 1].start_time > self.measurements[i].start_time
                {
                    self.properties_flags |= measurement_properties::NOT_TIME_SORTED_ORDER;
                    break;
                }
            }
        }

        self.detector_numbers.clear();
        self.detector_names.clear();
        self.gamma_detector_names.clear();
        self.neutron_detector_names.clear();

        let mut num_gamma_dets = 0usize;
        for (pos, name) in names.into_iter().enumerate() {
            if det_has_gamma[pos] {
                num_gamma_dets += 1;
                self.gamma_detector_names.push(name.clone());
            }
            if det_has_neut[pos] {
                self.neutron_detector_names.push(name.clone());
            }
            if det_seen[pos] {
                self.detector_numbers.push(pos as i32);
                self.detector_names.push(name);
            }
        }

        if have_neutrons && have_gammas && neutron_meas_do_not_have_gamma && !dont_reorder {
            self.merge_neutron_meas_into_gamma_meas();
        }

        let mut nbins = 0usize;
        let mut all_same_num_bins = true;
        let mut pt_num_items = 0usize;
        let mut pt_average_real_time = 0.0_f32;

        self.sample_numbers.clear();
        self.sample_to_measurements.clear();
        let mut samplenum_to_starttime: BTreeMap<i32, (TimePoint, f32)> = BTreeMap::new();
        let mut ngamma_meas = 0usize;

        for (measn, meas) in self.measurements.iter().enumerate() {
            self.sample_numbers.insert(meas.sample_number);
            self.sample_to_measurements
                .entry(meas.sample_number)
                .or_default()
                .push(measn);

            let Some(gc) = &meas.gamma_counts else {
                continue;
            };
            if gc.is_empty() {
                continue;
            }
            ngamma_meas += 1;
            if nbins == 0 {
                nbins = gc.len();
            }
            if nbins != gc.len() {
                all_same_num_bins = false;
            }

            // Note: preserves C++ check (RadiaCodeCsI10 checked twice + RadiaCodeGAGG10)
            let is_rc_short = (self.detector_type == DetectorType::RadiaCodeCsI10
                || self.detector_type == DetectorType::RadiaCodeGAGG10)
                && f64::from(meas.real_time) < 125.0;

            if meas.source_type != SourceType::IntrinsicActivity
                && meas.sample_number >= 0
                && f64::from(meas.live_time) > 1.0e-8
                && f64::from(meas.real_time) > 1.0e-8
                && meas.derived_data_properties == 0
                && (f64::from(meas.real_time) < 15.0 || is_rc_short)
            {
                pt_num_items += 1;
                pt_average_real_time += meas.real_time;
                if !is_special(meas.start_time) {
                    let entry = samplenum_to_starttime
                        .entry(meas.sample_number)
                        .or_insert((meas.start_time, meas.real_time));
                    entry.1 = entry.1.max(meas.real_time);
                }
            }
        }

        let mut is_passthrough = true;
        if self.sample_numbers.len() < 5 || self.detector_numbers.is_empty() {
            is_passthrough = false;
        }
        if f64::from(pt_average_real_time) <= 1.0e-8 {
            is_passthrough = false;
        }
        is_passthrough = is_passthrough
            && pt_num_items > 5
            && pt_num_items > (0.75 * ngamma_meas as f64) as usize;

        if !is_passthrough && samplenum_to_starttime.len() > 20 {
            let mut n_not_adjacent = 0i32;
            let mut n_adjacent = 0i32;
            let entries: Vec<(TimePoint, f32)> = samplenum_to_starttime.values().copied().collect();
            for win in entries.windows(2) {
                let (st, rt) = win[0];
                let (next_st, _) = win[1];
                let duration_us = (f64::from(rt) * 1.0e6) as i64;
                let diff = (st.0 + duration_us - next_st.0).abs();
                if diff < duration_us / 100 {
                    n_adjacent += 1;
                } else {
                    n_not_adjacent += 1;
                }
            }
            is_passthrough = 10 * n_not_adjacent < n_adjacent;
        }

        if all_same_num_bins {
            self.properties_flags |= measurement_properties::ALL_SPECTRA_SAME_NUMBER_CHANNELS;
        }
        if is_passthrough {
            self.properties_flags |= measurement_properties::PASSTHROUGH_OR_SEARCH_MODE;
        }

        if rebin_to_common
            && all_same_num_bins
            && !self.measurements.is_empty()
            && (num_gamma_dets > 1 || is_passthrough)
        {
            if unique_cals.len() <= 1 {
                self.properties_flags |= measurement_properties::HAS_COMMON_BINNING;
            } else {
                let mut nbin = 0usize;
                let mut min_energy = 99_999.9_f32;
                let mut max_energy = -99_999.9_f32;
                for m in &self.measurements {
                    nbin = nbin.max(m.num_gamma_channels());
                    if m.energy_calibration.cal_type() != EnergyCalType::InvalidEquationType {
                        min_energy = min_energy.min(m.gamma_energy_min());
                        max_energy = max_energy.max(m.gamma_energy_max());
                    }
                }
                let rebin_res: Result<()> = (|| {
                    if nbin < 2 {
                        return Err(SpecUtilsError::SpecFile("Too few bins to rebin".to_owned()));
                    }
                    let channel_width = (max_energy - min_energy) / (nbin - 1) as f32;
                    let mut new_cal = EnergyCalibration::new();
                    new_cal.set_polynomial(nbin, &[min_energy, channel_width], &[])?;
                    let new_cal = Arc::new(new_cal);
                    if self.measurements.iter().any(|m| m.num_gamma_channels() > 4) {
                        self.rebin_all_measurements(new_cal)?;
                        self.properties_flags |= measurement_properties::HAS_COMMON_BINNING
                            | measurement_properties::REBINNED_TO_COMMON_BINNING;
                    }
                    Ok(())
                })();
                if let Err(e) = rebin_res {
                    self.parse_warnings.push(format!(
                        "Error rebining measurements to a common binning: {e}"
                    ));
                }
            }
        } else if all_same_num_bins && !self.measurements.is_empty() && unique_cals.len() <= 1 {
            self.properties_flags |= measurement_properties::HAS_COMMON_BINNING;
        }

        if self.uuid.is_empty() || (self.uuid.starts_with('{') && self.uuid.ends_with('}')) {
            self.uuid = self.generate_psuedo_uuid();
        }

        self.set_detector_type_from_other_info();

        // Deduplicate component_versions preserving order
        let mut seen_cv = BTreeSet::new();
        let mut dedup_cv = Vec::with_capacity(self.component_versions.len());
        for pair in self.component_versions.drain(..) {
            if seen_cv.insert(pair.clone()) {
                dedup_cv.push(pair);
            }
        }
        self.component_versions = dedup_cv;

        // Clean & split combined nuclide+dose DetectorAnalysisResults
        if let Some(ana_arc) = &self.detectors_analysis {
            let mut new_ana = (**ana_arc).clone();
            new_ana.results.clear();
            for mut a in ana_arc.results.iter().cloned() {
                let mut duplicate_nuc = false;
                let mut duplicate_dose = false;
                for added in &new_ana.results {
                    duplicate_nuc |= a.nuclide == added.nuclide
                        && a.detector == added.detector
                        && a.id_confidence == added.id_confidence
                        && a.activity == added.activity;
                    duplicate_dose |=
                        a.dose_rate == added.dose_rate && a.detector == added.detector;
                    if duplicate_nuc && duplicate_dose {
                        break;
                    }
                }
                if a.dose_rate >= 0.0 && !a.nuclide.is_empty() {
                    if !duplicate_nuc {
                        let mut a_nuc: DetectorAnalysisResult = a.clone();
                        a_nuc.dose_rate = -1.0;
                        new_ana.results.push(a_nuc);
                    }
                    if !duplicate_dose {
                        a.activity = -1.0;
                        a.nuclide.clear();
                        a.nuclide_type.clear();
                        a.id_confidence.clear();
                        a.real_time = -1.0;
                        new_ana.results.push(a);
                    }
                } else if (a.dose_rate >= 0.0 && !duplicate_dose)
                    || (!a.nuclide.is_empty() && !duplicate_nuc)
                {
                    if a.nuclide.is_empty() {
                        a.activity = -1.0;
                        a.id_confidence.clear();
                        a.real_time = -1.0;
                    }
                    new_ana.results.push(a);
                }
            }

            let mut dedup_alg = Vec::with_capacity(new_ana.algorithm_component_versions.len());
            for item in new_ana.algorithm_component_versions.drain(..) {
                if !dedup_alg.contains(&item) {
                    dedup_alg.push(item);
                }
            }
            new_ana.algorithm_component_versions = dedup_alg;
            self.detectors_analysis = Some(Arc::new(new_ana));
        }

        self.recalc_total_counts();
        self.modified = false;
        self.modified_since_decode = false;
        Ok(())
    }

    /// Merges neutron-only measurements into corresponding gamma measurements when unambiguous.
    pub fn merge_neutron_meas_into_gamma_meas(&mut self) {
        let mut sample_to_meass: BTreeMap<i32, Vec<usize>> = BTreeMap::new();
        for (idx, m) in self.measurements.iter().enumerate() {
            let mv = sample_to_meass.entry(m.sample_number).or_default();
            for &prev_idx in mv.iter() {
                let prev = &self.measurements[prev_idx];
                if ((m.contained_neutron == prev.contained_neutron)
                    && ((m.num_gamma_channels() == 0) == (m.num_gamma_channels() == 0)))
                    || (m.contained_neutron && m.num_gamma_channels() > 0)
                {
                    continue;
                }
                let (neut_m, gamma_m) = if m.contained_neutron {
                    (m.as_ref(), prev.as_ref())
                } else {
                    (prev.as_ref(), m.as_ref())
                };
                let mut neut_time = neut_m.live_time.min(neut_m.real_time);
                if neut_time <= 0.1 {
                    neut_time = neut_m.live_time.max(neut_m.real_time);
                }
                let gamma_time = gamma_m.live_time.max(gamma_m.real_time);
                let diff = (gamma_time - neut_time).abs();
                if diff > 0.01 * gamma_time.max(neut_time) {
                    return;
                }
            }
            mv.push(idx);
            if mv.len() > self.detector_names.len() {
                return;
            }
        }

        let mut gamma_only_dets = self.gamma_detector_names.clone();
        let mut neutron_only_dets = self.neutron_detector_names.clone();
        gamma_only_dets.retain(|g| !neutron_only_dets.contains(g));

        let ngammadet = gamma_only_dets.len();
        let nneutdet = neutron_only_dets.len();
        if nneutdet == 0 || ngammadet == 0 {
            return;
        }

        gamma_only_dets.sort();
        neutron_only_dets.sort();

        let mut neutron_to_gamma_names: BTreeMap<String, Vec<String>> = BTreeMap::new();

        if ngammadet == nneutdet {
            for i in 0..ngammadet {
                neutron_to_gamma_names
                    .entry(neutron_only_dets[i].clone())
                    .or_default()
                    .push(gamma_only_dets[i].clone());
            }
        } else if nneutdet > ngammadet && nneutdet.is_multiple_of(ngammadet) {
            let mult = nneutdet / ngammadet;
            for (i, ndet) in neutron_only_dets.iter().enumerate() {
                neutron_to_gamma_names
                    .entry(ndet.clone())
                    .or_default()
                    .push(gamma_only_dets[i / mult].clone());
            }
        } else {
            let mut tested_gamma_to_actual: Vec<(String, Vec<String>)> = Vec::new();
            for gdet in &gamma_only_dets {
                let base = match gdet.find("_intercal_") {
                    Some(pos) => gdet[..pos].to_owned(),
                    None => gdet.clone(),
                };
                if let Some(entry) = tested_gamma_to_actual.iter_mut().find(|(k, _)| k == &base) {
                    entry.1.push(gdet.clone());
                } else {
                    tested_gamma_to_actual.push((base, vec![gdet.clone()]));
                }
            }

            let mut uniquely_assigned = true;
            for neutname in &neutron_only_dets {
                if !uniquely_assigned {
                    break;
                }
                let mut distances = vec![0u32; tested_gamma_to_actual.len()];
                for (di, (gammaname, _)) in tested_gamma_to_actual.iter().enumerate() {
                    let mut d = levenshtein_distance(neutname, gammaname, 1024);
                    if d > 3 {
                        if icontains(neutname, "Neutron") {
                            let mut alt = neutname.clone();
                            ireplace_all(&mut alt, "Neutron", "Gamma");
                            if iequals_ascii(&alt, gammaname) {
                                d = 0;
                            } else {
                                let mut alt2 = neutname.clone();
                                ireplace_all(&mut alt2, "Neutron", "");
                                if iequals_ascii(&alt2, gammaname) {
                                    d = 0;
                                }
                            }
                        } else if iends_with(neutname, "Ntr") {
                            let alt = &neutname[..neutname.len() - 3];
                            if iequals_ascii(alt, gammaname) {
                                d = 0;
                            }
                        } else if iends_with(neutname, "N") {
                            let alt = &neutname[..neutname.len() - 1];
                            if iequals_ascii(alt, gammaname) {
                                d = 0;
                            }
                        }
                    }
                    distances[di] = d;
                }
                let Some(&mindist) = distances.iter().min() else {
                    uniquely_assigned = false;
                    break;
                };
                let count = distances.iter().filter(|&&d| d == mindist).count();
                uniquely_assigned = count == 1;
                if uniquely_assigned && let Some(idx) = distances.iter().position(|&d| d == mindist)
                {
                    neutron_to_gamma_names
                        .insert(neutname.clone(), tested_gamma_to_actual[idx].1.clone());
                }
            }
            if !uniquely_assigned {
                neutron_to_gamma_names.clear();
            }
        }

        if neutron_to_gamma_names.is_empty() {
            return;
        }

        let mut new_neut_det_names = BTreeSet::new();
        let mut new_gamma_det_names = BTreeSet::new();
        let mut new_all_det_names = BTreeSet::new();
        let mut delete_flags = vec![false; self.measurements.len()];
        let nmeas = self.measurements.len();

        for (measindex, del_flag) in delete_flags.iter_mut().enumerate().take(nmeas) {
            let is_neut = self.measurements[measindex].contained_neutron;
            let has_gamma = self.measurements[measindex].num_gamma_channels() > 0;
            let det_name = self.measurements[measindex].detector_name.clone();
            let sample_num = self.measurements[measindex].sample_number;

            if !is_neut {
                new_all_det_names.insert(det_name.clone());
                if has_gamma {
                    new_gamma_det_names.insert(det_name);
                }
                continue;
            }
            if has_gamma {
                new_all_det_names.insert(det_name.clone());
                new_gamma_det_names.insert(det_name.clone());
                new_neut_det_names.insert(det_name);
                continue;
            }

            let Some(gamma_names) = neutron_to_gamma_names.get(&det_name).cloned() else {
                new_all_det_names.insert(det_name.clone());
                new_neut_det_names.insert(det_name);
                continue;
            };

            let max_search_dist = 2 * gamma_names.len() * (nneutdet + ngammadet);
            for gamma_name in &gamma_names {
                let mut gamma_idx: Option<usize> = None;
                let mut i = measindex;
                while gamma_idx.is_none() && i > 0 && (measindex - i) < max_search_dist {
                    if self.measurements[i - 1].detector_name == *gamma_name
                        && self.measurements[i - 1].sample_number == sample_num
                    {
                        gamma_idx = Some(i - 1);
                    }
                    i -= 1;
                }
                let mut j = measindex + 1;
                while gamma_idx.is_none() && j < nmeas && (j - measindex) < max_search_dist {
                    if self.measurements[j].detector_name == *gamma_name
                        && self.measurements[j].sample_number == sample_num
                    {
                        gamma_idx = Some(j);
                    }
                    j += 1;
                }

                let Some(gidx) = gamma_idx else {
                    let a_det_intercal = gamma_names.iter().any(|n| n.contains("_intercal_"));
                    if a_det_intercal && !gamma_name.contains("_intercal_") {
                        continue;
                    }
                    let same_gamma_info = self
                        .measurements
                        .iter()
                        .find(|m| m.detector_name == *gamma_name)
                        .map(|m| (m.detector_description.clone(), m.detector_number));

                    let m = Arc::make_mut(&mut self.measurements[measindex]);
                    m.detector_name = gamma_name.clone();
                    if let Some((desc, dnum)) = same_gamma_info {
                        m.detector_description = desc;
                        m.detector_number = dnum;
                    } else if let Some(pos) =
                        self.detector_names.iter().position(|n| n == gamma_name)
                        && let Some(&dnum) = self.detector_numbers.get(pos)
                    {
                        m.detector_number = dnum;
                    }
                    new_all_det_names.insert(gamma_name.clone());
                    new_neut_det_names.insert(gamma_name.clone());
                    continue;
                };

                let neut_counts = self.measurements[measindex].neutron_counts.clone();
                let neut_sum = self.measurements[measindex].neutron_counts_sum;
                let neut_lt = if self.measurements[measindex].neutron_live_time > 0.0 {
                    self.measurements[measindex].neutron_live_time
                } else {
                    self.measurements[measindex].real_time
                };
                let neut_remarks = self.measurements[measindex].remarks.clone();

                let gm = Arc::make_mut(&mut self.measurements[gidx]);
                if !gm.contained_neutron || gm.neutron_live_time < 0.0 {
                    gm.neutron_live_time = 0.0;
                }
                gm.contained_neutron = true;
                gm.neutron_counts.extend(neut_counts);
                gm.neutron_counts_sum += neut_sum;
                gm.neutron_live_time += neut_lt;
                gm.remarks.extend(neut_remarks);

                new_neut_det_names.insert(gm.detector_name.clone());
                *del_flag = true;
            }
        }

        let mut keep_idx = 0usize;
        self.measurements.retain(|_| {
            let keep = !delete_flags[keep_idx];
            keep_idx += 1;
            keep
        });

        let mapping_ok = self.detector_names.len() == self.detector_numbers.len()
            && new_all_det_names
                .iter()
                .all(|n| self.detector_names.contains(n));

        if mapping_ok {
            let mut name_to_num: BTreeMap<String, i32> = BTreeMap::new();
            for (n, &num) in self.detector_names.iter().zip(self.detector_numbers.iter()) {
                name_to_num.insert(n.clone(), num);
            }
            self.detector_numbers.clear();
            for n in &new_all_det_names {
                if let Some(&num) = name_to_num.get(n) {
                    self.detector_numbers.push(num);
                }
            }
        } else {
            self.detector_numbers = (0..new_all_det_names.len()).map(|i| i as i32).collect();
            let new_vec: Vec<String> = new_all_det_names.iter().cloned().collect();
            for m in &mut self.measurements {
                if let Some(idx) = new_vec.iter().position(|n| n == &m.detector_name) {
                    Arc::make_mut(m).detector_number = self.detector_numbers[idx];
                }
            }
        }

        self.detector_names = new_all_det_names.into_iter().collect();
        self.gamma_detector_names = new_gamma_det_names.into_iter().collect();
        self.neutron_detector_names = new_neut_det_names.into_iter().collect();
    }

    /// Infers `detector_type` from `manufacturer`, `instrument_model`, `instrument_id`,
    /// `component_versions`, `remarks`, and measurement descriptions.
    pub fn set_detector_type_from_other_info(&mut self) {
        if self.detector_type != DetectorType::Unknown
            && self.detector_type != DetectorType::IdentiFinderUnknown
        {
            return;
        }

        let model = self.instrument_model.clone();

        if icontains(&model, "SAM")
            && (contains(&model, "940") || icontains(&model, "Eagle+"))
            && !icontains(&self.manufacturer, "Princeton")
        {
            self.detector_type = if icontains(&model, "LaBr") {
                DetectorType::Sam940LaBr3
            } else {
                DetectorType::Sam940
            };
            return;
        }

        if icontains(&model, "SAM")
            && contains(&model, "945")
            && !icontains(&self.manufacturer, "Princeton")
        {
            self.detector_type = DetectorType::Sam945;
            return;
        }

        if icontains(&model, "RS-701") {
            self.detector_type = DetectorType::Rsi701;
            return;
        }
        if icontains(&model, "RS-705") {
            self.detector_type = DetectorType::Rsi705;
            return;
        }
        if icontains(&model, "RS???") {
            self.detector_type = DetectorType::AvidRsi;
            return;
        }
        if icontains(&model, "radHUNTER") {
            self.detector_type = if icontains(&model, "UL-LGH") {
                DetectorType::RadHunterLaBr3
            } else {
                DetectorType::RadHunterNaI
            };
            return;
        }

        if icontains(&self.manufacturer, "innoRIID")
            && !icontains(&self.manufacturer, "ortec")
            && (istarts_with(&model, "RE ") || icontains(&model, "RadEagle"))
        {
            self.manufacturer.push_str(" (Ortec)");
        }

        if (icontains(&model, "Rad") && icontains(&model, "Eagle"))
            || istarts_with(&model, "RE-")
            || istarts_with(&model, "RE ")
        {
            if icontains(&model, "3SG") {
                self.detector_type = DetectorType::OrtecRadEagleNai;
            } else if icontains(&model, "2CG") {
                self.detector_type = DetectorType::OrtecRadEagleCeBr2Inch;
            } else if icontains(&model, "3CG") {
                self.detector_type = DetectorType::OrtecRadEagleCeBr3Inch;
            } else if icontains(&model, "2LG") {
                self.detector_type = DetectorType::OrtecRadEagleLaBr;
            } else {
                for (k, v) in &self.component_versions {
                    if !iequals_ascii(k, "Model") {
                        continue;
                    }
                    // Preserves exact C++ mappings (including 2CG->Nai, 3CG->CeBr2Inch quirks)
                    if icontains(v, "3SG") || icontains(v, "2CG") {
                        self.detector_type = DetectorType::OrtecRadEagleNai;
                        return;
                    }
                    if icontains(v, "3CG") {
                        self.detector_type = DetectorType::OrtecRadEagleCeBr2Inch;
                        return;
                    }
                    if icontains(v, "2LG") {
                        self.detector_type = DetectorType::OrtecRadEagleLaBr;
                        return;
                    }
                }
                for m in self.measurements.iter().take(3) {
                    let desc = &m.detector_description;
                    if icontains(desc, "NaI") {
                        self.detector_type = DetectorType::OrtecRadEagleNai;
                        return;
                    }
                    if icontains(desc, "Ce") && icontains(desc, "Br") {
                        self.detector_type = DetectorType::OrtecRadEagleCeBr2Inch;
                        return;
                    }
                    if icontains(desc, "La") && icontains(desc, "Br") {
                        self.detector_type = DetectorType::OrtecRadEagleLaBr;
                        return;
                    }
                }
            }
            if istarts_with(&model, "RE ") {
                self.instrument_model = format!("RadEagle {}", &model[3..]);
            }
            return;
        }

        let manufacturer_is_ortec = icontains(&self.manufacturer, "ORTEC");
        if manufacturer_is_ortec || (self.manufacturer.is_empty() && icontains(&model, "Det")) {
            if iequals_ascii(&model, "OSASP")
                || (icontains(&model, "Detective") && contains(&model, "200"))
            {
                self.detector_type = DetectorType::DetectiveEx200;
            } else if icontains(&model, "100") {
                self.detector_type = DetectorType::DetectiveEx100;
            } else if icontains(&model, "Detective-EX") {
                self.detector_type = DetectorType::DetectiveEx;
            } else if icontains(&model, "uDetective")
                || (icontains(&model, "Detective") && icontains(&model, "micro"))
            {
                self.detector_type = DetectorType::MicroDetective;
            } else if iequals_ascii(&model, "Detective X")
                || iequals_ascii(&model, "Detective-X")
                || iequals_ascii(&model, "DetectiveX")
                || iequals_ascii(&model, "DetX")
                || iequals_ascii(&model, "Det-X")
                || iequals_ascii(&model, "Det X")
            {
                self.detector_type = DetectorType::DetectiveX;
            } else if icontains(&model, "Detective") {
                self.detector_type = DetectorType::DetectiveUnknown;
            }

            if manufacturer_is_ortec
                || (self.detector_type != DetectorType::Unknown
                    && self.detector_type != DetectorType::IdentiFinderUnknown)
            {
                if self.manufacturer.is_empty() {
                    self.manufacturer = "ORTEC".to_owned();
                }
                return;
            }
        }

        if icontains(&self.manufacturer, "Kromek") || icontains(&model, "Kromek") {
            if icontains(&model, "D3") || icontains(&model, "D3S") {
                self.detector_type = DetectorType::KromekD3S;
                return;
            }
            if icontains(&model, "D5") {
                self.detector_type = DetectorType::KromekD5;
                return;
            }
            if icontains(&model, "GR1") {
                self.detector_type = DetectorType::KromekGR1;
                return;
            }
        }

        if icontains(&model, "Raysid") {
            self.detector_type = DetectorType::Raysid;
            return;
        }

        if iequals_ascii(&self.instrument_type, "PVT Portal")
            && iequals_ascii(&self.manufacturer, "SAIC")
        {
            self.detector_type = DetectorType::SAIC8;
            return;
        }

        if icontains(&model, "identiFINDER")
            || icontains(&model, "R400")
            || icontains(&model, "R500")
        {
            if icontains(&model, "R500") {
                if icontains(&model, "ULCS") || icontains(&model, "NaI") {
                    self.detector_type = DetectorType::IdentiFinderR500NaI;
                } else if icontains(&model, "LG") || icontains(&model, "LaBr") {
                    self.detector_type = DetectorType::IdentiFinderR500LaBr;
                }
                return;
            }
            if icontains(&model, "R425") {
                self.detector_type = if icontains(&model, "LG")
                    || icontains(&model, "LNG")
                    || icontains(&model, "LaBr")
                {
                    DetectorType::IdentiFinderR425LaBr
                } else {
                    DetectorType::IdentiFinderR425NaI
                };
                return;
            }
            if icontains(&model, "NG") || (icontains(&model, "2") && !icontains(&model, "LG")) {
                self.detector_type = DetectorType::IdentiFinderNG;
                return;
            }
            if icontains(&model, "LG") {
                self.detector_type = DetectorType::IdentiFinderLaBr3;
                return;
            }
            if icontains(&model, "T1") || icontains(&model, "T2") {
                self.detector_type = DetectorType::IdentiFinderTungsten;
                return;
            }
            for remark in &self.remarks {
                if (contains(remark, "35 mm") && contains(remark, "51 mm"))
                    || (contains(remark, "35mm") && contains(remark, "51mm"))
                    || contains(remark, "35x51")
                    || contains(remark, "35 x 51")
                {
                    self.detector_type = DetectorType::IdentiFinderNG;
                    return;
                }
                if contains(remark, "30x30")
                    || contains(remark, "30 x 30")
                    || contains(remark, "30mm")
                    || contains(remark, "LaBr")
                {
                    self.detector_type = DetectorType::IdentiFinderLaBr3;
                    return;
                }
            }
            if self.detector_type == DetectorType::Unknown {
                self.detector_type = DetectorType::IdentiFinderUnknown;
            }
            return;
        }

        if icontains(&self.manufacturer, "FLIR") || icontains(&model, "Interceptor") {
            self.detector_type = DetectorType::Interceptor;
            return;
        }

        if icontains(&model, "RIIDEye") {
            if icontains(&model, "LaBr") {
                self.detector_type = DetectorType::RIIDEyeLaBr;
                return;
            }
            if icontains(&model, "NaI") {
                self.detector_type = DetectorType::RIIDEyeNaI;
                return;
            }
        }

        if (icontains(&model, "SAM940")
            || icontains(&model, "SAM 940")
            || icontains(&model, "SAM Eagle"))
            && !icontains(&self.manufacturer, "Princeton")
        {
            self.detector_type = if icontains(&model, "LaBr") {
                DetectorType::Sam940LaBr3
            } else {
                DetectorType::Sam940
            };
            return;
        }

        if icontains(&model, "SAM") && icontains(&model, "945") {
            self.detector_type = DetectorType::Sam945;
            return;
        }
        if icontains(&model, "SAM") && icontains(&model, "950") {
            self.detector_type = DetectorType::Sam950;
            return;
        }

        if (icontains(&self.manufacturer, "ICx Radiation") || icontains(&self.manufacturer, "FLIR"))
            && icontains(&model, "Raider")
        {
            self.detector_type = DetectorType::MicroRaider;
            return;
        }

        if icontains(&model, "SRPM") && icontains(&model, "210") {
            if self.manufacturer.len() < 2 {
                self.manufacturer = "Leidos".to_owned();
            }
            self.detector_type = DetectorType::Srpm210;
            return;
        }

        if icontains(&model, "RadSeeker") {
            if icontains(&model, "CS") {
                self.detector_type = DetectorType::RadSeekerNaI;
            } else if icontains(&model, "CL")
                || icontains(&model, "DL")
                || icontains(&model, "LaBr")
            {
                self.detector_type = DetectorType::RadSeekerLaBr;
            }
            return;
        }

        if icontains(&self.manufacturer, "Symetrica")
            || icontains(&model, "VeriFinder")
            || icontains(&model, "Symetrica")
        {
            let is_verifinder = icontains(&model, "SN2")
                || icontains(&model, "VeriFinder")
                || icontains(&model, "SL2")
                || istarts_with(&self.instrument_id, "SG_");
            if is_verifinder {
                let mut is_labr = icontains(&model, "SL2");
                for m in self.measurements.iter().take(12) {
                    if is_labr {
                        break;
                    }
                    let desc = &m.detector_description;
                    let key = "Kind: ";
                    if let Some(pos) = desc.find(key) {
                        let rest = &desc[(pos + key.len())..];
                        let take_len = rest.len().min(8);
                        // Ensure valid UTF-8 boundary
                        let mut end = take_len;
                        while end > 0 && !rest.is_char_boundary(end) {
                            end -= 1;
                        }
                        let val = &rest[..end];
                        if icontains(val, "LaBr")
                            || icontains(val, "La-Br")
                            || icontains(val, "Br3")
                        {
                            is_labr = true;
                            break;
                        }
                        if icontains(val, "NaI") {
                            is_labr = false;
                            break;
                        }
                    }
                }
                self.detector_type = if is_labr {
                    DetectorType::VerifinderLaBr
                } else {
                    DetectorType::VerifinderNaI
                };
                return;
            }
        }

        if icontains(&self.manufacturer, "H3D") && icontains(&model, "400") {
            self.detector_type = DetectorType::H3D400;
            return;
        }

        if icontains(&model, "Fulcrum") {
            self.detector_type = if icontains(&model, "40") {
                DetectorType::Fulcrum40h
            } else {
                DetectorType::Fulcrum
            };
            return;
        }

        if icontains(&model, "RadiaCode-103G") {
            if self.manufacturer.is_empty() {
                self.manufacturer = "Scan-Electronics".to_owned();
            }
            self.detector_type = DetectorType::RadiaCodeGAGG10;
            return;
        }
        if icontains(&model, "RadiaCode-110") {
            if self.manufacturer.is_empty() {
                self.manufacturer = "Scan-Electronics".to_owned();
            }
            self.detector_type = DetectorType::RadiaCodeCsI14;
            return;
        }
        if icontains(&model, "RadiaCode") {
            if self.manufacturer.is_empty() {
                self.manufacturer = "Scan-Electronics".to_owned();
            }
            self.detector_type = DetectorType::RadiaCodeCsI10;
            return;
        }

        if icontains(&model, "Raysid") {
            if self.manufacturer.is_empty() {
                self.manufacturer = "IN-NEW".to_owned();
            }
            self.detector_type = DetectorType::Raysid;
        }
    }

    /// Recomputes file-level live/real times and gamma/neutron count totals from measurements.
    pub fn recalc_total_counts(&mut self) {
        self.gamma_live_time = 0.0;
        self.gamma_real_time = 0.0;
        self.gamma_count_sum = 0.0;
        self.neutron_counts_sum = 0.0;

        for meas in &self.measurements {
            if meas.gamma_counts.as_ref().is_some_and(|c| !c.is_empty()) {
                self.gamma_live_time += meas.live_time;
                self.gamma_real_time += meas.real_time;
            }
            self.gamma_count_sum += meas.gamma_count_sum;
            self.neutron_counts_sum += meas.neutron_counts_sum;
        }
    }

    /// Generates a deterministic pseudo-UUID matching C++ `SpecFile::generate_psuedo_uuid()`.
    pub fn generate_psuedo_uuid(&self) -> String {
        let mut seed: usize = 0;
        hash_combine(&mut seed, &self.gamma_live_time);
        hash_combine(&mut seed, &self.gamma_real_time);
        hash_combine(&mut seed, &self.gamma_count_sum);
        hash_combine(&mut seed, &self.neutron_counts_sum);
        hash_combine(&mut seed, &self.detector_names);
        hash_combine(&mut seed, &self.neutron_detector_names);
        if !self.remarks.is_empty() {
            hash_combine(&mut seed, &self.remarks);
        }
        hash_combine(&mut seed, &self.lane_number);
        if !self.measurement_location_name.is_empty() {
            hash_combine(&mut seed, &self.measurement_location_name);
        }
        if !self.inspection.is_empty() {
            hash_combine(&mut seed, &self.inspection);
        }
        hash_combine(&mut seed, &self.instrument_type);
        hash_combine(&mut seed, &self.manufacturer);
        hash_combine(&mut seed, &self.instrument_model);
        if valid_latitude(self.mean_latitude) && valid_longitude(self.mean_longitude) {
            hash_combine(&mut seed, &self.mean_latitude);
            hash_combine(&mut seed, &self.mean_longitude);
        }
        hash_combine(&mut seed, &self.instrument_id);
        hash_combine(&mut seed, &self.measurements.len());
        hash_combine(&mut seed, &(self.detector_type as i32));
        hash_combine(&mut seed, &self.measurement_operator);

        for meas in &self.measurements {
            hash_combine(&mut seed, &meas.live_time());
            hash_combine(&mut seed, &meas.real_time());
            hash_combine(&mut seed, &meas.gamma_count_sum());
            hash_combine(&mut seed, &meas.neutron_counts_sum());
            if valid_latitude(meas.latitude()) {
                hash_combine(&mut seed, &meas.latitude());
            }
            if valid_longitude(meas.longitude()) {
                hash_combine(&mut seed, &meas.longitude());
            }
        }

        let mut uuid = if let Some(first) = self.measurements.first()
            && !is_special(first.start_time)
        {
            to_iso_string(first.start_time)
        } else {
            to_iso_string(time_from_string(
                "1982-07-28 23:59:59:000".to_owned(),
                DateParseEndianType::MiddleEndianFirst,
            ))
        };

        if uuid.len() >= 15 {
            let frac = if uuid.len() >= 18 {
                &uuid[16..18]
            } else {
                "00"
            };
            uuid = format!("{}{}-{}-4{frac}", &uuid[2..8], &uuid[9..11], &uuid[11..15]);
        }

        let seed64 = seed as u64;
        // C++ uses decimal formatting via `stringstream << setw(16) << setfill('0') << seed64`
        let seedstr = format!("{seed64:016}");
        if seedstr.len() >= 16 {
            uuid.push_str(&seedstr[0..1]);
            uuid.push_str("-a");
            uuid.push_str(&seedstr[1..4]);
            uuid.push('-');
            uuid.push_str(&seedstr[4..16]);
        }
        uuid
    }

    /// Suggests the best [`EnergyCalibration`] to rebin/sum into for the given samples and detectors.
    pub fn suggested_sum_energy_calibration(
        &self,
        sample_numbers: &BTreeSet<i32>,
        detector_names: &[String],
    ) -> Result<Option<Arc<EnergyCalibration>>> {
        if sample_numbers.is_empty() || detector_names.is_empty() {
            return Ok(None);
        }

        for &sample in sample_numbers {
            if !self.sample_numbers.contains(&sample) {
                return Err(SpecUtilsError::SpecFile(format!(
                    "suggested_sum_energy_calibration: invalid sample number {sample}"
                )));
            }
        }
        for name in detector_names {
            if !self.detector_names.contains(name) {
                return Err(SpecUtilsError::SpecFile(format!(
                    "suggested_sum_energy_calibration: invalid detector name '{name}'"
                )));
            }
        }

        let has_common = (self.properties_flags & measurement_properties::HAS_COMMON_BINNING) != 0;
        let energy_range = |cal: &Option<Arc<EnergyCalibration>>| -> f32 {
            cal.as_ref().map_or(0.0, |c| {
                c.upper_energy().unwrap_or(0.0) - c.lower_energy().unwrap_or(0.0)
            })
        };

        let mut energy_cal: Option<Arc<EnergyCalibration>> = None;
        for meas in &self.measurements {
            if !sample_numbers.contains(&meas.sample_number) {
                continue;
            }
            if !detector_names.iter().any(|n| n == &meas.detector_name) {
                continue;
            }
            let this_cal = &meas.energy_calibration;
            if this_cal.cal_type() != EnergyCalType::InvalidEquationType {
                if has_common {
                    return Ok(Some(Arc::clone(this_cal)));
                }
                if energy_cal
                    .as_ref()
                    .is_some_and(|c| Arc::ptr_eq(c, this_cal))
                {
                    continue;
                }
                let this_nch = this_cal.num_channels();
                let prev_nch = energy_cal.as_ref().map_or(0, |c| c.num_channels());
                let prev_range = energy_range(&energy_cal);
                let this_range =
                    this_cal.upper_energy().unwrap_or(0.0) - this_cal.lower_energy().unwrap_or(0.0);
                if energy_cal.is_none()
                    || prev_nch < this_nch
                    || (prev_nch == this_nch && prev_range < this_range)
                {
                    energy_cal = Some(Arc::clone(this_cal));
                }
            }
        }

        Ok(energy_cal)
    }

    /// Sums gamma spectra and neutron counts for the specified samples and detectors.
    pub fn sum_measurements(
        &self,
        sample_numbers: &BTreeSet<i32>,
        det_names: &[String],
        ene_cal: Option<Arc<EnergyCalibration>>,
    ) -> Result<Option<Measurement>> {
        if det_names.is_empty() || sample_numbers.is_empty() {
            return Ok(None);
        }

        for &sample in sample_numbers {
            if !self.sample_numbers.contains(&sample) {
                return Err(SpecUtilsError::SpecFile(format!(
                    "sum_measurements: invalid sample number passed in ('{sample}')"
                )));
            }
        }
        for name in det_names {
            if !self.detector_names.contains(name) {
                return Err(SpecUtilsError::SpecFile(format!(
                    "sum_measurements: invalid detector name passed in ('{name}')"
                )));
            }
        }

        let ene_cal = match ene_cal {
            Some(c) => c,
            None => match self.suggested_sum_energy_calibration(sample_numbers, det_names)? {
                Some(c) => c,
                None => return Ok(None),
            },
        };

        if ene_cal.cal_type() == EnergyCalType::InvalidEquationType {
            return Err(SpecUtilsError::SpecFile(
                "sum_measurements: called with InvalidEquationType energy calibration".to_owned(),
            ));
        }

        let mut data_h = Measurement::new();
        data_h.energy_calibration = Arc::clone(&ene_cal);
        if self.measurements.len() == 1 {
            data_h.title = self.measurements[0].title.clone();
        } else {
            data_h.title = self.filename.clone();
        }
        data_h.sample_number = if sample_numbers.len() == 1 {
            sample_numbers.iter().next().copied().unwrap_or(-1)
        } else {
            -1
        };
        data_h.start_time = TimePoint(i64::MAX);

        if det_names.len() == 1 {
            let name = &det_names[0];
            data_h.detector_name = name.clone();
            if let Some(pos) = self.detector_names.iter().position(|n| n == name) {
                data_h.detector_number = self.detector_numbers[pos];
            }
        } else {
            data_h.detector_name = "Summed".to_owned();
            data_h.detector_number = -1;
        }

        let all_binning_same =
            (self.properties_flags & measurement_properties::HAS_COMMON_BINNING) != 0;

        let mut num_gps = 0usize;
        let mut avrg_latitude = 0.0_f64;
        let mut avrg_longitude = 0.0_f64;
        let mut total_num_gamma_spec = 0usize;
        let mut source_types = BTreeSet::new();
        let mut remarks = BTreeSet::new();
        let mut first_gamma_meas: Option<&Measurement> = None;
        let mut common_spectra: Vec<&Arc<Vec<f32>>> = Vec::new();
        type CalGroup<'a> = (Arc<EnergyCalibration>, Vec<&'a Arc<Vec<f32>>>);
        let mut cal_groups: Vec<CalGroup<'_>> = Vec::new();

        for &sample_number in sample_numbers {
            for det in det_names {
                let Some(meas) = self.measurement(sample_number, det) else {
                    continue;
                };
                if meas.start_time < data_h.start_time {
                    data_h.start_time = meas.start_time;
                }
                data_h.neutron_counts_sum += meas.neutron_counts_sum;
                data_h.contained_neutron |= meas.contained_neutron;
                if data_h.neutron_counts.len() < meas.neutron_counts.len() {
                    data_h
                        .neutron_counts
                        .resize(meas.neutron_counts.len(), 0.0_f32);
                }
                for (dst, &src) in data_h
                    .neutron_counts
                    .iter_mut()
                    .zip(meas.neutron_counts.iter())
                {
                    *dst += src;
                }
                if meas.contained_neutron {
                    data_h.neutron_live_time += meas.neutron_live_time();
                }
                for r in &meas.remarks {
                    remarks.insert(r.clone());
                }
                source_types.insert(meas.source_type);

                if meas.dose_rate >= 0.0 {
                    if data_h.dose_rate >= 0.0 {
                        data_h.dose_rate += meas.dose_rate;
                    } else {
                        data_h.dose_rate = meas.dose_rate;
                    }
                }
                if meas.exposure_rate >= 0.0 {
                    if data_h.exposure_rate >= 0.0 {
                        data_h.exposure_rate += meas.exposure_rate;
                    } else {
                        data_h.exposure_rate = meas.exposure_rate;
                    }
                }
                if meas.pcf_tag != 0 {
                    data_h.pcf_tag = meas.pcf_tag;
                }
                if meas.has_gps_info() {
                    num_gps += 1;
                    avrg_latitude += meas.latitude();
                    avrg_longitude += meas.longitude();
                }

                if let Some(gc) = &meas.gamma_counts
                    && gc.len() > 3
                    && meas.energy_calibration.valid()
                {
                    data_h.live_time += meas.live_time;
                    data_h.real_time += meas.real_time;
                    data_h.gamma_count_sum += meas.gamma_count_sum;
                    if first_gamma_meas.is_none() {
                        first_gamma_meas = Some(meas);
                    }
                    total_num_gamma_spec += 1;

                    if all_binning_same {
                        common_spectra.push(gc);
                    } else if let Some(group) = cal_groups
                        .iter_mut()
                        .find(|(c, _)| Arc::ptr_eq(c, &meas.energy_calibration))
                    {
                        group.1.push(gc);
                    } else {
                        cal_groups.push((Arc::clone(&meas.energy_calibration), vec![gc]));
                    }
                }
            }
        }

        if total_num_gamma_spec == 0 {
            return Ok(None);
        }

        if source_types.len() == 1
            && let Some(&st) = source_types.iter().next()
        {
            data_h.source_type = st;
        }

        if total_num_gamma_spec == 1
            && let Some(first_m) = first_gamma_meas
        {
            data_h.sample_number = first_m.sample_number;
            data_h.occupied = first_m.occupied;
            data_h.detector_name = first_m.detector_name.clone();
            data_h.detector_number = first_m.detector_number;
            data_h.detector_description = first_m.detector_description.clone();
            data_h.quality_status = first_m.quality_status;
            data_h.location = first_m.location.clone();
        }

        if total_num_gamma_spec > 1 && num_gps > 0 {
            avrg_latitude /= num_gps as f64;
            avrg_longitude /= num_gps as f64;
            data_h.set_position(avrg_longitude, avrg_latitude, TimePoint::default());
        }

        if all_binning_same {
            let spec_size = common_spectra.first().map_or(0, |s| s.len());
            let mut result_vec = vec![0.0_f32; spec_size];
            for spec in &common_spectra {
                let nsum = spec_size.min(spec.len());
                for i in 0..nsum {
                    result_vec[i] += spec[i];
                }
            }

            let mut orig_bin: Option<Arc<EnergyCalibration>> = None;
            for m in &self.measurements {
                if m.energy_calibration.cal_type() != EnergyCalType::InvalidEquationType {
                    if !Arc::ptr_eq(&m.energy_calibration, &ene_cal)
                        && *m.energy_calibration != *ene_cal
                    {
                        orig_bin = Some(Arc::clone(&m.energy_calibration));
                    }
                    break;
                }
            }

            if let Some(ob) = orig_bin
                && let (Some(orig_e), Some(new_e)) =
                    (ob.channel_energies(), ene_cal.channel_energies())
            {
                result_vec = rebin_by_lower_edge(orig_e, &result_vec, new_e)?;
            }
            data_h.gamma_counts = Some(Arc::new(result_vec));
        } else {
            let spec_size = ene_cal.num_channels();
            let mut summed_counts = vec![0.0_f32; spec_size];
            let out_energies = ene_cal.channel_energies().ok_or_else(|| {
                SpecUtilsError::SpecFile("sum_measurements: missing output energies".to_owned())
            })?;

            for (cal, specs) in cal_groups {
                let Some(first_spec) = specs.first() else {
                    continue;
                };
                let mut group_sum = first_spec.as_ref().clone();
                for spec in specs.iter().skip(1) {
                    let n = group_sum.len().min(spec.len());
                    for i in 0..n {
                        group_sum[i] += spec[i];
                    }
                }
                let in_energies = cal.channel_energies().ok_or_else(|| {
                    SpecUtilsError::SpecFile("sum_measurements: missing input energies".to_owned())
                })?;
                let out_counts = rebin_by_lower_edge(in_energies, &group_sum, out_energies)?;
                for i in 0..spec_size.min(out_counts.len()) {
                    summed_counts[i] += out_counts[i];
                }
            }
            data_h.gamma_counts = Some(Arc::new(summed_counts));
        }

        if is_special(data_h.start_time) {
            data_h.start_time = TimePoint::default();
        }
        data_h.remarks = remarks.into_iter().collect();
        Ok(Some(data_h))
    }

    /// Applies one or more energy calibrations from a CALp stream to this `SpecFile`.
    pub fn set_energy_calibration_from_calp_file<R: BufRead + Seek>(
        &mut self,
        reader: &mut R,
    ) -> Result<()> {
        let start_pos = reader.stream_position()?;
        let res: Result<()> = (|| {
            let mut fewest_num_channel = 65_537usize;
            let mut max_num_channels = 0usize;
            let mut det_to_cal: BTreeMap<(String, usize), Option<Arc<EnergyCalibration>>> =
                BTreeMap::new();

            for m in &self.measurements {
                let nchan = m.num_gamma_channels();
                if nchan > 3 {
                    fewest_num_channel = fewest_num_channel.min(nchan);
                    max_num_channels = max_num_channels.max(nchan);
                    det_to_cal.insert((m.detector_name.clone(), nchan), None);
                }
            }
            if max_num_channels < 3 {
                return Err(SpecUtilsError::SpecFile(
                    "No gamma spectra to apply CALp to.".to_owned(),
                ));
            }

            let mut read_any = false;
            loop {
                let calp_pos = reader.stream_position()?;
                let (cal, name) = match energy_cal_from_calp_file(reader, fewest_num_channel) {
                    Ok(v) => v,
                    Err(_) => {
                        if !read_any {
                            return Err(SpecUtilsError::SpecFile(
                                "CALp file was invalid, or incompatible".to_owned(),
                            ));
                        }
                        break;
                    }
                };
                read_any = true;
                let cal_arc = Arc::new(cal);

                let mut nchan_to_cal: BTreeMap<usize, Arc<EnergyCalibration>> = BTreeMap::new();
                nchan_to_cal.insert(fewest_num_channel, Arc::clone(&cal_arc));

                for ((meas_det_name, nchan), slot) in &mut det_to_cal {
                    if !name.is_empty() && meas_det_name != &name {
                        continue;
                    }
                    let target_cal = if let Some(existing) = nchan_to_cal.get(nchan) {
                        Arc::clone(existing)
                    } else {
                        let c = match cal_arc.cal_type() {
                            EnergyCalType::Polynomial
                            | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                                let mut nc = EnergyCalibration::new();
                                nc.set_polynomial(
                                    *nchan,
                                    cal_arc.coefficients(),
                                    cal_arc.deviation_pairs(),
                                )?;
                                Arc::new(nc)
                            }
                            EnergyCalType::FullRangeFraction => {
                                let mut nc = EnergyCalibration::new();
                                nc.set_full_range_fraction(
                                    *nchan,
                                    cal_arc.coefficients(),
                                    cal_arc.deviation_pairs(),
                                )?;
                                Arc::new(nc)
                            }
                            EnergyCalType::LowerChannelEdge => {
                                reader.seek(SeekFrom::Start(calp_pos))?;
                                let (nc, _) = energy_cal_from_calp_file(reader, *nchan)?;
                                Arc::new(nc)
                            }
                            EnergyCalType::InvalidEquationType => {
                                return Err(SpecUtilsError::SpecFile(
                                    "Invalid calibration type???".to_owned(),
                                ));
                            }
                        };
                        nchan_to_cal.insert(*nchan, Arc::clone(&c));
                        c
                    };
                    *slot = Some(target_cal);
                }
            }

            for ((det_name, nchan), cal_opt) in &det_to_cal {
                if !cal_opt.as_ref().is_some_and(|c| c.valid()) {
                    return Err(SpecUtilsError::SpecFile(format!(
                        "Failed to get an energy calibration for detector '{det_name}' with {nchan} channels, from the CALp file."
                    )));
                }
            }

            for m in &mut self.measurements {
                let nchan = m.num_gamma_channels();
                if nchan <= 3 {
                    continue;
                }
                if let Some(Some(cal)) = det_to_cal.get(&(m.detector_name.clone(), nchan)) {
                    Arc::make_mut(m).set_energy_calibration(Arc::clone(cal))?;
                }
            }

            if (self.properties_flags & measurement_properties::HAS_COMMON_BINNING) != 0 {
                let mut common_cal: Option<&Arc<EnergyCalibration>> = None;
                for m in &self.measurements {
                    if m.num_gamma_channels() == 0 {
                        continue;
                    }
                    let cal = &m.energy_calibration;
                    match common_cal {
                        None => common_cal = Some(cal),
                        Some(cc) => {
                            if !Arc::ptr_eq(cal, cc) && **cal != **cc {
                                self.properties_flags &=
                                    !measurement_properties::HAS_COMMON_BINNING;
                                break;
                            }
                        }
                    }
                }
            }

            self.modified = true;
            self.modified_since_decode = true;
            Ok(())
        })();

        if res.is_err() {
            let _ = reader.seek(SeekFrom::Start(start_pos));
        }
        res
    }
}
