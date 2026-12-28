// Ported from: SpecUtils/SpecFile.h, src/SpecFile.cpp

use std::sync::Arc;

use crate::date_time::TimePoint;
use crate::energy_calibration::{
    EnergyCalType, EnergyCalibration, energy_cal_combine_channels,
    fullrangefraction_coef_to_polynomial, polynomial_cal_remove_first_channels,
    polynomial_coef_to_fullrangefraction, rebin_by_lower_edge,
};
use crate::location::{GeographicPoint, LocationState, StateType};
use crate::parse_utils::{valid_latitude, valid_longitude};
use crate::spec_file::enums::{OccupancyStatus, QualityStatus, SourceType};
use crate::{Result, SpecUtilsError};

/// Single spectrum and/or neutron gross-count measurement for a detector & sample.
#[derive(Debug, Clone)]
pub struct Measurement {
    pub(crate) live_time: f32,
    pub(crate) real_time: f32,
    pub(crate) neutron_live_time: f32,
    pub(crate) contained_neutron: bool,
    pub(crate) sample_number: i32,
    pub(crate) occupied: OccupancyStatus,
    pub(crate) gamma_count_sum: f64,
    pub(crate) neutron_counts_sum: f64,
    pub(crate) detector_name: String,
    pub(crate) detector_number: i32,
    pub(crate) detector_description: String,
    pub(crate) quality_status: QualityStatus,
    pub(crate) source_type: SourceType,
    pub(crate) remarks: Vec<String>,
    pub(crate) parse_warnings: Vec<String>,
    pub(crate) start_time: TimePoint,
    pub(crate) energy_calibration: Arc<EnergyCalibration>,
    pub(crate) gamma_counts: Option<Arc<Vec<f32>>>,
    pub(crate) neutron_counts: Vec<f32>,
    pub(crate) title: String,
    pub(crate) derived_data_properties: u32,
    pub(crate) dose_rate: f32,
    pub(crate) exposure_rate: f32,
    pub(crate) pcf_tag: u8,
    pub(crate) location: Option<Arc<LocationState>>,
}

impl Default for Measurement {
    fn default() -> Self {
        Self::new()
    }
}

