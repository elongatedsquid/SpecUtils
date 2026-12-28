// Ported from: SpecUtils/EnergyCalibration.h, src/EnergyCalibration.cpp

use std::cmp::Ordering;
use std::io::{BufRead, Seek, SeekFrom, Write};
use std::sync::Arc;

use crate::cubic_spline::{
    CubicSplineNode, create_cubic_spline_for_dev_pairs, create_inverse_dev_pairs_cubic_spline,
    eval_cubic_spline,
};
use crate::parse_utils::SafeLineReader;
use crate::string_algo::{
    icontains, istarts_with, parse_double, parse_int, split_to_floats, starts_with, trim, trim_copy,
};
use crate::{Result, SpecUtilsError};

const SM_MAX_LEADING_EQUAL_ENERGIES: usize = 9;

/// Minimum allowed number of channels for a valid calibration.
pub const SM_MIN_CHANNELS: usize = 1;
/// Maximum allowed number of channels for a valid calibration.
pub const SM_MAX_CHANNELS: usize = 131_072;
/// Maximum positive offset allowed for polynomial energy calibrations (keV).
pub const SM_POLYNOMIAL_OFFSET_LIMIT: f32 = 5500.0;

fn nudged_leading_energy(energies: &[f32], num_equal: usize, index: usize) -> f32 {
    let value = energies[num_equal - 1];
    if index + 1 == num_equal {
        return value;
    }
    let step = (energies[num_equal] - value) / (num_equal as f32);
    value - ((num_equal - 1 - index) as f32) * step
}

fn nudge_leading_equal_energies(energies: &mut [f32], num_equal: usize) {
    let nudged: Vec<f32> = (0..num_equal)
        .map(|i| nudged_leading_energy(energies, num_equal, i))
        .collect();
    energies[..num_equal].copy_from_slice(&nudged);
}

/// Energy calibration model type.
// Ported from: SpecUtils/EnergyCalibration.h:EnergyCalType
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(i32)]
pub enum EnergyCalType {
    /// Polynomial: `E_i = c0 + c1*i + c2*i^2 + ...`
    Polynomial = 0,
    /// Full-range fraction: `x = i / nbin; E_i = c0 + c1*x + c2*x^2 + c3*x^3 + c4/(1+60x)`
    FullRangeFraction = 1,
    /// Explicit lower channel energies.
    LowerChannelEdge = 2,
    /// Default guessed polynomial (0..3 MeV or detector default).
    UnspecifiedUsingDefaultPolynomial = 3,
    /// Invalid / unset calibration.
    InvalidEquationType = 4,
}

/// Holds spectrum energy calibration parameters, cached lower channel energies, and deviation pair
/// cubic splines.
// Ported from: SpecUtils/EnergyCalibration.h:EnergyCalibration
#[derive(Debug, Clone)]
pub struct EnergyCalibration {
    cal_type: EnergyCalType,
    coefficients: Vec<f32>,
    deviation_pairs: Vec<(f32, f32)>,
    channel_energies: Option<Arc<Vec<f32>>>,
    deviation_pair_spline: Vec<CubicSplineNode>,
    deviation_pair_inverse_spline: Vec<CubicSplineNode>,
}

impl Default for EnergyCalibration {
    fn default() -> Self {
        Self::new()
    }
}

impl EnergyCalibration {
    /// Creates an invalid/default calibration.
    pub fn new() -> Self {
        Self {
            cal_type: EnergyCalType::InvalidEquationType,
            coefficients: Vec::new(),
            deviation_pairs: Vec::new(),
            channel_energies: None,
            deviation_pair_spline: Vec::new(),
            deviation_pair_inverse_spline: Vec::new(),
        }
    }

    fn recompute_deviation_pair_splines(&mut self) {
        if self.deviation_pairs.is_empty() {
            self.deviation_pair_spline.clear();
            self.deviation_pair_inverse_spline.clear();
        } else {
            self.deviation_pair_spline =
                create_cubic_spline_for_dev_pairs(&self.deviation_pairs).unwrap_or_default();
            self.deviation_pair_inverse_spline =
                create_inverse_dev_pairs_cubic_spline(&self.deviation_pairs).unwrap_or_default();
        }
    }

    /// Returns the calibration type.
    pub const fn cal_type(&self) -> EnergyCalType {
        self.cal_type
    }

    /// Returns `true` if `cal_type != InvalidEquationType`.
    pub const fn valid(&self) -> bool {
        !matches!(self.cal_type, EnergyCalType::InvalidEquationType)
    }

    /// Returns calibration coefficients (or channel energies for `LowerChannelEdge`).
    pub fn coefficients(&self) -> &[f32] {
        if self.cal_type == EnergyCalType::LowerChannelEdge
            && let Some(ref energies) = self.channel_energies
        {
            return energies.as_slice();
        }
        &self.coefficients
    }

    /// Returns deviation pairs `(energy, offset)`.
    pub fn deviation_pairs(&self) -> &[(f32, f32)] {
        &self.deviation_pairs
    }

    /// Returns shared lower channel energies (`num_channels + 1` entries when valid).
    pub fn channel_energies(&self) -> Option<&Arc<Vec<f32>>> {
        self.channel_energies.as_ref()
    }

    /// Returns the number of channels this calibration describes.
    pub fn num_channels(&self) -> usize {
        match self.cal_type {
            EnergyCalType::InvalidEquationType => 0,
            _ => match self.channel_energies {
                Some(ref e) if e.len() > 1 => e.len() - 1,
                _ => 0,
            },
        }
    }

