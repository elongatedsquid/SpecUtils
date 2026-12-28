// Ported from: SpecUtils/SpecFile.h, src/SpecFile.cpp

//! Core [`SpecFile`] container, [`Measurement`], analysis results, multimedia data,
//! and format load/save dispatch.

pub mod analysis;
pub mod aram;
pub mod asc;
pub mod aspect;
pub mod boost_hash;
pub mod chn;
pub mod cleanup;
pub mod cnf;
pub mod csv;
pub mod enums;
#[cfg(feature = "equality-checks")]
pub mod equality;
pub mod gr135;
pub mod json;
pub mod lis;
pub mod lsrm;
pub mod lzs;
pub mod mca;
pub mod measurement;
pub mod mpa;
pub mod mps;
pub mod multiact;
pub mod n42;
pub mod pcf;
pub mod phd;
pub mod radiacode;
pub mod spc;
pub mod spe;
pub mod spmdf;
#[cfg(feature = "templates")]
pub mod template;
pub mod tka;
pub mod uraider;
#[cfg(feature = "uri-spectra")]
pub mod uri;
pub mod xml_other;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::sync::Arc;

use crate::date_time::TimePoint;
use crate::energy_calibration::{EnergyCalType, EnergyCalibration};
use crate::filesystem::{is_directory, is_file};
use crate::parse_utils::{valid_latitude, valid_longitude};
use crate::spec_file::cleanup::compare_by_derived_sample_det_time;
use crate::string_algo::{ireplace_all, istarts_with, parse_int, to_lower_ascii};
use crate::{Result, SpecUtilsError};

pub use analysis::{
    DetectorAnalysis, DetectorAnalysisResult, MultimediaData, MultimediaEncodingType,
};
pub use enums::{
    DerivedVariantToKeep, DetectorType, OccupancyStatus, ParserType, QualityStatus,
    SaveSpectrumAsType, SourceType, SpcBinaryType, SpectrumType, cleanup_flags,
    derived_data_properties, detector_type_to_string, measurement_properties,
    save_format_description, spectrum_type_description, spectrum_type_from_description,
    suggested_name_ending,
};
pub use measurement::{Measurement, gamma_integral};

/// Represents a radiation spectrum file containing one or more [`Measurement`] records.
#[derive(Debug, Clone)]
pub struct SpecFile {
    pub(crate) gamma_live_time: f64,
    pub(crate) gamma_real_time: f64,
    pub(crate) gamma_count_sum: f64,
    pub(crate) neutron_counts_sum: f64,
    pub(crate) filename: String,
    pub(crate) detector_names: Vec<String>,
    pub(crate) detector_numbers: Vec<i32>,
    pub(crate) gamma_detector_names: Vec<String>,
    pub(crate) neutron_detector_names: Vec<String>,
    pub(crate) uuid: String,
    pub(crate) remarks: Vec<String>,
    pub(crate) parse_warnings: Vec<String>,
    pub(crate) lane_number: i32,
    pub(crate) measurement_location_name: String,
    pub(crate) inspection: String,
    pub(crate) measurement_operator: String,
    pub(crate) sample_numbers: BTreeSet<i32>,
    pub(crate) sample_to_measurements: BTreeMap<i32, Vec<usize>>,
    pub(crate) detector_type: DetectorType,
    pub(crate) instrument_type: String,
    pub(crate) manufacturer: String,
    pub(crate) instrument_model: String,
    pub(crate) instrument_id: String,
    pub(crate) component_versions: Vec<(String, String)>,
    pub(crate) measurements: Vec<Arc<Measurement>>,
    pub(crate) mean_latitude: f64,
    pub(crate) mean_longitude: f64,
    pub(crate) detectors_analysis: Option<Arc<DetectorAnalysis>>,
    pub(crate) multimedia_data: Vec<Arc<MultimediaData>>,
    pub(crate) properties_flags: u32,
    pub(crate) modified: bool,
    pub(crate) modified_since_decode: bool,
}

impl Default for SpecFile {
    fn default() -> Self {
        Self::new()
    }
}