impl Measurement {
    pub fn new() -> Self {
        Self {
            live_time: 0.0,
            real_time: 0.0,
            neutron_live_time: 0.0,
            contained_neutron: false,
            sample_number: 1,
            occupied: OccupancyStatus::Unknown,
            gamma_count_sum: 0.0,
            neutron_counts_sum: 0.0,
            detector_name: String::new(),
            detector_number: -1,
            detector_description: String::new(),
            quality_status: QualityStatus::Missing,
            source_type: SourceType::Unknown,
            remarks: Vec::new(),
            parse_warnings: Vec::new(),
            start_time: TimePoint::default(),
            energy_calibration: Arc::new(EnergyCalibration::new()),
            gamma_counts: Some(Arc::new(Vec::new())),
            neutron_counts: Vec::new(),
            title: String::new(),
            derived_data_properties: 0,
            dose_rate: -1.0,
            exposure_rate: -1.0,
            pcf_tag: 0,
            location: None,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn memory_size(&self) -> usize {
        let mut size = std::mem::size_of::<Self>();
        size += self.detector_name.capacity();
        size += self.detector_description.capacity();
        for r in &self.remarks {
            size += r.capacity();
        }
        size += self.title.capacity();
        if let Some(gc) = &self.gamma_counts {
            size += std::mem::size_of::<Vec<f32>>() + gc.capacity() * std::mem::size_of::<f32>();
        }
        size += self.neutron_counts.capacity() * std::mem::size_of::<f32>();
        size += self.energy_calibration.memory_size();
        if let Some(loc) = &self.location {
            size += loc.memory_size();
        }
        size
    }

    // --- Accessors ---

    pub fn live_time(&self) -> f32 {
        self.live_time
    }

    pub fn real_time(&self) -> f32 {
        self.real_time
    }

    pub fn contained_neutron(&self) -> bool {
        self.contained_neutron
    }

    pub fn sample_number(&self) -> i32 {
        self.sample_number
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn occupied(&self) -> OccupancyStatus {
        self.occupied
    }

    pub fn gamma_count_sum(&self) -> f64 {
        self.gamma_count_sum
    }

    pub fn neutron_live_time(&self) -> f32 {
        if !self.contained_neutron {
            return 0.0;
        }
        if self.neutron_live_time > 0.0 && self.neutron_live_time.is_finite() {
            return self.neutron_live_time;
        }
        if self.real_time <= 0.0 && self.live_time > 0.0 {
            return self.live_time;
        }
        self.real_time
    }

    pub fn neutron_counts_sum(&self) -> f64 {
        self.neutron_counts_sum
    }

    pub fn speed(&self) -> f32 {
        match &self.location {
            Some(loc) if !loc.speed.is_nan() => loc.speed,
            _ => 0.0,
        }
    }

    pub fn dx(&self) -> f32 {
        self.location
            .as_ref()
            .and_then(|l| l.relative_location.as_ref())
            .map_or(0.0, |r| r.dx())
    }

    pub fn dy(&self) -> f32 {
        self.location
            .as_ref()
            .and_then(|l| l.relative_location.as_ref())
            .map_or(0.0, |r| r.dy())
    }

    pub fn latitude(&self) -> f64 {
        match self.location.as_ref().and_then(|l| l.geo_location.as_ref()) {
            Some(g) if !g.latitude.is_nan() => g.latitude,
            _ => -999.9,
        }
    }

    pub fn longitude(&self) -> f64 {
        match self.location.as_ref().and_then(|l| l.geo_location.as_ref()) {
            Some(g) if !g.longitude.is_nan() => g.longitude,
            _ => -999.9,
        }
    }

    pub fn has_gps_info(&self) -> bool {
        self.location
            .as_ref()
            .and_then(|l| l.geo_location.as_ref())
            .is_some_and(|g| valid_longitude(g.longitude) && valid_latitude(g.latitude))
    }

    pub fn dose_rate(&self) -> f32 {
        self.dose_rate
    }

    pub fn exposure_rate(&self) -> f32 {
        self.exposure_rate
    }

    pub fn pcf_tag(&self) -> u8 {
        self.pcf_tag
    }

    pub fn position_time(&self) -> TimePoint {
        self.location
            .as_ref()
            .and_then(|l| l.geo_location.as_ref())
            .map_or_else(TimePoint::default, |g| g.position_time)
    }

    pub fn detector_name(&self) -> &str {
        &self.detector_name
    }

    pub fn detector_number(&self) -> i32 {
        self.detector_number
    }

    pub fn detector_type(&self) -> &str {
        &self.detector_description
    }

    pub fn quality_status(&self) -> QualityStatus {
        self.quality_status
    }

    pub fn source_type(&self) -> SourceType {
        self.source_type
    }

    pub fn remarks(&self) -> &[String] {
        &self.remarks
    }

    pub fn parse_warnings(&self) -> &[String] {
        &self.parse_warnings
    }

    pub fn start_time(&self) -> TimePoint {
        self.start_time
    }

    pub fn energy_calibration_model(&self) -> EnergyCalType {
        self.energy_calibration.cal_type()
    }

    pub fn calibration_coeffs(&self) -> &[f32] {
        self.energy_calibration.coefficients()
    }

    pub fn deviation_pairs(&self) -> &[(f32, f32)] {
        self.energy_calibration.deviation_pairs()
    }

    pub fn energy_calibration(&self) -> &Arc<EnergyCalibration> {
        &self.energy_calibration
    }

    pub fn channel_energies(&self) -> Option<&Arc<Vec<f32>>> {
        self.energy_calibration.channel_energies()
    }

    pub fn gamma_counts(&self) -> Option<&Arc<Vec<f32>>> {
        self.gamma_counts.as_ref()
    }

    pub fn neutron_counts(&self) -> &[f32] {
        &self.neutron_counts
    }

    pub fn location_state(&self) -> Option<&Arc<LocationState>> {
        self.location.as_ref()
    }

    pub fn derived_data_properties(&self) -> u32 {
        self.derived_data_properties
    }

    // --- Setters ---

    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = title.into();
    }

    pub fn set_start_time(&mut self, timestamp: TimePoint) {
        self.start_time = timestamp;
    }

    pub fn set_remarks(&mut self, remarks: Vec<String>) {
        self.remarks = remarks;
    }

    pub fn set_parse_warnings(&mut self, warnings: Vec<String>) {
        self.parse_warnings = warnings;
    }

    pub fn set_source_type(&mut self, source_type: SourceType) {
        self.source_type = source_type;
    }

    pub fn set_sample_number(&mut self, sample_num: i32) {
        self.sample_number = sample_num;
    }

    pub fn set_occupancy_status(&mut self, status: OccupancyStatus) {
        self.occupied = status;
    }

    pub fn set_detector_name(&mut self, name: impl Into<String>) {
        self.detector_name = name.into();
    }

    pub fn set_detector_number(&mut self, det_num: i32) {
        self.detector_number = det_num;
    }

    pub fn set_pcf_tag(&mut self, tag: u8) {
        self.pcf_tag = tag;
    }

    pub fn set_position(&mut self, longitude: f64, latitude: f64, pos_time: TimePoint) {
        if !valid_latitude(latitude) && !valid_longitude(longitude) {
            let Some(existing) = &self.location else {
                return;
            };
            if existing.geo_location.is_none() {
                return;
            }
            let mut loc = (**existing).clone();
            loc.geo_location = None;
            if loc.speed.is_nan()
                && loc.geo_location.is_none()
                && loc.relative_location.is_none()
                && loc.orientation.is_none()
            {
                self.location = None;
            } else {
                self.location = Some(Arc::new(loc));
            }
            return;
        }

        let mut loc = match &self.location {
            Some(existing) => (**existing).clone(),
            None => LocationState {
                state_type: StateType::Instrument,
                ..LocationState::default()
            },
        };

        let mut geo = match &loc.geo_location {
            Some(existing) => (**existing).clone(),
            None => GeographicPoint::default(),
        };
        geo.latitude = latitude;
        geo.longitude = longitude;
        geo.position_time = pos_time;
        loc.geo_location = Some(Arc::new(geo));
        self.location = Some(Arc::new(loc));
    }

    pub fn set_gamma_counts(
        &mut self,
        counts: Option<Arc<Vec<f32>>>,
        live_time: f32,
        real_time: f32,
    ) {
        self.live_time = live_time;
        self.real_time = real_time;
        self.gamma_count_sum = 0.0;

        let counts = counts.unwrap_or_else(|| Arc::new(Vec::new()));
        for &val in counts.iter() {
            self.gamma_count_sum += f64::from(val);
        }
        let new_nchan = counts.len();
        self.gamma_counts = Some(counts);

        if new_nchan != self.energy_calibration.num_channels() {
            self.energy_calibration = Arc::new(EnergyCalibration::new());
        }
    }

    pub fn set_neutron_counts(&mut self, counts: Vec<f32>, live_time: f32) {
        self.neutron_counts_sum = 0.0;
        self.contained_neutron = !counts.is_empty();
        if counts.is_empty() || live_time < 0.0 || !live_time.is_finite() {
            self.neutron_live_time = 0.0;
        } else {
            self.neutron_live_time = live_time;
        }
        for &v in &counts {
            self.neutron_counts_sum += f64::from(v);
        }
        self.neutron_counts = counts;
    }

    // --- Channel & energy helpers ---

    pub fn num_gamma_channels(&self) -> usize {
        self.gamma_counts.as_ref().map_or(0, |gc| gc.len())
    }

    pub fn find_gamma_channel(&self, energy: f32) -> Result<usize> {
        let energies = self
            .energy_calibration
            .channel_energies()
            .filter(|e| e.len() >= 2)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile(
                    "find_gamma_channel: channel energies not defined".to_owned(),
                )
            })?;
        let counts = self
            .gamma_counts
            .as_ref()
            .filter(|c| !c.is_empty())
            .ok_or_else(|| {
                SpecUtilsError::SpecFile(
                    "find_gamma_channel: channel energies not defined".to_owned(),
                )
            })?;

        // Equivalent to std::upper_bound(energies.begin(), energies.end(), energy)
        let pos = energies.partition_point(|&e| e <= energy);
        if pos == 0 {
            return Ok(0);
        }
        let last_channel = counts.len() - 1;
        Ok((pos - 1).min(last_channel))
    }