    /// Sets a polynomial calibration (`E_i = sum c_k * i^k`). Strong exception safety.
    // Ported from: src/EnergyCalibration.cpp:EnergyCalibration::set_polynomial
    pub fn set_polynomial(
        &mut self,
        num_channels: usize,
        coeffs: &[f32],
        dev_pairs: &[(f32, f32)],
    ) -> Result<()> {
        if num_channels < SM_MIN_CHANNELS {
            return Err(SpecUtilsError::EnergyCalibration(
                "EnergyCalibration::set_polynomial: requires >=1 channels".to_owned(),
            ));
        }
        if num_channels > SM_MAX_CHANNELS {
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "EnergyCalibration::set_polynomial: must be called with <= {SM_MAX_CHANNELS} channels (called for {num_channels})"
            )));
        }

        let mut last_iter = coeffs.len();
        while last_iter != 0 && coeffs[last_iter - 1] == 0.0 {
            last_iter -= 1;
        }
        if last_iter < 2 {
            return Err(SpecUtilsError::EnergyCalibration(
                "EnergyCalibration::set_polynomial: requires >=2 coefficients".to_owned(),
            ));
        }

        for &c in &coeffs[..last_iter] {
            if c.is_nan() || c.is_infinite() {
                return Err(SpecUtilsError::EnergyCalibration(
                    "EnergyCalibration::set_polynomial: inf or nan coefficient".to_owned(),
                ));
            }
        }

        if f64::from(coeffs[0]) < -500.0
            || coeffs[0] > SM_POLYNOMIAL_OFFSET_LIMIT
            || coeffs[1].abs() > 450.0
            || (last_iter == 2 && coeffs[1] <= f32::EPSILON)
            || (last_iter >= 3 && coeffs[1] <= f32::EPSILON && coeffs[2] <= f32::EPSILON)
        {
            return Err(SpecUtilsError::EnergyCalibration(
                "EnergyCalibration::set_polynomial: Coefficients are unreasonable".to_owned(),
            ));
        }

        let finalcoefs = coeffs[..last_iter].to_vec();
        let energies = polynomial_binning(&finalcoefs, num_channels + 1, dev_pairs)?;

        self.channel_energies = Some(energies);
        self.cal_type = EnergyCalType::Polynomial;
        self.coefficients = finalcoefs;
        self.deviation_pairs = dev_pairs.to_vec();
        self.recompute_deviation_pair_splines();
        Ok(())
    }

    /// Sets a guessed/default polynomial calibration (`UnspecifiedUsingDefaultPolynomial`).
    pub fn set_default_polynomial(
        &mut self,
        num_channels: usize,
        coeffs: &[f32],
        dev_pairs: &[(f32, f32)],
    ) -> Result<()> {
        self.set_polynomial(num_channels, coeffs, dev_pairs)?;
        self.cal_type = EnergyCalType::UnspecifiedUsingDefaultPolynomial;
        Ok(())
    }

    /// Sets a full-range-fraction calibration. Strong exception safety.
    // Ported from: src/EnergyCalibration.cpp:EnergyCalibration::set_full_range_fraction
    pub fn set_full_range_fraction(
        &mut self,
        num_channels: usize,
        coeffs: &[f32],
        dev_pairs: &[(f32, f32)],
    ) -> Result<()> {
        if num_channels < SM_MIN_CHANNELS {
            return Err(SpecUtilsError::EnergyCalibration(
                "Full range fraction energy calibration requires >=1 channels".to_owned(),
            ));
        }
        if num_channels > SM_MAX_CHANNELS {
            return Err(SpecUtilsError::EnergyCalibration(
                "Full range fraction energy calibration must have <= 64k channels".to_owned(),
            ));
        }

        let mut last_iter = coeffs.len();
        while last_iter != 0 && coeffs[last_iter - 1] == 0.0 {
            last_iter -= 1;
        }
        if last_iter < 2 {
            return Err(SpecUtilsError::EnergyCalibration(
                "Full range fraction energy calibration requires >=2 coefficients".to_owned(),
            ));
        }

        for &c in &coeffs[..last_iter] {
            if c.is_nan() || c.is_infinite() {
                return Err(SpecUtilsError::EnergyCalibration(
                    "Full range fraction has inf or nan coefficient".to_owned(),
                ));
            }
        }

        let finalcoefs = coeffs[..last_iter].to_vec();
        let energies = fullrangefraction_binning(&finalcoefs, num_channels, dev_pairs, true)?;

        self.channel_energies = Some(energies);
        self.cal_type = EnergyCalType::FullRangeFraction;
        self.coefficients = finalcoefs;
        self.deviation_pairs = dev_pairs.to_vec();
        self.recompute_deviation_pair_splines();
        Ok(())
    }

    fn check_lower_energies(num_channels: usize, channel_energies: &[f32]) -> Result<usize> {
        if num_channels < SM_MIN_CHANNELS {
            return Err(SpecUtilsError::EnergyCalibration(
                "EnergyCalibration::set_lower_channel_energy: must be called with >=1 channels"
                    .to_owned(),
            ));
        }
        if num_channels > SM_MAX_CHANNELS {
            return Err(SpecUtilsError::EnergyCalibration(
                "EnergyCalibration::set_lower_channel_energy: called with too many channels"
                    .to_owned(),
            ));
        }
        if num_channels > channel_energies.len() {
            return Err(SpecUtilsError::EnergyCalibration(
                "EnergyCalibration::set_lower_channel_energy: not enough channel energies for the specified number of channels."
                    .to_owned(),
            ));
        }

        let numsrc_channels = (num_channels + 1).min(channel_energies.len());
        let mut num_equal = 1usize;
        while num_equal < numsrc_channels && channel_energies[num_equal] == channel_energies[0] {
            num_equal += 1;
        }

        let invalid_msg = "EnergyCalibration::set_lower_channel_energy: invalid calibration passed in at channel ";
        if num_equal > SM_MAX_LEADING_EQUAL_ENERGIES || num_equal >= numsrc_channels {
            return Err(SpecUtilsError::EnergyCalibration(format!("{invalid_msg}1")));
        }

        for i in 0..numsrc_channels {
            if !channel_energies[i].is_finite()
                || (i >= num_equal && channel_energies[i] <= channel_energies[i - 1])
            {
                return Err(SpecUtilsError::EnergyCalibration(format!(
                    "{invalid_msg}{i}"
                )));
            }
        }

        if num_equal > 1 {
            for i in 0..num_equal {
                let nudged = nudged_leading_energy(channel_energies, num_equal, i);
                if !nudged.is_finite()
                    || (i > 0
                        && nudged <= nudged_leading_energy(channel_energies, num_equal, i - 1))
                {
                    return Err(SpecUtilsError::EnergyCalibration(format!(
                        "{invalid_msg}{i}"
                    )));
                }
            }
        }

        Ok(num_equal)
    }

    /// Sets explicit lower channel edge energies (extrapolating the upper edge if `len == num_channels`).
    // Ported from: src/EnergyCalibration.cpp:EnergyCalibration::set_lower_channel_energy
    pub fn set_lower_channel_energy(
        &mut self,
        num_channels: usize,
        channel_energies: Vec<f32>,
    ) -> Result<()> {
        if channel_energies.len() <= 1 {
            return Err(SpecUtilsError::EnergyCalibration(
                "EnergyCalibration::set_lower_channel_energy: at least two channel energies must be passed in."
                    .to_owned(),
            ));
        }

        let num_leading_equal = Self::check_lower_energies(num_channels, &channel_energies)?;
        let need_upper_energy = channel_energies.len() < num_channels + 1;
        let mut upper_float = 0.0_f32;
        if need_upper_energy {
            let upper_energy = 2.0 * f64::from(channel_energies[num_channels - 1])
                - f64::from(channel_energies[num_channels - 2]);
            upper_float = upper_energy as f32;
            if !upper_energy.is_finite()
                || !upper_float.is_finite()
                || upper_float <= channel_energies[num_channels - 1]
            {
                return Err(SpecUtilsError::EnergyCalibration(
                    "EnergyCalibration::set_lower_channel_energy: extrapolated upper channel energy is invalid"
                        .to_owned(),
                ));
            }
        }

        let mut energies = channel_energies;
        if need_upper_energy {
            energies.push(upper_float);
        }
        if energies.len() > num_channels + 1 {
            energies.truncate(num_channels + 1);
        }
        if num_leading_equal > 1 {
            nudge_leading_equal_energies(&mut energies, num_leading_equal);
        }

        self.coefficients.clear();
        self.deviation_pairs.clear();
        self.deviation_pair_spline.clear();
        self.deviation_pair_inverse_spline.clear();
        self.cal_type = EnergyCalType::LowerChannelEdge;
        self.channel_energies = Some(Arc::new(energies));
        Ok(())
    }

    /// Approximate memory footprint in bytes.
    pub fn memory_size(&self) -> usize {
        let mut nbytes = std::mem::size_of::<Self>();
        nbytes += self.coefficients.capacity() * std::mem::size_of::<f32>();
        nbytes += self.deviation_pairs.capacity() * std::mem::size_of::<(f32, f32)>();
        nbytes += self.deviation_pair_spline.capacity() * std::mem::size_of::<CubicSplineNode>();
        nbytes +=
            self.deviation_pair_inverse_spline.capacity() * std::mem::size_of::<CubicSplineNode>();
        if let Some(ref e) = self.channel_energies {
            nbytes += std::mem::size_of::<Vec<f32>>() + e.capacity() * std::mem::size_of::<f32>();
        }
        nbytes
    }

    /// Returns the fractional channel corresponding to `energy` (keV).
    // Ported from: src/EnergyCalibration.cpp:EnergyCalibration::channel_for_energy
    pub fn channel_for_energy(&self, energy: f64) -> Result<f64> {
        match self.cal_type {
            EnergyCalType::InvalidEquationType => Err(SpecUtilsError::EnergyCalibration(
                "EnergyCalibration::channel_for_energy: InvalidEquationType".to_owned(),
            )),
            EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                find_polynomial_channel_with_splines(
                    energy,
                    &self.coefficients,
                    self.num_channels(),
                    &self.deviation_pair_spline,
                    &self.deviation_pair_inverse_spline,
                    0.001,
                )
            }
            EnergyCalType::FullRangeFraction => find_fullrangefraction_channel_with_splines(
                energy,
                &self.coefficients,
                self.num_channels(),
                &self.deviation_pair_spline,
                &self.deviation_pair_inverse_spline,
                0.001,
            ),
            EnergyCalType::LowerChannelEdge => {
                let energies = self.channel_energies.as_ref().ok_or_else(|| {
                    SpecUtilsError::EnergyCalibration(
                        "EnergyCalibration::channel_for_energy: missing channel energies"
                            .to_owned(),
                    )
                })?;
                let ef = energy as f32;
                let idx = energies
                    .partition_point(|&e| !matches!(ef.partial_cmp(&e), Some(Ordering::Less)));
                if idx == 0 || idx == energies.len() {
                    let lower_energy = energies[0];
                    let upper_energy = energies[energies.len() - 1];
                    let above_below = if idx == 0 { "below" } else { "above" };
                    return Err(SpecUtilsError::EnergyCalibration(format!(
                        "EnergyCalibration::channel_for_energy: input {above_below} defined range; energy {energy} keV, where calibration is from {lower_energy} to {upper_energy} keV."
                    )));
                }
                let left_edge = energies[idx - 1];
                let right_edge = energies[idx];
                let fraction =
                    ((energy - f64::from(left_edge)) / f64::from(right_edge - left_edge)) as f32;
                Ok(((idx - 1) as f64) + f64::from(fraction))
            }
        }
    }

    /// Returns the energy (keV) corresponding to fractional `channel`.
    // Ported from: src/EnergyCalibration.cpp:EnergyCalibration::energy_for_channel
    pub fn energy_for_channel(&self, channel: f64) -> Result<f64> {
        match self.cal_type {
            EnergyCalType::InvalidEquationType => Err(SpecUtilsError::EnergyCalibration(
                "EnergyCalibration::energy_for_channel: InvalidEquationType".to_owned(),
            )),
            EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                Ok(polynomial_energy_with_spline(
                    channel,
                    &self.coefficients,
                    &self.deviation_pair_spline,
                ))
            }
            EnergyCalType::FullRangeFraction => fullrangefraction_energy_with_spline(
                channel,
                &self.coefficients,
                self.num_channels(),
                &self.deviation_pair_spline,
            ),
            EnergyCalType::LowerChannelEdge => {
                let energies = self.channel_energies.as_ref().ok_or_else(|| {
                    SpecUtilsError::EnergyCalibration(
                        "EnergyCalibration::energy_for_channel: missing channel energies"
                            .to_owned(),
                    )
                })?;
                if channel < 0.0 {
                    return Err(SpecUtilsError::EnergyCalibration(
                        "EnergyCalibration::energy_for_channel: channel below zero".to_owned(),
                    ));
                }
                if channel.is_nan() {
                    return Err(SpecUtilsError::EnergyCalibration(
                        "EnergyCalibration::energy_for_channel: channel is NaN".to_owned(),
                    ));
                }
                if channel > (energies.len() - 1) as f64 {
                    return Err(SpecUtilsError::EnergyCalibration(
                        "EnergyCalibration::energy_for_channel: channel to large".to_owned(),
                    ));
                }
                let chan = channel as usize;
                if chan >= energies.len()
                    || (chan + 1 == energies.len() && (chan as f64) != channel)
                {
                    return Err(SpecUtilsError::EnergyCalibration(
                        "EnergyCalibration::energy_for_channel: channel to large".to_owned(),
                    ));
                }
                if (chan as f64) == channel {
                    Ok(f64::from(energies[chan]))
                } else {
                    Ok(f64::from(energies[chan])
                        + (channel - chan as f64) * f64::from(energies[chan + 1] - energies[chan]))
                }
            }
        }
    }

    /// Lower energy of first channel.
    pub fn lower_energy(&self) -> Result<f32> {
        if self.cal_type == EnergyCalType::InvalidEquationType {
            return Err(SpecUtilsError::EnergyCalibration(
                "EnergyCalibration::lower_energy: calibration not set".to_owned(),
            ));
        }
        self.channel_energies
            .as_ref()
            .and_then(|e| e.first().copied())
            .ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "EnergyCalibration::lower_energy: empty channel energies".to_owned(),
                )
            })
    }

    /// Upper energy of last channel.
    pub fn upper_energy(&self) -> Result<f32> {
        if self.cal_type == EnergyCalType::InvalidEquationType {
            return Err(SpecUtilsError::EnergyCalibration(
                "EnergyCalibration::lower_energy: calibration not set".to_owned(),
            ));
        }
        self.channel_energies
            .as_ref()
            .and_then(|e| e.last().copied())
            .ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "EnergyCalibration::upper_energy: empty channel energies".to_owned(),
                )
            })
    }
}