impl SpecFile {
    pub fn new() -> Self {
        Self {
            gamma_live_time: 0.0,
            gamma_real_time: 0.0,
            gamma_count_sum: 0.0,
            neutron_counts_sum: 0.0,
            filename: String::new(),
            detector_names: Vec::new(),
            detector_numbers: Vec::new(),
            gamma_detector_names: Vec::new(),
            neutron_detector_names: Vec::new(),
            uuid: String::new(),
            remarks: Vec::new(),
            parse_warnings: Vec::new(),
            lane_number: -1,
            measurement_location_name: String::new(),
            inspection: String::new(),
            measurement_operator: String::new(),
            sample_numbers: BTreeSet::new(),
            sample_to_measurements: BTreeMap::new(),
            detector_type: DetectorType::Unknown,
            instrument_type: String::new(),
            manufacturer: String::new(),
            instrument_model: String::new(),
            instrument_id: String::new(),
            component_versions: Vec::new(),
            measurements: Vec::new(),
            mean_latitude: -999.9,
            mean_longitude: -999.9,
            detectors_analysis: None,
            multimedia_data: Vec::new(),
            properties_flags: 0,
            modified: false,
            modified_since_decode: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    // --- Simple accessors ---

    pub fn modified(&self) -> bool {
        self.modified
    }

    pub fn reset_modified(&mut self) {
        self.modified = false;
    }

    pub fn modified_since_decode(&self) -> bool {
        self.modified_since_decode
    }

    pub fn reset_modified_since_decode(&mut self) {
        self.modified_since_decode = false;
    }

    pub fn gamma_live_time(&self) -> f64 {
        self.gamma_live_time
    }

    pub fn gamma_real_time(&self) -> f64 {
        self.gamma_real_time
    }

    pub fn gamma_count_sum(&self) -> f64 {
        self.gamma_count_sum
    }

    pub fn neutron_counts_sum(&self) -> f64 {
        self.neutron_counts_sum
    }

    pub fn filename(&self) -> &str {
        &self.filename
    }

    pub fn detector_names(&self) -> &[String] {
        &self.detector_names
    }

    pub fn detector_numbers(&self) -> &[i32] {
        &self.detector_numbers
    }

    pub fn gamma_detector_names(&self) -> &[String] {
        &self.gamma_detector_names
    }

    pub fn neutron_detector_names(&self) -> &[String] {
        &self.neutron_detector_names
    }

    pub fn uuid(&self) -> &str {
        &self.uuid
    }

    pub fn remarks(&self) -> &[String] {
        &self.remarks
    }

    pub fn parse_warnings(&self) -> &[String] {
        &self.parse_warnings
    }

    pub fn lane_number(&self) -> i32 {
        self.lane_number
    }

    pub fn measurement_location_name(&self) -> &str {
        &self.measurement_location_name
    }

    pub fn inspection(&self) -> &str {
        &self.inspection
    }

    pub fn measurement_operator(&self) -> &str {
        &self.measurement_operator
    }

    pub fn sample_numbers(&self) -> &BTreeSet<i32> {
        &self.sample_numbers
    }

    pub fn num_measurements(&self) -> usize {
        self.measurements.len()
    }

    pub fn detector_type(&self) -> DetectorType {
        self.detector_type
    }

    pub fn instrument_type(&self) -> &str {
        &self.instrument_type
    }

    pub fn manufacturer(&self) -> &str {
        &self.manufacturer
    }

    pub fn instrument_model(&self) -> &str {
        &self.instrument_model
    }

    pub fn instrument_id(&self) -> &str {
        &self.instrument_id
    }

    pub fn component_versions(&self) -> &[(String, String)] {
        &self.component_versions
    }

    pub fn measurements(&self) -> &[Arc<Measurement>] {
        &self.measurements
    }

    pub fn measurement_at_index(&self, num: usize) -> Result<&Arc<Measurement>> {
        self.measurements.get(num).ok_or_else(|| {
            SpecUtilsError::SpecFile("SpecFile::measurement(size_t): invalid index".to_owned())
        })
    }

    pub fn detectors_analysis(&self) -> Option<&Arc<DetectorAnalysis>> {
        self.detectors_analysis.as_ref()
    }

    pub fn multimedia_data(&self) -> &[Arc<MultimediaData>] {
        &self.multimedia_data
    }

    pub fn has_gps_info(&self) -> bool {
        valid_longitude(self.mean_longitude) && valid_latitude(self.mean_latitude)
    }

    pub fn mean_latitude(&self) -> f64 {
        self.mean_latitude
    }

    pub fn mean_longitude(&self) -> f64 {
        self.mean_longitude
    }

    pub fn passthrough(&self) -> bool {
        (self.properties_flags & measurement_properties::PASSTHROUGH_OR_SEARCH_MODE) != 0
    }

    pub fn contains_derived_data(&self) -> bool {
        (self.properties_flags & measurement_properties::DERIVED_DATA_MEASUREMENTS) != 0
    }

    pub fn contains_non_derived_data(&self) -> bool {
        (self.properties_flags & measurement_properties::NON_DERIVED_DATA_MEASUREMENTS) != 0
    }

    pub fn properties_flags(&self) -> u32 {
        self.properties_flags
    }

    // --- Simple setters ---

    pub fn set_filename(&mut self, name: impl Into<String>) {
        self.filename = name.into();
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_remarks(&mut self, remarks: Vec<String>) {
        self.remarks = remarks;
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn add_remark(&mut self, remark: impl Into<String>) {
        self.remarks.push(remark.into());
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_parse_warnings(&mut self, warnings: Vec<String>) {
        self.parse_warnings = warnings;
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_uuid(&mut self, uuid: impl Into<String>) {
        self.uuid = uuid.into();
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_lane_number(&mut self, num: i32) {
        self.lane_number = num;
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_measurement_location_name(&mut self, name: impl Into<String>) {
        self.measurement_location_name = name.into();
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_inspection(&mut self, inspection: impl Into<String>) {
        self.inspection = inspection.into();
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_instrument_type(&mut self, inst_type: impl Into<String>) {
        self.instrument_type = inst_type.into();
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_detector_type(&mut self, det_type: DetectorType) {
        self.detector_type = det_type;
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_manufacturer(&mut self, manufacturer: impl Into<String>) {
        self.manufacturer = manufacturer.into();
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_instrument_model(&mut self, model: impl Into<String>) {
        self.instrument_model = model.into();
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_instrument_id(&mut self, id: impl Into<String>) {
        self.instrument_id = id.into();
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn set_detectors_analysis(&mut self, ana: DetectorAnalysis) {
        let new_empty = ana.is_empty();
        if new_empty && self.detectors_analysis.is_none() {
            return;
        }
        if new_empty {
            self.detectors_analysis = None;
        } else {
            self.detectors_analysis = Some(Arc::new(ana));
        }
        self.modified = true;
        self.modified_since_decode = true;
    }

    pub fn clear_multimedia_data(&mut self) {
        self.multimedia_data.clear();
    }

    pub fn add_multimedia_data(&mut self, data: MultimediaData) {
        self.multimedia_data.push(Arc::new(data));
    }

    pub fn set_multimedia_data(&mut self, data: Vec<Arc<MultimediaData>>) {
        self.multimedia_data = data;
        self.modified = true;
        self.modified_since_decode = true;
    }

    // --- Lookup helpers ---

    fn find_measurement_index(&self, meas: &Arc<Measurement>) -> Option<usize> {
        self.measurements.iter().position(|m| Arc::ptr_eq(m, meas))
    }

    pub fn measurement(&self, sample_number: i32, det_name: &str) -> Option<&Arc<Measurement>> {
        let idx = self.detector_names.iter().position(|n| n == det_name)?;
        let det_num = self.detector_numbers[idx];
        self.measurement_by_det_num(sample_number, det_num)
    }

    pub fn measurement_by_det_num(
        &self,
        sample_number: i32,
        detector_number: i32,
    ) -> Option<&Arc<Measurement>> {
        if (self.properties_flags
            & (measurement_properties::NOT_SAMPLE_DETECTOR_TIME_SORTED
                | measurement_properties::DERIVED_DATA_MEASUREMENTS))
            != 0
        {
            let indices = self.sample_to_measurements.get(&sample_number)?;
            for &ind in indices {
                if self.measurements[ind].detector_number == detector_number {
                    return Some(&self.measurements[ind]);
                }
            }
            return None;
        }

        let pos = self.measurements.partition_point(|m| {
            if m.sample_number == sample_number {
                m.detector_number < detector_number
            } else {
                m.sample_number < sample_number
            }
        });
        let m = self.measurements.get(pos)?;
        if m.sample_number == sample_number && m.detector_number == detector_number {
            Some(m)
        } else {
            None
        }
    }

    pub fn sample_measurements(&self, sample: i32) -> Vec<&Arc<Measurement>> {
        match self.sample_to_measurements.get(&sample) {
            Some(indices) => indices
                .iter()
                .filter_map(|&i| self.measurements.get(i))
                .collect(),
            None => Vec::new(),
        }
    }

    pub fn occupancy_number_from_remarks(&self) -> i32 {
        for s in &self.remarks {
            if istarts_with(s, "Occupancy number = ") {
                if let Some(val) = parse_int(&s[19..]) {
                    return val;
                }
            } else if istarts_with(s, "OccupancyNumber") {
                let rest = &s[15..];
                let trimmed = rest.trim_start_matches([' ', ':', '\t', '\n', '\r', '=']);
                if !trimmed.is_empty()
                    && let Some(val) = parse_int(trimmed)
                {
                    return val;
                }
            }
        }
        -1
    }

    pub fn gamma_channel_counts(&self) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        for m in &self.measurements {
            let n = m.num_gamma_channels();
            if n > 0 {
                out.insert(n);
            }
        }
        out
    }

    pub fn num_gamma_channels(&self) -> usize {
        let mut max_n = 0usize;
        for m in &self.measurements {
            let n = m.num_gamma_channels();
            if n > 6 {
                return n;
            }
            max_n = max_n.max(n);
        }
        max_n
    }

    pub fn contained_neutron(&self) -> bool {
        self.measurements.iter().any(|m| m.contained_neutron)
    }

    pub fn background_sample_number(&self) -> i32 {
        for m in &self.measurements {
            if m.source_type == SourceType::Background {
                return m.sample_number;
            }
        }
        i32::MIN
    }

    pub fn detector_names_to_numbers(&self, det_names: &[String]) -> Result<BTreeSet<i32>> {
        let mut out = BTreeSet::new();
        for name in det_names {
            let pos = self
                .detector_names
                .iter()
                .position(|n| n == name)
                .ok_or_else(|| {
                    SpecUtilsError::SpecFile(format!(
                        "Invalid detector name ('{name}') in the input"
                    ))
                })?;
            out.insert(self.detector_numbers[pos]);
        }
        Ok(out)
    }

    pub fn memory_size(&self) -> usize {
        let mut size = std::mem::size_of::<Self>();
        size += self.filename.capacity();
        for s in &self.detector_names {
            size += s.capacity();
        }
        size += self.detector_numbers.capacity() * std::mem::size_of::<i32>();
        for s in &self.gamma_detector_names {
            size += s.capacity();
        }
        for s in &self.neutron_detector_names {
            size += s.capacity();
        }
        size += self.uuid.capacity();
        for s in &self.remarks {
            size += s.capacity();
        }
        size += self.measurement_location_name.capacity();
        size += self.inspection.capacity();
        size += self.sample_numbers.len() * std::mem::size_of::<i32>();
        for v in self.sample_to_measurements.values() {
            size += v.capacity() * std::mem::size_of::<usize>();
        }
        size += self.instrument_type.capacity();
        size += self.manufacturer.capacity();
        size += self.instrument_model.capacity();
        size += self.instrument_id.capacity();
        size += self.measurements.capacity() * std::mem::size_of::<Arc<Measurement>>();

        let mut cals_seen: Vec<*const EnergyCalibration> = Vec::new();
        let mut locs_seen: Vec<*const crate::location::LocationState> = Vec::new();
        for m in &self.measurements {
            size += m.memory_size();
            let cptr = Arc::as_ptr(&m.energy_calibration);
            if cals_seen.contains(&cptr) {
                size = size.saturating_sub(m.energy_calibration.memory_size());
            } else {
                cals_seen.push(cptr);
            }
            if let Some(loc) = &m.location {
                let lptr = Arc::as_ptr(loc);
                if locs_seen.contains(&lptr) {
                    size = size.saturating_sub(loc.memory_size());
                } else {
                    locs_seen.push(lptr);
                }
            }
        }
        size
    }

    // --- Measurement-level setters through SpecFile ---

    pub fn set_live_time(&mut self, lt: f64, meas: &Arc<Measurement>) -> Result<()> {
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "SpecFile::set_live_time(...): measurement passed in didnt belong to this SpecFile"
                    .to_owned(),
            )
        })?;
        let old_lt = self.measurements[idx].live_time;
        let has_gamma = self.measurements[idx].num_gamma_channels() > 0;
        Arc::make_mut(&mut self.measurements[idx]).live_time = lt;
        if has_gamma {
            self.gamma_live_time += lt - old_lt;
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn set_real_time(&mut self, rt: f64, meas: &Arc<Measurement>) -> Result<()> {
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "SpecFile::set_real_time(...): measurement passed in didnt belong to this SpecFile"
                    .to_owned(),
            )
        })?;
        let old_rt = self.measurements[idx].real_time;
        let has_gamma = self.measurements[idx].num_gamma_channels() > 0;
        Arc::make_mut(&mut self.measurements[idx]).real_time = rt;
        if has_gamma {
            self.gamma_real_time += rt - old_rt;
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn set_start_time(&mut self, timestamp: TimePoint, meas: &Arc<Measurement>) -> Result<()> {
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "SpecFile::set_start_time(...): measurement passed in didnt belong to this SpecFile"
                    .to_owned(),
            )
        })?;
        Arc::make_mut(&mut self.measurements[idx]).set_start_time(timestamp);
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn set_measurement_remarks(
        &mut self,
        remarks: Vec<String>,
        meas: &Arc<Measurement>,
    ) -> Result<()> {
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "SpecFile::set_remarks(...): measurement passed in didnt belong to this SpecFile"
                    .to_owned(),
            )
        })?;
        Arc::make_mut(&mut self.measurements[idx]).set_remarks(remarks);
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn set_source_type(&mut self, st: SourceType, meas: &Arc<Measurement>) -> Result<()> {
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "SpecFile::set_source_type(...): measurement passed in didnt belong to this SpecFile"
                    .to_owned(),
            )
        })?;
        Arc::make_mut(&mut self.measurements[idx]).set_source_type(st);
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn set_position(
        &mut self,
        longitude: f64,
        latitude: f64,
        position_time: TimePoint,
        meas: &Arc<Measurement>,
    ) -> Result<()> {
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "SpecFile::set_position(...): measurement passed in didnt belong to this SpecFile"
                    .to_owned(),
            )
        })?;
        Arc::make_mut(&mut self.measurements[idx]).set_position(longitude, latitude, position_time);

        let mut n_gps = 0usize;
        self.mean_latitude = 0.0;
        self.mean_longitude = 0.0;
        for m in &self.measurements {
            if m.has_gps_info() {
                n_gps += 1;
                self.mean_latitude += m.latitude();
                self.mean_longitude += m.longitude();
            }
        }
        if n_gps == 0 {
            self.mean_latitude = -999.9;
            self.mean_longitude = -999.9;
        } else {
            self.mean_latitude /= n_gps as f64;
            self.mean_longitude /= n_gps as f64;
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn set_title(&mut self, title: impl Into<String>, meas: &Arc<Measurement>) -> Result<()> {
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "SpecFile::set_title(...): measurement passed in didnt belong to this SpecFile"
                    .to_owned(),
            )
        })?;
        Arc::make_mut(&mut self.measurements[idx]).set_title(title);
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn set_contained_neutrons(
        &mut self,
        contained: bool,
        counts: f64,
        meas: &Arc<Measurement>,
        neutron_live_time: f64,
    ) -> Result<()> {
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "SpecFile::set_contained_neutrons(...): measurement passed in didnt belong to this SpecFile"
                    .to_owned(),
            )
        })?;
        let m = Arc::make_mut(&mut self.measurements[idx]);
        m.contained_neutron = contained;
        if contained {
            m.neutron_counts = vec![counts];
            m.neutron_counts_sum = counts;
            m.neutron_live_time = if neutron_live_time > 0.0 && neutron_live_time.is_finite() {
                neutron_live_time
            } else {
                0.0
            };
        } else {
            m.neutron_counts.clear();
            m.neutron_counts_sum = 0.0;
            m.neutron_live_time = 0.0;
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    // --- Collection & detector mutations ---

    pub fn add_measurement(&mut self, mut meas: Measurement, do_cleanup: bool) -> Result<()> {
        let detname = meas.detector_name.clone();
        if let Some(idx) = self.detector_names.iter().position(|n| n == &detname) {
            meas.detector_number = self.detector_numbers[idx];
        } else {
            let detnum = self.detector_numbers.iter().copied().max().unwrap_or(-1) + 1;
            self.detector_names.push(detname.clone());
            meas.detector_number = detnum;
            self.detector_numbers.push(detnum);
        }

        if meas.contained_neutron && !self.neutron_detector_names.contains(&detname) {
            self.neutron_detector_names.push(detname.clone());
            self.neutron_detector_names.sort();
        }
        if meas.num_gamma_channels() > 0 && !self.gamma_detector_names.contains(&detname) {
            self.gamma_detector_names.push(detname);
            self.gamma_detector_names.sort();
        }

        let detnum = meas.detector_number;
        let mut samplenum = meas.sample_number;
        let pos = self.measurements.partition_point(|m| {
            if m.sample_number == samplenum {
                m.detector_number < detnum
            } else {
                m.sample_number < samplenum
            }
        });
        if let Some(existing) = self.measurements.get(pos)
            && existing.sample_number == samplenum
            && existing.detector_number == detnum
            && let Some(&last_sample) = self.sample_numbers.iter().next_back()
        {
            let pos2 = self.measurements.partition_point(|m| {
                if m.sample_number == last_sample {
                    m.detector_number < detnum
                } else {
                    m.sample_number < last_sample
                }
            });
            let occupied_last = self
                .measurements
                .get(pos2)
                .is_some_and(|e| e.sample_number == last_sample && e.detector_number == detnum);
            samplenum = if occupied_last {
                last_sample + 1
            } else {
                last_sample
            };
            meas.sample_number = samplenum;
        }

        self.sample_numbers.insert(meas.sample_number);
        let ins_pos = self
            .measurements
            .partition_point(|m| compare_by_derived_sample_det_time(m, &meas) != Ordering::Greater);
        let meas_arc = Arc::new(meas);
        self.measurements.insert(ins_pos, Arc::clone(&meas_arc));

        if do_cleanup {
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        } else {
            self.gamma_count_sum += meas_arc.gamma_count_sum;
            self.neutron_counts_sum += meas_arc.neutron_counts_sum;
            self.gamma_live_time += meas_arc.live_time;
            self.gamma_real_time += meas_arc.real_time;

            self.sample_to_measurements.clear();
            for (i, m) in self.measurements.iter().enumerate() {
                self.sample_to_measurements
                    .entry(m.sample_number)
                    .or_default()
                    .push(i);
            }
            self.properties_flags |= if meas_arc.derived_data_properties != 0 {
                measurement_properties::DERIVED_DATA_MEASUREMENTS
            } else {
                measurement_properties::NON_DERIVED_DATA_MEASUREMENTS
            };
            if meas_arc.num_gamma_channels() > 0 {
                for m in &self.measurements {
                    if Arc::ptr_eq(m, &meas_arc) || m.num_gamma_channels() == 0 {
                        continue;
                    }
                    if m.num_gamma_channels() != meas_arc.num_gamma_channels() {
                        self.properties_flags &=
                            !measurement_properties::ALL_SPECTRA_SAME_NUMBER_CHANNELS;
                    }
                    if !Arc::ptr_eq(&m.energy_calibration, &meas_arc.energy_calibration)
                        && *m.energy_calibration != *meas_arc.energy_calibration
                    {
                        self.properties_flags &= !measurement_properties::HAS_COMMON_BINNING;
                    }
                    break;
                }
            }
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn remove_measurement(&mut self, meas: &Arc<Measurement>, do_cleanup: bool) -> Result<()> {
        let pos = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile("SpecFile::remove_measurement: invalid meas".to_owned())
        })?;
        let removed = self.measurements.remove(pos);
        if do_cleanup {
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        } else {
            self.gamma_count_sum -= removed.gamma_count_sum;
            self.neutron_counts_sum -= removed.neutron_counts_sum;
            self.gamma_live_time -= removed.live_time;
            self.gamma_real_time -= removed.real_time;

            self.sample_numbers.clear();
            self.sample_to_measurements.clear();
            let mut detnames = BTreeSet::new();
            for (i, m) in self.measurements.iter().enumerate() {
                self.sample_numbers.insert(m.sample_number);
                self.sample_to_measurements
                    .entry(m.sample_number)
                    .or_default()
                    .push(i);
                detnames.insert(m.detector_name.clone());
            }
            let mut i = 0usize;
            while i < self.detector_names.len() {
                if !detnames.contains(&self.detector_names[i]) {
                    self.detector_names.remove(i);
                    self.detector_numbers.remove(i);
                } else {
                    i += 1;
                }
            }
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn remove_measurements(&mut self, to_remove: &[Arc<Measurement>]) -> Result<()> {
        if to_remove.is_empty() {
            return Ok(());
        }
        let norig = self.measurements.len();
        if to_remove.len() > norig {
            return Err(SpecUtilsError::SpecFile(
                "SpecFile::remove_measurements: to many input measurements to remove".to_owned(),
            ));
        }
        let mut keep = vec![true; norig];
        for m in to_remove {
            if let Some(indices) = self.sample_to_measurements.get(&m.sample_number) {
                let mut found = false;
                for &idx in indices {
                    if Arc::ptr_eq(&self.measurements[idx], m) {
                        keep[idx] = false;
                        found = true;
                        break;
                    }
                }
                if !found {
                    return Err(SpecUtilsError::SpecFile(
                        "SpecFile::remove_measurements: invalid meas".to_owned(),
                    ));
                }
            }
        }

        let mut i = 0usize;
        self.measurements.retain(|_| {
            let k = keep[i];
            i += 1;
            k
        });
        self.cleanup_after_load(cleanup_flags::DONT_CHANGE_OR_REORDER_SAMPLES)?;
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn change_detector_name(&mut self, origname: &str, newname: &str) -> Result<()> {
        if origname == newname {
            return Ok(());
        }
        let old_idx = self
            .detector_names
            .iter()
            .position(|n| n == origname)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile(format!(
                    "change_detector_name: '{origname}' not a valid detector name"
                ))
            })?;
        if self.detector_names.iter().any(|n| n == newname) {
            return Err(SpecUtilsError::SpecFile(format!(
                "change_detector_name: '{newname}' is already a detector name"
            )));
        }
        let detnum = self.detector_numbers[old_idx];
        self.detector_names.remove(old_idx);
        self.detector_numbers.remove(old_idx);

        let new_idx = self
            .detector_names
            .partition_point(|n| n.as_str() < newname);
        self.detector_names.insert(new_idx, newname.to_owned());
        self.detector_numbers.insert(new_idx, detnum);

        if let Some(g) = self
            .gamma_detector_names
            .iter_mut()
            .find(|n| n.as_str() == origname)
        {
            *g = newname.to_owned();
            self.gamma_detector_names.sort();
        }
        if let Some(n) = self
            .neutron_detector_names
            .iter_mut()
            .find(|n| n.as_str() == origname)
        {
            *n = newname.to_owned();
            self.neutron_detector_names.sort();
        }
        for m in &mut self.measurements {
            if m.detector_name == origname {
                Arc::make_mut(m).detector_name = newname.to_owned();
            }
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn change_sample_numbers(&mut self, from_to: &[(i32, i32)]) {
        if from_to.is_empty() {
            return;
        }
        for m in &mut self.measurements {
            if let Some(&(_, to)) = from_to.iter().find(|&&(from, _)| from == m.sample_number) {
                Arc::make_mut(m).sample_number = to;
            }
        }
        self.sample_numbers.clear();
        self.sample_to_measurements.clear();
        for (i, m) in self.measurements.iter().enumerate() {
            self.sample_numbers.insert(m.sample_number);
            self.sample_to_measurements
                .entry(m.sample_number)
                .or_default()
                .push(i);
        }

        self.properties_flags &= !(measurement_properties::NOT_TIME_SORTED_ORDER
            | measurement_properties::NOT_SAMPLE_DETECTOR_TIME_SORTED
            | measurement_properties::NOT_UNIQUE_SAMPLE_DETECTOR_NUMBERS);

        for i in 1..self.measurements.len() {
            if compare_by_derived_sample_det_time(&self.measurements[i - 1], &self.measurements[i])
                != Ordering::Less
            {
                self.properties_flags |= measurement_properties::NOT_SAMPLE_DETECTOR_TIME_SORTED;
            }
            if !crate::date_time::is_special(self.measurements[i - 1].start_time)
                && !crate::date_time::is_special(self.measurements[i].start_time)
                && self.measurements[i - 1].start_time > self.measurements[i].start_time
            {
                self.properties_flags |= measurement_properties::NOT_TIME_SORTED_ORDER;
            }
            if (self.properties_flags & measurement_properties::NOT_TIME_SORTED_ORDER) != 0
                && (self.properties_flags & measurement_properties::NOT_SAMPLE_DETECTOR_TIME_SORTED)
                    != 0
            {
                break;
            }
        }
        if !self.has_unique_sample_and_detector_numbers() {
            self.properties_flags |= measurement_properties::NOT_UNIQUE_SAMPLE_DETECTOR_NUMBERS;
        }
        self.modified = true;
        self.modified_since_decode = true;
    }

    // --- Channel & calibration transforms ---

    fn do_channel_data_xform<F>(&mut self, nchannels: usize, mut xform: F) -> Result<usize>
    where
        F: FnMut(&mut Measurement) -> Result<()>,
    {
        let mut nchanged = 0usize;
        let mut nchannel_set = BTreeSet::new();
        let mut other_nchannel = BTreeSet::new();
        let mut other_calibs: Vec<EnergyCalibration> = Vec::new();
        let mut calibs: Vec<(EnergyCalibration, Arc<EnergyCalibration>)> = Vec::new();

        for m in &mut self.measurements {
            if m.num_gamma_channels() != nchannels {
                if m.num_gamma_channels() > 0 {
                    other_nchannel.insert(m.num_gamma_channels());
                    if !other_calibs
                        .iter()
                        .any(|c| c == m.energy_calibration.as_ref())
                    {
                        other_calibs.push((*m.energy_calibration).clone());
                    }
                }
                continue;
            }

            let mm = Arc::make_mut(m);
            xform(mm)?;
            if let Some((_, shared)) = calibs
                .iter()
                .find(|(c, _)| c == mm.energy_calibration.as_ref())
            {
                mm.set_energy_calibration(Arc::clone(shared))?;
            } else {
                calibs.push((
                    (*mm.energy_calibration).clone(),
                    Arc::clone(&mm.energy_calibration),
                ));
            }
            if mm.energy_calibration.channel_energies().is_some() {
                nchannel_set.insert(mm.energy_calibration.num_channels());
            }
            nchanged += 1;
        }

        if nchanged > 0 {
            let common_cal = calibs.len() <= 1
                && other_calibs.len() <= 1
                && !(calibs.len() == 1
                    && other_calibs.len() == 1
                    && calibs[0].0 != other_calibs[0]);
            if common_cal {
                self.properties_flags |= measurement_properties::HAS_COMMON_BINNING;
            } else {
                self.properties_flags &= !measurement_properties::HAS_COMMON_BINNING;
            }

            let same_nch = nchannel_set.len() <= 1
                && other_nchannel.len() <= 1
                && !(nchannel_set.len() == 1
                    && other_nchannel.len() == 1
                    && nchannel_set.iter().next() != other_nchannel.iter().next());
            if same_nch {
                self.properties_flags |= measurement_properties::ALL_SPECTRA_SAME_NUMBER_CHANNELS;
            } else {
                self.properties_flags &= !measurement_properties::ALL_SPECTRA_SAME_NUMBER_CHANNELS;
            }

            self.modified = true;
            self.modified_since_decode = true;
        }
        Ok(nchanged)
    }

    pub fn combine_gamma_channels(&mut self, ncombine: usize, nchannels: usize) -> Result<usize> {
        if ncombine == 0 || nchannels == 0 || !nchannels.is_multiple_of(ncombine) {
            return Err(SpecUtilsError::SpecFile(
                "SpecFile::combine_gamma_channels(): invalid input".to_owned(),
            ));
        }
        self.do_channel_data_xform(nchannels, |m| m.combine_gamma_channels(ncombine))
    }

    pub fn combine_gamma_channels_for_meas(
        &mut self,
        ncombine: usize,
        meas: &Arc<Measurement>,
    ) -> Result<()> {
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "SpecFile::combine_gamma_channels(): measurement passed in is not owned by this SpecFile."
                    .to_owned(),
            )
        })?;
        Arc::make_mut(&mut self.measurements[idx]).combine_gamma_channels(ncombine)?;
        if self.measurements.len() > 1 {
            self.properties_flags &= !(measurement_properties::HAS_COMMON_BINNING
                | measurement_properties::ALL_SPECTRA_SAME_NUMBER_CHANNELS);
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn truncate_gamma_channels(
        &mut self,
        keep_first_channel: usize,
        keep_last_channel: usize,
        nchannels: usize,
        keep_under_over_flow: bool,
    ) -> Result<usize> {
        self.do_channel_data_xform(nchannels, |m| {
            m.truncate_gamma_channels(keep_first_channel, keep_last_channel, keep_under_over_flow)
        })
    }

    pub fn truncate_gamma_channels_for_meas(
        &mut self,
        keep_first_channel: usize,
        keep_last_channel: usize,
        keep_under_over_flow: bool,
        meas: &Arc<Measurement>,
    ) -> Result<()> {
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "SpecFile::truncate_gamma_channels(): measurement passed in is not owned by this SpecFile."
                    .to_owned(),
            )
        })?;
        Arc::make_mut(&mut self.measurements[idx]).truncate_gamma_channels(
            keep_first_channel,
            keep_last_channel,
            keep_under_over_flow,
        )?;
        if self.measurements.len() > 1 {
            self.properties_flags &= !(measurement_properties::HAS_COMMON_BINNING
                | measurement_properties::ALL_SPECTRA_SAME_NUMBER_CHANNELS);
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn rebin_measurement(
        &mut self,
        cal: Arc<EnergyCalibration>,
        meas: &Arc<Measurement>,
    ) -> Result<()> {
        if cal.num_channels() < 4 {
            return Err(SpecUtilsError::SpecFile(
                "rebin_measurement: invalid calibration passed in".to_owned(),
            ));
        }
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile("rebin_measurement: invalid passed in measurement".to_owned())
        })?;
        if Arc::ptr_eq(&self.measurements[idx].energy_calibration, &cal) {
            return Ok(());
        }
        Arc::make_mut(&mut self.measurements[idx]).rebin(Arc::clone(&cal))?;
        if (self.properties_flags & measurement_properties::HAS_COMMON_BINNING) != 0
            && self.measurements.len() > 1
            && self
                .measurements
                .iter()
                .any(|m| m.num_gamma_channels() > 0 && !Arc::ptr_eq(&m.energy_calibration, &cal))
        {
            self.properties_flags &= !measurement_properties::HAS_COMMON_BINNING;
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn rebin_all_measurements(&mut self, cal: Arc<EnergyCalibration>) -> Result<()> {
        if cal.num_channels() < 4 {
            return Err(SpecUtilsError::SpecFile(
                "rebin_measurement: invalid calibration passed in".to_owned(),
            ));
        }
        for m in &mut self.measurements {
            if m.num_gamma_channels() < 4 || m.energy_calibration.num_channels() < 4 {
                continue;
            }
            Arc::make_mut(m).rebin(Arc::clone(&cal))?;
        }
        self.properties_flags |= measurement_properties::HAS_COMMON_BINNING;
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn set_energy_calibration_for_meas(
        &mut self,
        cal: Arc<EnergyCalibration>,
        meas: &Arc<Measurement>,
    ) -> Result<()> {
        let idx = self.find_measurement_index(meas).ok_or_else(|| {
            SpecUtilsError::SpecFile("set_calibration: invalid passed in measurement".to_owned())
        })?;
        if Arc::ptr_eq(&self.measurements[idx].energy_calibration, &cal) {
            return Ok(());
        }
        Arc::make_mut(&mut self.measurements[idx]).set_energy_calibration(Arc::clone(&cal))?;
        if (self.properties_flags & measurement_properties::HAS_COMMON_BINNING) != 0
            && self.measurements.len() > 1
            && self
                .measurements
                .iter()
                .any(|m| m.num_gamma_channels() > 0 && !Arc::ptr_eq(&m.energy_calibration, &cal))
        {
            self.properties_flags &= !measurement_properties::HAS_COMMON_BINNING;
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(())
    }

    pub fn set_energy_calibration(
        &mut self,
        cal: Arc<EnergyCalibration>,
        mut sample_numbers: BTreeSet<i32>,
        mut detectors: Vec<String>,
    ) -> Result<usize> {
        if sample_numbers.is_empty() {
            sample_numbers = self.sample_numbers.clone();
        }
        if detectors.is_empty() {
            detectors = self.detector_names.clone();
        }
        detectors.sort();

        let mut matching = Vec::new();
        for (idx, m) in self.measurements.iter().enumerate() {
            let nchannel = m.num_gamma_channels();
            let ncalchannel = cal.num_channels();
            if nchannel > 0
                && sample_numbers.contains(&m.sample_number)
                && detectors.binary_search(&m.detector_name).is_ok()
            {
                match cal.cal_type() {
                    EnergyCalType::Polynomial
                    | EnergyCalType::UnspecifiedUsingDefaultPolynomial
                    | EnergyCalType::FullRangeFraction
                    | EnergyCalType::LowerChannelEdge => {
                        if ncalchannel != nchannel
                            && (cal.cal_type() != EnergyCalType::LowerChannelEdge
                                || ncalchannel < nchannel)
                        {
                            return Err(SpecUtilsError::SpecFile(format!(
                                "set_energy_calibration: incomatible number of channels ({nchannel} vs the calibrations {ncalchannel})"
                            )));
                        }
                    }
                    EnergyCalType::InvalidEquationType => {}
                }
                matching.push(idx);
            }
        }

        for &idx in &matching {
            Arc::make_mut(&mut self.measurements[idx]).set_energy_calibration(Arc::clone(&cal))?;
        }

        let mut has_common = matching.len() == self.measurements.len();
        if !has_common
            && sample_numbers == self.sample_numbers
            && detectors.len() == self.detector_names.len()
        {
            let mut sorted_dets = self.detector_names.clone();
            sorted_dets.sort();
            has_common = sorted_dets == detectors;
        }
        if has_common {
            self.properties_flags |= measurement_properties::HAS_COMMON_BINNING;
        } else {
            self.properties_flags &= !measurement_properties::HAS_COMMON_BINNING;
        }
        self.modified = true;
        self.modified_since_decode = true;
        Ok(matching.len())
    }

    // --- Filtering & variants ---

    pub fn keep_n_bin_spectra_only(&mut self, nbin: usize) -> Result<usize> {
        let nstart = self.measurements.len();
        self.measurements.retain(|m| {
            let num_bin = m.num_gamma_channels();
            (num_bin == 0 && m.contained_neutron) || num_bin == nbin
        });
        let nremoved = nstart - self.measurements.len();
        if nremoved > 0 {
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        }
        Ok(nremoved)
    }

    pub fn remove_neutron_measurements(&mut self) -> Result<usize> {
        let nstart = self.measurements.len();
        self.measurements
            .retain(|m| !(m.contained_neutron && m.num_gamma_channels() == 0));
        let nremoved = nstart - self.measurements.len();
        if nremoved > 0 {
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
            self.modified = true;
            self.modified_since_decode = true;
        }
        Ok(nremoved)
    }

    pub fn energy_cal_variants(&self) -> BTreeSet<String> {
        let mut answer = BTreeSet::new();
        for det in &self.detector_names {
            if let Some(pos) = det.find("_intercal_") {
                answer.insert(det[(pos + 10)..].to_owned());
            }
        }
        answer
    }

    pub fn keep_energy_cal_variants(&mut self, variants: &BTreeSet<String>) -> Result<usize> {
        let orig_variants = self.energy_cal_variants();
        for v in variants {
            if !orig_variants.contains(v) {
                return Err(SpecUtilsError::SpecFile(format!(
                    "SpecFile::keep_energy_cal_variants(): measurement did not contain an energy variant named '{v}'"
                )));
            }
        }

        let orig_len = self.measurements.len();
        let mut keepers = Vec::with_capacity(orig_len);
        for mut m in self.measurements.drain(..) {
            if let Some(pos) = m.detector_name.find("_intercal_") {
                let suffix = &m.detector_name[(pos + 10)..];
                if variants.contains(suffix) {
                    let prefix = m.detector_name[..pos].to_owned();
                    Arc::make_mut(&mut m).detector_name = prefix;
                    keepers.push(m);
                }
            } else {
                keepers.push(m);
            }
        }
        self.measurements = keepers;

        if variants.len() == 1
            && let Some(v) = variants.iter().next()
        {
            let ending = format!("_intercal_{v}");
            for m in &mut self.measurements {
                if (m.derived_data_properties & derived_data_properties::SUM_OF_OTHER_DETECTORS)
                    != 0
                {
                    let mm = Arc::make_mut(m);
                    for r in &mut mm.remarks {
                        ireplace_all(r, &ending, "");
                    }
                }
            }
        }

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        self.modified = true;
        self.modified_since_decode = true;
        Ok(orig_len - self.measurements.len())
    }

    pub fn keep_derived_data_variant(&mut self, tokeep: DerivedVariantToKeep) -> Result<usize> {
        match tokeep {
            DerivedVariantToKeep::NonDerived => {
                if (self.properties_flags & measurement_properties::DERIVED_DATA_MEASUREMENTS) == 0
                {
                    return Ok(0);
                }
            }
            DerivedVariantToKeep::Derived => {
                if (self.properties_flags & measurement_properties::NON_DERIVED_DATA_MEASUREMENTS)
                    == 0
                {
                    return Ok(0);
                }
            }
        }
        let orig_len = self.measurements.len();
        self.measurements.retain(|m| match tokeep {
            DerivedVariantToKeep::NonDerived => m.derived_data_properties == 0,
            DerivedVariantToKeep::Derived => m.derived_data_properties != 0,
        });
        self.uuid.clear();
        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        self.modified = true;
        self.modified_since_decode = true;
        Ok(orig_len - self.measurements.len())
    }

    pub fn remove_detectors_data(&mut self, dets_to_remove: &BTreeSet<String>) -> Result<usize> {
        if dets_to_remove.is_empty() {
            return Ok(0);
        }
        for det in dets_to_remove {
            if !self.detector_names.contains(det) {
                return Err(SpecUtilsError::SpecFile(format!(
                    "SpecFile::remove_detectors_data: invalid detector name '{det}'"
                )));
            }
        }
        let norig = self.measurements.len();
        self.measurements
            .retain(|m| !dets_to_remove.contains(&m.detector_name));
        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        self.modified = true;
        self.modified_since_decode = true;
        Ok(norig - self.measurements.len())
    }

    // --- File loading & writing dispatch ---

    /// Opens `filename` using `parser_type` (or auto-detects using `file_ending_hint`).
    pub fn load_file(
        &mut self,
        filename: &str,
        parser_type: ParserType,
        file_ending_hint: &str,
    ) -> bool {
        let success = match parser_type {
            ParserType::N42_2006 | ParserType::N42_2012 => self.load_n42_file(filename),
            ParserType::Spc => self.load_spc_file(filename),
            ParserType::Exploranium => self.load_binary_exploranium_file(filename),
            ParserType::Pcf => self.load_pcf_file(filename),
            ParserType::Chn => self.load_chn_file(filename),
            ParserType::SpeIaea => self.load_iaea_file(filename),
            ParserType::TxtOrCsv => self.load_txt_or_csv_file(filename),
            ParserType::Cnf => self.load_cnf_file(filename),
            ParserType::TracsMps => self.load_tracs_mps_file(filename),
            ParserType::Aram => self.load_aram_file(filename),
            ParserType::SPMDailyFile => self.load_spectroscopic_daily_file(filename),
            ParserType::AmptekMca => self.load_amptek_file(filename),
            ParserType::OrtecListMode => self.load_ortec_listmode_file(filename),
            ParserType::Tka => self.load_tka_file(filename),
            ParserType::Asc => self.load_asc_file(filename),
            ParserType::MultiAct => self.load_multiact_file(filename),
            ParserType::Phd => self.load_phd_file(filename),
            ParserType::Lzs => self.load_lzs_file(filename),
            ParserType::ScanDataXml => self.load_xml_scan_data_file(filename),
            ParserType::Json => self.load_json_file(filename),
            ParserType::CaenHexagonGXml => self.load_caen_gxml_file(filename),
            #[cfg(feature = "uri-spectra")]
            ParserType::Uri => self.load_uri_file(filename),
            ParserType::MicroRaider => self.load_micro_raider_file(filename),
            ParserType::RadiaCode => self.load_radiacode_file(filename),
            ParserType::SpectraLine => self.load_spectraline_file(filename),
            ParserType::AspectSpc => self.load_aspect_spc_file(filename),
            ParserType::Mpa => self.load_mpa_file(filename),
            ParserType::Auto => self.load_file_auto(filename, file_ending_hint),
        };

        self.set_filename(filename);
        if self.num_measurements() == 0 {
            self.reset();
        }
        success && self.num_measurements() > 0
    }

    /// Parses an in-memory byte slice using `parser_type` (or auto-detects using
    /// `file_ending_hint`).
    pub fn load_from_bytes(
        &mut self,
        bytes: &[u8],
        parser_type: ParserType,
        file_ending_hint: &str,
    ) -> bool {
        use std::io::Cursor;

        fn try_cur<'a, F>(sf: &mut SpecFile, bytes: &'a [u8], f: F) -> bool
        where
            F: FnOnce(&mut SpecFile, &mut Cursor<&'a [u8]>) -> bool,
        {
            let mut cur = Cursor::new(bytes);
            if f(sf, &mut cur) && sf.num_measurements() > 0 {
                return true;
            }
            sf.reset();
            false
        }

        fn try_spc(sf: &mut SpecFile, bytes: &[u8]) -> bool {
            try_cur(sf, bytes, SpecFile::load_from_binary_spc)
                || try_cur(sf, bytes, SpecFile::load_from_iaea_spc)
        }

        fn try_radiacode(sf: &mut SpecFile, bytes: &[u8]) -> bool {
            try_cur(sf, bytes, SpecFile::load_from_radiacode)
                || try_cur(sf, bytes, SpecFile::load_from_radiacode_spectrogram)
        }

        fn try_spectraline(sf: &mut SpecFile, bytes: &[u8]) -> bool {
            try_cur(sf, bytes, SpecFile::load_from_spectraline_spe)
                || try_cur(sf, bytes, SpecFile::load_from_spectraline_spex)
                || try_cur(sf, bytes, SpecFile::load_from_spectraline_spef)
                || try_cur(sf, bytes, SpecFile::load_from_spectraline_sps)
                || try_cur(sf, bytes, SpecFile::load_from_spectraline_iec)
        }

        let success = match parser_type {
            ParserType::N42_2006 | ParserType::N42_2012 => {
                try_cur(self, bytes, SpecFile::load_from_n42)
            }
            ParserType::Spc => try_spc(self, bytes),
            ParserType::Exploranium => {
                try_cur(self, bytes, SpecFile::load_from_binary_exploranium)
                    || try_cur(self, bytes, SpecFile::load_from_gr135_txt)
            }
            ParserType::Pcf => try_cur(self, bytes, SpecFile::load_from_pcf),
            ParserType::Chn => try_cur(self, bytes, SpecFile::load_from_chn),
            ParserType::SpeIaea => try_cur(self, bytes, SpecFile::load_from_iaea),
            ParserType::TxtOrCsv => try_cur(self, bytes, SpecFile::load_from_txt_or_csv),
            ParserType::Cnf => try_cur(self, bytes, SpecFile::load_from_cnf),
            ParserType::TracsMps => try_cur(self, bytes, SpecFile::load_from_tracs_mps),
            ParserType::Aram => try_cur(self, bytes, SpecFile::load_from_aram),
            ParserType::SPMDailyFile => {
                try_cur(self, bytes, SpecFile::load_from_spectroscopic_daily_file)
            }
            ParserType::AmptekMca => try_cur(self, bytes, SpecFile::load_from_amptek_mca),
            ParserType::OrtecListMode => try_cur(self, bytes, SpecFile::load_from_ortec_listmode),
            ParserType::Tka => try_cur(self, bytes, SpecFile::load_from_tka),
            ParserType::Asc => try_cur(self, bytes, SpecFile::load_from_asc),
            ParserType::MultiAct => try_cur(self, bytes, SpecFile::load_from_multiact),
            ParserType::Phd => try_cur(self, bytes, SpecFile::load_from_phd),
            ParserType::Lzs => try_cur(self, bytes, SpecFile::load_from_lzs),
            ParserType::ScanDataXml => try_cur(self, bytes, SpecFile::load_from_xml_scan_data),
            ParserType::Json => try_cur(self, bytes, SpecFile::load_from_json),
            ParserType::CaenHexagonGXml => try_cur(self, bytes, SpecFile::load_from_caen_gxml),
            #[cfg(feature = "uri-spectra")]
            ParserType::Uri => try_cur(self, bytes, SpecFile::load_from_uri),
            ParserType::MicroRaider => self.load_from_micro_raider_from_data(bytes),
            ParserType::RadiaCode => try_radiacode(self, bytes),
            ParserType::SpectraLine => try_spectraline(self, bytes),
            ParserType::AspectSpc => try_cur(self, bytes, SpecFile::load_from_aspect_spc),
            ParserType::Mpa => try_cur(self, bytes, SpecFile::load_from_mpa),
            ParserType::Auto => self.load_from_bytes_auto(bytes, file_ending_hint),
        };

        if !file_ending_hint.is_empty() {
            self.set_filename(file_ending_hint);
        }
        if self.num_measurements() == 0 {
            self.reset();
        }
        success && self.num_measurements() > 0
    }

    fn load_from_bytes_auto(&mut self, bytes: &[u8], file_ending_hint: &str) -> bool {
        use std::io::Cursor;

        fn try_cur<'a, F>(sf: &mut SpecFile, bytes: &'a [u8], f: F) -> bool
        where
            F: FnOnce(&mut SpecFile, &mut Cursor<&'a [u8]>) -> bool,
        {
            let mut cur = Cursor::new(bytes);
            if f(sf, &mut cur) && sf.num_measurements() > 0 {
                return true;
            }
            sf.reset();
            false
        }

        fn try_spc(sf: &mut SpecFile, bytes: &[u8]) -> bool {
            try_cur(sf, bytes, SpecFile::load_from_binary_spc)
                || try_cur(sf, bytes, SpecFile::load_from_iaea_spc)
        }

        fn try_radiacode(sf: &mut SpecFile, bytes: &[u8]) -> bool {
            try_cur(sf, bytes, SpecFile::load_from_radiacode)
                || try_cur(sf, bytes, SpecFile::load_from_radiacode_spectrogram)
        }

        fn try_spectraline(sf: &mut SpecFile, bytes: &[u8]) -> bool {
            try_cur(sf, bytes, SpecFile::load_from_spectraline_spe)
                || try_cur(sf, bytes, SpecFile::load_from_spectraline_spex)
                || try_cur(sf, bytes, SpecFile::load_from_spectraline_spef)
                || try_cur(sf, bytes, SpecFile::load_from_spectraline_sps)
                || try_cur(sf, bytes, SpecFile::load_from_spectraline_iec)
        }

        let mut tried_pcf = false;
        let mut tried_spc = false;
        let mut tried_aspect_spc = false;
        let mut tried_n42 = false;
        let mut tried_txt = false;
        let mut tried_gr135 = false;
        let mut tried_gr135_txt = false;
        let mut tried_chn = false;
        let mut tried_iaea = false;
        let mut tried_cnf = false;
        let mut tried_mps = false;
        let mut tried_spm = false;
        let mut tried_mca = false;
        let mut tried_ortec_lm = false;
        let mut tried_micro_raider = false;
        let mut tried_aram = false;
        let mut tried_tka = false;
        let mut tried_multiact = false;
        let mut tried_phd = false;
        let mut tried_lzs = false;
        let mut tried_xml_scan = false;
        let mut tried_json = false;
        let mut tried_gxml = false;
        let mut tried_radiacode = false;
        #[cfg(feature = "uri-spectra")]
        let mut tried_uri = false;
        let mut tried_spectraline = false;
        let mut tried_asc = false;
        let mut tried_mpa = false;

        if !file_ending_hint.is_empty() {
            let mut ext = file_ending_hint.to_owned();
            if let Some(dot) = ext.rfind('.') {
                ext = ext[(dot + 1)..].to_owned();
            }
            to_lower_ascii(&mut ext);

            match ext.as_str() {
                "pcf" => {
                    tried_pcf = true;
                    if try_cur(self, bytes, SpecFile::load_from_pcf) {
                        return true;
                    }
                }
                "dat" | "gr130" | "gr135" => {
                    tried_gr135 = true;
                    if try_cur(self, bytes, SpecFile::load_from_binary_exploranium) {
                        return true;
                    }
                    tried_gr135_txt = true;
                    if try_cur(self, bytes, SpecFile::load_from_gr135_txt) {
                        return true;
                    }
                }
                "spc" => {
                    tried_spc = true;
                    if try_spc(self, bytes) {
                        return true;
                    }
                    tried_aspect_spc = true;
                    if try_cur(self, bytes, SpecFile::load_from_aspect_spc) {
                        return true;
                    }
                }
                "n42" | "icd1" | "icd" => {
                    tried_n42 = true;
                    if try_cur(self, bytes, SpecFile::load_from_n42) {
                        return true;
                    }
                }
                "xml" => {
                    tried_n42 = true;
                    if try_cur(self, bytes, SpecFile::load_from_n42) {
                        return true;
                    }
                    tried_micro_raider = true;
                    if self.load_from_micro_raider_from_data(bytes) && self.num_measurements() > 0
                    {
                        return true;
                    }
                    self.reset();
                    tried_xml_scan = true;
                    if try_cur(self, bytes, SpecFile::load_from_xml_scan_data) {
                        return true;
                    }
                    tried_radiacode = true;
                    if try_radiacode(self, bytes) {
                        return true;
                    }
                }
                "chn" => {
                    tried_chn = true;
                    if try_cur(self, bytes, SpecFile::load_from_chn) {
                        return true;
                    }
                }
                "spe" => {
                    tried_iaea = true;
                    if try_cur(self, bytes, SpecFile::load_from_iaea) {
                        return true;
                    }
                    tried_spectraline = true;
                    if try_spectraline(self, bytes) {
                        return true;
                    }
                }
                "spex" | "spef" | "sps" | "iec" => {
                    tried_spectraline = true;
                    if try_spectraline(self, bytes) {
                        return true;
                    }
                }
                "tka" | "jac" => {
                    tried_tka = true;
                    if try_cur(self, bytes, SpecFile::load_from_tka) {
                        return true;
                    }
                }
                "asc" => {
                    tried_asc = true;
                    if try_cur(self, bytes, SpecFile::load_from_asc) {
                        return true;
                    }
                }
                "spm" => {
                    tried_multiact = true;
                    if try_cur(self, bytes, SpecFile::load_from_multiact) {
                        return true;
                    }
                }
                "txt" => {
                    tried_spm = true;
                    if try_cur(self, bytes, SpecFile::load_from_spectroscopic_daily_file) {
                        return true;
                    }
                    tried_gr135_txt = true;
                    if try_cur(self, bytes, SpecFile::load_from_gr135_txt) {
                        return true;
                    }
                    tried_txt = true;
                    if try_cur(self, bytes, SpecFile::load_from_txt_or_csv) {
                        return true;
                    }
                }
                "csv" => {
                    tried_txt = true;
                    if try_cur(self, bytes, SpecFile::load_from_txt_or_csv) {
                        return true;
                    }
                }
                "cnf" => {
                    tried_cnf = true;
                    if try_cur(self, bytes, SpecFile::load_from_cnf) {
                        return true;
                    }
                }
                "mps" => {
                    tried_mps = true;
                    if try_cur(self, bytes, SpecFile::load_from_tracs_mps) {
                        return true;
                    }
                }
                "gam" => {
                    tried_aram = true;
                    if try_cur(self, bytes, SpecFile::load_from_aram) {
                        return true;
                    }
                }
                "mca" => {
                    tried_mca = true;
                    if try_cur(self, bytes, SpecFile::load_from_amptek_mca) {
                        return true;
                    }
                }
                "lis" => {
                    tried_ortec_lm = true;
                    if try_cur(self, bytes, SpecFile::load_from_ortec_listmode) {
                        return true;
                    }
                }
                "phd" => {
                    tried_phd = true;
                    if try_cur(self, bytes, SpecFile::load_from_phd) {
                        return true;
                    }
                }
                "lzs" => {
                    tried_lzs = true;
                    if try_cur(self, bytes, SpecFile::load_from_lzs) {
                        return true;
                    }
                }
                "rco" | "rctrk" => {
                    tried_radiacode = true;
                    if try_radiacode(self, bytes) {
                        return true;
                    }
                }
                "json" => {
                    tried_json = true;
                    if try_cur(self, bytes, SpecFile::load_from_json) {
                        return true;
                    }
                }
                "gxml" => {
                    tried_gxml = true;
                    if try_cur(self, bytes, SpecFile::load_from_caen_gxml) {
                        return true;
                    }
                }
                "mpa" => {
                    tried_mpa = true;
                    if try_cur(self, bytes, SpecFile::load_from_mpa) {
                        return true;
                    }
                }
                _ => {}
            }

            #[cfg(feature = "uri-spectra")]
            if ext == "uri" {
                tried_uri = true;
                if try_cur(self, bytes, SpecFile::load_from_uri) {
                    return true;
                }
            }
        }

        if !tried_spc && try_spc(self, bytes) {
            return true;
        }
        if !tried_gr135 && try_cur(self, bytes, SpecFile::load_from_binary_exploranium) {
            return true;
        }
        if !tried_n42 && try_cur(self, bytes, SpecFile::load_from_n42) {
            return true;
        }
        if !tried_pcf && try_cur(self, bytes, SpecFile::load_from_pcf) {
            return true;
        }
        if !tried_chn && try_cur(self, bytes, SpecFile::load_from_chn) {
            return true;
        }
        if !tried_iaea && try_cur(self, bytes, SpecFile::load_from_iaea) {
            return true;
        }
        if !tried_asc && try_cur(self, bytes, SpecFile::load_from_asc) {
            return true;
        }
        if !tried_spm && try_cur(self, bytes, SpecFile::load_from_spectroscopic_daily_file) {
            return true;
        }
        if !tried_gr135_txt && try_cur(self, bytes, SpecFile::load_from_gr135_txt) {
            return true;
        }
        if !tried_txt && try_cur(self, bytes, SpecFile::load_from_txt_or_csv) {
            return true;
        }
        if !tried_cnf && try_cur(self, bytes, SpecFile::load_from_cnf) {
            return true;
        }
        if !tried_mps && try_cur(self, bytes, SpecFile::load_from_tracs_mps) {
            return true;
        }
        if !tried_mca && try_cur(self, bytes, SpecFile::load_from_amptek_mca) {
            return true;
        }
        if !tried_micro_raider {
            if self.load_from_micro_raider_from_data(bytes) && self.num_measurements() > 0 {
                return true;
            }
            self.reset();
        }
        if !tried_aram && try_cur(self, bytes, SpecFile::load_from_aram) {
            return true;
        }
        if !tried_spectraline && try_spectraline(self, bytes) {
            return true;
        }
        if !tried_tka && try_cur(self, bytes, SpecFile::load_from_tka) {
            return true;
        }
        if !tried_multiact && try_cur(self, bytes, SpecFile::load_from_multiact) {
            return true;
        }
        if !tried_phd && try_cur(self, bytes, SpecFile::load_from_phd) {
            return true;
        }
        if !tried_lzs && try_cur(self, bytes, SpecFile::load_from_lzs) {
            return true;
        }
        if !tried_ortec_lm && try_cur(self, bytes, SpecFile::load_from_ortec_listmode) {
            return true;
        }
        if !tried_xml_scan && try_cur(self, bytes, SpecFile::load_from_xml_scan_data) {
            return true;
        }
        if !tried_json && try_cur(self, bytes, SpecFile::load_from_json) {
            return true;
        }
        if !tried_gxml && try_cur(self, bytes, SpecFile::load_from_caen_gxml) {
            return true;
        }
        if !tried_aspect_spc && try_cur(self, bytes, SpecFile::load_from_aspect_spc) {
            return true;
        }
        #[cfg(feature = "uri-spectra")]
        if !tried_uri && try_cur(self, bytes, SpecFile::load_from_uri) {
            return true;
        }
        if !tried_radiacode && try_radiacode(self, bytes) {
            return true;
        }
        if !tried_mpa && try_cur(self, bytes, SpecFile::load_from_mpa) {
            return true;
        }
        false
    }

    fn load_file_auto(&mut self, filename: &str, file_ending_hint: &str) -> bool {
        let mut tried_pcf = false;
        let mut tried_spc = false;
        let mut tried_aspect_spc = false;
        let mut tried_n42 = false;
        let mut tried_txt = false;
        let mut tried_gr135 = false;
        let mut tried_chn = false;
        let mut tried_iaea = false;
        let mut tried_cnf = false;
        let mut tried_mps = false;
        let mut tried_spm = false;
        let mut tried_mca = false;
        let mut tried_ortec_lm = false;
        let mut tried_micro_raider = false;
        let mut tried_aram = false;
        let mut tried_tka = false;
        let mut tried_multiact = false;
        let mut tried_phd = false;
        let mut tried_lzs = false;
        let mut tried_xml_scan = false;
        let mut tried_json = false;
        let mut tried_gxml = false;
        let mut tried_radiacode = false;
        #[cfg(feature = "uri-spectra")]
        let mut tried_uri = false;
        let mut tried_spectraline = false;
        let mut tried_asc = false;
        let mut tried_mpa = false;

        let mut ext = if file_ending_hint.is_empty() {
            filename.to_owned()
        } else {
            file_ending_hint.to_owned()
        };

        if !ext.is_empty() {
            if let Some(dot) = ext.rfind('.') {
                ext = ext[(dot + 1)..].to_owned();
            }
            to_lower_ascii(&mut ext);

            match ext.as_str() {
                "pcf" => {
                    tried_pcf = true;
                    if self.load_pcf_file(filename) {
                        return true;
                    }
                }
                "dat" => {
                    tried_gr135 = true;
                    if self.load_binary_exploranium_file(filename) {
                        return true;
                    }
                }
                "spc" => {
                    tried_spc = true;
                    if self.load_spc_file(filename) {
                        return true;
                    }
                    tried_aspect_spc = true;
                    if self.load_aspect_spc_file(filename) {
                        return true;
                    }
                }
                "n42" | "icd1" | "icd" => {
                    tried_n42 = true;
                    if self.load_n42_file(filename) {
                        return true;
                    }
                }
                "xml" => {
                    tried_n42 = true;
                    if self.load_n42_file(filename) {
                        return true;
                    }
                    tried_micro_raider = true;
                    if self.load_micro_raider_file(filename) {
                        return true;
                    }
                    tried_xml_scan = true;
                    if self.load_xml_scan_data_file(filename) {
                        return true;
                    }
                    tried_radiacode = true;
                    if self.load_radiacode_file(filename) {
                        return true;
                    }
                }
                "chn" => {
                    tried_chn = true;
                    if self.load_chn_file(filename) {
                        return true;
                    }
                }
                "spe" => {
                    tried_iaea = true;
                    if self.load_iaea_file(filename) {
                        return true;
                    }
                    tried_spectraline = true;
                    if self.load_spectraline_file(filename) {
                        return true;
                    }
                }
                "spex" | "spef" | "sps" | "iec" => {
                    tried_spectraline = true;
                    if self.load_spectraline_file(filename) {
                        return true;
                    }
                }
                "tka" | "jac" => {
                    tried_tka = true;
                    if self.load_tka_file(filename) {
                        return true;
                    }
                }
                "asc" => {
                    tried_asc = true;
                    if self.load_asc_file(filename) {
                        return true;
                    }
                }
                "spm" => {
                    tried_multiact = true;
                    if self.load_multiact_file(filename) {
                        return true;
                    }
                }
                "txt" => {
                    tried_spm = true;
                    if self.load_spectroscopic_daily_file(filename) {
                        return true;
                    }
                    tried_txt = true;
                    if self.load_txt_or_csv_file(filename) {
                        return true;
                    }
                }
                "csv" => {
                    tried_txt = true;
                    if self.load_txt_or_csv_file(filename) {
                        return true;
                    }
                }
                "cnf" => {
                    tried_cnf = true;
                    if self.load_cnf_file(filename) {
                        return true;
                    }
                }
                "mps" => {
                    tried_mps = true;
                    if self.load_tracs_mps_file(filename) {
                        return true;
                    }
                }
                "gam" => {
                    tried_aram = true;
                    if self.load_aram_file(filename) {
                        return true;
                    }
                }
                "mca" => {
                    tried_mca = true;
                    if self.load_amptek_file(filename) {
                        return true;
                    }
                }
                "lis" => {
                    tried_ortec_lm = true;
                    if self.load_ortec_listmode_file(filename) {
                        return true;
                    }
                }
                "phd" => {
                    tried_phd = true;
                    if self.load_phd_file(filename) {
                        return true;
                    }
                }
                "lzs" => {
                    tried_lzs = true;
                    if self.load_lzs_file(filename) {
                        return true;
                    }
                }
                "rco" => {
                    tried_radiacode = true;
                    if self.load_radiacode_file(filename) {
                        return true;
                    }
                }
                "json" => {
                    tried_json = true;
                    if self.load_json_file(filename) {
                        return true;
                    }
                }
                "gxml" => {
                    tried_gxml = true;
                    if self.load_caen_gxml_file(filename) {
                        return true;
                    }
                }
                "mpa" => {
                    tried_mpa = true;
                    if self.load_mpa_file(filename) {
                        return true;
                    }
                }
                _ => {}
            }

            #[cfg(feature = "uri-spectra")]
            if istarts_with(filename, "raddata://") || ext == "uri" {
                tried_uri = true;
                if self.load_uri_file(filename) {
                    return true;
                }
            }
        }

        if !tried_spc && self.load_spc_file(filename) {
            return true;
        }
        if !tried_gr135 && self.load_binary_exploranium_file(filename) {
            return true;
        }
        if !tried_n42 && self.load_n42_file(filename) {
            return true;
        }
        if !tried_pcf && self.load_pcf_file(filename) {
            return true;
        }
        if !tried_chn && self.load_chn_file(filename) {
            return true;
        }
        if !tried_iaea && self.load_iaea_file(filename) {
            return true;
        }
        if !tried_asc && self.load_asc_file(filename) {
            return true;
        }
        if !tried_spm && self.load_spectroscopic_daily_file(filename) {
            return true;
        }
        if !tried_txt && self.load_txt_or_csv_file(filename) {
            return true;
        }
        if !tried_cnf && self.load_cnf_file(filename) {
            return true;
        }
        if !tried_mps && self.load_tracs_mps_file(filename) {
            return true;
        }
        if !tried_mca && self.load_amptek_file(filename) {
            return true;
        }
        if !tried_micro_raider && self.load_micro_raider_file(filename) {
            return true;
        }
        if !tried_aram && self.load_aram_file(filename) {
            return true;
        }
        if !tried_spectraline && self.load_spectraline_file(filename) {
            return true;
        }
        if !tried_tka && self.load_tka_file(filename) {
            return true;
        }
        if !tried_multiact && self.load_multiact_file(filename) {
            return true;
        }
        if !tried_phd && self.load_phd_file(filename) {
            return true;
        }
        if !tried_lzs && self.load_lzs_file(filename) {
            return true;
        }
        if !tried_ortec_lm && self.load_ortec_listmode_file(filename) {
            return true;
        }
        if !tried_xml_scan && self.load_xml_scan_data_file(filename) {
            return true;
        }
        if !tried_json && self.load_json_file(filename) {
            return true;
        }
        if !tried_gxml && self.load_caen_gxml_file(filename) {
            return true;
        }
        if !tried_aspect_spc && self.load_aspect_spc_file(filename) {
            return true;
        }
        #[cfg(feature = "uri-spectra")]
        if !tried_uri && self.load_uri_file(filename) {
            return true;
        }
        if !tried_radiacode && self.load_radiacode_file(filename) {
            return true;
        }
        if !tried_mpa && self.load_mpa_file(filename) {
            return true;
        }
        false
    }

    /// Writes all samples and detectors to a new file (refuses to overwrite existing files).
    pub fn write_to_file_all(&self, filename: &str, format: SaveSpectrumAsType) -> Result<()> {
        let samples = self.sample_numbers.clone();
        let detectors: BTreeSet<i32> = self.detector_numbers.iter().copied().collect();
        self.write_to_file(filename, &samples, &detectors, format)
    }

    /// Writes selected samples and detector numbers to a new file (refuses to overwrite existing).
    pub fn write_to_file(
        &self,
        name: &str,
        sample_nums: &BTreeSet<i32>,
        det_nums: &BTreeSet<i32>,
        format: SaveSpectrumAsType,
    ) -> Result<()> {
        if is_file(name) || is_directory(name) {
            return Err(SpecUtilsError::SpecFile(format!(
                "File ({name}) already exists, not overwriting"
            )));
        }
        let file = File::create(name).map_err(|_| {
            SpecUtilsError::SpecFile(format!("Failed to open file ({name}) for writing"))
        })?;
        let mut writer = BufWriter::new(file);
        self.write(&mut writer, sample_nums, det_nums, format)?;
        writer.flush()?;
        Ok(())
    }

    /// Writes selected samples and detector names to a new file.
    pub fn write_to_file_by_det_names(
        &self,
        name: &str,
        sample_nums: &BTreeSet<i32>,
        det_names: &[String],
        format: SaveSpectrumAsType,
    ) -> Result<()> {
        let det_nums = self.detector_names_to_numbers(det_names)?;
        self.write_to_file(name, sample_nums, &det_nums, format)
    }

    /// Writes selected samples and detector names to a writer stream.
    pub fn write_by_det_names<W: Write>(
        &self,
        strm: &mut W,
        sample_nums: &BTreeSet<i32>,
        det_names: &[String],
        format: SaveSpectrumAsType,
    ) -> Result<()> {
        let det_nums = self.detector_names_to_numbers(det_names)?;
        self.write(strm, sample_nums, &det_nums, format)
    }

    /// Writes selected samples and detector numbers to a writer stream.
    pub fn write<W: Write>(
        &self,
        strm: &mut W,
        sample_nums: &BTreeSet<i32>,
        det_nums: &BTreeSet<i32>,
        format: SaveSpectrumAsType,
    ) -> Result<()> {
        if sample_nums.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "No sample numbers were specified to write out".to_owned(),
            ));
        }
        if det_nums.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "No detector numbers were specified to write out".to_owned(),
            ));
        }
        for &sample in sample_nums {
            if !self.sample_numbers.contains(&sample) {
                return Err(SpecUtilsError::SpecFile(
                    "Specified invalid sample number to write out".to_owned(),
                ));
            }
        }
        for &detnum in det_nums {
            if !self.detector_numbers.contains(&detnum) {
                return Err(SpecUtilsError::SpecFile(
                    "Specified invalid detector number to write out".to_owned(),
                ));
            }
        }