    pub fn gamma_channel_content(&self, channel: usize) -> f32 {
        self.gamma_counts
            .as_ref()
            .and_then(|c| c.get(channel))
            .copied()
            .unwrap_or(0.0)
    }

    pub fn gamma_channel_lower(&self, channel: usize) -> Result<f32> {
        let energies = self
            .energy_calibration
            .channel_energies()
            .filter(|e| !e.is_empty())
            .ok_or_else(|| {
                SpecUtilsError::SpecFile(
                    "gamma_channel_lower: channel energies not defined".to_owned(),
                )
            })?;
        energies.get(channel).copied().ok_or_else(|| {
            SpecUtilsError::SpecFile(format!(
                "gamma_channel_lower: requesting larger channel ({channel}) than available ({})",
                energies.len() - 1
            ))
        })
    }

    pub fn gamma_channel_upper(&self, channel: usize) -> Result<f32> {
        let energies = self
            .energy_calibration
            .channel_energies()
            .filter(|e| e.len() >= 2)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile(
                    "gamma_channel_upper: channel energies not defined".to_owned(),
                )
            })?;
        energies.get(channel + 1).copied().ok_or_else(|| {
            SpecUtilsError::SpecFile(format!(
                "gamma_channel_upper: requesting larger channel ({channel}) than available ({})",
                energies.len() - 1
            ))
        })
    }

    pub fn gamma_channel_width(&self, channel: usize) -> Result<f32> {
        let energies = self
            .energy_calibration
            .channel_energies()
            .filter(|e| e.len() >= 2)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile(
                    "gamma_channel_width: channel energies not defined".to_owned(),
                )
            })?;
        if channel + 1 >= energies.len() {
            return Err(SpecUtilsError::SpecFile(format!(
                "gamma_channel_width: requesting larger channel ({channel}) than available ({})",
                energies.len() - 1
            )));
        }
        Ok(energies[channel + 1] - energies[channel])
    }

    pub fn gamma_channel_center(&self, channel: usize) -> Result<f32> {
        Ok(self.gamma_channel_lower(channel)? + 0.5 * self.gamma_channel_width(channel)?)
    }

    pub fn gamma_channel_energies(&self) -> Option<&Arc<Vec<f32>>> {
        self.channel_energies()
    }

    pub fn gamma_channel_contents(&self) -> Option<&Arc<Vec<f32>>> {
        self.gamma_counts()
    }

    pub fn gamma_energy_min(&self) -> f32 {
        self.energy_calibration
            .channel_energies()
            .and_then(|e| e.first().copied())
            .unwrap_or(0.0)
    }

    pub fn gamma_energy_max(&self) -> f32 {
        self.energy_calibration
            .channel_energies()
            .and_then(|e| e.last().copied())
            .unwrap_or(0.0)
    }

    pub fn gamma_integral(&self, mut lowerx: f32, mut upperx: f32) -> f64 {
        let Some(x) = self.energy_calibration.channel_energies() else {
            return 0.0;
        };
        let Some(y) = self.gamma_counts.as_ref() else {
            return 0.0;
        };
        if x.len() < 2 || y.len() < 2 {
            return 0.0;
        }

        let nchannel = x.len();
        let max_x = x[nchannel - 1];
        lowerx = max_x.min(lowerx.max(x[0]));
        upperx = x[0].max(upperx.min(max_x));

        if lowerx == upperx {
            return 0.0;
        }
        if lowerx > upperx {
            std::mem::swap(&mut lowerx, &mut upperx);
        }

        let max_channel = y.len() - 1;
        let Ok(lo_ch) = self.find_gamma_channel(lowerx) else {
            return 0.0;
        };
        let Ok(hi_ch) = self.find_gamma_channel(upperx) else {
            return 0.0;
        };
        let lower_channel = lo_ch.min(max_channel);
        let upper_channel = hi_ch.min(max_channel);

        let lower_low_edge = x[lower_channel];
        let lower_bin_width = if lower_channel < nchannel - 1 {
            x[lower_channel + 1] - x[lower_channel]
        } else {
            x[lower_channel] - x[lower_channel - 1]
        };
        let lower_up_edge = lower_low_edge + lower_bin_width;

        if lower_channel == upper_channel {
            let frac = f64::from(upperx - lowerx) / f64::from(lower_bin_width);
            return frac * f64::from(y[lower_channel]);
        }

        let mut sum = 0.0_f64;
        let frac_low = f64::from(lower_up_edge - lowerx) / f64::from(lower_bin_width);
        sum += frac_low * f64::from(y[lower_channel]);

        let upper_low_edge = x[upper_channel];
        let upper_bin_width = if upper_channel < nchannel - 1 {
            x[upper_channel + 1] - x[upper_channel]
        } else {
            x[upper_channel] - x[upper_channel - 1]
        };
        let frac_up = f64::from(upperx - upper_low_edge) / f64::from(upper_bin_width);
        sum += frac_up * f64::from(y[upper_channel]);

        for &val in &y[(lower_channel + 1)..upper_channel] {
            sum += f64::from(val);
        }

        sum
    }

    pub fn gamma_channels_sum(&self, mut startbin: usize, mut endbin: usize) -> f64 {
        let Some(counts) = self.gamma_counts.as_ref() else {
            return 0.0;
        };
        let nchannels = counts.len();
        if startbin > endbin {
            std::mem::swap(&mut startbin, &mut endbin);
        }
        if startbin >= nchannels {
            return 0.0;
        }
        endbin = endbin.min(nchannels - 1);
        let mut sum = 0.0_f64;
        for &val in &counts[startbin..=endbin] {
            sum += f64::from(val);
        }
        sum
    }

    // --- Transformations ---

    pub fn set_energy_calibration(&mut self, cal: Arc<EnergyCalibration>) -> Result<()> {
        if self.gamma_counts.is_none() && cal.cal_type() != EnergyCalType::InvalidEquationType {
            return Err(SpecUtilsError::SpecFile(
                "set_energy_calibration: Measurement does not contain gamma counts".to_owned(),
            ));
        }

        match cal.cal_type() {
            EnergyCalType::Polynomial
            | EnergyCalType::UnspecifiedUsingDefaultPolynomial
            | EnergyCalType::FullRangeFraction
            | EnergyCalType::LowerChannelEdge => {
                let nchan = self.gamma_counts.as_ref().map_or(0, |c| c.len());
                if nchan != cal.num_channels() {
                    return Err(SpecUtilsError::SpecFile(format!(
                        "set_energy_calibration: calibration has {} but there are {nchan} gamma channels.",
                        cal.num_channels()
                    )));
                }
            }
            EnergyCalType::InvalidEquationType => {}
        }

        self.energy_calibration = cal;
        Ok(())
    }

    pub fn rebin(&mut self, cal: Arc<EnergyCalibration>) -> Result<()> {
        if self.energy_calibration.num_channels() < 4 {
            return Err(SpecUtilsError::SpecFile(
                "Measurement::rebin(): invalid previous energy calibration".to_owned(),
            ));
        }
        if cal.num_channels() < 4 {
            return Err(SpecUtilsError::SpecFile(
                "Measurement::rebin(): invalid new energy calibration".to_owned(),
            ));
        }

        let old_energies = self.energy_calibration.channel_energies().ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "Measurement::rebin(): missing previous channel energies".to_owned(),
            )
        })?;
        let new_energies = cal.channel_energies().ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "Measurement::rebin(): missing new channel energies".to_owned(),
            )
        })?;
        let counts = self.gamma_counts.as_ref().ok_or_else(|| {
            SpecUtilsError::SpecFile("Measurement::rebin(): missing gamma counts".to_owned())
        })?;

        let rebinned = rebin_by_lower_edge(old_energies, counts, new_energies)?;
        self.gamma_counts = Some(Arc::new(rebinned));
        self.energy_calibration = cal;
        Ok(())
    }

    pub fn combine_gamma_channels(&mut self, ncombine: usize) -> Result<()> {
        let nchannel_orig = self.gamma_counts.as_ref().map_or(0, |c| c.len());
        if nchannel_orig < ncombine || ncombine < 2 {
            return Ok(());
        }

        let newcal =
            if self.energy_calibration.valid() && self.energy_calibration.num_channels() > 0 {
                energy_cal_combine_channels(&self.energy_calibration, ncombine)?
            } else {
                EnergyCalibration::new()
            };

        let even_divide = nchannel_orig.is_multiple_of(ncombine);
        let nnewchann = (nchannel_orig / ncombine) + usize::from(!even_divide);

        if newcal.valid() && newcal.num_channels() != nnewchann {
            return Err(SpecUtilsError::SpecFile(
                "Measurement::combine_gamma_channels: num channels logic error.".to_owned(),
            ));
        }

        let mut new_data = vec![0.0_f32; nnewchann];
        if let Some(old_counts) = self.gamma_counts.as_ref() {
            for (i, &val) in old_counts.iter().enumerate() {
                new_data[i / ncombine] += val;
            }
        }

        self.gamma_counts = Some(Arc::new(new_data));
        self.energy_calibration = Arc::new(newcal);
        Ok(())
    }

    pub fn truncate_gamma_channels(
        &mut self,
        keep_first_channel: usize,
        keep_last_channel: usize,
        keep_under_over_flow: bool,
    ) -> Result<()> {
        let Some(old_counts) = self.gamma_counts.as_ref() else {
            return Ok(());
        };
        if old_counts.is_empty() {
            return Ok(());
        }
        let nprev = old_counts.len();
        if keep_last_channel >= nprev {
            return Err(SpecUtilsError::SpecFile(
                "truncate_gamma_channels: invalid upper channel.".to_owned(),
            ));
        }
        if keep_first_channel > keep_last_channel {
            return Err(SpecUtilsError::SpecFile(
                "truncate_gamma_channels: invalid channel range.".to_owned(),
            ));
        }

        let mut underflow = 0.0_f64;
        let mut overflow = 0.0_f64;
        if keep_under_over_flow {
            for &v in &old_counts[..keep_first_channel] {
                underflow += f64::from(v);
            }
            for &v in &old_counts[(keep_last_channel + 1)..nprev] {
                overflow += f64::from(v);
            }
        }

        let nnew = 1 + keep_last_channel - keep_first_channel;
        let mut new_counts = old_counts[keep_first_channel..=keep_last_channel].to_vec();
        if let Some(first) = new_counts.first_mut() {
            *first += underflow as f32;
        }
        if let Some(last) = new_counts.last_mut() {
            *last += overflow as f32;
        }

        let old_cal = &self.energy_calibration;
        let mut newcal = EnergyCalibration::new();
        let n_remove_front = keep_first_channel as i32;
        let old_coefs = old_cal.coefficients();
        let old_dev = old_cal.deviation_pairs();

        match old_cal.cal_type() {
            EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                let new_coefs = polynomial_cal_remove_first_channels(n_remove_front, old_coefs);
                newcal.set_polynomial(nnew, &new_coefs, old_dev)?;
            }
            EnergyCalType::FullRangeFraction => {
                let oldpoly = fullrangefraction_coef_to_polynomial(old_coefs, nprev);
                let newpoly = polynomial_cal_remove_first_channels(n_remove_front, &oldpoly);
                let newfwf = polynomial_coef_to_fullrangefraction(&newpoly, nnew);
                newcal.set_full_range_fraction(nnew, &newfwf, old_dev)?;
            }
            EnergyCalType::LowerChannelEdge => {
                let mut new_energies = vec![0.0_f32; nnew + 1];
                let old_e = old_cal.channel_energies().ok_or_else(|| {
                    SpecUtilsError::SpecFile(
                        "truncate_gamma_channels: missing lower channel energies".to_owned(),
                    )
                })?;
                if keep_last_channel + 1 >= old_e.len() {
                    return Err(SpecUtilsError::SpecFile(
                        "truncate_gamma_channels: channel energies out of range".to_owned(),
                    ));
                }
                for i in keep_first_channel..=keep_last_channel {
                    new_energies[i - keep_first_channel] = old_e[i];
                }
                new_energies[nnew] = old_e[keep_last_channel + 1];
                newcal.set_lower_channel_energy(nnew, new_energies)?;
            }
            EnergyCalType::InvalidEquationType => {}
        }

        if !keep_under_over_flow {
            self.gamma_count_sum = new_counts.iter().map(|&v| f64::from(v)).sum();
        }
        self.energy_calibration = Arc::new(newcal);
        self.gamma_counts = Some(Arc::new(new_counts));
        Ok(())
    }
}

/// Free-function helper matching `SpecUtils::gamma_integral(hist, low, high)`.
pub fn gamma_integral(hist: Option<&Measurement>, min_energy: f32, max_energy: f32) -> f64 {
    hist.map_or(0.0, |m| m.gamma_integral(min_energy, max_energy))
}