impl PartialEq for EnergyCalibration {
    fn eq(&self, rhs: &Self) -> bool {
        if self.cal_type != rhs.cal_type
            || self.coefficients != rhs.coefficients
            || self.deviation_pairs != rhs.deviation_pairs
        {
            return false;
        }
        match (&self.channel_energies, &rhs.channel_energies) {
            (None, None) => true,
            (Some(l), Some(r)) => {
                if l.len() != r.len() {
                    return false;
                }
                if self.cal_type == EnergyCalType::LowerChannelEdge {
                    for (&lv, &rv) in l.iter().zip(r.iter()) {
                        let maxval = lv.abs().max(rv.abs());
                        if (lv - rv).abs() > (1.0e-5_f32 * maxval).max(1.0e-6_f32) {
                            return false;
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }
}

impl PartialOrd for EnergyCalibration {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> {
        let lt = Self::cpp_less_than(self, rhs);
        let gt = Self::cpp_less_than(rhs, self);
        if lt {
            Some(Ordering::Less)
        } else if gt {
            Some(Ordering::Greater)
        } else {
            Some(Ordering::Equal)
        }
    }
}

impl EnergyCalibration {
    /// Exact C++ `EnergyCalibration::operator<` comparator.
    pub fn cpp_less_than(lhs: &Self, rhs: &Self) -> bool {
        let nl = lhs.channel_energies.as_ref().map_or(0, |v| v.len());
        let nr = rhs.channel_energies.as_ref().map_or(0, |v| v.len());
        if nl != nr {
            return nl < nr;
        }
        if lhs.cal_type != rhs.cal_type {
            return lhs.cal_type < rhs.cal_type;
        }
        if lhs.cal_type == EnergyCalType::InvalidEquationType {
            return false;
        }
        let lc = lhs.coefficients();
        let rc = rhs.coefficients();
        if lc.len() != rc.len() {
            return lc.len() < rc.len();
        }
        for (&l, &r) in lc.iter().zip(rc.iter()) {
            let maxcoef = f64::from(l.abs().max(r.abs()));
            if f64::from((l - r).abs()) > 1.0e-5 * maxcoef {
                return l < r;
            }
        }
        if lhs.deviation_pairs.len() != rhs.deviation_pairs.len() {
            return lhs.deviation_pairs.len() < rhs.deviation_pairs.len();
        }
        for (&lv, &rv) in lhs.deviation_pairs.iter().zip(rhs.deviation_pairs.iter()) {
            let maxe = lv.0.abs().max(rv.0.abs());
            if (lv.0 - rv.0).abs() > 1.0e-5_f32 * maxe {
                return lv.0 < rv.0;
            }
            let maxd = lv.1.abs().max(rv.1.abs());
            if (lv.1 - rv.1).abs() > 1.0e-5_f32 * maxd {
                return lv.1 < rv.1;
            }
        }
        false
    }
}

#[cfg(feature = "equality-checks")]
impl EnergyCalibration {
    /// Checks whether two calibrations are approximately equivalent.
    // Ported from: src/EnergyCalibration.cpp:EnergyCalibration::equal_enough
    pub fn equal_enough(lhs: &Self, rhs: &Self) -> Result<()> {
        let floats_equiv = |a: f32, b: f32| -> bool {
            let diff = (a - b).abs();
            let maxval = a.abs().max(b.abs());
            diff <= 1.0e-5_f32 * maxval || diff < f32::EPSILON
        };

        let mut lhs_model = lhs.cal_type;
        let mut rhs_model = rhs.cal_type;
        if lhs_model == EnergyCalType::UnspecifiedUsingDefaultPolynomial {
            lhs_model = EnergyCalType::Polynomial;
        }
        if rhs_model == EnergyCalType::UnspecifiedUsingDefaultPolynomial {
            rhs_model = EnergyCalType::Polynomial;
        }
        if lhs_model == rhs_model && lhs_model == EnergyCalType::InvalidEquationType {
            return Ok(());
        }
        if lhs_model != rhs_model
            && (lhs_model == EnergyCalType::LowerChannelEdge
                || rhs_model == EnergyCalType::LowerChannelEdge)
        {
            return Err(SpecUtilsError::EqualityCheck(format!(
                "Calibration model of LHS ({}) different from RHS ({})",
                lhs.cal_type as i32, rhs.cal_type as i32
            )));
        }

        let nchannel = lhs.num_channels();
        let rhs_nchannel = rhs.num_channels();
        if nchannel != rhs_nchannel {
            return Err(SpecUtilsError::EqualityCheck(format!(
                "Calibrations have different number of channel energies (LHS {nchannel}, RHS {rhs_nchannel})"
            )));
        }

        if lhs.deviation_pairs.len() != rhs.deviation_pairs.len() {
            return Err(SpecUtilsError::EqualityCheck(format!(
                "Number of deviation pairs of RHS ({}) doesnt match LHS ({})",
                rhs.deviation_pairs.len(),
                lhs.deviation_pairs.len()
            )));
        }
        for (i, (&ld, &rd)) in lhs
            .deviation_pairs
            .iter()
            .zip(rhs.deviation_pairs.iter())
            .enumerate()
        {
            if (ld.0 - rd.0).abs() > 0.001 {
                return Err(SpecUtilsError::EqualityCheck(format!(
                    "Deviation pair {i} has RHS energy {} and LHS {}",
                    rd.0, ld.0
                )));
            }
            if (ld.1 - rd.1).abs() > 0.001 {
                return Err(SpecUtilsError::EqualityCheck(format!(
                    "Deviation pair {i} has RHS offset {} and LHS {}",
                    rd.1, ld.1
                )));
            }
        }

        let mut lhscoef = lhs.coefficients.clone();
        let mut rhscoef = rhs.coefficients.clone();
        if lhs_model != rhs_model {
            if lhs_model != EnergyCalType::Polynomial {
                lhscoef = fullrangefraction_coef_to_polynomial(&lhscoef, nchannel);
            }
            if rhs_model != EnergyCalType::Polynomial {
                rhscoef = fullrangefraction_coef_to_polynomial(&rhscoef, nchannel);
            }
        }
        while lhscoef.last() == Some(&0.0) {
            lhscoef.pop();
        }
        while rhscoef.last() == Some(&0.0) {
            rhscoef.pop();
        }
        if lhscoef.len() != rhscoef.len() {
            return Err(SpecUtilsError::EqualityCheck(format!(
                "Number of calibration coefficients LHS ({lhscoef:?}) and RHS ({rhscoef:?}) do not match"
            )));
        }
        for (i, (&lc, &rc)) in lhscoef.iter().zip(rhscoef.iter()).enumerate() {
            if !floats_equiv(lc, rc) {
                return Err(SpecUtilsError::EqualityCheck(format!(
                    "Calibration coefficient {i} of LHS ({lc:.8E}) doesnt match RHS ({rc:.8E})"
                )));
            }
        }

        if let (Some(le), Some(re)) = (&lhs.channel_energies, &rhs.channel_energies) {
            for (i, (&lv, &rv)) in le.iter().zip(re.iter()).enumerate() {
                let diff = (lv - rv).abs();
                if f64::from(diff) > 0.00001 * f64::from(lv.abs().max(rv.abs()))
                    && f64::from(diff) > 0.001
                {
                    return Err(SpecUtilsError::EqualityCheck(format!(
                        "Energy of channel {i} of LHS ({lv:.8E}) doesnt match RHS ({rv:.8E})"
                    )));
                }
            }
        }

        Ok(())
    }
}

/// Returns an [`EnergyCalibration`] with every `ncombine` channels combined together.
// Ported from: src/EnergyCalibration.cpp:energy_cal_combine_channels
pub fn energy_cal_combine_channels(
    orig_cal: &EnergyCalibration,
    ncombine: usize,
) -> Result<EnergyCalibration> {
    if !orig_cal.valid() {
        return Ok(EnergyCalibration::new());
    }
    if ncombine == 0 {
        return Err(SpecUtilsError::EnergyCalibration(
            "energy_cal_combine_channels: ncombine can not be equal to zero.".to_owned(),
        ));
    }
    if ncombine == 1 {
        return Ok(orig_cal.clone());
    }

    let nchannelorig = orig_cal.num_channels();
    let even_divide = nchannelorig.is_multiple_of(ncombine);
    let nnewchann = (nchannelorig / ncombine) + usize::from(!even_divide);

    let mut newcal = EnergyCalibration::new();
    match orig_cal.cal_type() {
        EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
            let mut newcalcoefs = orig_cal.coefficients().to_vec();
            for (i, coef) in newcalcoefs.iter_mut().enumerate().skip(1) {
                let newcoef = f64::from(*coef) * (ncombine as f64).powf(i as f64);
                *coef = newcoef as f32;
            }
            newcal.set_polynomial(nnewchann, &newcalcoefs, orig_cal.deviation_pairs())?;
        }
        EnergyCalType::FullRangeFraction => {
            if even_divide {
                newcal.set_full_range_fraction(
                    nnewchann,
                    orig_cal.coefficients(),
                    orig_cal.deviation_pairs(),
                )?;
            } else {
                let nextraequiv = ncombine - (nchannelorig % ncombine);
                let equivupper = orig_cal
                    .energy_for_channel((orig_cal.num_channels() + nextraequiv) as f64)?
                    as f32;
                let lower = orig_cal.lower_energy()?;
                let upper = orig_cal.upper_energy()?;
                let new_range = equivupper - lower;
                let prev_range = upper - lower;
                let mut newcoefs = orig_cal.coefficients().to_vec();
                if newcoefs.len() > 1 {
                    newcoefs[1] *= new_range / prev_range;
                }
                newcal.set_full_range_fraction(nnewchann, &newcoefs, orig_cal.deviation_pairs())?;
            }
        }
        EnergyCalType::LowerChannelEdge => {
            let old_energies = orig_cal.channel_energies().ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "combine_gamma_channels: missing channel energies".to_owned(),
                )
            })?;
            if old_energies.len() < nchannelorig {
                return Err(SpecUtilsError::EnergyCalibration(format!(
                    "combine_gamma_channels: channel energies (size={}) smaller than gamma channels ({nchannelorig})",
                    old_energies.len()
                )));
            }
            let mut newbinning = vec![0.0_f32; nnewchann + 1];
            let mut i = 0usize;
            while (i / ncombine) < (nnewchann + 1) && i < old_energies.len() {
                newbinning[i / ncombine] = old_energies[i];
                i += ncombine;
            }
            if let Some(&last) = old_energies.last() {
                newbinning[nnewchann] = last;
            }
            newcal.set_lower_channel_energy(nnewchann, newbinning)?;
        }
        EnergyCalType::InvalidEquationType => {}
    }

    Ok(newcal)
}

/// Computes lower channel energies from polynomial coefficients and deviation pairs.
// Ported from: src/EnergyCalibration.cpp:polynomial_binning
pub fn polynomial_binning(
    coeffs: &[f32],
    nbin: usize,
    dev_pairs: &[(f32, f32)],
) -> Result<Arc<Vec<f32>>> {
    let mut answer = vec![0.0_f32; nbin];
    let mut prev_energy = f32::NEG_INFINITY;

    for (i, slot) in answer.iter_mut().enumerate() {
        let x = i as f64;
        let mut x_pow = 1.0_f64;
        let mut val = 0.0_f64;
        for &coef in coeffs {
            val += f64::from(coef) * x_pow;
            x_pow *= x;
        }
        let float_val = val as f32;
        if !val.is_finite() || !float_val.is_finite() {
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "Polynomial equation produced a non-finite channel energy at channel {i}"
            )));
        }
        *slot = float_val;

        if dev_pairs.is_empty() && float_val <= prev_energy {
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "Invalid polynomial equation {coeffs:?} starting at channel {i}"
            )));
        }
        prev_energy = float_val;
    }

    if dev_pairs.is_empty() {
        return Ok(Arc::new(answer));
    }

    let corrected = apply_deviation_pair(&answer, dev_pairs)?;
    for i in 0..corrected.len() {
        if !corrected[i].is_finite() || (i > 0 && corrected[i] <= corrected[i - 1]) {
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "Polynomial equation is invalid after applying deviation pairs at channel {i}"
            )));
        }
    }
    Ok(corrected)
}