        let mut info = self.clone();
        if sample_nums != &self.sample_numbers || det_nums.len() != self.detector_numbers.len() {
            let to_remove: Vec<Arc<Measurement>> = info
                .measurements
                .iter()
                .filter(|m| {
                    !sample_nums.contains(&m.sample_number)
                        || !det_nums.contains(&m.detector_number)
                })
                .cloned()
                .collect();
            info.remove_measurements(&to_remove)?;
        }

        if info.measurements.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "No Measurements to write out".to_owned(),
            ));
        }

        let samples = info.sample_numbers.clone();
        let detectors: BTreeSet<i32> = info.detector_numbers.iter().copied().collect();

        let success = match format {
            SaveSpectrumAsType::Txt => info.write_txt(strm),
            SaveSpectrumAsType::Csv => info.write_csv(strm),
            SaveSpectrumAsType::Pcf => info.write_pcf(strm),
            SaveSpectrumAsType::N42_2006 => info.write_2006_n42(strm),
            SaveSpectrumAsType::N42_2012 => info.write_2012_n42(strm),
            SaveSpectrumAsType::Chn => info.write_integer_chn(strm, &samples, &detectors),
            SaveSpectrumAsType::SpcBinaryInt => {
                info.write_binary_spc(strm, SpcBinaryType::IntegerSpcType, &samples, &detectors)
            }
            SaveSpectrumAsType::SpcBinaryFloat => {
                info.write_binary_spc(strm, SpcBinaryType::FloatSpcType, &samples, &detectors)
            }
            SaveSpectrumAsType::SpcAscii => info.write_ascii_spc(strm, &samples, &detectors),
            SaveSpectrumAsType::ExploraniumGr130v0 => info.write_binary_exploranium_gr130v0(strm),
            SaveSpectrumAsType::ExploraniumGr135v2 => info.write_binary_exploranium_gr135v2(strm),
            SaveSpectrumAsType::SpeIaea => info.write_iaea_spe(strm, &samples, &detectors),
            SaveSpectrumAsType::Cnf => info.write_cnf(strm, &samples, &detectors),
            SaveSpectrumAsType::Tka => info.write_tka(strm, &samples, &detectors),
            SaveSpectrumAsType::Asc => info.write_asc(strm),
            #[cfg(feature = "d3-chart")]
            SaveSpectrumAsType::HtmlD3 => info.write_d3_html_default(strm, &samples),
            #[cfg(feature = "templates")]
            SaveSpectrumAsType::Template => {
                return Err(SpecUtilsError::SpecFile(
                    "Templates not supported from this method".to_owned(),
                ));
            }
            #[cfg(feature = "uri-spectra")]
            SaveSpectrumAsType::Uri => info.write_uri_default(strm),
            SaveSpectrumAsType::NumTypes => {
                return Err(SpecUtilsError::SpecFile(
                    "Invalid output format specified".to_owned(),
                ));
            }
        };

        if !success {
            return Err(SpecUtilsError::SpecFile(
                "Failed to write to output".to_owned(),
            ));
        }
        Ok(())
    }

    // Helper for file-based loaders
    #[allow(dead_code)]
    pub(crate) fn open_file_buf(filename: &str) -> Option<BufReader<File>> {
        File::open(filename).ok().map(BufReader::new)
    }

    #[cfg(feature = "d3-chart")]
    fn write_d3_html_default<W: Write>(&self, ostr: &mut W, samples: &BTreeSet<i32>) -> bool {
        crate::d3_export::write_d3_html_impl(self, ostr, samples)
    }
}