/// Computes lower channel energies from full-range-fraction coefficients and deviation pairs.
// Ported from: src/EnergyCalibration.cpp:fullrangefraction_binning
pub fn fullrangefraction_binning(
    coeffs: &[f32],
    nbin: usize,
    dev_pairs: &[(f32, f32)],
    include_upper_energy: bool,
) -> Result<Arc<Vec<f32>>> {
    if nbin == 0 {
        return Err(SpecUtilsError::EnergyCalibration(
            "fullrangefraction_binning: nbin cannot be zero".to_owned(),
        ));
    }

    let nentries = nbin + usize::from(include_upper_energy);
    let mut answer = vec![0.0_f32; nentries];
    let ncoeffs = coeffs.len().min(4);
    let low_e_coef = if coeffs.len() > 4 { coeffs[4] } else { 0.0_f32 };

    let mut prev_energy = f32::NEG_INFINITY;
    let inv_nbin = 1.0_f64 / (nbin as f64);
    for (i, slot) in answer.iter_mut().enumerate() {
        let x = (i as f64) * inv_nbin;
        let mut x_pow = 1.0_f64;
        let mut val = 0.0_f64;
        for &coef in coeffs.iter().take(ncoeffs) {
            val += f64::from(coef) * x_pow;
            x_pow *= x;
        }
        if low_e_coef != 0.0 {
            val += f64::from(low_e_coef) / (1.0 + 60.0 * x);
        }

        let float_val = val as f32;
        if !val.is_finite() || !float_val.is_finite() {
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "FullRangeFraction equation produced a non-finite channel energy at channel {i}"
            )));
        }
        *slot = float_val;

        if dev_pairs.is_empty() && float_val <= prev_energy {
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "Invalid FullRangeFraction equation {coeffs:?} starting at channel {i}"
            )));
        }
        prev_energy = float_val;
    }

    if dev_pairs.is_empty() {
        return Ok(Arc::new(answer));
    }

    let corrected = apply_deviation_pair(&answer, dev_pairs)?;
    for i in 0..corrected.len() {
        if !corrected[i].is_finite() || (i > 0 && corrected[i] <= corrected[i - 1]) {
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "FullRangeFraction equation is invalid after applying deviation pairs at channel {i}"
            )));
        }
    }
    Ok(corrected)
}

/// Evaluates FRF energy at `bin_number` using a pre-computed forward spline.
pub fn fullrangefraction_energy_with_spline(
    bin_number: f64,
    coeffs: &[f32],
    nbin: usize,
    fwd_spline: &[CubicSplineNode],
) -> Result<f64> {
    if nbin == 0 {
        return Err(SpecUtilsError::EnergyCalibration(
            "fullrangefraction_energy: nbin cannot be zero".to_owned(),
        ));
    }
    let x = bin_number / (nbin as f64);
    let ncoeffs = coeffs.len().min(4);
    let mut x_pow = 1.0_f64;
    let mut val = 0.0_f64;
    for &coef in coeffs.iter().take(ncoeffs) {
        val += f64::from(coef) * x_pow;
        x_pow *= x;
    }
    if coeffs.len() > 4 {
        val += f64::from(coeffs[4]) / (1.0 + 60.0 * x);
    }
    Ok(val + deviation_pair_correction_with_spline(val, fwd_spline))
}

/// Evaluates FRF energy at `bin_number` with deviation pairs.
// Ported from: src/EnergyCalibration.cpp:fullrangefraction_energy
pub fn fullrangefraction_energy(
    bin_number: f64,
    coeffs: &[f32],
    nbin: usize,
    deviation_pairs: &[(f32, f32)],
) -> Result<f64> {
    if deviation_pairs.is_empty() {
        return fullrangefraction_energy_with_spline(bin_number, coeffs, nbin, &[]);
    }
    let spline = create_cubic_spline_for_dev_pairs(deviation_pairs)?;
    fullrangefraction_energy_with_spline(bin_number, coeffs, nbin, &spline)
}

/// Evaluates polynomial energy at `channel_number` using a pre-computed forward spline.
pub fn polynomial_energy_with_spline(
    channel_number: f64,
    coeffs: &[f32],
    fwd_spline: &[CubicSplineNode],
) -> f64 {
    let mut x_pow = 1.0_f64;
    let mut val = 0.0_f64;
    for &coef in coeffs {
        val += f64::from(coef) * x_pow;
        x_pow *= channel_number;
    }
    val + deviation_pair_correction_with_spline(val, fwd_spline)
}

/// Evaluates polynomial energy at `channel_number` with deviation pairs.
// Ported from: src/EnergyCalibration.cpp:polynomial_energy
pub fn polynomial_energy(
    channel_number: f64,
    coeffs: &[f32],
    deviation_pairs: &[(f32, f32)],
) -> Result<f64> {
    if deviation_pairs.is_empty() {
        return Ok(polynomial_energy_with_spline(channel_number, coeffs, &[]));
    }
    let spline = create_cubic_spline_for_dev_pairs(deviation_pairs)?;
    Ok(polynomial_energy_with_spline(
        channel_number,
        coeffs,
        &spline,
    ))
}

/// Applies deviation pairs to a vector of lower channel energies.
// Ported from: src/EnergyCalibration.cpp:apply_deviation_pair
pub fn apply_deviation_pair(binning: &[f32], dps: &[(f32, f32)]) -> Result<Arc<Vec<f32>>> {
    let mut ex = binning.to_vec();
    if dps.is_empty() || ex.is_empty() {
        return Ok(Arc::new(ex));
    }

    let spline = create_cubic_spline_for_dev_pairs(dps)?;
    if spline.is_empty() {
        return Ok(Arc::new(ex));
    }

    let first_e = f64::from(ex[0]);
    let mut spline_pos = spline
        .partition_point(|node| !matches!(first_e.partial_cmp(&node.x), Some(Ordering::Less)));

    for i in 0..ex.len() {
        while spline_pos < spline.len() && f64::from(ex[i]) > spline[spline_pos].x {
            spline_pos += 1;
        }
        if spline_pos == 0 {
            ex[i] += spline[0].y as f32;
        } else if spline_pos == spline.len() {
            ex[i] += spline[spline.len() - 1].y as f32;
        } else {
            let node = &spline[spline_pos - 1];
            let h = f64::from(ex[i]) - node.x;
            ex[i] += (((node.a * h + node.b) * h + node.c) * h + node.y) as f32;
        }

        if !ex[i].is_finite() {
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "apply_deviation_pair: application of deviation pairs produced a non-finite energy at channel {i}"
            )));
        }
        if i > 0 && ex[i] <= ex[i - 1] {
            if binning[i - 1] >= binning[i] {
                return Err(SpecUtilsError::EnergyCalibration(format!(
                    "Invalid energy calibration starting at channel {i}"
                )));
            }
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "apply_deviation_pair: application of deviation pairs caused calbration to become invalid starting at channel {i}"
            )));
        }
    }

    Ok(Arc::new(ex))
}

/// Evaluates deviation pair correction using a pre-computed spline.
pub fn deviation_pair_correction_with_spline(energy: f64, spline: &[CubicSplineNode]) -> f64 {
    if spline.is_empty() {
        return 0.0;
    }
    eval_cubic_spline(energy, spline)
}

/// Evaluates deviation pair correction at `polynomial_energy`.
// Ported from: src/EnergyCalibration.cpp:deviation_pair_correction
pub fn deviation_pair_correction(polynomial_energy: f64, dps: &[(f32, f32)]) -> Result<f64> {
    if dps.is_empty() {
        return Ok(0.0);
    }
    let spline = create_cubic_spline_for_dev_pairs(dps)?;
    Ok(deviation_pair_correction_with_spline(
        polynomial_energy,
        &spline,
    ))
}

/// Computes the deviation pair offset contribution at `true_energy` using pre-computed splines.
// Ported from: src/EnergyCalibration.cpp:correction_due_to_dev_pairs
pub fn correction_due_to_dev_pairs_with_splines(
    true_energy: f64,
    fwd_spline: &[CubicSplineNode],
    inv_spline: &[CubicSplineNode],
) -> f64 {
    if fwd_spline.is_empty() {
        return 0.0;
    }

    let mut answer = eval_cubic_spline(true_energy, inv_spline);
    let mut check = eval_cubic_spline(true_energy - answer, fwd_spline);
    let mut diff = answer - check;
    const TOLERANCE: f64 = 0.0001;

    if diff.abs() < TOLERANCE {
        return answer;
    }

    const MAX_AVG_ITERS: usize = 25;
    let mut niters = 0usize;
    while diff.abs() > TOLERANCE && niters < MAX_AVG_ITERS {
        answer = 0.5 * (answer + check);
        check = eval_cubic_spline(true_energy - answer, fwd_spline);
        diff = answer - check;
        niters += 1;
    }

    if diff.abs() <= TOLERANCE {
        return answer;
    }

    let mut y_min = fwd_spline[0].y;
    let mut y_max = fwd_spline[0].y;
    for node in &fwd_spline[1..] {
        y_min = y_min.min(node.y);
        y_max = y_max.max(node.y);
    }

    let margin = ((y_max - y_min) * 0.5).max(10.0);
    let mut a_lo = y_min - margin;
    let mut a_hi = y_max + margin;

    let f_scalar = |a: f64| a - eval_cubic_spline(true_energy - a, fwd_spline);
    let mut f_lo = f_scalar(a_lo);
    let mut f_hi = f_scalar(a_hi);

    for _ in 0..10 {
        if f_lo * f_hi <= 0.0 {
            break;
        }
        let width = a_hi - a_lo;
        a_lo -= width;
        a_hi += width;
        f_lo = f_scalar(a_lo);
        f_hi = f_scalar(a_hi);
    }

    if f_lo * f_hi > 0.0 {
        return answer;
    }

    for _ in 0..60 {
        let a_scalar = 0.5 * (a_lo + a_hi);
        let f_mid = f_scalar(a_scalar);
        if f_mid.abs() < TOLERANCE * 0.01 {
            break;
        }
        if f_mid * f_lo < 0.0 {
            a_hi = a_scalar;
        } else {
            a_lo = a_scalar;
            f_lo = f_mid;
        }
    }

    0.5 * (a_lo + a_hi)
}

/// Computes the deviation pair offset contribution at `true_energy`.
pub fn correction_due_to_dev_pairs(true_energy: f64, dev_pairs: &[(f32, f32)]) -> Result<f64> {
    if dev_pairs.is_empty() {
        return Ok(0.0);
    }
    let fwd = create_cubic_spline_for_dev_pairs(dev_pairs)?;
    let inv = create_inverse_dev_pairs_cubic_spline(dev_pairs)?;
    Ok(correction_due_to_dev_pairs_with_splines(
        true_energy,
        &fwd,
        &inv,
    ))
}

/// Converts polynomial coefficients to full-range-fraction coefficients.
// Ported from: src/EnergyCalibration.cpp:polynomial_coef_to_fullrangefraction
pub fn polynomial_coef_to_fullrangefraction(coeffs: &[f32], nbin: usize) -> Vec<f32> {
    let c0 = coeffs.first().copied().unwrap_or(0.0);
    let c1 = coeffs.get(1).copied().unwrap_or(0.0);
    let c2 = coeffs.get(2).copied().unwrap_or(0.0);
    let c3 = coeffs.get(3).copied().unwrap_or(0.0);
    let nf = nbin as f32;
    let a0 = c0;
    let a1 = nf * c1;
    let a2 = ((nbin.wrapping_mul(nbin)) as f32) * c2;
    let a3 = ((nbin.wrapping_mul(nbin).wrapping_mul(nbin)) as f32) * c3;
    let mut answer = vec![a0, a1];
    if a2 != 0.0 || a3 != 0.0 {
        answer.push(a2);
    }
    if a3 != 0.0 {
        answer.push(a3);
    }
    answer
}

/// Converts full-range-fraction coefficients to polynomial coefficients.
// Ported from: src/EnergyCalibration.cpp:fullrangefraction_coef_to_polynomial
pub fn fullrangefraction_coef_to_polynomial(coeffs: &[f32], nbinint: usize) -> Vec<f32> {
    if nbinint == 0 || coeffs.is_empty() {
        return Vec::new();
    }
    let nbin = nbinint as f32;
    let a0 = coeffs.first().copied().unwrap_or(0.0);
    let a1 = coeffs.get(1).copied().unwrap_or(0.0);
    let a2 = coeffs.get(2).copied().unwrap_or(0.0);
    let a3 = coeffs.get(3).copied().unwrap_or(0.0);

    let c0 = a0;
    let c1 = a1 / nbin;
    let c2 = a2 / (nbin * nbin);
    let c3 = a3 / (nbin * nbin * nbin);

    let mut answer = Vec::new();
    if c0 != 0.0 || c1 != 0.0 || c2 != 0.0 || c3 != 0.0 {
        answer.push(c0);
        if c1 != 0.0 || c2 != 0.0 || c3 != 0.0 {
            answer.push(c1);
            if c2 != 0.0 || c3 != 0.0 {
                answer.push(c2);
                if c3 != 0.0 {
                    answer.push(c3);
                }
            }
        }
    }
    answer
}

/// Converts mid-channel polynomial coefficients to full-range-fraction coefficients.
// Ported from: src/EnergyCalibration.cpp:mid_channel_polynomial_to_fullrangeFraction
pub fn mid_channel_polynomial_to_fullrange_fraction(coeffs: &[f32], nbini: usize) -> Vec<f32> {
    let nbin = nbini as f32;
    let c0 = coeffs.first().copied().unwrap_or(0.0);
    let c1 = coeffs.get(1).copied().unwrap_or(0.0);
    let c2 = coeffs.get(2).copied().unwrap_or(0.0);
    let c3 = coeffs.get(3).copied().unwrap_or(0.0);

    let a0 = c0 - 0.5 * c1 + 0.25 * c2 + (1.0 / 8.0) * c3;
    let a1 = nbin * (c1 + c2 + 0.75 * c3);
    let a2 = nbin * nbin * (c2 + 1.5 * c3);
    let a3 = nbin * nbin * nbin * c3;

    let mut answer = vec![a0, a1];
    if a2 != 0.0 || a3 != 0.0 {
        answer.push(a2);
    }
    if a3 != 0.0 {
        answer.push(a3);
    }
    answer
}

/// Checks if a calibration is valid for `nbin` channels.
// Ported from: src/EnergyCalibration.cpp:calibration_is_valid
pub fn calibration_is_valid(
    cal_type: EnergyCalType,
    ineqn: &[f32],
    devpairs: &[(f32, f32)],
    nbin: usize,
) -> bool {
    if ineqn.iter().any(|v| v.is_infinite() || v.is_nan()) {
        return false;
    }
    match cal_type {
        EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
            let Ok(nearend) = polynomial_energy((nbin.wrapping_sub(2)) as f64, ineqn, devpairs)
            else {
                return false;
            };
            let Ok(end) = polynomial_energy((nbin.wrapping_sub(1)) as f64, ineqn, devpairs) else {
                return false;
            };
            let Ok(begin) = polynomial_energy(0.0, ineqn, devpairs) else {
                return false;
            };
            let Ok(nearbegin) = polynomial_energy(1.0, ineqn, devpairs) else {
                return false;
            };
            !(nearend >= end || begin >= nearbegin)
        }
        EnergyCalType::FullRangeFraction => {
            let Ok(nearend) =
                fullrangefraction_energy((nbin.wrapping_sub(2)) as f64, ineqn, nbin, devpairs)
            else {
                return false;
            };
            let Ok(end) =
                fullrangefraction_energy((nbin.wrapping_sub(1)) as f64, ineqn, nbin, devpairs)
            else {
                return false;
            };
            let Ok(begin) = fullrangefraction_energy(0.0, ineqn, nbin, devpairs) else {
                return false;
            };
            let Ok(nearbegin) = fullrangefraction_energy(1.0, ineqn, nbin, devpairs) else {
                return false;
            };
            !(nearend >= end || begin >= nearbegin)
        }
        EnergyCalType::LowerChannelEdge => {
            for w in ineqn.windows(2) {
                if w[0] > w[1] {
                    return false;
                }
            }
            !ineqn.is_empty() && ineqn.len() >= nbin
        }
        EnergyCalType::InvalidEquationType => false,
    }
}

/// Shifts polynomial coefficients to account for removing the first `nchannel` channels.
// Ported from: src/EnergyCalibration.cpp:polynomial_cal_remove_first_channels
pub fn polynomial_cal_remove_first_channels(nchannel: i32, a: &[f32]) -> Vec<f32> {
    let n = nchannel as f32;
    let mut answer = vec![0.0_f32; a.len()];
    match a.len() {
        2 => {
            answer[0] = a[0] + n * a[1];
            answer[1] = a[1];
        }
        3 => {
            answer[0] = a[0] + n * a[1] + n * n * a[2];
            answer[1] = a[1] + 2.0 * n * a[2];
            answer[2] = a[2];
        }
        4 => {
            answer[0] = n * n * n * a[3] + n * n * a[2] + n * a[1] + a[0];
            answer[1] = 3.0 * n * n * a[3] + 2.0 * n * a[2] + a[1];
            answer[2] = 3.0 * n * a[3] + a[2];
            answer[3] = a[3];
        }
        5 => {
            answer[0] = n * n * n * n * a[4] + n * n * n * a[3] + n * n * a[2] + n * a[1] + a[0];
            answer[1] = 4.0 * n * n * n * a[4] + 3.0 * n * n * a[3] + 2.0 * n * a[2] + a[1];
            answer[2] = 6.0 * n * n * a[4] + 3.0 * n * a[3] + a[2];
            answer[3] = 4.0 * n * a[4] + a[3];
            answer[4] = a[4];
        }
        l if l >= 6 => {
            answer.resize(6, 0.0);
            answer[0] = n.powf(5.0) * a[5]
                + n.powf(4.0) * a[4]
                + n.powf(3.0) * a[3]
                + n.powf(2.0) * a[2]
                + n * a[1]
                + a[0];
            answer[1] = 5.0 * n.powf(4.0) * a[5]
                + 4.0 * n.powf(3.0) * a[4]
                + 3.0 * n.powf(2.0) * a[3]
                + 2.0 * n * a[2]
                + a[1];
            answer[2] =
                10.0 * n.powf(3.0) * a[5] + 6.0 * n.powf(2.0) * a[4] + 3.0 * n * a[3] + a[2];
            answer[3] = 10.0 * n.powf(2.0) * a[5] + 4.0 * n * a[4] + a[3];
            answer[4] = 5.0 * n * a[5] + a[4];
            answer[5] = a[5];
        }
        _ => {}
    }
    answer
}

/// Finds fractional channel for `energy` using FRF equation and pre-computed splines.
// Ported from: src/EnergyCalibration.cpp:find_fullrangefraction_channel
pub fn find_fullrangefraction_channel_with_splines(
    energy: f64,
    coeffs: &[f32],
    nbin: usize,
    fwd_spline: &[CubicSplineNode],
    _inv_spline: &[CubicSplineNode],
    accuracy: f64,
) -> Result<f64> {
    let mut ncoefs = 0usize;
    for (i, &c) in coeffs.iter().enumerate() {
        if c.abs() > f32::MIN_POSITIVE {
            ncoefs = i + 1;
        }
    }
    if nbin < 2 {
        return Err(SpecUtilsError::EnergyCalibration(
            "find_fullrangefraction_channel: must have at least 2 channels".to_owned(),
        ));
    }
    if ncoefs < 2 {
        return Err(SpecUtilsError::EnergyCalibration(
            "find_fullrangefraction_channel: must pass in at least two coefficients".to_owned(),
        ));
    }

    if ncoefs < 4 && fwd_spline.is_empty() {
        if ncoefs == 2 {
            return Ok((nbin as f64) * (energy - f64::from(coeffs[0])) / f64::from(coeffs[1]));
        }
        let a = f64::from(coeffs[0]) - energy;
        let b = f64::from(coeffs[1]);
        let c = f64::from(coeffs[2]);
        let sqrtarg = b * b - 4.0 * a * c;
        if sqrtarg >= 0.0 {
            let root_1 = (-b + sqrtarg.sqrt()) / (2.0 * c);
            let root_2 = (-b - sqrtarg.sqrt()) / (2.0 * c);
            let max_frac = ((nbin + 1) as f64) / (nbin as f64);
            let root_1_valid = root_1 >= 0.0 && root_1 <= max_frac;
            let root_2_valid = root_2 >= 0.0 && root_2 <= max_frac;
            if root_1_valid != root_2_valid {
                return Ok((nbin as f64) * if root_1_valid { root_1 } else { root_2 });
            }
            if (root_1 >= 0.0 && root_2 >= 0.0) || (root_1 <= 0.0 && root_2 <= 0.0) {
                return Ok((nbin as f64)
                    * if root_1.abs() < root_2.abs() {
                        root_1
                    } else {
                        root_2
                    });
            }
            let linanswer = (energy - f64::from(coeffs[0])) / f64::from(coeffs[1]);
            let d1 = (root_1 - linanswer).abs();
            let d2 = (root_2 - linanswer).abs();
            return Ok((nbin as f64) * if d1 < d2 { root_1 } else { root_2 });
        }
    }

    if accuracy <= 0.0 {
        return Err(SpecUtilsError::EnergyCalibration(
            "find_fullrangefraction_channel: accuracy must be greater than zero".to_owned(),
        ));
    }

    let e_at_0 = fullrangefraction_energy_with_spline(0.0, coeffs, nbin, fwd_spline)?;
    let e_at_nbin = fullrangefraction_energy_with_spline(nbin as f64, coeffs, nbin, fwd_spline)?;
    let e_min = e_at_0.min(e_at_nbin);
    let e_max = e_at_0.max(e_at_nbin);

    if energy < e_min {
        let gain = f64::from(coeffs[1]) / (nbin as f64);
        return Ok((energy - e_at_0) / gain);
    }
    if energy > e_max {
        let gain = f64::from(coeffs[1]) / (nbin as f64);
        return Ok((nbin as f64) + (energy - e_at_nbin) / gain);
    }

    const MAX_ITERATIONS: usize = 1000;
    let mut iteration = 0usize;
    let mut lowbin = 0.0_f64;
    let mut highbin = nbin as f64;
    let mut testenergy = fullrangefraction_energy_with_spline(highbin, coeffs, nbin, fwd_spline)?;
    while testenergy < energy && iteration < MAX_ITERATIONS {
        highbin += (0.125 * (nbin as f64)).max(2.0);
        testenergy = fullrangefraction_energy_with_spline(highbin, coeffs, nbin, fwd_spline)?;
        iteration += 1;
    }
    if iteration >= MAX_ITERATIONS {
        return Err(SpecUtilsError::EnergyCalibration(
            "find_fullrangefraction_channel: failed to find channel high-enough".to_owned(),
        ));
    }

    testenergy = fullrangefraction_energy_with_spline(lowbin, coeffs, nbin, fwd_spline)?;
    while testenergy > energy && iteration < MAX_ITERATIONS {
        lowbin -= (0.125 * (nbin as f64)).max(2.0);
        testenergy = fullrangefraction_energy_with_spline(lowbin, coeffs, nbin, fwd_spline)?;
        iteration += 1;
    }
    if iteration >= MAX_ITERATIONS {
        return Err(SpecUtilsError::EnergyCalibration(
            "find_fullrangefraction_channel: failed to find channel low-enough".to_owned(),
        ));
    }

    let mut bin = lowbin + (highbin - lowbin) / 2.0;
    testenergy = fullrangefraction_energy_with_spline(bin, coeffs, nbin, fwd_spline)?;
    let mut dx = (testenergy - energy).abs();

    while dx > accuracy && iteration < MAX_ITERATIONS {
        if highbin == lowbin {
            return Err(SpecUtilsError::EnergyCalibration(
                "find_fullrangefraction_channel: error finding bin".to_owned(),
            ));
        }
        if testenergy == energy {
            return Ok(bin);
        }
        if testenergy > energy {
            highbin = bin;
        } else {
            lowbin = bin;
        }
        bin = lowbin + (highbin - lowbin) / 2.0;
        testenergy = fullrangefraction_energy_with_spline(bin, coeffs, nbin, fwd_spline)?;
        dx = (testenergy - energy).abs();
        iteration += 1;
    }

    if iteration >= MAX_ITERATIONS {
        return Err(SpecUtilsError::EnergyCalibration(
            "find_fullrangefraction_channel: failed to converge".to_owned(),
        ));
    }
    Ok(bin)
}

/// Finds fractional channel for `energy` using FRF equation and deviation pairs.
pub fn find_fullrangefraction_channel(
    energy: f64,
    coeffs: &[f32],
    nbin: usize,
    devpair: &[(f32, f32)],
    accuracy: f64,
) -> Result<f64> {
    if devpair.is_empty() {
        return find_fullrangefraction_channel_with_splines(
            energy,
            coeffs,
            nbin,
            &[],
            &[],
            accuracy,
        );
    }
    let fwd = create_cubic_spline_for_dev_pairs(devpair)?;
    let inv = create_inverse_dev_pairs_cubic_spline(devpair)?;
    find_fullrangefraction_channel_with_splines(energy, coeffs, nbin, &fwd, &inv, accuracy)
}

/// Finds fractional channel for `energy` using polynomial equation and pre-computed splines.
// Ported from: src/EnergyCalibration.cpp:find_polynomial_channel
pub fn find_polynomial_channel_with_splines(
    energy: f64,
    coeffs: &[f32],
    nchannel: usize,
    fwd_spline: &[CubicSplineNode],
    inv_spline: &[CubicSplineNode],
    accuracy: f64,
) -> Result<f64> {
    let mut ncoefs = 0usize;
    for (i, &c) in coeffs.iter().enumerate() {
        if c.abs() > f32::MIN_POSITIVE {
            ncoefs = i + 1;
        }
    }
    if ncoefs < 2 {
        return Err(SpecUtilsError::EnergyCalibration(
            "find_polynomial_channel: must pass in at least two coefficients".to_owned(),
        ));
    }

    if ncoefs < 4 {
        let mut polyenergy = energy;
        if !fwd_spline.is_empty() {
            polyenergy -= correction_due_to_dev_pairs_with_splines(energy, fwd_spline, inv_spline);
        }
        if ncoefs == 2 {
            return Ok((polyenergy - f64::from(coeffs[0])) / f64::from(coeffs[1]));
        }
        let a = f64::from(coeffs[0]) - polyenergy;
        let b = f64::from(coeffs[1]);
        let c = f64::from(coeffs[2]);
        let sqrtarg = b * b - 4.0 * a * c;
        if sqrtarg >= 0.0 {
            let root_1 = (-b + sqrtarg.sqrt()) / (2.0 * c);
            let root_2 = (-b - sqrtarg.sqrt()) / (2.0 * c);
            let root_1_valid = root_1 >= 0.0 && root_1 <= (nchannel + 1) as f64;
            let root_2_valid = root_2 >= 0.0 && root_2 <= (nchannel + 1) as f64;
            if root_1_valid != root_2_valid {
                return Ok(if root_1_valid { root_1 } else { root_2 });
            }
            if (root_1 >= 0.0 && root_2 >= 0.0) || (root_1 <= 0.0 && root_2 <= 0.0) {
                return Ok(if root_1.abs() < root_2.abs() {
                    root_1
                } else {
                    root_2
                });
            }
            let linanswer = (polyenergy - f64::from(coeffs[0])) / f64::from(coeffs[1]);
            let d1 = (root_1 - linanswer).abs();
            let d2 = (root_2 - linanswer).abs();
            return Ok(if d1 < d2 { root_1 } else { root_2 });
        }
    }

    if nchannel < 2 || accuracy <= 0.0 {
        return Err(SpecUtilsError::EnergyCalibration(
            "find_polynomial_channel: accuracy must be greater than zero".to_owned(),
        ));
    }

    const MAX_ITERATIONS: usize = 1000;
    let mut iteration = 0usize;
    let mut lowbin = 0.0_f64;
    let mut highbin = nchannel as f64;
    let mut testenergy = polynomial_energy_with_spline(highbin, coeffs, fwd_spline);
    while testenergy < energy && iteration < MAX_ITERATIONS {
        highbin += (0.125 * (nchannel as f64)).max(2.0);
        testenergy = polynomial_energy_with_spline(highbin, coeffs, fwd_spline);
        iteration += 1;
    }
    if iteration >= MAX_ITERATIONS {
        return Err(SpecUtilsError::EnergyCalibration(
            "find_polynomial_channel: failed to find channel high-enough".to_owned(),
        ));
    }

    iteration = 0;
    testenergy = polynomial_energy_with_spline(lowbin, coeffs, fwd_spline);
    while testenergy > energy && iteration < MAX_ITERATIONS {
        lowbin -= (0.125 * (nchannel as f64)).max(2.0);
        testenergy = polynomial_energy_with_spline(lowbin, coeffs, fwd_spline);
        iteration += 1;
    }
    if iteration >= MAX_ITERATIONS {
        return Err(SpecUtilsError::EnergyCalibration(
            "find_polynomial_channel: failed to find channel low-enough".to_owned(),
        ));
    }

    let mut bin = lowbin + (highbin - lowbin) / 2.0;
    testenergy = polynomial_energy_with_spline(bin, coeffs, fwd_spline);
    let mut dx = (testenergy - energy).abs();

    iteration = 0;
    while dx > accuracy && iteration < MAX_ITERATIONS {
        if highbin == lowbin {
            return Err(SpecUtilsError::EnergyCalibration(
                "find_polynomial_channel: error finding bin".to_owned(),
            ));
        }
        if testenergy == energy {
            return Ok(bin);
        }
        if testenergy > energy {
            highbin = bin;
        } else {
            lowbin = bin;
        }
        bin = lowbin + (highbin - lowbin) / 2.0;
        testenergy = polynomial_energy_with_spline(bin, coeffs, fwd_spline);
        dx = (testenergy - energy).abs();
        iteration += 1;
    }

    if iteration >= MAX_ITERATIONS {
        return Err(SpecUtilsError::EnergyCalibration(
            "find_polynomial_channel: failed to converge".to_owned(),
        ));
    }
    Ok(bin)
}

/// Finds fractional channel for `energy` using polynomial equation and deviation pairs.
pub fn find_polynomial_channel(
    energy: f64,
    coeffs: &[f32],
    nchannel: usize,
    devpair: &[(f32, f32)],
    accuracy: f64,
) -> Result<f64> {
    if devpair.is_empty() {
        return find_polynomial_channel_with_splines(energy, coeffs, nchannel, &[], &[], accuracy);
    }
    let fwd = create_cubic_spline_for_dev_pairs(devpair)?;
    let inv = create_inverse_dev_pairs_cubic_spline(devpair)?;
    find_polynomial_channel_with_splines(energy, coeffs, nchannel, &fwd, &inv, accuracy)
}

/// Rebins channel counts from `original_energies` onto `new_energies`, conserving total counts.
// Ported from: src/EnergyCalibration.cpp:rebin_by_lower_edge
pub fn rebin_by_lower_edge(
    original_energies: &[f32],
    original_counts: &[f32],
    new_energies: &[f32],
) -> Result<Vec<f32>> {
    let num_orig_counts = original_counts.len();
    let num_orig_energies = original_energies.len();

    if num_orig_energies.min(num_orig_counts) < 4 {
        return Err(SpecUtilsError::EnergyCalibration(
            "rebin_by_lower_edge: input must have more than 3 bins".to_owned(),
        ));
    }
    if new_energies.len() < 4 {
        return Err(SpecUtilsError::EnergyCalibration(
            "rebin_by_lower_edge: output energy must have more than 3 bins".to_owned(),
        ));
    }
    if num_orig_energies < num_orig_counts || num_orig_energies > num_orig_counts + 1 {
        return Err(SpecUtilsError::EnergyCalibration(format!(
            "rebin_by_lower_edge: input energies and gamma counts have mismatched number of channels; {num_orig_energies} energies, vs {num_orig_counts} channels."
        )));
    }

    let has_upper = num_orig_energies > num_orig_counts;
    let new_nbin = new_energies.len() - usize::from(has_upper);
    if new_nbin < 4 {
        return Err(SpecUtilsError::EnergyCalibration(
            "rebin_by_lower_edge: output have more than 3 bins".to_owned(),
        ));
    }

    let last_orig = num_orig_counts - 1;
    let old_right = if has_upper {
        f64::from(original_energies[num_orig_counts])
    } else {
        2.0 * f64::from(original_energies[last_orig]) - f64::from(original_energies[last_orig - 1])
    };

    let mut resulting_counts = vec![0.0_f32; new_nbin];
    let last_new_index = new_nbin - 1;
    let new_uppers = &new_energies[1..new_nbin];
    let mut new_index = 0usize;
    let mut new_upper = f64::from(new_uppers[0]);
    let mut new_sum = 0.0_f64;

    let mut lower = f64::from(original_energies[0]);
    let main_len = (num_orig_energies - 1).min(num_orig_counts);
    for (&count_f, &upper_f) in original_counts[..main_len]
        .iter()
        .zip(original_energies[1..1 + main_len].iter())
    {
        let upper = f64::from(upper_f);
        let counts = f64::from(count_f);

        while new_index < last_new_index && lower >= new_upper {
            resulting_counts[new_index] = new_sum as f32;
            new_sum = 0.0;
            new_index += 1;
            new_upper = if new_index < last_new_index {
                f64::from(new_uppers[new_index])
            } else {
                f64::INFINITY
            };
        }

        if upper <= new_upper {
            new_sum += counts;
        } else {
            let density = counts / (upper - lower);
            let mut x = lower;
            let mut remaining = counts;
            while new_index < last_new_index && upper > new_upper {
                let piece = density * (new_upper - x);
                new_sum += piece;
                remaining -= piece;
                x = new_upper;
                resulting_counts[new_index] = new_sum as f32;
                new_sum = 0.0;
                new_index += 1;
                new_upper = if new_index < last_new_index {
                    f64::from(new_uppers[new_index])
                } else {
                    f64::INFINITY
                };
            }
            new_sum += remaining;
        }

        lower = upper;
    }

    if main_len < num_orig_counts {
        let upper = old_right;
        let counts = f64::from(original_counts[main_len]);
        while new_index < last_new_index && lower >= new_upper {
            resulting_counts[new_index] = new_sum as f32;
            new_sum = 0.0;
            new_index += 1;
            new_upper = if new_index < last_new_index {
                f64::from(new_uppers[new_index])
            } else {
                f64::INFINITY
            };
        }
        if upper <= new_upper {
            new_sum += counts;
        } else {
            let density = counts / (upper - lower);
            let mut x = lower;
            let mut remaining = counts;
            while new_index < last_new_index && upper > new_upper {
                let piece = density * (new_upper - x);
                new_sum += piece;
                remaining -= piece;
                x = new_upper;
                resulting_counts[new_index] = new_sum as f32;
                new_sum = 0.0;
                new_index += 1;
                new_upper = if new_index < last_new_index {
                    f64::from(new_uppers[new_index])
                } else {
                    f64::INFINITY
                };
            }
            new_sum += remaining;
        }
    }

    resulting_counts[new_index] = new_sum as f32;
    Ok(resulting_counts)
}

/// Parses an energy calibration and optional detector name from a CALp stream.
// Ported from: src/EnergyCalibration.cpp:energy_cal_from_CALp_file
pub fn energy_cal_from_calp_file<R: BufRead + Seek>(
    input: &mut R,
    num_channels: usize,
) -> Result<(EnergyCalibration, String)> {
    let start_pos = input.stream_position()?;
    if num_channels < 2 {
        return Err(SpecUtilsError::EnergyCalibration(
            "energy_cal_from_calp_file: num_channels < 2".to_owned(),
        ));
    }

    let res = parse_calp_inner(input, num_channels);
    if res.is_err() {
        let _ = input.seek(SeekFrom::Start(start_pos));
    }
    res
}

fn parse_calp_inner<R: BufRead + Seek>(
    input: &mut R,
    num_channels: usize,
) -> Result<(EnergyCalibration, String)> {
    let mut reader = SafeLineReader::new(input);
    let mut line = String::new();
    let mut has_line = false;
    while reader.next_line_str(&mut line, 2048)? {
        has_line = true;
        if !line.is_empty() {
            break;
        }
    }

    if !has_line || !icontains(&line, "CALp File") {
        return Err(SpecUtilsError::EnergyCalibration(
            "Failed to parse CALp file: First line doesnt contain CALp".to_owned(),
        ));
    }

    let mut name = String::new();
    let mut exact_energies = Vec::new();
    let mut deviation_pairs = Vec::new();
    let mut poly_coefs = vec![0.0_f32; 6];
    let mut frf_coefs = vec![0.0_f32; 5];

    let parse_number = |data: &str| -> Option<f32> {
        let mut word = data.to_owned();
        trim(&mut word);
        if let Some(ws) = word.find([' ', '\t']) {
            word.truncate(ws);
        }
        let mut vals = Vec::new();
        if !split_to_floats(&word, &mut vals) || vals.len() != 1 {
            return None;
        }
        parse_double(&word).map(|d| d as f32)
    };

    const LABELS: &[&str] = &[
        "Offset",
        "Gain",
        "2nd Order",
        "3rd Order",
        "4th Order",
        "5th Order",
        "FRF Offset",
        "FRF Gain",
        "FRF 2nd Order",
        "FRF 3rd Order",
        "FRF 4th Order",
        "Deviation Pairs",
        "Exact Energies",
        "Detector Name",
    ];

    let mut found_label = false;
    let first_line = trim_copy(&line);

    while reader.next_line_str(&mut line, 2048)? {
        trim(&mut line);
        if istarts_with(&line, "#END") {
            break;
        }
        if found_label && (line == first_line || icontains(&line, "CALp File Ver")) {
            return Err(SpecUtilsError::EnergyCalibration(
                "Failed to parse CALp file: The #END line is missing before the next calibration"
                    .to_owned(),
            ));
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let is_label = LABELS.iter().any(|l| starts_with(&line, l));
        found_label |= is_label;

        let Some(semi_pos) = line.find(':') else {
            let mut numbers = Vec::new();
            if is_label || split_to_floats(&line, &mut numbers) {
                return Err(SpecUtilsError::EnergyCalibration(format!(
                    "Failed to parse CALp file: Invalid line '{line}'"
                )));
            }
            continue;
        };

        let data = &line[semi_pos + 1..];
        if starts_with(&line, "Offset") {
            poly_coefs[0] = parse_number(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid offset".to_owned(),
                )
            })?;
        } else if starts_with(&line, "Gain") {
            poly_coefs[1] = parse_number(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid gain".to_owned(),
                )
            })?;
        } else if starts_with(&line, "2nd Order") {
            poly_coefs[2] = parse_number(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid 2nd Order".to_owned(),
                )
            })?;
        } else if starts_with(&line, "3rd Order") {
            poly_coefs[3] = parse_number(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid 3rd Order".to_owned(),
                )
            })?;
        } else if starts_with(&line, "4th Order") {
            poly_coefs[4] = parse_number(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid 4th Order".to_owned(),
                )
            })?;
        } else if starts_with(&line, "5th Order") {
            poly_coefs[5] = parse_number(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid 5th Order".to_owned(),
                )
            })?;
        } else if starts_with(&line, "FRF Offset") {
            frf_coefs[0] = parse_number(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid FRF Offset".to_owned(),
                )
            })?;
        } else if starts_with(&line, "FRF Gain") {
            frf_coefs[1] = parse_number(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid FRF Gain".to_owned(),
                )
            })?;
        } else if starts_with(&line, "FRF 2nd Order") {
            frf_coefs[2] = parse_number(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid FRF 2nd Order".to_owned(),
                )
            })?;
        } else if starts_with(&line, "FRF 3rd Order") {
            frf_coefs[3] = parse_number(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid FRF 3rd Order".to_owned(),
                )
            })?;
        } else if starts_with(&line, "FRF 4th Order") {
            frf_coefs[4] = parse_number(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid FRF 4th Order".to_owned(),
                )
            })?;
        } else if starts_with(&line, "Deviation Pairs") {
            let num_pairs = parse_int(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid number deviation pairs".to_owned(),
                )
            })?;
            for _ in 0..num_pairs {
                if !reader.next_line_str(&mut line, 2048)? {
                    return Err(SpecUtilsError::EnergyCalibration(
                        "Failed to parse CALp file: Not as many deviation pairs as specified"
                            .to_owned(),
                    ));
                }
                trim(&mut line);
                let mut pair = Vec::new();
                split_to_floats(&line, &mut pair);
                if pair.len() != 2 {
                    return Err(SpecUtilsError::EnergyCalibration(
                        "Failed to parse CALp file: Deviation pair line didnt have exactly 2 floats"
                            .to_owned(),
                    ));
                }
                deviation_pairs.push((pair[0], pair[1]));
            }
        } else if starts_with(&line, "Exact Energies") {
            let num_energies = parse_int(data).ok_or_else(|| {
                SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Invalid number exact energies".to_owned(),
                )
            })?;
            if num_energies < num_channels as i32 {
                return Err(SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: Not enough exact energies".to_owned(),
                ));
            }
            if num_energies > 65536 + 3 {
                return Err(SpecUtilsError::EnergyCalibration(
                    "Failed to parse CALp file: More exact energies than expected".to_owned(),
                ));
            }
            for _ in 0..num_energies {
                if !reader.next_line_str(&mut line, 128)? {
                    return Err(SpecUtilsError::EnergyCalibration(
                        "Failed to parse CALp file: Not as many exact energies as specified"
                            .to_owned(),
                    ));
                }
                trim(&mut line);
                let val = parse_number(&line).ok_or_else(|| {
                    SpecUtilsError::EnergyCalibration(format!(
                        "Failed to parse CALp file: Invalid exact energy given: {line}"
                    ))
                })?;
                exact_energies.push(val);
            }
        } else if starts_with(&line, "Detector Name") {
            name = trim_copy(data);
        }
    }

    if !exact_energies.is_empty() {
        let mut cal = EnergyCalibration::new();
        cal.set_lower_channel_energy(num_channels, exact_energies)?;
        return Ok((cal, name));
    }

    let has_poly = poly_coefs[0] != 0.0 || poly_coefs[1] != 0.0 || poly_coefs[2] != 0.0;
    let has_frf = frf_coefs[0] != 0.0 || frf_coefs[1] != 0.0 || frf_coefs[2] != 0.0;
    if !has_frf && !has_poly {
        return Err(SpecUtilsError::EnergyCalibration(
            "Failed to parse CALp file: Didnt read any coefficients".to_owned(),
        ));
    }

    let mut cal = EnergyCalibration::new();
    if has_frf {
        cal.set_full_range_fraction(num_channels, &frf_coefs, &deviation_pairs)?;
    } else {
        cal.set_polynomial(num_channels, &poly_coefs, &deviation_pairs)?;
    }

    Ok((cal, name))
}

/// Formats `f32` matching C `printf("%1.5e")` / `printf("%1.8e")` (2-digit exponent with sign).
fn format_c_sci(val: f64, prec: usize) -> String {
    let s = format!("{val:.prec$e}");
    let Some(epos) = s.find('e') else {
        return s;
    };
    let mant = &s[..epos];
    let exp_str = &s[epos + 1..];
    let (sign, digits) = if let Some(rest) = exp_str.strip_prefix('-') {
        ('-', rest)
    } else if let Some(rest) = exp_str.strip_prefix('+') {
        ('+', rest)
    } else {
        ('+', exp_str)
    };
    if digits.len() < 2 {
        format!("{mant}e{sign}0{digits}")
    } else {
        format!("{mant}e{sign}{digits}")
    }
}

/// Writes an [`EnergyCalibration`] in PeakEasy/InterSpec CALp format.
// Ported from: src/EnergyCalibration.cpp:write_CALp_file
pub fn write_calp_file<W: Write>(
    output: &mut W,
    cal: &EnergyCalibration,
    detector_name: &str,
) -> Result<bool> {
    if !cal.valid() {
        return Ok(false);
    }
    if detector_name.contains('\n') || detector_name.contains('\r') {
        return Err(SpecUtilsError::EnergyCalibration(
            "Detector name cant contain newline.".to_owned(),
        ));
    }

    let mut poly_coefs = match cal.cal_type() {
        EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
            cal.coefficients().to_vec()
        }
        EnergyCalType::FullRangeFraction => {
            fullrangefraction_coef_to_polynomial(cal.coefficients(), cal.num_channels())
        }
        EnergyCalType::LowerChannelEdge | EnergyCalType::InvalidEquationType => Vec::new(),
    };

    if poly_coefs.len() >= 6 {
        poly_coefs.truncate(6);
        if poly_coefs.last() == Some(&0.0) {
            poly_coefs.truncate(5);
        }
    } else {
        poly_coefs.resize(5, 0.0);
    }

    const POLY_LABELS: [&str; 6] = [
        "Offset (keV)           :  ",
        "Gain (keV / Chan)      :  ",
        "2nd Order Coef         :  ",
        "3rd Order Coef         :  ",
        "4th Order Coef         :  ",
        "5th Order Coef         :  ",
    ];

    write!(output, "#PeakEasy CALp File Ver:  4.00\r\n")?;
    for (i, &c) in poly_coefs.iter().enumerate() {
        write!(
            output,
            "{}{}\r\n",
            POLY_LABELS[i],
            format_c_sci(f64::from(c), 5)
        )?;
    }

    match cal.cal_type() {
        EnergyCalType::Polynomial
        | EnergyCalType::FullRangeFraction
        | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
            if !cal.deviation_pairs().is_empty() {
                write!(
                    output,
                    "Deviation Pairs        :  {}\r\n",
                    cal.deviation_pairs().len()
                )?;
                for &(e, d) in cal.deviation_pairs() {
                    write!(
                        output,
                        "{} {}\r\n",
                        format_c_sci(f64::from(e), 5),
                        format_c_sci(f64::from(d), 5)
                    )?;
                }
            }
        }
        EnergyCalType::LowerChannelEdge => {
            if let Some(energies) = cal.channel_energies()
                && !energies.is_empty()
            {
                let nchan = energies.len() - 1;
                write!(output, "Exact Energies         :  {nchan}\r\n")?;
                for &e in &energies[..nchan] {
                    write!(output, "{}\r\n", format_c_sci(f64::from(e), 8))?;
                }
            }
        }
        EnergyCalType::InvalidEquationType => {}
    }

    if !detector_name.is_empty() {
        write!(output, "Detector Name          :  {detector_name}\r\n")?;
    }

    if cal.cal_type() == EnergyCalType::FullRangeFraction {
        const FRF_LABELS: [&str; 5] = [
            "FRF Offset             :  ",
            "FRF Gain               :  ",
            "FRF 2nd Order          :  ",
            "FRF 3rd Order          :  ",
            "FRF 4th Order          :  ",
        ];
        for (i, &c) in cal.coefficients().iter().enumerate().take(5) {
            write!(
                output,
                "{}{}\r\n",
                FRF_LABELS[i],
                format_c_sci(f64::from(c), 5)
            )?;
        }
    }

    write!(output, "#END\r\n\r\n")?;
    Ok(true)
}

/// Fits polynomial energy calibration coefficients from `(channel, energy)` pairs using unweighted
/// normal equations and Gaussian elimination with partial pivoting.
// Ported from: src/EnergyCalibration.cpp:fit_poly_energy_cal_from_points
pub fn fit_poly_energy_cal_from_points(
    channel_energy_pairs: &[(f32, f32)],
    max_orders: usize,
) -> Result<Vec<f32>> {
    if channel_energy_pairs.is_empty() {
        return Err(SpecUtilsError::EnergyCalibration(
            "fit_poly_energy_cal_from_points: No data points provided".to_owned(),
        ));
    }
    if max_orders == 0 {
        return Err(SpecUtilsError::EnergyCalibration(
            "fit_poly_energy_cal_from_points: max_orders must be at least 1".to_owned(),
        ));
    }
    if max_orders > channel_energy_pairs.len() {
        return Err(SpecUtilsError::EnergyCalibration(
            "fit_poly_energy_cal_from_points: max_orders cannot exceed number of data points"
                .to_owned(),
        ));
    }

    for (i, &(ch, en)) in channel_energy_pairs.iter().enumerate() {
        if !ch.is_finite() {
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "fit_poly_energy_cal_from_points: Channel value is NaN or Inf at index {i}"
            )));
        }
        if !en.is_finite() {
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "fit_poly_energy_cal_from_points: Energy value is NaN or Inf at index {i}"
            )));
        }
    }

    if max_orders == 1 {
        let mut sum_ch_e = 0.0_f64;
        let mut sum_ch2 = 0.0_f64;
        for &(ch, en) in channel_energy_pairs {
            let ch = f64::from(ch);
            let en = f64::from(en);
            sum_ch_e += ch * en;
            sum_ch2 += ch * ch;
        }
        if sum_ch2 < 1e-10 {
            return Err(SpecUtilsError::EnergyCalibration(
                "fit_poly_energy_cal_from_points: All channel values are zero or near-zero"
                    .to_owned(),
            ));
        }
        let gain = (sum_ch_e / sum_ch2) as f32;
        if !gain.is_finite() {
            return Err(SpecUtilsError::EnergyCalibration(
                "fit_poly_energy_cal_from_points: Computed gain is NaN or Inf".to_owned(),
            ));
        }
        return Ok(vec![0.0_f32, gain]);
    }

    let mut matrix = vec![vec![0.0_f64; max_orders]; max_orders];
    let mut rhs = vec![0.0_f64; max_orders];

    for &(ch, en) in channel_energy_pairs {
        let ch = f64::from(ch);
        let en = f64::from(en);
        for row in 0..max_orders {
            let ch_pow_row = ch.powi(row as i32);
            rhs[row] += ch_pow_row * en;
            for (col, cell) in matrix[row].iter_mut().enumerate().take(max_orders) {
                let ch_pow_col = ch.powi(col as i32);
                *cell += ch_pow_row * ch_pow_col;
            }
        }
    }

    for k in 0..max_orders {
        let mut pivot_row = k;
        let mut max_val = matrix[k][k].abs();
        for (i, row) in matrix.iter().enumerate().skip(k + 1) {
            if row[k].abs() > max_val {
                max_val = row[k].abs();
                pivot_row = i;
            }
        }
        if max_val < 1e-10 {
            return Err(SpecUtilsError::EnergyCalibration(
                "fit_poly_energy_cal_from_points: Singular matrix (determinant near zero)"
                    .to_owned(),
            ));
        }
        if pivot_row != k {
            matrix.swap(k, pivot_row);
            rhs.swap(k, pivot_row);
        }

        let pivot_vals = matrix[k].clone();
        let rhs_k = rhs[k];
        for i in (k + 1)..max_orders {
            let factor = matrix[i][k] / pivot_vals[k];
            for j in k..max_orders {
                matrix[i][j] -= factor * pivot_vals[j];
            }
            rhs[i] -= factor * rhs_k;
        }
    }

    let mut coeffs = vec![0.0_f32; max_orders];
    for i in (0..max_orders).rev() {
        let mut sum = rhs[i];
        for j in (i + 1)..max_orders {
            sum -= matrix[i][j] * f64::from(coeffs[j]);
        }
        coeffs[i] = (sum / matrix[i][i]) as f32;
    }

    for (i, &c) in coeffs.iter().enumerate() {
        if !c.is_finite() {
            return Err(SpecUtilsError::EnergyCalibration(format!(
                "fit_poly_energy_cal_from_points: Computed coefficient is NaN or Inf at index {i}"
            )));
        }
    }

    Ok(coeffs)
}
