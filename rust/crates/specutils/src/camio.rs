// Ported from: SpecUtils/CAMIO.h, src/CAMIO.cpp

//! Canberra CAMIO binary file reader and writer (used by Genie 2000 `.CNF` and `.NLB` files).

use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::date_time::{TimePoint, is_special};
use crate::parse_utils::float_to_u32;
use crate::string_algo::cp1252_to_utf8;
use crate::{Result, SpecUtilsError};

/// Offset in seconds between the DEC/VMS modified Julian epoch (`1858-11-17T00:00:00Z`)
/// and the Unix epoch (`1970-01-01T00:00:00Z`).
const CAM_EPOCH_OFFSET_SECS: i64 = 3_506_716_800;

/// Number of 100-nanosecond ticks per second in DEC/VMS timestamps and CAM durations.
const CAM_TICKS_PER_SEC: i64 = 10_000_000;

/// Number of seconds in a Julian year (365.25 days).
const SECONDS_PER_JULIAN_YEAR: f64 = 31_557_600.0;

// --- Public binary format conversion helpers ---

/// Converts an IEEE-754 `f32` to a 4-byte VAX/PDP-11 `F_floating` CAM float.
// Ported from: src/CAMIO.cpp:convert_to_CAM_float
pub fn ieee_to_vax_f32(input: f32) -> [u8; 4] {
    let temp = (input * 4.0_f32).to_le_bytes();
    [temp[2], temp[3], temp[0], temp[1]]
}

/// Converts a 4-byte VAX/PDP-11 `F_floating` CAM float to an IEEE-754 `f32`.
// Ported from: src/CAMIO.cpp:convert_from_CAM_float
pub fn vax_to_ieee_f32(bytes: [u8; 4]) -> f32 {
    let ieee = [bytes[2], bytes[3], bytes[0], bytes[1]];
    f32::from_le_bytes(ieee) / 4.0_f32
}

/// Converts an IEEE-754 `f64` to an 8-byte VAX/PDP-11 `G_floating` CAM double.
// Ported from: src/CAMIO.cpp:convert_to_CAM_double
pub fn ieee_to_vax_f64(input: f64) -> [u8; 8] {
    let temp = (input * 4.0_f64).to_le_bytes();
    [
        temp[6], temp[7], temp[4], temp[5], temp[2], temp[3], temp[0], temp[1],
    ]
}

/// Converts an 8-byte VAX/PDP-11 `G_floating` CAM double to an IEEE-754 `f64`.
// Ported from: src/CAMIO.cpp:convert_from_CAM_double
pub fn vax_to_ieee_f64(bytes: [u8; 8]) -> f64 {
    let ieee = [
        bytes[6], bytes[7], bytes[4], bytes[5], bytes[2], bytes[3], bytes[0], bytes[1],
    ];
    f64::from_le_bytes(ieee) / 4.0_f64
}

/// Converts a [`TimePoint`] to an 8-byte DEC/VMS 64-bit timestamp
/// (100-nanosecond ticks since `1858-11-17T00:00:00Z`).
// Ported from: src/CAMIO.cpp:convert_to_CAM_datetime
pub fn time_point_to_cam_datetime(date_time: TimePoint) -> Result<[u8; 8]> {
    if is_special(date_time) {
        return Err(SpecUtilsError::SpecFile(
            "The input date time is not a valid date time".to_owned(),
        ));
    }

    let since_unix_ticks = i128::from(date_time.as_micros()) * 10;
    let cam_epoch_offset = i128::from(CAM_EPOCH_OFFSET_SECS) * i128::from(CAM_TICKS_PER_SEC);
    let cam_value = since_unix_ticks + cam_epoch_offset;
    if cam_value < 0 || cam_value > i128::from(u64::MAX) {
        return Err(SpecUtilsError::SpecFile(
            "The input date time is out of CAM datetime range".to_owned(),
        ));
    }

    Ok((cam_value as u64).to_le_bytes())
}

/// Converts an 8-byte DEC/VMS 64-bit timestamp to a [`TimePoint`].
/// A raw value of `0` yields [`TimePoint::ZERO`].
// Ported from: src/CAMIO.cpp:convert_from_CAM_datetime
pub fn cam_datetime_to_time_point(bytes: [u8; 8]) -> TimePoint {
    let time_raw = u64::from_le_bytes(bytes);
    if time_raw == 0 {
        return TimePoint::ZERO;
    }

    let total_ticks = time_raw as i64;
    let whole_secs = total_ticks.div_euclid(CAM_TICKS_PER_SEC);
    let sub_second_ticks = total_ticks.rem_euclid(CAM_TICKS_PER_SEC);
    let sub_second_micros = sub_second_ticks / 10;

    let unix_secs = i128::from(whole_secs) - i128::from(CAM_EPOCH_OFFSET_SECS);
    let total_micros = unix_secs * 1_000_000 + i128::from(sub_second_micros);
    TimePoint::from_micros(total_micros as i64)
}

fn f64_to_i32_clamped(val: f64) -> i32 {
    if val.is_nan() || val.is_infinite() {
        return 0;
    }
    let rounded = val.round();
    if rounded <= f64::from(i32::MIN) {
        return i32::MIN;
    }
    if rounded >= f64::from(i32::MAX) {
        return i32::MAX;
    }
    rounded as i32
}

/// Converts a duration in seconds (`f32`) to an 8-byte CAM duration.
// Ported from: src/CAMIO.cpp:convert_to_CAM_duration
pub fn seconds_to_cam_duration(duration: f32) -> [u8; 8] {
    let mut bytes = [0u8; 8];
    if (f64::from(duration) * 10_000_000.0) > (i64::MAX as f64) {
        let t_duration = f64::from(duration / 31_557_600.0_f32);
        if (f64::from(duration) / SECONDS_PER_JULIAN_YEAR) > f64::from(i32::MAX) {
            let y_duration = f64_to_i32_clamped(t_duration / 1e6);
            bytes[0..4].copy_from_slice(&y_duration.to_le_bytes());
            bytes[7] = 0x80;
            bytes[4] = 0x01;
            bytes
        } else {
            let y_duration = t_duration as i32;
            bytes[0..4].copy_from_slice(&y_duration.to_le_bytes());
            bytes[7] = 0x80;
            bytes
        }
    } else {
        let t_duration = (f64::from(duration) * -10_000_000.0) as i64;
        t_duration.to_le_bytes()
    }
}

/// Converts an 8-byte CAM duration to seconds (`f32`).
// Ported from: src/CAMIO.cpp:convert_from_CAM_duration
pub fn cam_duration_to_seconds(bytes: [u8; 8]) -> f32 {
    let span = if bytes[7] != 0x80 {
        let value = i64::from_le_bytes(bytes);
        ((value as f64) / 10_000_000.0).abs()
    } else {
        let value = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let years = if bytes[4] == 0x01 {
            f64::from(value) * 1e6
        } else {
            f64::from(value)
        };
        years * SECONDS_PER_JULIAN_YEAR
    };
    span as f32
}

/// Returns how many seconds one of the given CAM half-life units (`y`, `d`, `h`, `m`, `s`) is.
///
/// Case-insensitive and ignores space padding (e.g. `"Y "`, `"S "`).
// Ported from: src/CAMIO.cpp:half_life_unit_to_seconds
pub fn half_life_unit_to_seconds(unit_str: &str) -> Result<f64> {
    let upper = unit_str.to_ascii_uppercase();
    let unit = match upper.find(' ') {
        Some(pos) => &upper[..pos],
        None => &upper,
    };

    match unit {
        "Y" => Ok(SECONDS_PER_JULIAN_YEAR),
        "D" => Ok(86_400.0),
        "H" => Ok(3_600.0),
        "M" => Ok(60.0),
        "S" => Ok(1.0),
        _ => Err(SpecUtilsError::SpecFile(format!(
            "Half Life Unit {unit} not recognized"
        ))),
    }
}

// --- Public data structures ---

/// A single efficiency calibration point in a CAM `GEOM` block.
// Ported from: SpecUtils/CAMIO.h:EfficiencyPoint
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EfficiencyPoint {
    pub index: i32,
    pub energy: f32,
    pub efficiency: f32,
    pub efficiency_uncertainty: f32,
}

/// A peak-search/fit result stored in a CAM file's `PEAK` block.
// Ported from: SpecUtils/CAMIO.h:Peak
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Peak {
    /// Peak energy, in keV.
    pub energy: f32,
    /// Channel number of the peak.
    pub centroid: f32,
    /// Uncertainty in `centroid`, in channels.
    pub centroid_uncertainty: f32,
    /// FWHM in keV (not channels).
    pub full_width_at_half_maximum: f32,
    /// Genie's low-tail parameter `T` (in keV); see [`Peak::NO_LOW_TAIL`].
    pub low_tail: f32,
    /// Net peak area, in counts.
    pub area: f32,
    /// Absolute uncertainty on `area`, in counts.
    pub area_uncertainty: f32,
    /// Counts in the continuum under the peak's ROI.
    pub continuum: f32,
    /// Currie critical level, in counts; `0.0` leaves it for Genie to determine.
    pub critical_level: f32,
    /// Counts per second (`area / live_time`).
    pub count_rate: f32,
    /// Relative uncertainty on count rate as a percent (`100 * area_uncertainty / area`).
    pub count_rate_uncertainty: f32,
    pub left_channel: i32,
    pub right_channel: i32,
    /// Absolute full-energy-peak efficiency at `energy`.
    pub efficiency: f32,
    /// Absolute uncertainty on `efficiency`.
    pub efficiency_uncertainty: f32,
    /// Peak significance.
    pub significance: f32,
    /// 1-sigma background uncertainty associated with the critical level.
    pub background_sigma: f32,
}

impl Peak {
    /// The `low_tail` value Genie uses to mean "no low-energy tail".
    pub const NO_LOW_TAIL: f32 = 1000.0;

    /// Constructs a [`Peak`] from its core fitted fields (leaving efficiency, significance, and
    /// background sigma at `0.0`).
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        energy: f32,
        centroid: f32,
        centroid_uncertainty: f32,
        fwhm: f32,
        low_tail: f32,
        area: f32,
        area_uncertainty: f32,
        continuum: f32,
        critical_level: f32,
        count_rate: f32,
        count_rate_uncertainty: f32,
        left_channel: i32,
        right_channel: i32,
    ) -> Self {
        Self {
            energy,
            centroid,
            centroid_uncertainty,
            full_width_at_half_maximum: fwhm,
            low_tail,
            area,
            area_uncertainty,
            continuum,
            critical_level,
            count_rate,
            count_rate_uncertainty,
            left_channel,
            right_channel,
            efficiency: 0.0,
            efficiency_uncertainty: 0.0,
            significance: 0.0,
            background_sigma: 0.0,
        }
    }
}

/// Decomposes an isotope name matching `^([A-Za-z]+)-?(\d+)([A-Za-z]*)$`.
// Ported from: src/CAMIO.cpp:DecomposeIsotopeName
fn decompose_isotope_name(name: &str) -> Result<(String, i32, String)> {
    let bytes = name.as_bytes();
    let mut i = 0;

    let sym_start = i;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        i += 1;
    }
    if i == sym_start {
        return Err(SpecUtilsError::SpecFile(format!(
            "Could not determine nuclude atomic number or element symbol for: {name}"
        )));
    }
    let elem = name[sym_start..i].to_owned();

    if i < bytes.len() && bytes[i] == b'-' {
        i += 1;
    }

    let num_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == num_start {
        return Err(SpecUtilsError::SpecFile(format!(
            "Could not determine nuclude atomic number or element symbol for: {name}"
        )));
    }
    let num_str = &name[num_start..i];

    let meta_start = i;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        i += 1;
    }
    if i != bytes.len() {
        return Err(SpecUtilsError::SpecFile(format!(
            "Could not determine nuclude atomic number or element symbol for: {name}"
        )));
    }
    let meta = name[meta_start..i].to_owned();

    let atomic_number = num_str.parse::<i32>().map_err(|_| {
        SpecUtilsError::SpecFile(format!(
            "Could not determine nuclude atomic number or element symbol for: {name}"
        ))
    })?;

    Ok((elem, atomic_number, meta))
}

/// Nuclide library or analysis entry stored in a CAM `NUCL` block.
// Ported from: SpecUtils/CAMIO.h:Nuclide
#[derive(Debug, Clone, PartialEq)]
pub struct Nuclide {
    pub name: String,
    /// Half-life in `half_life_unit` (not seconds).
    pub half_life: f32,
    /// Uncertainty on `half_life`, in `half_life_unit`.
    pub half_life_uncertainty: f32,
    /// Unit string (`"y"`, `"d"`, `"h"`, `"m"`, `"s"`), case-insensitive and possibly space-padded.
    pub half_life_unit: String,
    pub index: i32,
    pub atomic_number: i32,
    pub element_symbol: String,
    pub metastable: String,
    /// Mean activity in uCi (Genie default unit).
    pub activity: f64,
    /// Activity uncertainty in uCi.
    pub activity_unc: f64,
    /// Minimum detectable activity in uCi.
    pub mda: f64,
}

impl Default for Nuclide {
    fn default() -> Self {
        Self {
            name: String::new(),
            half_life: 0.0,
            half_life_uncertainty: 0.0,
            half_life_unit: String::new(),
            index: -1,
            atomic_number: 0,
            element_symbol: String::new(),
            metastable: String::new(),
            activity: 0.0,
            activity_unc: 0.0,
            mda: 0.0,
        }
    }
}

impl Nuclide {
    /// Constructs a [`Nuclide`] by decomposing its isotope name into element symbol, mass number,
    /// and metastable suffix.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: &str,
        half_life: f32,
        half_life_unc: f32,
        half_life_unit: &str,
        nuc_no: i32,
        activity: f64,
        activity_unc: f64,
        mda: f64,
    ) -> Result<Self> {
        let (element_symbol, atomic_number, metastable) = decompose_isotope_name(name)?;
        Ok(Self {
            name: name.to_owned(),
            half_life,
            half_life_uncertainty: half_life_unc,
            half_life_unit: half_life_unit.to_owned(),
            index: nuc_no,
            atomic_number,
            element_symbol,
            metastable,
            activity,
            activity_unc,
            mda,
        })
    }
}

/// Nuclide gamma/x-ray emission line stored in a CAM `NLINES` block.
// Ported from: SpecUtils/CAMIO.h:Line
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub energy: f32,
    pub energy_uncertainty: f32,
    /// Emission probability as a percent (0-100).
    pub abundance: f32,
    pub abundance_uncertainty: f32,
    pub is_key_line: bool,
    pub nuclide_index: i32,
    pub no_weight_mean: bool,
    pub line_activity: f64,
    pub line_activity_uncertainty: f64,
    pub line_efficiency: f32,
    pub line_efficiency_uncertainty: f32,
    pub line_mda: f64,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            energy: 0.0,
            energy_uncertainty: 0.0,
            abundance: 0.0,
            abundance_uncertainty: 0.0,
            is_key_line: false,
            nuclide_index: -1,
            no_weight_mean: false,
            line_activity: 0.0,
            line_activity_uncertainty: 0.0,
            line_efficiency: 0.0,
            line_efficiency_uncertainty: 0.0,
            line_mda: 0.0,
        }
    }
}

impl Line {
    /// Constructs a [`Line`] with all fields specified.
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        energy: f32,
        energy_unc: f32,
        abundance: f32,
        abundance_unc: f32,
        nuc_no: i32,
        is_key_line: bool,
        no_weight_mean: bool,
        line_activity: f64,
        line_activity_uncertainty: f64,
        line_efficiency: f32,
        line_efficiency_uncertainty: f32,
        line_mda: f64,
    ) -> Self {
        Self {
            energy,
            energy_uncertainty: energy_unc,
            abundance,
            abundance_uncertainty: abundance_unc,
            is_key_line,
            nuclide_index: nuc_no,
            no_weight_mean,
            line_activity,
            line_activity_uncertainty,
            line_efficiency,
            line_efficiency_uncertainty,
            line_mda,
        }
    }
}

/// Detector metadata extracted from an `ACQP` block.
// Ported from: SpecUtils/CAMIO.h:DetInfo
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DetInfo {
    /// `DETTYPE`
    pub det_type: String,
    /// `DETNAME`
    pub name: String,
    /// `MCAID`
    pub serial_no: String,
    /// `MCATYPE`
    pub mca_type: String,
}

impl DetInfo {
    pub fn new(
        det_type: impl Into<String>,
        name: impl Into<String>,
        serial_no: impl Into<String>,
        mca_type: impl Into<String>,
    ) -> Self {
        Self {
            det_type: det_type.into(),
            name: name.into(),
            serial_no: serial_no.into(),
            mca_type: mca_type.into(),
        }
    }
}

/// K-edge densitometry (HKED) information stored in CNF files.
// Ported from: SpecUtils/CAMIO.h:KEdgeInfo
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct KEdgeInfo {
    /// Sample temperature in degrees Celsius (`CAM_F_STEMP`).
    pub temperature: f32,
    /// Path length/diameter of sample container in cm (`CAM_F_KCPATHLEN`).
    pub path_length: f32,
    /// Default declared U-235 enrichment in percent (`CAM_F_PRKEDDCL235`).
    pub u235_enrichment: f32,
    /// Default declared Pu atomic weight in grams/mole (`CAM_F_PRKEDDPUAWT`).
    pub pu_atomic_weight: f32,
    /// Whether any valid K-edge info was found in the file.
    pub has_info: bool,
}

/// Additional string fields read from the `SAMP` block.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SampleStrings {
    pub sample_id: String,
    pub sample_type: String,
    pub sample_units: String,
    pub sample_geometry: String,
    pub user_name: String,
    pub sample_desc: String,
}

/// GPS coordinates and metadata read from the `SAMP` block.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GpsData {
    pub latitude: f64,
    pub longitude: f64,
    pub speed: f64,
    pub position_time: TimePoint,
}

/// A spectrum file Genie embedded in a CNF (`CamBlock::EmbeddedFile`).
// Ported from: SpecUtils/CAMIO.h:EmbeddedFile
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EmbeddedFile {
    /// Path of the file on the computer Genie ran on (e.g. `C:\GENIE2K\CAMFILES\bkg.CNF`).
    pub original_path: String,
    /// Filename of the ZIP member.
    pub member_name: String,
    /// ZIP compression method: `0` is stored (uncompressed), `8` is raw DEFLATE.
    pub compression_method: u16,
    /// CRC-32 of the uncompressed file.
    pub crc: u32,
    /// Expected uncompressed size in bytes.
    pub uncompressed_size: u32,
    /// Raw (still-compressed if method 8) bytes of the ZIP member.
    pub compressed_data: Vec<u8>,
}

/// Known CAM file section / block identifiers.
// Ported from: SpecUtils/CAMIO.h:CAMIO::CAMBlock
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum CamBlock {
    Acqp = 0x0001_2000,
    Samp = 0x0001_2001,
    Geom = 0x0001_2002,
    Proc = 0x0001_2003,
    Disp = 0x0001_2004,
    Spec = 0x0001_2005,
    Peak = 0x0001_2006,
    Nucl = 0x0001_2007,
    Nlines = 0x0001_2008,
    EnergyCalMethod = 0x0001_200D,
    AnalysisSequence = 0x0001_2010,
    EnergyCalMethod2 = 0x0001_2013,
    KEdgeConfig = 0x0001_2024,
    EmbeddedFile = 0x0000_4006,
}

/// Alias preserving C++ `CAMBlock` name.
#[allow(clippy::upper_case_acronyms)]
pub type CAMBlock = CamBlock;

impl CamBlock {
    pub const ACQP: Self = Self::Acqp;
    pub const SAMP: Self = Self::Samp;
    pub const GEOM: Self = Self::Geom;
    pub const PROC: Self = Self::Proc;
    pub const DISP: Self = Self::Disp;
    pub const SPEC: Self = Self::Spec;
    pub const PEAK: Self = Self::Peak;
    pub const NUCL: Self = Self::Nucl;
    pub const NLINES: Self = Self::Nlines;
    pub const ENERGY_CAL_METHOD: Self = Self::EnergyCalMethod;
    pub const ANALYSIS_SEQUENCE: Self = Self::AnalysisSequence;
    pub const ENERGY_CAL_METHOD2: Self = Self::EnergyCalMethod2;
    pub const K_EDGE_CONFIG: Self = Self::KEdgeConfig;
    pub const EMBEDDED_FILE: Self = Self::EmbeddedFile;

    /// Returns the 32-bit block identifier value.
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Efficiency model tags stored in a CAM `GEOM` block.
// Ported from: SpecUtils/CAMIO.h:CAMIO::EfficiencyModel
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EfficiencyModel {
    Spline,
    Empirical,
    Average,
    Dual,
    Linear,
    Interpol,
    Unknown,
    #[default]
    NotReadin,
}

/// One nuclide/x-ray emission line to write into a CNF nuclide library via [`CnfGenieExtras`].
// Ported from: SpecUtils/CAMIO.h:CnfGenieExtras::LibraryLine
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryLine {
    pub nuclide_name: String,
    pub half_life_seconds: f32,
    /// Negative (default `-1.0`) leaves the half-life uncertainty for `Camio` to estimate.
    pub half_life_uncert_seconds: f32,
    pub energy: f32,
    /// Negative (default `-1.0`) leaves the energy uncertainty for `Camio` to estimate.
    pub energy_uncert: f32,
    /// Emission probability as a percent (0-100).
    pub yield_pct: f32,
    /// Negative (default `-1.0`) leaves the yield uncertainty for `Camio` to estimate.
    pub yield_uncert: f32,
    /// Excludes this line from Genie's weighted-mean activity determination (e.g. x-ray lines).
    pub no_weight_mean: bool,
    /// Marks this as the nuclide's key line.
    pub is_key_line: bool,
}

impl Default for LibraryLine {
    fn default() -> Self {
        Self {
            nuclide_name: String::new(),
            half_life_seconds: 0.0,
            half_life_uncert_seconds: -1.0,
            energy: 0.0,
            energy_uncert: -1.0,
            yield_pct: 0.0,
            yield_uncert: -1.0,
            no_weight_mean: false,
            is_key_line: false,
        }
    }
}

/// Additional Genie-specific metadata (nuclide library, FWHM shape calibration, efficiency curve,
/// peaks) that `SpecFile::write_cnf_with_extras` can write into a CNF file.
// Ported from: SpecUtils/CAMIO.h:CnfGenieExtras
#[derive(Debug, Clone, PartialEq)]
pub struct CnfGenieExtras {
    pub library_lines: Vec<LibraryLine>,
    /// `(fwhm_offset, fwhm_slope)` for `FWHM = fwhm_offset + fwhm_slope * sqrt(energy)`.
    pub shape_cal: Option<(f32, f32)>,
    /// `(low_tail_offset, low_tail_slope)` for `T(E) = B2 + B3 * E`.
    pub low_tail_cal: Option<(f32, f32)>,
    pub eff_model: EfficiencyModel,
    pub eff_points: Vec<EfficiencyPoint>,
    pub eff_fit_coeffs: Vec<f32>,
    pub eff_fit_reference_energy: f32,
    pub eff_fit_chi_square: f32,
    pub eff_detector_name: String,
    pub peaks: Vec<Peak>,
    pub omit_spectrum: bool,
    pub omit_energy_calibration: bool,
}

impl Default for CnfGenieExtras {
    fn default() -> Self {
        Self {
            library_lines: Vec::new(),
            shape_cal: None,
            low_tail_cal: None,
            eff_model: EfficiencyModel::NotReadin,
            eff_points: Vec::new(),
            eff_fit_coeffs: Vec::new(),
            eff_fit_reference_energy: 0.0,
            eff_fit_chi_square: 1.0,
            eff_detector_name: String::new(),
            peaks: Vec::new(),
            omit_spectrum: false,
            omit_energy_calibration: false,
        }
    }
}

// --- Internal layout constants ---

const HEADER_SIZE: usize = 0x800;
const BLOCK_HEADER_SIZE: usize = 0x30;
const SEC_HEADER_LENGTH: u16 = 0x30;
const ACQP_REC_TAB_LOC: usize = 0x01FB;
const NUCLIDE_LINE_SIZE: usize = 0x03;
const MAX_ENERGY_CAL_COEFS: usize = 4;

const RECORD_SIZE_ACQP: u16 = 0x0440;
const RECORD_SIZE_NUCL: u16 = 0x023B;
const RECORD_SIZE_NLINES: u16 = 0x0085;
const RECORD_SIZE_PEAK: u16 = 0x00F8;

const BLOCK_SIZE_ACQP: usize = 0x800;
const BLOCK_SIZE_PROC: usize = 0x800;
const BLOCK_SIZE_NUCL: usize = 0x4800;
const BLOCK_SIZE_NLINES: usize = 0x4200;
const BLOCK_SIZE_SAMP: usize = 0x0A00;

const PEAK_LOC_ENERGY: usize = 0x00;
const PEAK_LOC_LEFT_CHANNEL: usize = 0x06;
const PEAK_LOC_WIDTH: usize = 0x0A;
const PEAK_LOC_CONTINUUM: usize = 0x0C;
const PEAK_LOC_FWHM: usize = 0x10;
const PEAK_LOC_COUNT_RATE: usize = 0x18;
const PEAK_LOC_COUNT_RATE_UNC: usize = 0x1C;
const PEAK_LOC_AREA: usize = 0x34;
const PEAK_LOC_CENTROID: usize = 0x40;
const PEAK_LOC_CENTROID_UNC: usize = 0x44;
const PEAK_LOC_LOW_TAIL: usize = 0x50;
const PEAK_LOC_AREA_UNC: usize = 0x84;
const PEAK_LOC_CRITICAL_LEVEL: usize = 0xD1;

const PEAK_LOC2_CENTROID_AGAIN: usize = 0x14;
const PEAK_LOC2_EFFICIENCY: usize = 0x20;
const PEAK_LOC2_MULTIPLET_INDEX: usize = 0x28;
const PEAK_LOC2_MULTIPLET_FLAG: usize = 0x29;
const PEAK_LOC2_MULTIPLET_FLAG2: usize = 0x2A;
const PEAK_LOC2_EFFICIENCY_UNC: usize = 0x38;
const PEAK_LOC2_UNKNOWN_LONGWORD: usize = 0x3C;
const PEAK_LOC2_SIGNIFICANCE: usize = 0x60;
const PEAK_LOC2_BACKGROUND_SIGMA: usize = 0x68;
const PEAK_LOC2_AREA_AGAIN: usize = 0x8C;
const PEAK_LOC2_AREA_UNC_AGAIN: usize = 0x90;
const PEAK_LOC2_FIT_ENGINE_NAME: usize = 0x98;
const PEAK_LOC2_EFFICIENCY_AGAIN: usize = 0xB9;
const PEAK_LOC2_EFFICIENCY_UNC_AGAIN: usize = 0xBD;

const EFF_LOC_ENERGY: usize = 0x01;
const EFF_LOC_EFFICIENCY: usize = 0x05;
const EFF_LOC_EFFICIENCY_UNC: usize = 0x09;

const NUCL_LOC_NAME: usize = 0x03;
const NUCL_LOC_HALF_LIFE: usize = 0x1B;
const NUCL_LOC_MDA: usize = 0x27;
const NUCL_LOC_MEAN_ACTIVITY: usize = 0x57;
const NUCL_LOC_HALF_LIFE_UNIT: usize = 0x61;
const NUCL_LOC_MEAN_ACTIVITY_UNC: usize = 0x69;
const NUCL_LOC_HALF_LIFE_UNC: usize = 0x89;

const LINE_LOC_ENERGY: usize = 0x01;
const LINE_LOC_ABUNDANCE: usize = 0x05;
const LINE_LOC_ACTIVITY: usize = 0x0B;
const LINE_LOC_ACTIVITY_UNC: usize = 0x13;
const LINE_LOC_NUCLIDE_INDEX: usize = 0x1B;
const LINE_LOC_IS_KEY_LINE: usize = 0x1D;
const LINE_LOC_NO_WEIGHT_MEAN: usize = 0x1F;
const LINE_LOC_ENERGY_UNC: usize = 0x21;
const LINE_LOC_MDA: usize = 0x25;
const LINE_LOC_EFFICIENCY: usize = 0x31;
const LINE_LOC_EFFICIENCY_UNC: usize = 0x35;
const LINE_LOC_ABUNDANCE_UNC: usize = 0x39;

const FILE_HEADER: [u8; 0x60] = {
    let mut h = [0u8; 0x60];
    h[0x01] = 0x04;
    h[0x07] = 0x08;
    h[0x0B] = 0xA4;
    h[0x10] = 0x30;
    h[0x12] = 0x29;
    h
};

const NUCL_COMMON: [u8; 0x401] = {
    let mut buf = [0u8; 0x401];
    let uci = *b"uCi     ";
    let cm3 = *b"cm3     ";
    let one_cam: [u8; 4] = [0x80, 0x40, 0x00, 0x00];
    let quotes: [u8; 8] = [0x22, 0x22, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20];

    let mut k = 0;
    while k < 8 {
        let mut j = 0;
        while j < 8 {
            buf[0x10C + k * 8 + j] = uci[j];
            buf[0x14C + k * 8 + j] = cm3[j];
            j += 1;
        }
        let mut f = 0;
        while f < 4 {
            buf[0x18C + k * 4 + f] = one_cam[f];
            f += 1;
        }
        k += 1;
    }

    let mut j = 0;
    while j < 8 {
        buf[0x1B4 + j] = uci[j];
        buf[0x1BC + j] = cm3[j];
        buf[0x202 + j] = quotes[j];
        buf[0x20A + j] = quotes[j];
        j += 1;
    }
    let mut f = 0;
    while f < 4 {
        buf[0x1C4 + f] = one_cam[f];
        f += 1;
    }
    buf
};

const NLINE_COMMON: [u8; 0x18] = [
    0x6B, 0x65, 0x56, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20,
    0x80, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

// --- Low-level slice read/write helpers ---

fn validate_bounds(data: &[u8], pos: usize, size: usize, context: &str) -> Result<()> {
    if pos > data.len() {
        return Err(SpecUtilsError::SpecFile(format!(
            "{context}: position {pos} exceeds data size {}",
            data.len()
        )));
    }
    if size > data.len() - pos {
        return Err(SpecUtilsError::SpecFile(format!(
            "{context}: attempting to read {size} bytes at position {pos} but only {} bytes available",
            data.len() - pos
        )));
    }
    Ok(())
}

fn read_u16(data: &[u8], offset: usize) -> Result<u16> {
    validate_bounds(data, offset, 2, "ReadUInt16")?;
    Ok(u16::from_le_bytes([data[offset], data[offset + 1]]))
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32> {
    validate_bounds(data, offset, 4, "ReadUInt32")?;
    Ok(u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ]))
}

fn read_cam_float(data: &[u8], pos: usize) -> Result<f32> {
    validate_bounds(data, pos, 4, "convert_from_CAM_float")?;
    Ok(vax_to_ieee_f32([
        data[pos],
        data[pos + 1],
        data[pos + 2],
        data[pos + 3],
    ]))
}

fn read_cam_double(data: &[u8], pos: usize) -> Result<f64> {
    validate_bounds(data, pos, 8, "convert_from_CAM_double")?;
    Ok(vax_to_ieee_f64([
        data[pos],
        data[pos + 1],
        data[pos + 2],
        data[pos + 3],
        data[pos + 4],
        data[pos + 5],
        data[pos + 6],
        data[pos + 7],
    ]))
}

fn read_cam_datetime(data: &[u8], pos: usize) -> Result<TimePoint> {
    validate_bounds(data, pos, 8, "convert_from_CAM_datetime")?;
    Ok(cam_datetime_to_time_point([
        data[pos],
        data[pos + 1],
        data[pos + 2],
        data[pos + 3],
        data[pos + 4],
        data[pos + 5],
        data[pos + 6],
        data[pos + 7],
    ]))
}

fn read_cam_duration(data: &[u8], pos: usize) -> Result<f32> {
    validate_bounds(data, pos, 8, "convert_from_CAM_duration")?;
    Ok(cam_duration_to_seconds([
        data[pos],
        data[pos + 1],
        data[pos + 2],
        data[pos + 3],
        data[pos + 4],
        data[pos + 5],
        data[pos + 6],
        data[pos + 7],
    ]))
}

fn write_slice(dest: &mut [u8], loc: usize, src: &[u8], context: &str) -> Result<()> {
    let end = loc.checked_add(src.len()).ok_or_else(|| {
        SpecUtilsError::SpecFile(format!("{context} invalid write location (overflow)"))
    })?;
    if end > dest.len() {
        return Err(SpecUtilsError::SpecFile(format!(
            "{context} invalid write location"
        )));
    }
    dest[loc..end].copy_from_slice(src);
    Ok(())
}

fn write_cam_float(dest: &mut [u8], loc: usize, val: f32) -> Result<()> {
    write_slice(
        dest,
        loc,
        &ieee_to_vax_f32(val),
        "enter_CAM_value(cam_float)",
    )
}

fn write_cam_double(dest: &mut [u8], loc: usize, val: f64) -> Result<()> {
    write_slice(
        dest,
        loc,
        &ieee_to_vax_f64(val),
        "enter_CAM_value(cam_double)",
    )
}

fn write_cam_duration(dest: &mut [u8], loc: usize, val: f32) -> Result<()> {
    write_slice(
        dest,
        loc,
        &seconds_to_cam_duration(val),
        "enter_CAM_value(cam_duration)",
    )
}

fn write_cam_datetime(dest: &mut [u8], loc: usize, val: TimePoint) -> Result<()> {
    let bytes = time_point_to_cam_datetime(val)?;
    write_slice(dest, loc, &bytes, "enter_CAM_value(ptime)")
}

fn write_cam_longword(dest: &mut [u8], loc: usize, val: u32) -> Result<()> {
    write_slice(
        dest,
        loc,
        &val.to_le_bytes(),
        "enter_CAM_value(cam_longword)",
    )
}

fn write_cam_word(dest: &mut [u8], loc: usize, val: u16) -> Result<()> {
    write_slice(dest, loc, &val.to_le_bytes(), "enter_CAM_value(cam_word)")
}

fn write_cam_byte(dest: &mut [u8], loc: usize, val: u8) -> Result<()> {
    write_slice(dest, loc, &[val], "enter_CAM_value(cam_byte)")
}

fn write_cam_bytes(dest: &mut [u8], loc: usize, val: &[u8]) -> Result<()> {
    write_slice(dest, loc, val, "enter_CAM_value(string)")
}

fn read_nul_terminated_cp1252(data: &[u8], offset: usize, max_len: usize) -> String {
    let Some(end) = offset.checked_add(max_len) else {
        return String::new();
    };
    let Some(slice) = data.get(offset..end) else {
        return String::new();
    };
    let len = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    cp1252_to_utf8(&slice[..len])
}

fn read_padded_string(data: &[u8], offset: usize, max_len: usize) -> String {
    let Some(end) = offset.checked_add(max_len) else {
        return String::new();
    };
    let Some(slice) = data.get(offset..end) else {
        return String::new();
    };
    let len = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    let mut trimmed = &slice[..len];
    while let Some(&last) = trimmed.last() {
        if last == b' ' || last == b'\t' {
            trimmed = &trimmed[..trimmed.len() - 1];
        } else {
            break;
        }
    }
    while let Some(&first) = trimmed.first() {
        if first == b' ' || first == b'\t' {
            trimmed = &trimmed[1..];
        } else {
            break;
        }
    }
    cp1252_to_utf8(trimmed)
}

fn clamp_peak_channel(channel: i32) -> u16 {
    channel.clamp(0, i32::from(u16::MAX)) as u16
}

fn peak_right_channel(left_channel: i32, width: u16) -> i32 {
    let right = i64::from(left_channel) + i64::from(width) - 1;
    right.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn slice_contains_ascii(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn compare_line_records(a: &[u8], b: &[u8]) -> Ordering {
    let ea = read_cam_float(a, LINE_LOC_ENERGY).unwrap_or(0.0);
    let eb = read_cam_float(b, LINE_LOC_ENERGY).unwrap_or(0.0);
    ea.partial_cmp(&eb).unwrap_or(Ordering::Equal)
}

/// Reader and writer for Canberra CAM / Genie 2000 binary files (`.CNF`, `.NLB`).
// Ported from: SpecUtils/CAMIO.h:CAMIO, src/CAMIO.cpp
#[derive(Debug, Clone)]
pub struct Camio {
    /// Block directory mapping `block_id -> list of byte offsets` in file order.
    block_addresses: BTreeMap<u32, Vec<u32>>,
    read_data: Vec<u8>,
    writebytes: Vec<u8>,
    lines: Vec<Vec<u8>>,
    nucs: Vec<Vec<u8>>,
    spec_data: Vec<u8>,
    write_nuclides: Vec<Nuclide>,
    file_lines: Vec<Line>,
    file_nuclides: Vec<Nuclide>,
    file_peaks: Vec<Peak>,
    file_spectrum: Vec<u32>,
    file_ene_cal: Vec<f32>,
    file_shape_cal: Vec<f32>,
    efficiency_model: EfficiencyModel,
    efficiency_points: Vec<EfficiencyPoint>,
    peaks: Vec<Peak>,

    write_efficiency_model: EfficiencyModel,
    write_efficiency_points: Vec<EfficiencyPoint>,
    write_efficiency_fit_coeffs: Vec<f32>,
    write_efficiency_fit_ref_energy: f32,
    write_efficiency_fit_chi_square: f32,
    write_efficiency_detector_name: String,

    write_peaks: Vec<Peak>,
    write_live_time: f32,
    analysis_time: TimePoint,

    acqp_common: Vec<u8>,
    samp_common: Vec<u8>,

    det_info: DetInfo,
    num_channels: u32,

    key_line_intf_limit: f32,
    samp_block: bool,
    spec_block: bool,
}

impl Default for Camio {
    fn default() -> Self {
        Self::new()
    }
}

impl Camio {
    /// Maximum fit coefficients `add_efficiency_fit` can write.
    pub const GEOM_MAX_FIT_COEFFS: usize = 6;

    /// Default reference energy (`E0`, keV) for Genie's Empirical efficiency display basis.
    pub const GEOM_DEFAULT_FIT_REF_ENERGY: f32 = 1260.0;

    /// Maximum blocks written to the file directory (kept at 28 for backwards compatibility with
    /// older SpecUtils readers, while `read_header` scans all 40 entries).
    pub const MAX_BLOCKS: usize = 28;

    const MAX_EFFICIENCY_POINTS: usize = 4080;

    const GEOM_REC_OFFSET: u16 = 32;
    const GEOM_ENT_OFFSET: u16 = 0x04B2;
    const GEOM_ENT_SIZE: u16 = 33;
    const GEOM_REC_SIZE: u16 = 0x0F02;
    const GEOM_MODEL_NAME_SIZE: usize = 32;

    const GEOM_FIT_REF_ENERGY_OFFSET: usize = 82;
    const GEOM_FIT_LN_E_COEFFS_OFFSET: usize = 218;
    const GEOM_FIT_ORDER_OFFSET: usize = 122;
    const GEOM_FIT_DISPLAY_COEFF_OFFSETS: [usize; 6] = [86, 90, 94, 58, 62, 118];

    const GEOM_CALIBRATED_FLAG_OFFSET: usize = 78;
    const GEOM_FIT_CHI_SQUARE_OFFSET: usize = 126;
    const GEOM_FIT_ORDER2_OFFSET: usize = 374;
    const GEOM_FIT_SCALE_OFFSET: usize = 375;
    const GEOM_FIT_CHI_SQUARE2_OFFSET: usize = 379;
    const GEOM_ENGINE_NAME_OFFSET: usize = 383;
    const GEOM_FIT_ORDER3_OFFSET: usize = 595;
    const GEOM_DETECTOR_NAME_OFFSET: usize = 10;
    const GEOM_CAL_FILE_NAME_OFFSET: usize = 423;
    const GEOM_BLANK_FIELD_OFFSET: usize = 815;
    const GEOM_BLANK_FIELD_SIZE: usize = 96;
    const GEOM_NAME_FIELD_SIZE: usize = 32;

    const GENIE_PEAK_BLOCK_SIZE: usize = 0x3000;
    const GENIE_PEAK_SEARCH_NAME_OFFSET: usize = 0x3C;
    const GENIE_PEAK_FIT_NAME_OFFSET: usize = 0x9D;
    const GENIE_PEAK_TIME_OFFSETS: [usize; 2] = [0x8D, 0xB9];

    const DISP_REC_SIZE: u16 = 0x0010;
    const DISP_REC_OFFSET: u16 = 0x019C;
    const GENIE_DISP_BLOCK_SIZE: usize = 0x0E00;

    /// Creates a new, empty [`Camio`] instance.
    pub fn new() -> Self {
        Self {
            block_addresses: BTreeMap::new(),
            read_data: Vec::new(),
            writebytes: Vec::new(),
            lines: Vec::new(),
            nucs: Vec::new(),
            spec_data: Vec::new(),
            write_nuclides: Vec::new(),
            file_lines: Vec::new(),
            file_nuclides: Vec::new(),
            file_peaks: Vec::new(),
            file_spectrum: Vec::new(),
            file_ene_cal: Vec::new(),
            file_shape_cal: Vec::new(),
            efficiency_model: EfficiencyModel::NotReadin,
            efficiency_points: Vec::new(),
            peaks: Vec::new(),

            write_efficiency_model: EfficiencyModel::Unknown,
            write_efficiency_points: Vec::new(),
            write_efficiency_fit_coeffs: Vec::new(),
            write_efficiency_fit_ref_energy: 0.0,
            write_efficiency_fit_chi_square: 1.0,
            write_efficiency_detector_name: String::new(),

            write_peaks: Vec::new(),
            write_live_time: 0.0,
            analysis_time: TimePoint::ZERO,

            acqp_common: vec![0u8; BLOCK_SIZE_ACQP - BLOCK_HEADER_SIZE],
            samp_common: vec![0u8; BLOCK_SIZE_SAMP - BLOCK_HEADER_SIZE],

            det_info: DetInfo::default(),
            num_channels: 0,

            key_line_intf_limit: 2.0,
            samp_block: false,
            spec_block: false,
        }
    }

    pub fn set_key_line_interference_limit(&mut self, limit: f32) {
        self.key_line_intf_limit = limit;
    }

    pub const fn get_key_line_interference_limit(&self) -> f32 {
        self.key_line_intf_limit
    }

    // --- Reading API ---

    /// Loads raw CNF/CAM bytes and parses the block directory header.
    // Ported from: src/CAMIO.cpp:CAMIO::ReadFile
    pub fn read_file(&mut self, file_data: &[u8]) -> Result<()> {
        self.file_lines.clear();
        self.file_nuclides.clear();
        self.file_peaks.clear();
        self.file_spectrum.clear();
        self.file_ene_cal.clear();
        self.file_shape_cal.clear();
        self.efficiency_model = EfficiencyModel::NotReadin;
        self.efficiency_points.clear();
        self.peaks.clear();
        self.det_info = DetInfo::default();

        self.read_data = file_data.to_vec();
        self.block_addresses = self.read_header()?;

        if self.block_addresses.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "The header format could not be read".to_owned(),
            ));
        }
        Ok(())
    }

    // Ported from: src/CAMIO.cpp:CAMIO::ReadHeader
    fn read_header(&self) -> Result<BTreeMap<u32, Vec<u32>>> {
        if self.read_data.is_empty() {
            return Ok(BTreeMap::new());
        }

        let mut block_info: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        let mut seen_locs: Vec<u32> = Vec::new();

        // Scan all 40 entries from 0x70 up to 0x800 (Genie files with >28 entries exist).
        let first_entry_offset: usize = 0x70;
        let max_entries: usize = (HEADER_SIZE - first_entry_offset) / BLOCK_HEADER_SIZE;

        for i in 0..max_entries {
            let head_off = first_entry_offset + i * BLOCK_HEADER_SIZE;
            if head_off + 0x20 > self.read_data.len() {
                return Ok(BTreeMap::new());
            }

            let sec_id = read_u32(&self.read_data, head_off)?;
            if sec_id == 0 {
                continue;
            }

            let loc = read_u32(&self.read_data, head_off + 0x0A)?;
            if (loc as usize) >= self.read_data.len() {
                continue;
            }

            if seen_locs.contains(&loc) {
                continue;
            }
            seen_locs.push(loc);
            block_info.entry(sec_id).or_default().push(loc);
        }

        Ok(block_info)
    }

    fn block_positions(&self, block: CamBlock) -> Option<&[u32]> {
        self.block_addresses.get(&block.as_u32()).map(Vec::as_slice)
    }

    /// Returns the nuclide library lines read from the file (cached).
    // Ported from: src/CAMIO.cpp:CAMIO::GetLines
    pub fn get_lines(&mut self) -> Result<&[Line]> {
        if !self.file_lines.is_empty() {
            return Ok(&self.file_lines);
        }

        let positions = self
            .block_positions(CamBlock::Nlines)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile(
                    "There is no nuclide line data in the loaded file".to_owned(),
                )
            })?
            .to_vec();

        let max_offset = [
            LINE_LOC_ENERGY + 4,
            LINE_LOC_ENERGY_UNC + 4,
            LINE_LOC_ABUNDANCE + 4,
            LINE_LOC_ABUNDANCE_UNC + 4,
            LINE_LOC_IS_KEY_LINE + 1,
            LINE_LOC_NUCLIDE_INDEX + 1,
            LINE_LOC_NO_WEIGHT_MEAN + 1,
        ]
        .into_iter()
        .max()
        .unwrap_or(0);

        for pos_u32 in positions {
            let pos = pos_u32 as usize;
            if pos
                .checked_add(0x24)
                .is_none_or(|e| e > self.read_data.len())
            {
                return Err(SpecUtilsError::SpecFile(
                    "Data smaller than lines pos".to_owned(),
                ));
            }

            let common_flag = read_u16(&self.read_data, pos + 0x04)?;
            let rec_offset = if common_flag == 0x700 || common_flag == 0x300 {
                0u16
            } else {
                read_u16(&self.read_data, pos + 0x22)?
            };
            let rec_size = read_u16(&self.read_data, pos + 0x20)?;
            let num_rec = read_u16(&self.read_data, pos + 0x1E)?;
            let head_size = read_u16(&self.read_data, pos + 0x10)?;

            if usize::from(rec_size) < max_offset && num_rec > 1 {
                return Err(SpecUtilsError::SpecFile(
                    "Invalid CAM block: line record size smaller than a line".to_owned(),
                ));
            }

            for i in 0..usize::from(num_rec) {
                if self.file_lines.len() >= 0xFFFF {
                    return Err(SpecUtilsError::SpecFile(
                        "GetLines: too many lines".to_owned(),
                    ));
                }

                let rec_step = i.checked_mul(usize::from(rec_size)).ok_or_else(|| {
                    SpecUtilsError::SpecFile(
                        "GetLines: record index * recSize would overflow".to_owned(),
                    )
                })?;
                let loc = pos
                    .checked_add(usize::from(head_size))
                    .and_then(|v| v.checked_add(usize::from(rec_offset)))
                    .and_then(|v| v.checked_add(rec_step))
                    .ok_or_else(|| {
                        SpecUtilsError::SpecFile("GetLines: offset overflow".to_owned())
                    })?;

                validate_bounds(
                    &self.read_data,
                    loc,
                    max_offset,
                    "GetLines: reading line data",
                )?;

                let line = Line {
                    energy: read_cam_float(&self.read_data, loc + LINE_LOC_ENERGY)?,
                    energy_uncertainty: read_cam_float(&self.read_data, loc + LINE_LOC_ENERGY_UNC)?,
                    abundance: read_cam_float(&self.read_data, loc + LINE_LOC_ABUNDANCE)?,
                    abundance_uncertainty: read_cam_float(
                        &self.read_data,
                        loc + LINE_LOC_ABUNDANCE_UNC,
                    )?,
                    is_key_line: self.read_data[loc + LINE_LOC_IS_KEY_LINE] == 0x04,
                    nuclide_index: i32::from(self.read_data[loc + LINE_LOC_NUCLIDE_INDEX]),
                    no_weight_mean: self.read_data[loc + LINE_LOC_NO_WEIGHT_MEAN] == 0x02,
                    ..Line::default()
                };
                self.file_lines.push(line);
            }
        }

        self.file_lines
            .sort_by(|a, b| a.energy.partial_cmp(&b.energy).unwrap_or(Ordering::Equal));

        Ok(&self.file_lines)
    }

    /// Returns the nuclides read from the file (populates the lines cache if empty).
    // Ported from: src/CAMIO.cpp:CAMIO::GetNuclides
    pub fn get_nuclides(&mut self) -> Result<&[Nuclide]> {
        let positions = self
            .block_positions(CamBlock::Nucl)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile("There is no nuclide data in the loaded file".to_owned())
            })?
            .to_vec();

        self.file_nuclides.clear();

        if self.file_lines.is_empty() {
            self.get_lines()?;
        }
        if self.file_lines.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "There are no lines in the file".to_owned(),
            ));
        }

        for pos_u32 in positions {
            let pos = pos_u32 as usize;
            if pos
                .checked_add(0x24)
                .is_none_or(|e| e > self.read_data.len())
            {
                return Err(SpecUtilsError::SpecFile(
                    "Data smaller than nuclides pos".to_owned(),
                ));
            }

            let common_flag = read_u16(&self.read_data, pos + 0x04)?;
            let rec_offset = if common_flag == 0x700 || common_flag == 0x300 {
                0u16
            } else {
                read_u16(&self.read_data, pos + 0x22)?
            };
            let rec_size = read_u16(&self.read_data, pos + 0x20)?;
            let num_rec = read_u16(&self.read_data, pos + 0x1E)?;
            let head_size = read_u16(&self.read_data, pos + 0x10)?;
            let mut line_list_offset: u32 = 0;
            let line_list_loc = usize::from(rec_size);

            if usize::from(rec_size) < (NUCL_LOC_HALF_LIFE_UNC + 8) && num_rec > 1 {
                return Err(SpecUtilsError::SpecFile(
                    "Invalid CAM block: nuclide record size smaller than a nuclide".to_owned(),
                ));
            }

            for i in 0..usize::from(num_rec) {
                if self.file_nuclides.len() >= 0xFFFF {
                    return Err(SpecUtilsError::SpecFile(
                        "GetNuclides: too many nuclides".to_owned(),
                    ));
                }

                let rec_step = i.checked_mul(usize::from(rec_size)).ok_or_else(|| {
                    SpecUtilsError::SpecFile(
                        "GetNuclides: record index * recSize would overflow".to_owned(),
                    )
                })?;
                let loc = pos
                    .checked_add(usize::from(head_size))
                    .and_then(|v| v.checked_add(usize::from(rec_offset)))
                    .and_then(|v| v.checked_add(line_list_offset as usize))
                    .and_then(|v| v.checked_add(rec_step))
                    .ok_or_else(|| {
                        SpecUtilsError::SpecFile("GetNuclides: offset overflow".to_owned())
                    })?;

                validate_bounds(
                    &self.read_data,
                    loc,
                    2,
                    "GetNuclides: reading nuclide size field",
                )?;
                let size_field = read_u16(&self.read_data, loc)?;
                if size_field < rec_size {
                    return Err(SpecUtilsError::SpecFile(
                        "GetNuclides: invalid nuclide size field (too small)".to_owned(),
                    ));
                }

                let num_lines = u32::from(size_field - rec_size) / 3;
                let max_offset = [
                    NUCL_LOC_HALF_LIFE + 8,
                    NUCL_LOC_HALF_LIFE_UNC + 8,
                    NUCL_LOC_NAME + 8,
                    NUCL_LOC_HALF_LIFE_UNIT + 3,
                    NUCL_LOC_MEAN_ACTIVITY + 8,
                    NUCL_LOC_MEAN_ACTIVITY_UNC + 8,
                    NUCL_LOC_MDA + 8,
                    line_list_loc + 0x01 + 2,
                ]
                .into_iter()
                .max()
                .unwrap_or(0);

                validate_bounds(
                    &self.read_data,
                    loc,
                    max_offset,
                    "GetNuclides: reading nuclide data",
                )?;

                let mut nuc = Nuclide {
                    half_life: read_cam_duration(&self.read_data, loc + NUCL_LOC_HALF_LIFE)?,
                    half_life_uncertainty: read_cam_duration(
                        &self.read_data,
                        loc + NUCL_LOC_HALF_LIFE_UNC,
                    )?,
                    name: read_nul_terminated_cp1252(&self.read_data, loc + NUCL_LOC_NAME, 8),
                    half_life_unit: read_nul_terminated_cp1252(
                        &self.read_data,
                        loc + NUCL_LOC_HALF_LIFE_UNIT,
                        3,
                    ),
                    ..Nuclide::default()
                };

                let secs_per_unit = half_life_unit_to_seconds(&nuc.half_life_unit)?;
                nuc.half_life = (f64::from(nuc.half_life) / secs_per_unit) as f32;
                nuc.half_life_uncertainty =
                    (f64::from(nuc.half_life_uncertainty) / secs_per_unit) as f32;

                let line_index =
                    usize::from(read_u16(&self.read_data, loc + line_list_loc + 0x01)?);
                if line_index == 0 || line_index > self.file_lines.len() {
                    return Err(SpecUtilsError::SpecFile(format!(
                        "GetNuclides: lineIndex {line_index} is out of range (fileLines size: {})",
                        self.file_lines.len()
                    )));
                }
                nuc.index = self.file_lines[line_index - 1].nuclide_index;

                let lines_size =
                    num_lines
                        .checked_mul(NUCLIDE_LINE_SIZE as u32)
                        .ok_or_else(|| {
                            SpecUtilsError::SpecFile(
                                "GetNuclides: numLines * nuclide_line_size would overflow"
                                    .to_owned(),
                            )
                        })?;
                line_list_offset = line_list_offset.checked_add(lines_size).ok_or_else(|| {
                    SpecUtilsError::SpecFile(
                        "GetNuclides: lineListOffset accumulation overflow".to_owned(),
                    )
                })?;

                let next_loc = pos
                    .checked_add(usize::from(head_size))
                    .and_then(|v| v.checked_add(usize::from(rec_offset)))
                    .and_then(|v| v.checked_add(line_list_offset as usize))
                    .ok_or_else(|| {
                        SpecUtilsError::SpecFile("GetNuclides: nextLoc overflow".to_owned())
                    })?;
                if next_loc > self.read_data.len() {
                    return Err(SpecUtilsError::SpecFile(
                        "GetNuclides: accumulated lineListOffset exceeds data size".to_owned(),
                    ));
                }

                nuc.activity = read_cam_double(&self.read_data, loc + NUCL_LOC_MEAN_ACTIVITY)?;
                nuc.activity_unc =
                    read_cam_double(&self.read_data, loc + NUCL_LOC_MEAN_ACTIVITY_UNC)?;
                nuc.mda = read_cam_double(&self.read_data, loc + NUCL_LOC_MDA)?;

                self.file_nuclides.push(nuc);
            }
        }

        Ok(&self.file_nuclides)
    }

    /// Returns the peaks read from the file's `PEAK` block(s).
    // Ported from: src/CAMIO.cpp:CAMIO::GetPeaks
    pub fn get_peaks(&mut self) -> Result<&[Peak]> {
        let positions = self
            .block_positions(CamBlock::Peak)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile("There is no peak data in the loaded file".to_owned())
            })?
            .to_vec();

        self.file_peaks.clear();

        let max_offset = [
            PEAK_LOC_ENERGY + 4,
            PEAK_LOC_CENTROID + 4,
            PEAK_LOC_CENTROID_UNC + 4,
            PEAK_LOC_CONTINUUM + 4,
            PEAK_LOC_CRITICAL_LEVEL + 4,
            PEAK_LOC_AREA + 4,
            PEAK_LOC_AREA_UNC + 4,
            PEAK_LOC_COUNT_RATE + 4,
            PEAK_LOC_COUNT_RATE_UNC + 4,
            PEAK_LOC_FWHM + 4,
            PEAK_LOC_LOW_TAIL + 4,
            PEAK_LOC_LEFT_CHANNEL + 4,
            PEAK_LOC_WIDTH + 2,
        ]
        .into_iter()
        .max()
        .unwrap_or(0);
        let min_rec_size = PEAK_LOC_AREA_UNC + 4 + 1;

        for pos_u32 in positions {
            let pos = pos_u32 as usize;
            if pos
                .checked_add(0x24)
                .is_none_or(|e| e > self.read_data.len())
            {
                return Err(SpecUtilsError::SpecFile(
                    "Data smaller than peaks pos".to_owned(),
                ));
            }

            let common_flag = read_u16(&self.read_data, pos + 0x04)?;
            let rec_offset = if common_flag == 0x700 || common_flag == 0x300 {
                0u16
            } else {
                read_u16(&self.read_data, pos + 0x22)?
            };
            let rec_size = read_u16(&self.read_data, pos + 0x20)?;
            let num_rec = read_u16(&self.read_data, pos + 0x1E)?;
            let head_size = read_u16(&self.read_data, pos + 0x10)?;

            if usize::from(rec_size) < min_rec_size && num_rec > 1 {
                return Err(SpecUtilsError::SpecFile(
                    "Invalid CAM block: peak record size smaller than a peak".to_owned(),
                ));
            }

            for i in 0..usize::from(num_rec) {
                if self.file_peaks.len() >= 0xFFFF {
                    return Err(SpecUtilsError::SpecFile(
                        "GetPeaks: too many peaks".to_owned(),
                    ));
                }

                let rec_step = i.checked_mul(usize::from(rec_size)).ok_or_else(|| {
                    SpecUtilsError::SpecFile(
                        "GetPeaks: record index * recSize would overflow".to_owned(),
                    )
                })?;
                let loc = pos
                    .checked_add(usize::from(head_size))
                    .and_then(|v| v.checked_add(usize::from(rec_offset)))
                    .and_then(|v| v.checked_add(0x01))
                    .and_then(|v| v.checked_add(rec_step))
                    .ok_or_else(|| {
                        SpecUtilsError::SpecFile("GetPeaks: offset overflow".to_owned())
                    })?;

                validate_bounds(
                    &self.read_data,
                    loc,
                    max_offset,
                    "GetPeaks: reading peak record",
                )?;

                let left_channel = read_u32(&self.read_data, loc + PEAK_LOC_LEFT_CHANNEL)? as i32;
                let width = read_u16(&self.read_data, loc + PEAK_LOC_WIDTH)?;

                let peak = Peak {
                    energy: read_cam_float(&self.read_data, loc + PEAK_LOC_ENERGY)?,
                    centroid: read_cam_float(&self.read_data, loc + PEAK_LOC_CENTROID)?,
                    centroid_uncertainty: read_cam_float(
                        &self.read_data,
                        loc + PEAK_LOC_CENTROID_UNC,
                    )?,
                    continuum: read_cam_float(&self.read_data, loc + PEAK_LOC_CONTINUUM)?,
                    critical_level: read_cam_float(&self.read_data, loc + PEAK_LOC_CRITICAL_LEVEL)?,
                    area: read_cam_float(&self.read_data, loc + PEAK_LOC_AREA)?,
                    area_uncertainty: read_cam_float(&self.read_data, loc + PEAK_LOC_AREA_UNC)?,
                    count_rate: read_cam_float(&self.read_data, loc + PEAK_LOC_COUNT_RATE)?,
                    count_rate_uncertainty: read_cam_float(
                        &self.read_data,
                        loc + PEAK_LOC_COUNT_RATE_UNC,
                    )?,
                    full_width_at_half_maximum: read_cam_float(
                        &self.read_data,
                        loc + PEAK_LOC_FWHM,
                    )?,
                    low_tail: read_cam_float(&self.read_data, loc + PEAK_LOC_LOW_TAIL)?,
                    left_channel,
                    right_channel: peak_right_channel(left_channel, width),
                    ..Peak::default()
                };
                self.file_peaks.push(peak);
            }
        }

        Ok(&self.file_peaks)
    }

    // Ported from: src/CAMIO.cpp:CAMIO::ReadGeometryBlock
    fn read_geometry_block(&mut self, pos: usize, records: u16) -> Result<()> {
        if pos
            .checked_add(0x2A)
            .is_none_or(|e| e > self.read_data.len())
        {
            return Err(SpecUtilsError::SpecFile(
                "Data smaller than geometry block".to_owned(),
            ));
        }

        let common_flag = read_u16(&self.read_data, pos + 0x04)?;
        let rec_offset = if common_flag == 0x700 || common_flag == 0x300 {
            0u16
        } else {
            read_u16(&self.read_data, pos + 0x22)?
        };
        let ent_offset = read_u16(&self.read_data, pos + 0x28)?;
        let rec_size = read_u16(&self.read_data, pos + 0x20)?;
        let ent_size = read_u16(&self.read_data, pos + 0x2A)?;
        let head_size = read_u16(&self.read_data, pos + 0x10)?;

        let point_size = [
            EFF_LOC_ENERGY + 4,
            EFF_LOC_EFFICIENCY + 4,
            EFF_LOC_EFFICIENCY_UNC + 4,
        ]
        .into_iter()
        .max()
        .unwrap_or(0);
        const MAX_EFFICIENCY_POINTS_READ: usize = 131_072;

        if records > 0 && rec_size == 0 {
            return Err(SpecUtilsError::SpecFile(
                "ReadGeometryBlock: record size cannot be zero".to_owned(),
            ));
        }
        if records > 0 && usize::from(ent_size) < point_size {
            return Err(SpecUtilsError::SpecFile(
                "ReadGeometryBlock: efficiency entry size is too small".to_owned(),
            ));
        }

        let model_start = pos
            .checked_add(usize::from(rec_offset))
            .and_then(|v| v.checked_add(222));
        if let Some(start) = model_start
            && let Some(end) = start.checked_add(Self::GEOM_MODEL_NAME_SIZE)
            && end <= self.read_data.len()
        {
            let slice = &self.read_data[start..end];
            self.efficiency_model = if slice_contains_ascii(slice, b"SPLINE") {
                EfficiencyModel::Spline
            } else if slice_contains_ascii(slice, b"EMPIRICAL") {
                EfficiencyModel::Empirical
            } else if slice_contains_ascii(slice, b"AVERAGE") {
                EfficiencyModel::Average
            } else if slice_contains_ascii(slice, b"DUAL") {
                EfficiencyModel::Dual
            } else if slice_contains_ascii(slice, b"LINEAR") {
                EfficiencyModel::Linear
            } else if slice_contains_ascii(slice, b"INTERPOL") {
                EfficiencyModel::Interpol
            } else {
                EfficiencyModel::Unknown
            };
        } else {
            self.efficiency_model = EfficiencyModel::Unknown;
        }

        for i in 0..usize::from(records) {
            let record_offset = i.checked_mul(usize::from(rec_size)).ok_or_else(|| {
                SpecUtilsError::SpecFile(
                    "ReadGeometryBlock: record index * recSize would overflow".to_owned(),
                )
            })?;
            let fixed_offset = usize::from(head_size) + usize::from(rec_offset);
            if fixed_offset > self.read_data.len()
                || pos > self.read_data.len() - fixed_offset
                || record_offset > self.read_data.len() - pos - fixed_offset
            {
                break;
            }

            let record_start = pos + fixed_offset + record_offset;
            let record_bytes = usize::from(rec_size).min(self.read_data.len() - record_start);
            let record_end = record_start + record_bytes;

            if usize::from(ent_offset) > record_bytes {
                return Err(SpecUtilsError::SpecFile(
                    "ReadGeometryBlock: entry offset exceeds record size".to_owned(),
                ));
            }
            let mut loc = record_start + usize::from(ent_offset);
            if loc >= self.read_data.len() {
                break;
            }

            let expected_tag = (i + 1) as u8;
            while loc < record_end && self.read_data[loc] == expected_tag {
                if point_size > record_end - loc {
                    return Err(SpecUtilsError::SpecFile(
                        "ReadGeometryBlock: truncated efficiency point".to_owned(),
                    ));
                }
                validate_bounds(
                    &self.read_data,
                    loc,
                    point_size,
                    "ReadGeometryBlock: reading efficiency point",
                )?;
                if self.efficiency_points.len() >= MAX_EFFICIENCY_POINTS_READ {
                    return Err(SpecUtilsError::SpecFile(
                        "ReadGeometryBlock: too many efficiency points".to_owned(),
                    ));
                }

                let point = EfficiencyPoint {
                    index: i as i32,
                    energy: read_cam_float(&self.read_data, loc + EFF_LOC_ENERGY)?,
                    efficiency: read_cam_float(&self.read_data, loc + EFF_LOC_EFFICIENCY)?,
                    efficiency_uncertainty: read_cam_float(
                        &self.read_data,
                        loc + EFF_LOC_EFFICIENCY_UNC,
                    )?,
                };
                self.efficiency_points.push(point);
                loc += usize::from(ent_size);
            }
        }

        Ok(())
    }

    /// Reads efficiency points from geometry blocks transactionally (clears partial data on error).
    // Ported from: src/CAMIO.cpp:CAMIO::GetEfficiencyPoints
    pub fn get_efficiency_points(&mut self) -> Result<&[EfficiencyPoint]> {
        if !self.efficiency_points.is_empty() {
            return Ok(&self.efficiency_points);
        }

        let positions = self
            .block_positions(CamBlock::Geom)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile(
                    "There is no efficiency calibration data in the loaded file".to_owned(),
                )
            })?
            .to_vec();

        self.efficiency_points.clear();

        for pos_u32 in positions {
            let pos = pos_u32 as usize;
            let res = (|| {
                let records = read_u16(&self.read_data, pos + 0x1E)?;
                self.read_geometry_block(pos, records)
            })();
            if let Err(e) = res {
                self.efficiency_points.clear();
                return Err(e);
            }
        }

        Ok(&self.efficiency_points)
    }

    /// Returns the efficiency model read from the `GEOM` block (`NotReadin` until
    /// [`Camio::get_efficiency_points`] has been called).
    // Ported from: src/CAMIO.cpp:CAMIO::GetEfficiencyModel
    pub const fn get_efficiency_model(&self) -> EfficiencyModel {
        self.efficiency_model
    }

    /// Returns the sample timestamp from the `SAMP` block.
    // Ported from: src/CAMIO.cpp:CAMIO::GetSampleTime
    pub fn get_sample_time(&self) -> Result<TimePoint> {
        let positions = self.block_positions(CamBlock::Samp).ok_or_else(|| {
            SpecUtilsError::SpecFile("There is no sample data in the loaded file".to_owned())
        })?;

        if let Some(&pos_u32) = positions.first() {
            let pos = pos_u32 as usize;
            let head_size = read_u16(&self.read_data, pos + 0x10)?;
            let time_pos = pos
                .checked_add(usize::from(head_size))
                .and_then(|v| v.checked_add(0xB4))
                .ok_or_else(|| {
                    SpecUtilsError::SpecFile("GetSampleTime: offset overflow".to_owned())
                })?;
            return read_cam_datetime(&self.read_data, time_pos);
        }

        Ok(TimePoint::ZERO)
    }

    /// Returns the acquisition start timestamp from the `ACQP` block.
    // Ported from: src/CAMIO.cpp:CAMIO::GetAquisitionTime
    pub fn get_acquisition_time(&self) -> Result<TimePoint> {
        let positions = self.block_positions(CamBlock::Acqp).ok_or_else(|| {
            SpecUtilsError::SpecFile("There is no temporal data in the loaded file".to_owned())
        })?;

        for &pos_u32 in positions {
            let pos = pos_u32 as usize;
            let head_size = read_u16(&self.read_data, pos + 0x10)?;
            let time_offset = read_u16(&self.read_data, pos + 0x24)?;
            let time_pos = pos
                .checked_add(usize::from(head_size))
                .and_then(|v| v.checked_add(usize::from(time_offset)))
                .and_then(|v| v.checked_add(0x01))
                .ok_or_else(|| {
                    SpecUtilsError::SpecFile("GetAquisitionTime: offset overflow".to_owned())
                })?;
            let block_time = read_cam_datetime(&self.read_data, time_pos)?;
            if !is_special(block_time) {
                return Ok(block_time);
            }
        }

        Ok(TimePoint::ZERO)
    }

    /// Returns the live time in seconds from the `ACQP` block.
    // Ported from: src/CAMIO.cpp:CAMIO::GetLiveTime
    pub fn get_live_time(&self) -> Result<f32> {
        let positions = self.block_positions(CamBlock::Acqp).ok_or_else(|| {
            SpecUtilsError::SpecFile("There is no temporal data in the loaded file".to_owned())
        })?;

        for &pos_u32 in positions {
            let pos = pos_u32 as usize;
            let time_offset = read_u16(&self.read_data, pos + 0x24)?;
            let live_pos = pos
                .checked_add(0x30)
                .and_then(|v| v.checked_add(usize::from(time_offset)))
                .and_then(|v| v.checked_add(0x11))
                .ok_or_else(|| {
                    SpecUtilsError::SpecFile("GetLiveTime: offset overflow".to_owned())
                })?;
            let live_time = read_cam_duration(&self.read_data, live_pos)?;
            if live_time > 0.0 {
                return Ok(live_time);
            }
        }

        Ok(0.0)
    }

    /// Returns the real time in seconds from the `ACQP` block.
    // Ported from: src/CAMIO.cpp:CAMIO::GetRealTime
    pub fn get_real_time(&self) -> Result<f32> {
        let positions = self.block_positions(CamBlock::Acqp).ok_or_else(|| {
            SpecUtilsError::SpecFile("There is no temporal data in the loaded file".to_owned())
        })?;

        for &pos_u32 in positions {
            let pos = pos_u32 as usize;
            let time_offset = read_u16(&self.read_data, pos + 0x24)?;
            let real_pos = pos
                .checked_add(0x30)
                .and_then(|v| v.checked_add(usize::from(time_offset)))
                .and_then(|v| v.checked_add(0x09))
                .ok_or_else(|| {
                    SpecUtilsError::SpecFile("GetRealTime: offset overflow".to_owned())
                })?;
            let real_time = read_cam_duration(&self.read_data, real_pos)?;
            if real_time > 0.0 {
                return Ok(real_time);
            }
        }

        Ok(0.0)
    }

    /// Returns the four shape calibration coefficients `{B0, B1, B2, B3}` where
    /// `FWHM = B0 + B1 * sqrt(E)` and `T(E) = B2 + B3 * E`.
    // Ported from: src/CAMIO.cpp:CAMIO::GetShapeCalibration
    pub fn get_shape_calibration(&mut self) -> Result<&[f32]> {
        if !self.file_shape_cal.is_empty() {
            return Ok(&self.file_shape_cal);
        }

        let positions = self
            .block_positions(CamBlock::Acqp)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile(
                    "There is no calibration data in the loaded file".to_owned(),
                )
            })?
            .to_vec();

        let mut shape_cal = vec![0.0_f32; 4];

        for pos_u32 in positions {
            let pos = pos_u32 as usize;
            let common_flag = read_u16(&self.read_data, pos + 0x04)?;
            let rec_offset = if common_flag == 0x700 || common_flag == 0x300 {
                0u16
            } else {
                read_u16(&self.read_data, pos + 0x22)?
            };
            let shape_cal_offset = 0x30 + usize::from(rec_offset) + 0xDC;
            let calib_start = pos.checked_add(shape_cal_offset).ok_or_else(|| {
                SpecUtilsError::SpecFile("GetShapeCalibration: offset overflow".to_owned())
            })?;
            validate_bounds(
                &self.read_data,
                calib_start,
                shape_cal.len() * 4,
                "GetShapeCalibration: reading coefficients",
            )?;

            let mut all_zeros = true;
            let mut temp_cal = vec![0.0_f32; shape_cal.len()];
            for (i, dst) in temp_cal.iter_mut().enumerate() {
                *dst = read_cam_float(&self.read_data, calib_start + i * 4)?;
                if *dst != 0.0 {
                    all_zeros = false;
                }
            }

            if !all_zeros {
                shape_cal = temp_cal;
                break;
            }
        }

        self.file_shape_cal = shape_cal;
        Ok(&self.file_shape_cal)
    }

    /// Returns the four polynomial energy calibration coefficients from the `ACQP` block.
    // Ported from: src/CAMIO.cpp:CAMIO::GetEnergyCalibration
    pub fn get_energy_calibration(&mut self) -> Result<&[f32]> {
        if !self.file_ene_cal.is_empty() {
            return Ok(&self.file_ene_cal);
        }

        let positions = self
            .block_positions(CamBlock::Acqp)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile(
                    "There is no calibration data in the loaded file".to_owned(),
                )
            })?
            .to_vec();

        let mut ene_cal = vec![0.0_f32; MAX_ENERGY_CAL_COEFS];

        for pos_u32 in positions {
            let pos = pos_u32 as usize;
            let common_flag = read_u16(&self.read_data, pos + 0x04)?;
            let rec_offset = if common_flag == 0x700 || common_flag == 0x300 {
                0u16
            } else {
                read_u16(&self.read_data, pos + 0x22)?
            };
            let e_cal_offset = 0x30 + usize::from(rec_offset) + 0x44;
            let calib_start = pos.checked_add(e_cal_offset).ok_or_else(|| {
                SpecUtilsError::SpecFile("GetEnergyCalibration: offset overflow".to_owned())
            })?;
            validate_bounds(
                &self.read_data,
                calib_start,
                ene_cal.len() * 4,
                "GetEnergyCalibration: reading calibration coefficients",
            )?;

            let mut all_zeros = true;
            let mut temp_cal = vec![0.0_f32; ene_cal.len()];
            for (i, dst) in temp_cal.iter_mut().enumerate() {
                *dst = read_cam_float(&self.read_data, calib_start + i * 4)?;
                if *dst != 0.0 {
                    all_zeros = false;
                }
            }

            if !all_zeros {
                ene_cal = temp_cal;
                break;
            }
        }

        self.file_ene_cal = ene_cal;
        Ok(&self.file_ene_cal)
    }

    /// Returns the spectrum channel counts from the `SPEC` block, trimmed to the authoritative
    /// `ACQP` channel count when single-row/single-group and trailing channels are all zero.
    // Ported from: src/CAMIO.cpp:CAMIO::GetSpectrum
    pub fn get_spectrum(&mut self) -> Result<&[u32]> {
        let positions = self
            .block_positions(CamBlock::Spec)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile("There is no spectral data in the loaded file".to_owned())
            })?
            .to_vec();

        for pos_u32 in positions {
            let pos = pos_u32 as usize;
            if pos
                .checked_add(0x2C)
                .is_none_or(|e| e > self.read_data.len())
            {
                return Err(SpecUtilsError::SpecFile(
                    "Data smaller than spectrum pos".to_owned(),
                ));
            }

            let channels = usize::from(read_u16(&self.read_data, pos + 0x2A)?);
            let header_offset = usize::from(read_u16(&self.read_data, pos + 0x10)?);
            let data_offset = usize::from(read_u16(&self.read_data, pos + 0x28)?);

            let data_start = pos
                .checked_add(data_offset)
                .and_then(|v| v.checked_add(header_offset))
                .ok_or_else(|| {
                    SpecUtilsError::SpecFile("GetSpectrum: dataStart overflow".to_owned())
                })?;
            let total_data_size = channels.checked_mul(4).ok_or_else(|| {
                SpecUtilsError::SpecFile("GetSpectrum: totalDataSize overflow".to_owned())
            })?;

            validate_bounds(
                &self.read_data,
                data_start,
                total_data_size,
                "GetSpectrum: reading spectrum data",
            )?;

            self.file_spectrum.resize(channels, 0);
            for i in 0..channels {
                self.file_spectrum[i] = read_u32(&self.read_data, data_start + i * 4)?;
            }
        }

        let acqp_channels = self.get_num_channels_from_acqp() as usize;
        if acqp_channels > 0
            && acqp_channels < self.file_spectrum.len()
            && self.is_single_row_and_group()
            && self.file_spectrum[acqp_channels..].iter().all(|&c| c == 0)
        {
            self.file_spectrum.truncate(acqp_channels);
        }

        Ok(&self.file_spectrum)
    }

    /// Returns the sample title from the `SAMP` block (decoded from Windows-1252 if non-UTF-8).
    // Ported from: src/CAMIO.cpp:CAMIO::GetSampleTitle
    pub fn get_sample_title(&self) -> Result<String> {
        let positions = self.block_positions(CamBlock::Samp).ok_or_else(|| {
            SpecUtilsError::SpecFile("There is no sample data in the loaded file".to_owned())
        })?;

        if let Some(&pos_u32) = positions.first() {
            let pos = pos_u32 as usize;
            let head_size = read_u16(&self.read_data, pos + 0x10)?;
            let start = pos.checked_add(usize::from(head_size)).ok_or_else(|| {
                SpecUtilsError::SpecFile("GetSampleTitle: offset overflow".to_owned())
            })?;
            validate_bounds(
                &self.read_data,
                start,
                64,
                "GetSampleTitle: reading sample title",
            )?;
            return Ok(read_nul_terminated_cp1252(&self.read_data, start, 64));
        }

        Ok(String::new())
    }

    /// Returns the detector info from the `ACQP` block.
    // Ported from: src/CAMIO.cpp:CAMIO::GetDetectorInfo
    pub fn get_detector_info(&mut self) -> Result<&DetInfo> {
        let positions = self
            .block_positions(CamBlock::Acqp)
            .ok_or_else(|| {
                SpecUtilsError::SpecFile("There is no aqusition data in the loaded file".to_owned())
            })?
            .to_vec();

        let max_offset = [0x2DC + 8, 0x9C + 24, 0x108 + 16, 0x1CB + 8]
            .into_iter()
            .max()
            .unwrap_or(0);

        for pos_u32 in positions {
            let pos = pos_u32 as usize;
            let common_flag = read_u16(&self.read_data, pos + 0x04)?;
            let rec_offset = if common_flag == 0x700 || common_flag == 0x300 {
                0u16
            } else {
                read_u16(&self.read_data, pos + 0x22)?
            };
            let _rec_size = read_u16(&self.read_data, pos + 0x20)?;
            let head_size = read_u16(&self.read_data, pos + 0x10)?;

            let loc = pos
                .checked_add(usize::from(head_size))
                .and_then(|v| v.checked_add(usize::from(rec_offset)))
                .ok_or_else(|| {
                    SpecUtilsError::SpecFile("GetDetectorInfo: offset overflow".to_owned())
                })?;

            validate_bounds(
                &self.read_data,
                loc,
                max_offset,
                "GetDetectorInfo: reading detector info fields",
            )?;

            let det_type = read_nul_terminated_cp1252(&self.read_data, loc + 0x2DC, 8);
            let mca_type = read_nul_terminated_cp1252(&self.read_data, loc + 0x9C, 24);
            let name = read_nul_terminated_cp1252(&self.read_data, loc + 0x108, 16);
            let serial_no = read_nul_terminated_cp1252(&self.read_data, loc + 0x1CB, 8);

            if !det_type.is_empty()
                || !mca_type.is_empty()
                || !name.is_empty()
                || !serial_no.is_empty()
            {
                self.det_info = DetInfo {
                    det_type,
                    mca_type,
                    name,
                    serial_no,
                };
                return Ok(&self.det_info);
            }
        }

        Ok(&self.det_info)
    }

    /// Returns the authoritative channel count stored at `ACQP` parameter offset `0x89` (`0` if
    /// unavailable or out of range).
    // Ported from: src/CAMIO.cpp:CAMIO::GetNumChannelsFromAcqp
    pub fn get_num_channels_from_acqp(&self) -> u32 {
        let Some(positions) = self.block_positions(CamBlock::Acqp) else {
            return 0;
        };

        for &pos_u32 in positions {
            let pos = pos_u32 as usize;
            if pos
                .checked_add(0x12)
                .is_none_or(|e| e > self.read_data.len())
            {
                continue;
            }
            let Ok(head_size) = read_u16(&self.read_data, pos + 0x10) else {
                continue;
            };
            let Some(chan_pos) = pos
                .checked_add(usize::from(head_size))
                .and_then(|v| v.checked_add(0x89))
            else {
                continue;
            };
            if chan_pos
                .checked_add(4)
                .is_none_or(|e| e > self.read_data.len())
            {
                continue;
            }
            if let Ok(nchan) = read_u32(&self.read_data, chan_pos)
                && nchan > 0
                && nchan <= 1_000_000
            {
                return nchan;
            }
        }

        0
    }

    /// Returns `true` if the `ACQP` section declares at most 1 row and 1 group.
    // Ported from: src/CAMIO.cpp:CAMIO::IsSingleRowAndGroup
    pub fn is_single_row_and_group(&self) -> bool {
        let Some(positions) = self.block_positions(CamBlock::Acqp) else {
            return false;
        };

        for &pos_u32 in positions {
            let pos = pos_u32 as usize;
            if pos
                .checked_add(0x12)
                .is_none_or(|e| e > self.read_data.len())
            {
                continue;
            }
            let Ok(head_size) = read_u16(&self.read_data, pos + 0x10) else {
                continue;
            };
            let Some(data_start) = pos.checked_add(usize::from(head_size)) else {
                continue;
            };
            if data_start
                .checked_add(0x91 + 2)
                .is_none_or(|e| e > self.read_data.len())
            {
                continue;
            }
            if let (Ok(rows), Ok(groups)) = (
                read_u16(&self.read_data, data_start + 0x8D),
                read_u16(&self.read_data, data_start + 0x91),
            ) {
                return rows <= 1 && groups <= 1;
            }
        }

        false
    }

    /// Reads additional fixed-offset string fields from the `SAMP` block.
    // Ported from: src/CAMIO.cpp:CAMIO::GetSampleStrings
    pub fn get_sample_strings(&self) -> Option<SampleStrings> {
        let positions = self.block_positions(CamBlock::Samp)?;

        for &pos_u32 in positions {
            let pos = pos_u32 as usize;
            if pos
                .checked_add(0x12)
                .is_none_or(|e| e > self.read_data.len())
            {
                continue;
            }
            let Ok(head_size) = read_u16(&self.read_data, pos + 0x10) else {
                continue;
            };
            let Some(data_start) = pos.checked_add(usize::from(head_size)) else {
                continue;
            };

            return Some(SampleStrings {
                sample_id: read_padded_string(&self.read_data, data_start + 0x40, 16),
                sample_type: read_padded_string(&self.read_data, data_start + 0x80, 16),
                sample_units: read_padded_string(&self.read_data, data_start + 0x94, 16),
                sample_geometry: read_padded_string(&self.read_data, data_start + 0xA4, 16),
                user_name: read_padded_string(&self.read_data, data_start + 0x2A6, 24),
                sample_desc: read_padded_string(&self.read_data, data_start + 0x33E, 256),
            });
        }

        None
    }

    /// Reads K-edge densitometry (HKED) information from `SAMP` and `K_EDGE_CONFIG` blocks.
    // Ported from: src/CAMIO.cpp:CAMIO::GetKEdgeInfo
    pub fn get_kedge_info(&self) -> KEdgeInfo {
        let mut info = KEdgeInfo::default();

        if let Some(positions) = self.block_positions(CamBlock::Samp) {
            for &pos_u32 in positions {
                let pos = pos_u32 as usize;
                if pos
                    .checked_add(0x12)
                    .is_none_or(|e| e > self.read_data.len())
                {
                    continue;
                }
                let Ok(head_size) = read_u16(&self.read_data, pos + 0x10) else {
                    continue;
                };
                let Some(data_start) = pos.checked_add(usize::from(head_size)) else {
                    continue;
                };

                if let Some(temp_off) = data_start.checked_add(0x22A)
                    && let Ok(temp) = read_cam_float(&self.read_data, temp_off)
                    && temp > -50.0
                    && temp < 100.0
                    && temp != 0.0
                {
                    info.temperature = temp;
                    info.has_info = true;
                }

                if let Some(u235_off) = data_start.checked_add(0xD3B)
                    && let Ok(u235) = read_cam_float(&self.read_data, u235_off)
                    && u235 > 0.0
                    && u235 <= 100.0
                {
                    info.u235_enrichment = u235;
                    info.has_info = true;
                }

                if let Some(pu_off) = data_start.checked_add(0xD3F)
                    && let Ok(pu_awt) = read_cam_float(&self.read_data, pu_off)
                    && (238.0..=244.0).contains(&pu_awt)
                {
                    info.pu_atomic_weight = pu_awt;
                    info.has_info = true;
                }
            }
        }

        if let Some(positions) = self.block_positions(CamBlock::KEdgeConfig) {
            for &pos_u32 in positions {
                let pos = pos_u32 as usize;
                if pos
                    .checked_add(0x12)
                    .is_none_or(|e| e > self.read_data.len())
                {
                    continue;
                }
                let Ok(head_size) = read_u16(&self.read_data, pos + 0x10) else {
                    continue;
                };
                if let Some(path_off) = pos
                    .checked_add(usize::from(head_size))
                    .and_then(|v| v.checked_add(0x60))
                    && let Ok(path_len) = read_cam_float(&self.read_data, path_off)
                    && path_len > 0.0
                    && path_len < 100.0
                {
                    info.path_length = path_len;
                    info.has_info = true;
                }
            }
        }

        info
    }

    /// Reads GPS coordinates, speed, and optional position timestamp from the `SAMP` block.
    // Ported from: src/CAMIO.cpp:CAMIO::GetGPSData
    pub fn get_gps_data(&self) -> Option<GpsData> {
        let positions = self.block_positions(CamBlock::Samp)?;

        for &pos_u32 in positions {
            let pos = pos_u32 as usize;
            if pos
                .checked_add(0x12)
                .is_none_or(|e| e > self.read_data.len())
            {
                continue;
            }
            let Ok(head_size) = read_u16(&self.read_data, pos + 0x10) else {
                continue;
            };
            let Some(data_start) = pos.checked_add(usize::from(head_size)) else {
                continue;
            };

            let (Some(lat_off), Some(lon_off)) =
                (data_start.checked_add(0x8D0), data_start.checked_add(0x928))
            else {
                continue;
            };
            let (Ok(lat), Ok(lon)) = (
                read_cam_double(&self.read_data, lat_off),
                read_cam_double(&self.read_data, lon_off),
            ) else {
                continue;
            };

            if lat == 0.0 && lon == 0.0 {
                continue;
            }
            if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
                continue;
            }

            let speed = data_start
                .checked_add(0x938)
                .and_then(|off| read_cam_double(&self.read_data, off).ok())
                .unwrap_or(0.0);

            let position_time = data_start
                .checked_add(0x940)
                .and_then(|off| read_cam_datetime(&self.read_data, off).ok())
                .unwrap_or(TimePoint::ZERO);

            return Some(GpsData {
                latitude: lat,
                longitude: lon,
                speed,
                position_time,
            });
        }

        None
    }

    /// Returns the embedded file from an `EMBEDDED_FILE` (`0x00004006`) block, if present.
    ///
    /// Returns `Ok(None)` if no `EMBEDDED_FILE` block exists, or `Err` if the block is malformed.
    // Ported from: src/CAMIO.cpp:CAMIO::GetEmbeddedFile
    pub fn get_embedded_file(&self) -> Result<Option<EmbeddedFile>> {
        let Some(positions) = self.block_positions(CamBlock::EmbeddedFile) else {
            return Ok(None);
        };
        let Some(&pos_u32) = positions.first() else {
            return Ok(None);
        };

        let pos = pos_u32 as usize;
        let data = &self.read_data;

        let header_size = read_u32(data, pos)? as usize;
        let total_size = read_u32(data, pos + 4)? as usize;
        let block_id = read_u32(data, pos + 8)?;

        if block_id != CamBlock::EmbeddedFile.as_u32() {
            return Err(SpecUtilsError::SpecFile(
                "GetEmbeddedFile: block ID mismatch".to_owned(),
            ));
        }
        if header_size < 12 || total_size < header_size {
            return Err(SpecUtilsError::SpecFile(
                "GetEmbeddedFile: invalid header or total size".to_owned(),
            ));
        }

        validate_bounds(data, pos, total_size, "GetEmbeddedFile: reading block")?;

        let original_path = read_padded_string(data, pos + 12, header_size - 12);

        let zip_pos = pos + header_size;
        let block_end = pos + total_size;
        const LOCAL_HEADER_SIZE: usize = 30;

        if block_end - zip_pos < LOCAL_HEADER_SIZE {
            return Err(SpecUtilsError::SpecFile(
                "GetEmbeddedFile: too small for ZIP header".to_owned(),
            ));
        }

        if read_u32(data, zip_pos)? != 0x0403_4B50 {
            return Err(SpecUtilsError::SpecFile(
                "GetEmbeddedFile: missing ZIP local header".to_owned(),
            ));
        }

        let flags = read_u16(data, zip_pos + 6)?;
        let compression_method = read_u16(data, zip_pos + 8)?;
        let crc = read_u32(data, zip_pos + 14)?;
        let compressed_size = read_u32(data, zip_pos + 18)? as usize;
        let uncompressed_size = read_u32(data, zip_pos + 22)?;
        let name_len = usize::from(read_u16(data, zip_pos + 26)?);
        let extra_len = usize::from(read_u16(data, zip_pos + 28)?);

        // Bit 0 is encryption; bit 3 indicates a trailing data descriptor.
        if (flags & 0x0009) != 0 {
            return Err(SpecUtilsError::SpecFile(
                "GetEmbeddedFile: unsupported ZIP flags (encrypted or data descriptor)".to_owned(),
            ));
        }

        if compression_method != 0 && compression_method != 8 {
            return Err(SpecUtilsError::SpecFile(format!(
                "GetEmbeddedFile: unsupported ZIP compression method {compression_method}"
            )));
        }

        let data_pos = zip_pos
            .checked_add(LOCAL_HEADER_SIZE)
            .and_then(|v| v.checked_add(name_len))
            .and_then(|v| v.checked_add(extra_len))
            .ok_or_else(|| {
                SpecUtilsError::SpecFile("GetEmbeddedFile: ZIP offset overflow".to_owned())
            })?;

        if data_pos > block_end || compressed_size > (block_end - data_pos) {
            return Err(SpecUtilsError::SpecFile(
                "GetEmbeddedFile: ZIP member extends past end of block".to_owned(),
            ));
        }

        let member_name = cp1252_to_utf8(
            &data[zip_pos + LOCAL_HEADER_SIZE..zip_pos + LOCAL_HEADER_SIZE + name_len],
        );
        let compressed_data = data[data_pos..data_pos + compressed_size].to_vec();

        Ok(Some(EmbeddedFile {
            original_path,
            member_name,
            compression_method,
            crc,
            uncompressed_size,
            compressed_data,
        }))
    }

    // --- Writing API ---

    /// Adds a nuclide by individual parameters.
    // Ported from: src/CAMIO.cpp:CAMIO::AddNuclide(name, ...)
    pub fn add_nuclide_params(
        &mut self,
        name: &str,
        half_life: f32,
        half_life_unc: f32,
        half_life_unit: &str,
        nuc_no: i32,
    ) -> Result<()> {
        let nuc = Nuclide::new(
            name,
            half_life,
            half_life_unc,
            half_life_unit,
            nuc_no,
            0.0,
            0.0,
            0.0,
        )?;
        self.add_nuclide(&nuc)
    }

    /// Adds a [`Nuclide`] record, linking it to any already-added lines with matching `index`.
    // Ported from: src/CAMIO.cpp:CAMIO::AddNuclide(const Nuclide&)
    pub fn add_nuclide(&mut self, nuc: &Nuclide) -> Result<()> {
        let seconds_per_unit = half_life_unit_to_seconds(&nuc.half_life_unit)?;

        let mut nuc_in_seconds = nuc.clone();
        nuc_in_seconds.half_life = (f64::from(nuc.half_life) * seconds_per_unit) as f32;
        nuc_in_seconds.half_life_uncertainty =
            (f64::from(nuc.half_life_uncertainty) * seconds_per_unit) as f32;

        let nuc_no_byte = nuc.index as u8;
        let mut line_nums: Vec<u16> = Vec::new();
        for (i, line) in self.lines.iter().enumerate() {
            if line.get(LINE_LOC_NUCLIDE_INDEX) == Some(&nuc_no_byte) {
                line_nums.push((i + 1) as u16);
            }
        }
        line_nums.sort_unstable();

        let nuc_bytes = Self::generate_nuclide(&nuc_in_seconds, &line_nums)?;
        self.nucs.push(nuc_bytes);
        Ok(())
    }

    /// Adds a gamma/x-ray emission line by individual parameters.
    // Ported from: src/CAMIO.cpp:CAMIO::AddLine(energy, ...)
    pub fn add_line_params(
        &mut self,
        energy: f32,
        en_unc: f32,
        yield_pct: f32,
        yield_unc: f32,
        nuc_no: i32,
        is_key: bool,
    ) -> Result<()> {
        let line = Line::new(
            energy, en_unc, yield_pct, yield_unc, nuc_no, is_key, false, 0.0, 0.0, 0.0, 0.0, 0.0,
        );
        self.add_line(&line)
    }

    /// Adds a [`Line`] record, inserting it sorted by energy.
    // Ported from: src/CAMIO.cpp:CAMIO::AddLine(const Line&)
    pub fn add_line(&mut self, line: &Line) -> Result<()> {
        let nuc_no = line.nuclide_index;
        if nuc_no > 255 {
            return Err(SpecUtilsError::SpecFile(
                "Cannot have more than 255 nuclides".to_owned(),
            ));
        }

        let line_bytes = Self::generate_line(line)?;
        let insert_index = self.lines.partition_point(|existing| {
            compare_line_records(existing, &line_bytes) == Ordering::Less
        });
        self.lines.insert(insert_index, line_bytes);

        if !self.nucs.is_empty() && nuc_no >= 0 && (nuc_no as usize) < self.nucs.len() {
            let idx = nuc_no as usize;
            let updated = Self::add_lines_to_nuclide(&self.nucs[idx], &[insert_index as u8]);
            self.nucs[idx] = updated;
        }
        Ok(())
    }

    /// Adds a line and stages its owning nuclide (deduplicated by `name`, materialized in
    /// [`Camio::create_cam_file`]).
    // Ported from: src/CAMIO.cpp:CAMIO::AddLineAndNuclide
    #[allow(clippy::too_many_arguments)]
    pub fn add_line_and_nuclide(
        &mut self,
        energy: f32,
        yield_pct: f32,
        name: &str,
        half_life: f32,
        half_life_unit: &str,
        no_weight_mean: bool,
        en_unc: f32,
        yield_unc: f32,
        half_life_unc: f32,
        is_key_line: bool,
    ) -> Result<()> {
        let energy_unc = if en_unc < 0.0 {
            Self::compute_uncertainty(energy)
        } else {
            en_unc
        };
        let abundance_unc = if yield_unc < 0.0 {
            Self::compute_uncertainty(yield_pct)
        } else {
            yield_unc
        };
        let t12_unc = if half_life_unc < 0.0 {
            Self::compute_uncertainty(half_life)
        } else {
            half_life_unc
        };

        let mut nuc_no = (self.write_nuclides.len() + 1) as i32;
        let nuc = Nuclide::new(
            name,
            half_life,
            t12_unc,
            half_life_unit,
            nuc_no,
            0.0,
            0.0,
            0.0,
        )?;

        if let Some(existing) = self.write_nuclides.iter().find(|n| n.name == nuc.name) {
            nuc_no = existing.index;
        } else {
            self.write_nuclides.push(nuc);
        }

        let line = Line::new(
            energy,
            energy_unc,
            yield_pct,
            abundance_unc,
            nuc_no,
            is_key_line,
            no_weight_mean,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
        );
        self.add_line(&line)
    }

    /// Writes polynomial energy calibration coefficients (clamped to 4 coefficients).
    // Ported from: src/CAMIO.cpp:CAMIO::AddEnergyCalibration
    pub fn add_energy_calibration(&mut self, coefficients: &[f32]) -> Result<()> {
        write_cam_bytes(&mut self.acqp_common, 0x5E, b"POLY")?;
        write_cam_bytes(&mut self.acqp_common, 0xFB, b"POLY")?;
        write_cam_bytes(&mut self.acqp_common, 0x346, b"keV")?;
        write_cam_float(&mut self.acqp_common, 0x312, 1.0)?;

        if !coefficients.is_empty() {
            let num_coefs = coefficients.len().min(MAX_ENERGY_CAL_COEFS);
            for (i, &c) in coefficients.iter().take(num_coefs).enumerate() {
                write_cam_float(&mut self.acqp_common, 0x32E + i * 0x04, c)?;
            }
            write_cam_word(&mut self.acqp_common, 0x46C, num_coefs as u16)?;
            write_cam_longword(&mut self.acqp_common, 0x32A, 3)?;
        } else {
            write_cam_longword(&mut self.acqp_common, 0x32A, 2)?;
        }
        Ok(())
    }

    /// Writes default NaI or Ge FWHM shape calibration based on `detector_type`.
    // Ported from: src/CAMIO.cpp:CAMIO::AddDetectorType
    pub fn add_detector_type(&mut self, detector_type: &str) -> Result<()> {
        write_cam_bytes(&mut self.acqp_common, 0x464, b"SQRT")?;
        if detector_type.starts_with("NaI")
            || detector_type.starts_with("nai")
            || detector_type.starts_with("NAI")
        {
            write_cam_float(&mut self.acqp_common, 0x3C6, -7.0)?;
            write_cam_float(&mut self.acqp_common, 0x3CA, 2.0)?;
        } else {
            write_cam_float(&mut self.acqp_common, 0x3C6, 1.0)?;
            write_cam_float(&mut self.acqp_common, 0x3CA, 0.035)?;
        }
        Ok(())
    }

    /// Writes explicit `FWHM = fwhm_offset + fwhm_slope * sqrt(energy)` shape calibration.
    // Ported from: src/CAMIO.cpp:CAMIO::AddShapeCalibration
    pub fn add_shape_calibration(&mut self, fwhm_offset: f32, fwhm_slope: f32) -> Result<()> {
        write_cam_bytes(&mut self.acqp_common, 0x464, b"SQRT")?;
        write_cam_float(&mut self.acqp_common, 0x3C6, fwhm_offset)?;
        write_cam_float(&mut self.acqp_common, 0x3CA, fwhm_slope)?;
        Ok(())
    }

    /// Writes low-tail calibration `T(E) = low_tail_offset + low_tail_slope * E`.
    // Ported from: src/CAMIO.cpp:CAMIO::AddLowTailCalibration
    pub fn add_low_tail_calibration(
        &mut self,
        low_tail_offset: f32,
        low_tail_slope: f32,
    ) -> Result<()> {
        write_cam_float(&mut self.acqp_common, 0x3CE, low_tail_offset)?;
        write_cam_float(&mut self.acqp_common, 0x3D2, low_tail_slope)?;
        Ok(())
    }

    /// Sets the efficiency model tag written into the `GEOM` block.
    // Ported from: src/CAMIO.cpp:CAMIO::AddEfficiencyModel
    pub fn add_efficiency_model(&mut self, model: EfficiencyModel) {
        self.write_efficiency_model = model;
    }

    /// Appends a single efficiency calibration point.
    // Ported from: src/CAMIO.cpp:CAMIO::AddEfficiencyPoint
    pub fn add_efficiency_point(
        &mut self,
        energy: f32,
        efficiency: f32,
        efficiency_uncertainty: f32,
    ) {
        let index = self.write_efficiency_points.len() as i32;
        self.write_efficiency_points.push(EfficiencyPoint {
            index,
            energy,
            efficiency,
            efficiency_uncertainty,
        });
    }

    /// Appends multiple efficiency calibration points.
    // Ported from: src/CAMIO.cpp:CAMIO::AddEfficiencyPoints
    pub fn add_efficiency_points(&mut self, points: &[EfficiencyPoint]) {
        for pt in points {
            self.add_efficiency_point(pt.energy, pt.efficiency, pt.efficiency_uncertainty);
        }
    }

    /// Sets the fitted efficiency curve (`ln(eff) = sum_i c_i * ln(E)^i`) to write into `GEOM`.
    // Ported from: src/CAMIO.cpp:CAMIO::AddEfficiencyFit
    pub fn add_efficiency_fit(
        &mut self,
        coefficients: &[f32],
        reference_energy: f32,
        chi_square: f32,
        detector_name: &str,
    ) -> Result<()> {
        if coefficients.len() > Self::GEOM_MAX_FIT_COEFFS {
            return Err(SpecUtilsError::SpecFile(format!(
                "AddEfficiencyFit: at most {} coefficients can be written, but {} were given.",
                Self::GEOM_MAX_FIT_COEFFS,
                coefficients.len()
            )));
        }

        for &c in coefficients {
            if !c.is_finite() {
                return Err(SpecUtilsError::SpecFile(
                    "AddEfficiencyFit: non-finite coefficient.".to_owned(),
                ));
            }
        }

        if !chi_square.is_finite() || !reference_energy.is_finite() {
            return Err(SpecUtilsError::SpecFile(
                "AddEfficiencyFit: non-finite chi-square or reference energy.".to_owned(),
            ));
        }

        if coefficients.is_empty() {
            self.write_efficiency_fit_coeffs.clear();
            self.write_efficiency_fit_ref_energy = 0.0;
            self.write_efficiency_fit_chi_square = 1.0;
            self.write_efficiency_detector_name.clear();
            return Ok(());
        }

        self.write_efficiency_fit_coeffs = coefficients.to_vec();
        self.write_efficiency_fit_ref_energy = if reference_energy > 0.0 {
            reference_energy
        } else {
            Self::GEOM_DEFAULT_FIT_REF_ENERGY
        };
        self.write_efficiency_fit_chi_square = if chi_square > 0.0 { chi_square } else { 1.0 };
        self.write_efficiency_detector_name = detector_name.to_owned();
        Ok(())
    }

    /// Appends a fitted peak to be written into the `PEAK` (and accompanying `DISP`) block.
    // Ported from: src/CAMIO.cpp:CAMIO::AddPeak
    pub fn add_peak(&mut self, peak: Peak) {
        self.write_peaks.push(peak);
    }

    /// Appends fitted peaks to be written into the `PEAK` (and accompanying `DISP`) block.
    // Ported from: src/CAMIO.cpp:CAMIO::AddPeaks
    pub fn add_peaks(&mut self, peaks: &[Peak]) {
        self.write_peaks.extend_from_slice(peaks);
    }

    /// Sets the acquisition start timestamp (and sample time + analysis timestamp).
    // Ported from: src/CAMIO.cpp:CAMIO::AddAcquitionTime
    pub fn add_acquisition_time(&mut self, start_time: TimePoint) -> Result<()> {
        write_cam_byte(&mut self.acqp_common, ACQP_REC_TAB_LOC, 0x01)?;
        write_cam_datetime(&mut self.acqp_common, ACQP_REC_TAB_LOC + 0x01, start_time)?;
        write_cam_datetime(&mut self.samp_common, 0xB4, start_time)?;
        self.analysis_time = start_time;
        Ok(())
    }

    /// Sets the real time in seconds.
    // Ported from: src/CAMIO.cpp:CAMIO::AddRealTime
    pub fn add_real_time(&mut self, real_time: f32) -> Result<()> {
        write_cam_duration(&mut self.acqp_common, ACQP_REC_TAB_LOC + 0x09, real_time)
    }

    /// Sets the live time in seconds.
    // Ported from: src/CAMIO.cpp:CAMIO::AddLiveTime
    pub fn add_live_time(&mut self, live_time: f32) -> Result<()> {
        self.write_live_time = live_time;
        write_cam_duration(&mut self.acqp_common, ACQP_REC_TAB_LOC + 0x11, live_time)
    }

    /// Sets the sample title from a UTF-8 string (zero-padded/truncated to 64 bytes).
    // Ported from: src/CAMIO.cpp:CAMIO::AddSampleTitle
    pub fn add_sample_title(&mut self, title: &str) -> Result<()> {
        self.add_sample_title_bytes(title.as_bytes())
    }

    /// Sets the sample title from raw bytes (allowing Windows-1252 bytes in tests/interop).
    pub fn add_sample_title_bytes(&mut self, title: &[u8]) -> Result<()> {
        self.samp_block = true;
        write_cam_float(&mut self.samp_common, 0x90, 1.0)?;
        let mut temp = [0u8; 0x40];
        let copy_len = title.len().min(0x40);
        temp[..copy_len].copy_from_slice(&title[..copy_len]);
        write_cam_bytes(&mut self.samp_common, 0x00, &temp)
    }

    /// Writes GPS coordinates and speed (without position timestamp) into `SAMP`.
    // Ported from: src/CAMIO.cpp:CAMIO::AddGPSData(lat, lon, speed)
    pub fn add_gps_data(&mut self, latitude: f64, longitude: f64, speed: f32) -> Result<()> {
        write_cam_double(&mut self.samp_common, 0x8D0, latitude)?;
        write_cam_double(&mut self.samp_common, 0x928, longitude)?;
        write_cam_double(&mut self.samp_common, 0x938, f64::from(speed))
    }

    /// Writes GPS coordinates, speed, and position timestamp into `SAMP`.
    // Ported from: src/CAMIO.cpp:CAMIO::AddGPSData(lat, lon, speed, position_time)
    pub fn add_gps_data_with_time(
        &mut self,
        latitude: f64,
        longitude: f64,
        speed: f32,
        position_time: TimePoint,
    ) -> Result<()> {
        self.add_gps_data(latitude, longitude, speed)?;
        write_cam_datetime(&mut self.samp_common, 0x940, position_time)
    }

    /// Stages integer spectrum channel counts for writing (at most 65535 channels).
    // Ported from: src/CAMIO.cpp:CAMIO::AddSpectrum(const std::vector<uint32_t>&)
    pub fn add_spectrum_u32(&mut self, channel_counts: &[u32]) -> Result<()> {
        if channel_counts.len() > usize::from(u16::MAX) {
            return Err(SpecUtilsError::SpecFile(
                "CAMIO::AddSpectrum: CNF files can have at most 65535 channels".to_owned(),
            ));
        }
        self.num_channels = channel_counts.len() as u32;
        self.spec_data.resize(channel_counts.len() * 4, 0);
        for (i, &cnt) in channel_counts.iter().enumerate() {
            write_cam_longword(&mut self.spec_data, i * 4, cnt)?;
        }
        write_cam_longword(&mut self.acqp_common, 0x89, self.num_channels)?;
        self.spec_block = true;
        self.samp_block = true;
        Ok(())
    }

    /// Stages floating-point spectrum channel counts (rounded/clamped to `u32`).
    // Ported from: src/CAMIO.cpp:CAMIO::AddSpectrum(const std::vector<float>&)
    pub fn add_spectrum_f32(&mut self, channel_counts: &[f32]) -> Result<()> {
        if channel_counts.len() > usize::from(u16::MAX) {
            return Err(SpecUtilsError::SpecFile(
                "CAMIO::AddSpectrum: CNF files can have at most 65535 channels".to_owned(),
            ));
        }
        self.num_channels = channel_counts.len() as u32;
        self.spec_data.resize(channel_counts.len() * 4, 0);
        for (i, &cnt) in channel_counts.iter().enumerate() {
            write_cam_longword(&mut self.spec_data, i * 4, float_to_u32(f64::from(cnt)))?;
        }
        write_cam_longword(&mut self.acqp_common, 0x89, self.num_channels)?;
        self.spec_block = true;
        self.samp_block = true;
        Ok(())
    }

    /// Serializes all staged blocks into a complete CAM/CNF file in memory, resets all staged
    /// write state, and returns a slice referencing the generated bytes.
    // Ported from: src/CAMIO.cpp:CAMIO::CreateCAMFile
    pub fn create_cam_file(&mut self) -> Result<&[u8]> {
        let staged_nucs = std::mem::take(&mut self.write_nuclides);
        for nuc in &staged_nucs {
            self.add_nuclide(nuc)?;
        }

        self.assign_key_lines()?;

        let mut block_list: Vec<Vec<u8>> = Vec::new();
        let mut loc = HEADER_SIZE;

        // ACQP
        let acqp_block = self.generate_block(CamBlock::Acqp, loc, &[], 0, true)?;
        block_list.push(acqp_block);
        loc += BLOCK_SIZE_ACQP;

        // Optional SAMP
        if self.samp_block {
            let samp_block = self.generate_block(CamBlock::Samp, loc, &[], 0, true)?;
            block_list.push(samp_block);
            loc += BLOCK_SIZE_SAMP;
        }

        // PROC
        let proc_block = self.generate_block(CamBlock::Proc, loc, &[], 0, true)?;
        block_list.push(proc_block);
        loc += BLOCK_SIZE_PROC;

        // Optional SPEC
        if self.spec_block {
            let spec_block_data = self.generate_block(CamBlock::Spec, loc, &[], 0, true)?;
            loc += spec_block_data.len();
            block_list.push(spec_block_data);
        }

        // Optional GEOM
        if !self.write_efficiency_points.is_empty() || !self.write_efficiency_fit_coeffs.is_empty()
        {
            let geom_block_data = self.generate_geometry_block(loc)?;
            loc += geom_block_data.len();
            block_list.push(geom_block_data);
        }

        // Optional PEAK + DISP
        if !self.write_peaks.is_empty() {
            let peak_block_data = self.generate_peak_block(loc)?;
            loc += peak_block_data.len();
            block_list.push(peak_block_data);

            let disp_block_data = self.generate_disp_block(loc)?;
            loc += disp_block_data.len();
            block_list.push(disp_block_data);
        }

        let set_next_block_link = |block: &mut [u8], next_index: usize| -> Result<()> {
            if next_index == 0 {
                block[0x0E] = 0;
                return Ok(());
            }
            let value = next_index + 2;
            if value > 255 {
                return Err(SpecUtilsError::SpecFile(format!(
                    "CAMIO::CreateCAMFile: too many blocks to chain - next-block link ({value}) does not fit in a byte."
                )));
            }
            block[0x0E] = value as u8;
            Ok(())
        };

        // NLINES chain
        let mut start_record = 0usize;
        while start_record < self.lines.len() {
            let this_index = block_list.len();
            let line_subset = self.lines[start_record..].to_vec();
            let mut block =
                self.generate_block(CamBlock::Nlines, loc, &line_subset, 0, start_record == 0)?;
            let added = usize::from(read_u16(&block, 0x1E)?);
            if added == 0 {
                return Err(SpecUtilsError::SpecFile(
                    "CAMIO::CreateCAMFile: line record exceeds NLINES block capacity".to_owned(),
                ));
            }
            start_record += added;

            let next_idx = if start_record < self.lines.len() {
                this_index + 1
            } else {
                0
            };
            set_next_block_link(&mut block, next_idx)?;

            block_list.push(block);
            loc += BLOCK_SIZE_NLINES;
        }

        // NUCL chain
        start_record = 0;
        while start_record < self.nucs.len() {
            let this_index = block_list.len();
            let nuc_subset = self.nucs[start_record..].to_vec();
            let mut block =
                self.generate_block(CamBlock::Nucl, loc, &nuc_subset, 0, start_record == 0)?;
            let added = usize::from(read_u16(&block, 0x1E)?);
            if added == 0 {
                return Err(SpecUtilsError::SpecFile(
                    "CAMIO::CreateCAMFile: nuclide record exceeds NUCL block capacity".to_owned(),
                ));
            }
            start_record += added;

            let next_idx = if start_record < self.nucs.len() {
                this_index + 1
            } else {
                0
            };
            set_next_block_link(&mut block, next_idx)?;

            block_list.push(block);
            loc += BLOCK_SIZE_NUCL;
        }

        if block_list.len() > Self::MAX_BLOCKS {
            return Err(SpecUtilsError::SpecFile(format!(
                "CAMIO::CreateCAMFile: too much data - would need {} blocks, but a CAM file's block directory only supports {}.  Reduce the number of nuclide library lines.",
                block_list.len(),
                Self::MAX_BLOCKS
            )));
        }

        self.generate_file(&block_list)?;

        let file_size = self.writebytes.len() as u32;
        self.writebytes[0x0A..0x0E].copy_from_slice(&file_size.to_le_bytes());

        // Clear all temporary write-side state so this instance can be reused cleanly.
        self.lines.clear();
        self.nucs.clear();
        self.spec_data.clear();
        self.write_nuclides.clear();
        self.write_efficiency_points.clear();
        self.write_efficiency_model = EfficiencyModel::Unknown;
        self.write_efficiency_fit_coeffs.clear();
        self.write_efficiency_fit_ref_energy = 0.0;
        self.write_efficiency_fit_chi_square = 1.0;
        self.write_efficiency_detector_name.clear();
        self.write_peaks.clear();
        self.write_live_time = 0.0;

        self.acqp_common.fill(0);
        self.samp_common.fill(0);
        self.spec_block = false;
        self.samp_block = false;
        self.num_channels = 0;
        self.det_info = DetInfo::default();
        self.analysis_time = TimePoint::ZERO;

        Ok(&self.writebytes)
    }

    // --- Internal block generation helpers ---

    // Ported from: src/CAMIO.cpp:CAMIO::GenerateFile
    fn generate_file(&mut self, blocks: &[Vec<u8>]) -> Result<()> {
        let mut file_length = HEADER_SIZE;
        for block in blocks {
            file_length = file_length.checked_add(block.len()).ok_or_else(|| {
                SpecUtilsError::SpecFile("GenerateFile: total file length overflow".to_owned())
            })?;
        }

        self.writebytes.clear();
        self.writebytes.resize(file_length, 0);
        self.writebytes[..FILE_HEADER.len()].copy_from_slice(&FILE_HEADER);

        for (i, block) in blocks.iter().enumerate() {
            if block.len() < BLOCK_HEADER_SIZE {
                return Err(SpecUtilsError::SpecFile(format!(
                    "GenerateFile: block size ({}) is smaller than header size (0x30)",
                    block.len()
                )));
            }

            let header_dest_start = i
                .checked_mul(BLOCK_HEADER_SIZE)
                .and_then(|v| v.checked_add(0x70))
                .ok_or_else(|| {
                    SpecUtilsError::SpecFile("GenerateFile: header offset overflow".to_owned())
                })?;
            let header_dest_end = header_dest_start + BLOCK_HEADER_SIZE;
            if header_dest_end > self.writebytes.len() {
                return Err(SpecUtilsError::SpecFile(format!(
                    "GenerateFile: block header destination ({header_dest_start} + 0x30) exceeds writebytes size ({})",
                    self.writebytes.len()
                )));
            }

            self.writebytes[header_dest_start..header_dest_end]
                .copy_from_slice(&block[..BLOCK_HEADER_SIZE]);

            // Genie clears bit 0x0400 of commonFlag in the directory copy.
            let common_flag = read_u16(block, 0x04)?;
            let dir_flag = common_flag & !0x0400_u16;
            self.writebytes[header_dest_start + 0x04..header_dest_start + 0x06]
                .copy_from_slice(&dir_flag.to_le_bytes());

            let block_loc = read_u32(block, 0x0A)? as usize;
            let block_end = block_loc.checked_add(block.len()).ok_or_else(|| {
                SpecUtilsError::SpecFile("GenerateFile: block destination overflow".to_owned())
            })?;
            if block_end > self.writebytes.len() {
                return Err(SpecUtilsError::SpecFile(format!(
                    "GenerateFile: block destination ({block_loc} + {}) exceeds writebytes size ({})",
                    block.len(),
                    self.writebytes.len()
                )));
            }

            self.writebytes[block_loc..block_end].copy_from_slice(block);
        }

        Ok(())
    }

    // Ported from: src/CAMIO.cpp:CAMIO::WriteEfficiencyFit
    fn write_efficiency_fit(&self, block: &mut [u8]) -> Result<()> {
        let num_coefs = self.write_efficiency_fit_coeffs.len();
        if num_coefs == 0 || num_coefs > Self::GEOM_MAX_FIT_COEFFS {
            return Ok(());
        }

        let rec_start = BLOCK_HEADER_SIZE + usize::from(Self::GEOM_REC_OFFSET);
        let needed = rec_start + Self::GEOM_BLANK_FIELD_OFFSET + Self::GEOM_BLANK_FIELD_SIZE;
        if needed > block.len() {
            return Err(SpecUtilsError::SpecFile(
                "WriteEfficiencyFit: block too small for the efficiency fit".to_owned(),
            ));
        }

        let ref_energy = if self.write_efficiency_fit_ref_energy > 0.0 {
            self.write_efficiency_fit_ref_energy
        } else {
            Self::GEOM_DEFAULT_FIT_REF_ENERGY
        };

        write_cam_float(
            block,
            rec_start + Self::GEOM_FIT_REF_ENERGY_OFFSET,
            ref_energy,
        )?;
        write_cam_longword(
            block,
            rec_start + Self::GEOM_FIT_ORDER_OFFSET,
            (num_coefs - 1) as u32,
        )?;

        for (i, &c) in self.write_efficiency_fit_coeffs.iter().enumerate() {
            write_cam_float(
                block,
                rec_start + Self::GEOM_FIT_LN_E_COEFFS_OFFSET + 4 * i,
                c,
            )?;
        }

        // Pascal's triangle binomial coefficients C(i, j)
        let mut binomial = [[0.0_f64; Self::GEOM_MAX_FIT_COEFFS]; Self::GEOM_MAX_FIT_COEFFS];
        binomial[0][0] = 1.0;
        for i in 1..Self::GEOM_MAX_FIT_COEFFS {
            binomial[i][0] = 1.0;
            for j in 1..=i {
                binomial[i][j] = binomial[i - 1][j - 1] + binomial[i - 1][j];
            }
        }

        let ln_ref = f64::from(ref_energy).ln();
        for (j, &disp_off) in Self::GEOM_FIT_DISPLAY_COEFF_OFFSETS
            .iter()
            .take(num_coefs)
            .enumerate()
        {
            let mut a_j = 0.0_f64;
            for (i, &c_i) in self.write_efficiency_fit_coeffs.iter().enumerate().skip(j) {
                a_j += f64::from(c_i) * binomial[i][j] * ln_ref.powf((i - j) as f64);
            }
            if !j.is_multiple_of(2) {
                a_j = -a_j;
            }
            write_cam_float(block, rec_start + disp_off, a_j as f32)?;
        }

        let order_byte = (num_coefs - 1) as u8;
        block[rec_start + Self::GEOM_CALIBRATED_FLAG_OFFSET] = 0x02;
        block[rec_start + Self::GEOM_FIT_ORDER2_OFFSET] = order_byte;
        block[rec_start + Self::GEOM_FIT_ORDER3_OFFSET] = order_byte;

        write_cam_float(block, rec_start + Self::GEOM_FIT_SCALE_OFFSET, 1.0)?;
        write_cam_float(
            block,
            rec_start + Self::GEOM_FIT_CHI_SQUARE_OFFSET,
            self.write_efficiency_fit_chi_square,
        )?;
        write_cam_float(
            block,
            rec_start + Self::GEOM_FIT_CHI_SQUARE2_OFFSET,
            self.write_efficiency_fit_chi_square,
        )?;

        let put_padded = |buf: &mut [u8], offset: usize, text: &[u8], field_len: usize| {
            for i in 0..field_len {
                buf[rec_start + offset + i] = text.get(i).copied().unwrap_or(b' ');
            }
        };

        put_padded(
            block,
            Self::GEOM_ENGINE_NAME_OFFSET,
            b"Gamma Efcal v2.2",
            16,
        );
        put_padded(
            block,
            Self::GEOM_DETECTOR_NAME_OFFSET,
            self.write_efficiency_detector_name.as_bytes(),
            Self::GEOM_NAME_FIELD_SIZE,
        );
        put_padded(
            block,
            Self::GEOM_CAL_FILE_NAME_OFFSET,
            b"",
            Self::GEOM_NAME_FIELD_SIZE,
        );
        put_padded(
            block,
            Self::GEOM_BLANK_FIELD_OFFSET,
            b"",
            Self::GEOM_BLANK_FIELD_SIZE,
        );

        Ok(())
    }

    // Ported from: src/CAMIO.cpp:CAMIO::GenerateGeometryBlock
    fn generate_geometry_block(&self, loc: usize) -> Result<Vec<u8>> {
        if self.write_efficiency_points.len() > Self::MAX_EFFICIENCY_POINTS {
            return Err(SpecUtilsError::SpecFile(format!(
                "GenerateGeometryBlock: too many efficiency points ({}); the block size field only supports {}.",
                self.write_efficiency_points.len(),
                Self::MAX_EFFICIENCY_POINTS
            )));
        }

        let rec_offset = Self::GEOM_REC_OFFSET;
        let ent_offset = Self::GEOM_ENT_OFFSET;
        let ent_size = Self::GEOM_ENT_SIZE;
        let num_points = self.write_efficiency_points.len() as u16;

        let used_size = BLOCK_HEADER_SIZE
            + usize::from(rec_offset)
            + usize::from(ent_offset)
            + usize::from(ent_size) * usize::from(num_points);
        let record_end =
            BLOCK_HEADER_SIZE + usize::from(rec_offset) + usize::from(Self::GEOM_REC_SIZE);
        let block_size = used_size.max(record_end).div_ceil(0x200) * 0x200;

        let mut block = vec![0u8; block_size];
        let header = self.generate_block_header(CamBlock::Geom, loc, 1, num_points, 0, true)?;
        if header.len() > block.len() {
            return Err(SpecUtilsError::SpecFile(
                "GenerateGeometryBlock: header larger than block".to_owned(),
            ));
        }
        block[..header.len()].copy_from_slice(&header);

        let model_bytes: &[u8] = match self.write_efficiency_model {
            EfficiencyModel::Spline => b"SPLINE",
            EfficiencyModel::Empirical => b"EMPIRICAL",
            EfficiencyModel::Average => b"AVERAGE",
            EfficiencyModel::Dual => b"DUAL",
            EfficiencyModel::Linear => b"LINEAR",
            EfficiencyModel::Interpol | EfficiencyModel::Unknown | EfficiencyModel::NotReadin => {
                b"INTERPOL"
            }
        };

        let type_str_pos = usize::from(rec_offset) + 222;
        if type_str_pos + Self::GEOM_MODEL_NAME_SIZE > block.len() {
            return Err(SpecUtilsError::SpecFile(
                "GenerateGeometryBlock: block too small for model type string".to_owned(),
            ));
        }
        for i in 0..Self::GEOM_MODEL_NAME_SIZE {
            block[type_str_pos + i] = model_bytes.get(i).copied().unwrap_or(b' ');
        }

        if !self.write_efficiency_fit_coeffs.is_empty() {
            self.write_efficiency_fit(&mut block)?;
        }

        let ent_start = BLOCK_HEADER_SIZE + usize::from(rec_offset) + usize::from(ent_offset);
        for (i, pt) in self.write_efficiency_points.iter().enumerate() {
            let ent_pos = ent_start + i * usize::from(ent_size);
            if ent_pos + usize::from(ent_size) > block.len() {
                return Err(SpecUtilsError::SpecFile(
                    "GenerateGeometryBlock: entry destination out of bounds".to_owned(),
                ));
            }
            block[ent_pos] = 1;
            write_cam_float(&mut block, ent_pos + EFF_LOC_ENERGY, pt.energy)?;
            write_cam_float(&mut block, ent_pos + EFF_LOC_EFFICIENCY, pt.efficiency)?;
            write_cam_float(
                &mut block,
                ent_pos + EFF_LOC_EFFICIENCY_UNC,
                pt.efficiency_uncertainty,
            )?;
        }

        Ok(block)
    }

    // Ported from: src/CAMIO.cpp:CAMIO::GeneratePeakBlock
    fn generate_peak_block(&self, loc: usize) -> Result<Vec<u8>> {
        const REC_OFFSET: u16 = 0x00F3;
        let rec_size = RECORD_SIZE_PEAK;

        if self.write_peaks.len() > usize::from(u16::MAX) {
            return Err(SpecUtilsError::SpecFile(format!(
                "GeneratePeakBlock: too many peaks ({})",
                self.write_peaks.len()
            )));
        }

        let num_peaks = self.write_peaks.len() as u16;
        let rec_base = BLOCK_HEADER_SIZE + usize::from(REC_OFFSET);
        let used_size = rec_base + usize::from(rec_size) * usize::from(num_peaks);
        let block_size = Self::GENIE_PEAK_BLOCK_SIZE.max(used_size.div_ceil(0x200) * 0x200);

        let mut block = vec![0u8; block_size];
        let header = self.generate_block_header(CamBlock::Peak, loc, num_peaks, 0, 0, true)?;
        if header.len() > block.len() {
            return Err(SpecUtilsError::SpecFile(
                "GeneratePeakBlock: header larger than block".to_owned(),
            ));
        }
        block[..header.len()].copy_from_slice(&header);

        write_cam_bytes(
            &mut block,
            Self::GENIE_PEAK_SEARCH_NAME_OFFSET,
            b"2nd Diff v2.1   ",
        )?;
        write_cam_bytes(
            &mut block,
            Self::GENIE_PEAK_FIT_NAME_OFFSET,
            b"NLSQ Fit v2.8   ",
        )?;

        if !is_special(self.analysis_time) {
            for offset in Self::GENIE_PEAK_TIME_OFFSETS {
                write_cam_datetime(&mut block, offset, self.analysis_time)?;
            }
        }

        write_cam_longword(&mut block, 0x30, 0x20)?;
        write_cam_duration(&mut block, 0x34, self.write_live_time)?;

        for (i, p) in self.write_peaks.iter().enumerate() {
            let rec_pos = rec_base + i * usize::from(rec_size) + 1;
            if rec_pos + usize::from(rec_size) > block.len() {
                return Err(SpecUtilsError::SpecFile(
                    "GeneratePeakBlock: record destination out of bounds".to_owned(),
                ));
            }
            block[rec_pos - 1] = 0x01;

            write_cam_float(&mut block, rec_pos + PEAK_LOC_ENERGY, p.energy)?;
            write_cam_float(&mut block, rec_pos + PEAK_LOC_CENTROID, p.centroid)?;
            write_cam_float(
                &mut block,
                rec_pos + PEAK_LOC_CENTROID_UNC,
                p.centroid_uncertainty,
            )?;
            write_cam_float(
                &mut block,
                rec_pos + PEAK_LOC_FWHM,
                p.full_width_at_half_maximum,
            )?;
            write_cam_float(&mut block, rec_pos + PEAK_LOC_LOW_TAIL, p.low_tail)?;
            write_cam_float(&mut block, rec_pos + PEAK_LOC_AREA, p.area)?;
            write_cam_float(&mut block, rec_pos + PEAK_LOC_AREA_UNC, p.area_uncertainty)?;
            write_cam_float(&mut block, rec_pos + PEAK_LOC_CONTINUUM, p.continuum)?;
            write_cam_float(
                &mut block,
                rec_pos + PEAK_LOC_CRITICAL_LEVEL,
                p.critical_level,
            )?;
            write_cam_float(&mut block, rec_pos + PEAK_LOC_COUNT_RATE, p.count_rate)?;
            write_cam_float(
                &mut block,
                rec_pos + PEAK_LOC_COUNT_RATE_UNC,
                p.count_rate_uncertainty,
            )?;

            let left = clamp_peak_channel(p.left_channel);
            let right = clamp_peak_channel(p.right_channel);
            let width_int = if right >= left {
                i32::from(right) - i32::from(left) + 1
            } else {
                1
            };
            let width = width_int.min(i32::from(u16::MAX)) as u16;
            write_cam_longword(&mut block, rec_pos + PEAK_LOC_LEFT_CHANNEL, u32::from(left))?;
            write_cam_word(&mut block, rec_pos + PEAK_LOC_WIDTH, width)?;

            // PeakParameterLocation2 fields
            write_cam_float(&mut block, rec_pos + PEAK_LOC2_CENTROID_AGAIN, p.centroid)?;
            write_cam_float(&mut block, rec_pos + PEAK_LOC2_AREA_AGAIN, p.area)?;
            write_cam_float(
                &mut block,
                rec_pos + PEAK_LOC2_AREA_UNC_AGAIN,
                p.area_uncertainty,
            )?;
            write_cam_float(&mut block, rec_pos + PEAK_LOC2_EFFICIENCY, p.efficiency)?;
            write_cam_float(
                &mut block,
                rec_pos + PEAK_LOC2_EFFICIENCY_AGAIN,
                p.efficiency,
            )?;
            write_cam_float(
                &mut block,
                rec_pos + PEAK_LOC2_EFFICIENCY_UNC,
                p.efficiency_uncertainty,
            )?;
            write_cam_float(
                &mut block,
                rec_pos + PEAK_LOC2_EFFICIENCY_UNC_AGAIN,
                p.efficiency_uncertainty,
            )?;
            write_cam_float(&mut block, rec_pos + PEAK_LOC2_SIGNIFICANCE, p.significance)?;
            write_cam_float(
                &mut block,
                rec_pos + PEAK_LOC2_BACKGROUND_SIGMA,
                p.background_sigma,
            )?;
            write_cam_longword(&mut block, rec_pos + PEAK_LOC2_UNKNOWN_LONGWORD, 1)?;

            let mut multiplet_index = 0usize;
            let mut multiplet_count = 0usize;
            for (j, o) in self.write_peaks.iter().enumerate() {
                if clamp_peak_channel(o.left_channel) != left
                    || clamp_peak_channel(o.right_channel) != right
                {
                    continue;
                }
                if j < i {
                    multiplet_index += 1;
                }
                multiplet_count += 1;
            }

            let in_multiplet = multiplet_count > 1;
            block[rec_pos + PEAK_LOC2_MULTIPLET_FLAG] = if in_multiplet { 0xD8 } else { 0x10 };
            if in_multiplet {
                block[rec_pos + PEAK_LOC2_MULTIPLET_INDEX] = multiplet_index.min(0xFF) as u8;
                block[rec_pos + PEAK_LOC2_MULTIPLET_FLAG2] = 0x03;
            }

            write_cam_bytes(
                &mut block,
                rec_pos + PEAK_LOC2_FIT_ENGINE_NAME,
                b"PANOLIN1S",
            )?;
        }

        Ok(block)
    }

    // Ported from: src/CAMIO.cpp:CAMIO::GenerateDispBlock
    fn generate_disp_block(&self, loc: usize) -> Result<Vec<u8>> {
        struct Region {
            left: u16,
            right: u16,
            num_peaks: u16,
        }

        let mut regions: Vec<Region> = Vec::new();
        for p in &self.write_peaks {
            let left = clamp_peak_channel(p.left_channel);
            let right = clamp_peak_channel(p.right_channel);
            if let Some(existing) = regions
                .iter_mut()
                .find(|r| r.left == left && r.right == right)
            {
                existing.num_peaks = existing.num_peaks.saturating_add(1);
            } else {
                regions.push(Region {
                    left,
                    right,
                    num_peaks: 1,
                });
            }
        }

        if regions.len() > usize::from(u16::MAX) {
            return Err(SpecUtilsError::SpecFile(format!(
                "GenerateDispBlock: too many regions ({})",
                regions.len()
            )));
        }

        let num_regions = regions.len() as u16;
        let rec_start = BLOCK_HEADER_SIZE + usize::from(Self::DISP_REC_OFFSET);
        let used_size = rec_start + usize::from(Self::DISP_REC_SIZE) * usize::from(num_regions);
        let block_size = Self::GENIE_DISP_BLOCK_SIZE.max(used_size.div_ceil(0x200) * 0x200);

        let mut block = vec![0u8; block_size];
        let header = self.generate_block_header(CamBlock::Disp, loc, num_regions, 0, 0, true)?;
        if header.len() > block.len() {
            return Err(SpecUtilsError::SpecFile(
                "GenerateDispBlock: header larger than block".to_owned(),
            ));
        }
        block[..header.len()].copy_from_slice(&header);

        for (i, r) in regions.iter().enumerate() {
            let rec_pos = rec_start + i * usize::from(Self::DISP_REC_SIZE);
            if rec_pos + usize::from(Self::DISP_REC_SIZE) > block.len() {
                return Err(SpecUtilsError::SpecFile(
                    "GenerateDispBlock: record destination out of bounds".to_owned(),
                ));
            }
            write_cam_word(&mut block, rec_pos, Self::DISP_REC_SIZE)?;
            block[rec_pos + 0x02] = 0x01;
            block[rec_pos + 0x03] = r.num_peaks.min(0xFF) as u8;
            write_cam_word(&mut block, rec_pos + 0x04, r.left)?;
            write_cam_word(&mut block, rec_pos + 0x06, r.right)?;
        }

        Ok(block)
    }

    // Ported from: src/CAMIO.cpp:CAMIO::GenerateNuclide
    fn generate_nuclide(nuclide: &Nuclide, line_nums: &[u16]) -> Result<Vec<u8>> {
        if line_nums.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "GenerateNuclide: lineNums must not be empty".to_owned(),
            ));
        }

        let num_lines = line_nums.len();
        let nuc_rec_size = usize::from(RECORD_SIZE_NUCL);
        let size_field = (num_lines - 1) * 3 + nuc_rec_size + 0x03;
        if size_field > usize::from(u16::MAX) {
            return Err(SpecUtilsError::SpecFile(format!(
                "GenerateNuclide: too many lines for one nuclide ({num_lines}); the record size field is only 16 bits."
            )));
        }

        let mut nuc = vec![0u8; nuc_rec_size + num_lines * 3];
        nuc[0] = (size_field & 0xFF) as u8;
        nuc[1] = ((size_field >> 8) & 0xFF) as u8;
        nuc[2] = 0x01;
        nuc[0x5F] = 0x01;

        write_cam_duration(&mut nuc, NUCL_LOC_HALF_LIFE, nuclide.half_life)?;
        write_cam_duration(
            &mut nuc,
            NUCL_LOC_HALF_LIFE_UNC,
            nuclide.half_life_uncertainty,
        )?;
        write_cam_double(&mut nuc, NUCL_LOC_MEAN_ACTIVITY, nuclide.activity)?;
        write_cam_double(&mut nuc, NUCL_LOC_MEAN_ACTIVITY_UNC, nuclide.activity_unc)?;
        write_cam_double(&mut nuc, NUCL_LOC_MDA, nuclide.mda)?;

        let name_bytes = nuclide.name.as_bytes();
        let mut padded_name = [b' '; 8];
        let name_len = name_bytes.len().min(8);
        padded_name[..name_len].copy_from_slice(&name_bytes[..name_len]);
        write_cam_bytes(&mut nuc, NUCL_LOC_NAME, &padded_name)?;

        let unit_upper = nuclide.half_life_unit.to_ascii_uppercase();
        let unit_bytes = unit_upper.as_bytes();
        let mut padded_unit = [b' '; 2];
        let unit_len = unit_bytes.len().min(2);
        padded_unit[..unit_len].copy_from_slice(&unit_bytes[..unit_len]);
        write_cam_bytes(&mut nuc, NUCL_LOC_HALF_LIFE_UNIT, &padded_unit)?;

        for (i, &line_num) in line_nums.iter().enumerate() {
            let offset = nuc_rec_size + i * NUCLIDE_LINE_SIZE;
            if offset + 3 > nuc.len() {
                return Err(SpecUtilsError::SpecFile(format!(
                    "GenerateNuclide: line number destination out of bounds at index {i}"
                )));
            }
            nuc[offset] = 0x01;
            nuc[offset + 1..offset + 3].copy_from_slice(&line_num.to_le_bytes());
        }

        Ok(nuc)
    }

    // Ported from: src/CAMIO.cpp:CAMIO::AddLinesToNuclide
    fn add_lines_to_nuclide(nuc: &[u8], line_nums: &[u8]) -> Vec<u8> {
        let mut result = nuc.to_vec();
        if line_nums.is_empty() || result.is_empty() {
            return result;
        }
        let num_lines = line_nums.len() as u32;
        result[0] = (num_lines
            .wrapping_sub(1)
            .wrapping_mul(NUCLIDE_LINE_SIZE as u32)
            .wrapping_add(u32::from(RECORD_SIZE_NUCL))
            .wrapping_add(NUCLIDE_LINE_SIZE as u32)) as u8;

        let mut sorted = line_nums.to_vec();
        sorted.sort_unstable();
        for line_idx in sorted {
            result.push(0x01);
            result.push(line_idx);
            result.push(0x00);
        }
        result
    }

    // Ported from: src/CAMIO.cpp:CAMIO::GenerateLine
    fn generate_line(t_line: &Line) -> Result<Vec<u8>> {
        let mut line = vec![0u8; usize::from(RECORD_SIZE_NLINES)];
        line[0] = 0x01;

        write_cam_float(&mut line, LINE_LOC_ENERGY, t_line.energy)?;
        write_cam_float(&mut line, LINE_LOC_ENERGY_UNC, t_line.energy_uncertainty)?;
        write_cam_float(&mut line, LINE_LOC_ABUNDANCE, t_line.abundance)?;
        write_cam_float(
            &mut line,
            LINE_LOC_ABUNDANCE_UNC,
            t_line.abundance_uncertainty,
        )?;

        write_cam_double(&mut line, LINE_LOC_ACTIVITY, t_line.line_activity)?;
        write_cam_double(
            &mut line,
            LINE_LOC_ACTIVITY_UNC,
            t_line.line_activity_uncertainty,
        )?;
        write_cam_float(&mut line, LINE_LOC_EFFICIENCY, t_line.line_efficiency)?;
        write_cam_float(
            &mut line,
            LINE_LOC_EFFICIENCY_UNC,
            t_line.line_efficiency_uncertainty,
        )?;
        write_cam_double(&mut line, LINE_LOC_MDA, t_line.line_mda)?;

        line[LINE_LOC_IS_KEY_LINE] = if t_line.is_key_line { 0x04 } else { 0x00 };
        line[LINE_LOC_NUCLIDE_INDEX] = t_line.nuclide_index as u8;
        line[LINE_LOC_NO_WEIGHT_MEAN] = if t_line.no_weight_mean { 0x02 } else { 0x00 };

        Ok(line)
    }

    // Ported from: src/CAMIO.cpp:CAMIO::GenerateBlock
    fn generate_block(
        &mut self,
        block: CamBlock,
        loc: usize,
        records: &[Vec<u8>],
        block_no: u16,
        has_common: bool,
    ) -> Result<Vec<u8>> {
        match block {
            CamBlock::Acqp => {
                let mut acqp_head = self.generate_block_header(block, loc, 1, 1, 0, false)?;
                write_cam_bytes(&mut self.acqp_common, 0x80, b"PHA ")?;
                write_cam_byte(&mut self.acqp_common, 0x88, 0x04)?;
                write_cam_word(&mut self.acqp_common, 0x8D, 0x01)?;
                write_cam_word(&mut self.acqp_common, 0x91, 0x01)?;
                write_cam_word(&mut self.acqp_common, 0x55, 0x04)?;
                acqp_head.extend_from_slice(&self.acqp_common);
                return Ok(acqp_head);
            }
            CamBlock::Proc => {
                let mut proc_head = self.generate_block_header(block, loc, 1, 1, 0, false)?;
                proc_head.resize(proc_head.len() + 0x7D0, 0);
                return Ok(proc_head);
            }
            CamBlock::Samp => {
                let mut samp_head = self.generate_block_header(block, loc, 1, 1, 0, false)?;
                write_cam_float(&mut self.samp_common, 0x90, 1.0)?;
                samp_head.extend_from_slice(&self.samp_common);
                return Ok(samp_head);
            }
            CamBlock::Spec => {
                let mut data_head = self.generate_block_header(block, loc, 1, 1, 0, false)?;
                let offset = usize::from(read_u16(&data_head, 0x28)?);
                data_head.resize(data_head.len() + offset, 0);
                data_head.extend_from_slice(&self.spec_data);

                let declared_channels = usize::from(read_u16(&data_head, 0x2A)?);
                let declared_size =
                    usize::from(read_u16(&data_head, 0x10)?) + offset + declared_channels * 4;
                if data_head.len() < declared_size {
                    data_head.resize(declared_size, 0);
                }
                return Ok(data_head);
            }
            _ => {}
        }

        let block_size = if block == CamBlock::Nucl {
            BLOCK_SIZE_NUCL
        } else {
            BLOCK_SIZE_NLINES
        };

        let mut block_bytes = vec![0u8; block_size];
        let mut dest_index = BLOCK_HEADER_SIZE;

        if has_common {
            if block == CamBlock::Nucl {
                if BLOCK_HEADER_SIZE + NUCL_COMMON.len() > block_bytes.len() {
                    return Err(SpecUtilsError::SpecFile(
                        "GenerateBlock: nuclCommon destination out of bounds".to_owned(),
                    ));
                }
                block_bytes[BLOCK_HEADER_SIZE..BLOCK_HEADER_SIZE + NUCL_COMMON.len()]
                    .copy_from_slice(&NUCL_COMMON);
                dest_index += NUCL_COMMON.len();
            } else if block == CamBlock::Nlines {
                if BLOCK_HEADER_SIZE + NLINE_COMMON.len() > block_bytes.len() {
                    return Err(SpecUtilsError::SpecFile(
                        "GenerateBlock: nlineCommon destination out of bounds".to_owned(),
                    ));
                }
                block_bytes[BLOCK_HEADER_SIZE..BLOCK_HEADER_SIZE + NLINE_COMMON.len()]
                    .copy_from_slice(&NLINE_COMMON);
                dest_index += NLINE_COMMON.len();
            }
        }

        let mut total_rec = 0u16;
        let mut tot_rec_lines = 0u16;

        for rec in records {
            if dest_index + rec.len() >= block_size {
                break;
            }
            block_bytes[dest_index..dest_index + rec.len()].copy_from_slice(rec);
            dest_index += rec.len();
            total_rec = total_rec.wrapping_add(1);
            if block == CamBlock::Nucl {
                tot_rec_lines = tot_rec_lines.wrapping_add(Self::get_num_lines(rec)?);
            }
        }

        let header =
            self.generate_block_header(block, loc, total_rec, tot_rec_lines, block_no, has_common)?;
        if header.len() > block_bytes.len() {
            return Err(SpecUtilsError::SpecFile(
                "GenerateBlock: header destination out of bounds".to_owned(),
            ));
        }
        block_bytes[..header.len()].copy_from_slice(&header);

        Ok(block_bytes)
    }

    // Ported from: src/CAMIO.cpp:CAMIO::GenerateBlockHeader
    fn generate_block_header(
        &self,
        block: CamBlock,
        loc: usize,
        num_rec: u16,
        num_lines: u16,
        block_num: u16,
        has_common: bool,
    ) -> Result<Vec<u8>> {
        let mut header = vec![0u8; BLOCK_HEADER_SIZE];
        let block_rec: u16 = if block_num >= 1 {
            block_num.wrapping_add(4)
        } else {
            0
        };

        let mut values: [u16; 20] = [
            0x0100,                 // 0x04
            BLOCK_SIZE_ACQP as u16, // 0x06
            0x0000,                 // 0x08
            0x0000,                 // 0x0E
            SEC_HEADER_LENGTH,      // 0x10
            0x0000,                 // 0x12
            0x0000,                 // 0x14
            0x0000,                 // 0x16
            0x0000,                 // 0x18
            0x003C,                 // 0x1A
            0x0000,                 // 0x1C
            num_rec,                // 0x1E
            RECORD_SIZE_ACQP,       // 0x20
            0x02EA,                 // 0x22
            0x01FB,                 // 0x24
            0x0019,                 // 0x26
            0x03E6,                 // 0x28
            0x0009,                 // 0x2A
            0x0000,                 // 0x2C
            SEC_HEADER_LENGTH
                .wrapping_add(num_rec.wrapping_mul(RECORD_SIZE_ACQP))
                .wrapping_add(0x02EA), // 0x2E
        ];

        match block {
            CamBlock::Acqp
            | CamBlock::EnergyCalMethod
            | CamBlock::EnergyCalMethod2
            | CamBlock::AnalysisSequence
            | CamBlock::KEdgeConfig
            | CamBlock::EmbeddedFile => {}

            CamBlock::Disp => {
                values[0] = 0x0500;
                values[5] = 0xF628;
                values[6] = 0x000C;
                values[7] = 0x1200;
                values[11] = num_rec;
                values[12] = Self::DISP_REC_SIZE;
                values[13] = Self::DISP_REC_OFFSET;
                values[14] = 0x7FFF;
                values[15] = 0x0000;
                values[16] = 0x0002;
                values[17] = 0x000C;

                let used_size = u32::from(values[4])
                    + u32::from(Self::DISP_REC_OFFSET)
                    + u32::from(Self::DISP_REC_SIZE) * u32::from(num_rec);
                let total_size =
                    (Self::GENIE_DISP_BLOCK_SIZE as u32).max(used_size.div_ceil(0x200) * 0x200);
                values[1] = (total_size & 0xFFFF) as u16;
                values[2] = ((total_size >> 16) & 0xFFFF) as u16;
                values[19] = used_size.min(0xFFFF) as u16;
            }

            CamBlock::Peak => {
                const REC_OFFSET_PEAK: u16 = 0x00F3;
                let rec_size_peak = RECORD_SIZE_PEAK;

                values[0] = 0x0500;
                values[3] = 0x1400;
                values[5] = 0xF890;
                values[6] = 0x000D;
                values[7] = 0x2400;
                values[11] = num_rec;
                values[12] = rec_size_peak;
                values[13] = REC_OFFSET_PEAK;
                values[14] = 0x7FFF;
                values[15] = 0x0000;
                values[16] = 0x7FFF;
                values[17] = 0x0000;

                let used_size = u32::from(values[4])
                    + u32::from(REC_OFFSET_PEAK)
                    + u32::from(rec_size_peak) * u32::from(num_rec);
                let total_size =
                    (Self::GENIE_PEAK_BLOCK_SIZE as u32).max(used_size.div_ceil(0x200) * 0x200);
                values[1] = (total_size & 0xFFFF) as u16;
                values[2] = ((total_size >> 16) & 0xFFFF) as u16;
                values[19] = used_size.min(0xFFFF) as u16;
            }

            CamBlock::Geom => {
                let ent_offset_geom = Self::GEOM_ENT_OFFSET;
                let ent_size_geom = Self::GEOM_ENT_SIZE;
                let rec_offset_geom = Self::GEOM_REC_OFFSET;
                let num_points_geom = num_lines;

                values[0] = 0x0500;
                values[6] = 0x000D;
                values[7] = 0x2400;
                values[11] = 1;
                values[12] = Self::GEOM_REC_SIZE;
                values[13] = rec_offset_geom;
                values[14] = 0x7FFF;
                values[15] = 0x0000;
                values[16] = ent_offset_geom;
                values[17] = ent_size_geom;

                let used_size = u32::from(values[4])
                    + u32::from(rec_offset_geom)
                    + u32::from(ent_offset_geom)
                    + u32::from(ent_size_geom) * u32::from(num_points_geom);
                let record_end = u32::from(values[4])
                    + u32::from(rec_offset_geom)
                    + u32::from(Self::GEOM_REC_SIZE);
                let total_size = used_size.max(record_end).div_ceil(0x200) * 0x200;

                values[1] = (total_size & 0xFFFF) as u16;
                values[2] = ((total_size >> 16) & 0xFFFF) as u16;
                values[19] = used_size.min(0xFFFF) as u16;
            }

            CamBlock::Proc => {
                values[0] = 0x0100;
                values[1] = BLOCK_SIZE_PROC as u16;
                values[5] = 0x1C90;
                values[6] = 0x000E;
                values[7] = 0xBE00;
                values[8] = 0x0001;
                values[11] = 0x0000;
                values[12] = 0x0000;
                values[13] = 0x7FFF;
                values[14] = 0x7FFF;
                values[15] = 0x0000;
                values[16] = 0x7FFF;
                values[17] = 0x0000;
                values[19] = 0x0800;
            }

            CamBlock::Nucl => {
                values[0] = if has_common { 0x0500 } else { 0x0700 };
                values[1] = BLOCK_SIZE_NUCL as u16;
                values[3] = 0x2800_u16.wrapping_add(block_rec);
                values[5] = 0x5E90;
                values[6] = 0x0010;
                values[7] = 0x4800;
                values[12] = RECORD_SIZE_NUCL;
                values[13] = 0x0401;
                values[14] = 0x7FFF;
                values[15] = 0x0000;
                values[16] = 0x0239;
                values[17] = 0x0003;
                values[19] = values[4]
                    .wrapping_add(values[11].wrapping_mul(values[12]))
                    .wrapping_add(if has_common { values[13] } else { 0 })
                    .wrapping_add(values[17])
                    .wrapping_add(num_lines.wrapping_sub(1).wrapping_mul(3));
            }

            CamBlock::Nlines => {
                values[0] = if has_common { 0x0500 } else { 0x0700 };
                values[1] = BLOCK_SIZE_NLINES as u16;
                values[3] = 0x2800_u16.wrapping_add(block_rec);
                values[5] = 0x2290;
                values[6] = 0x0015;
                values[7] = 0x1200;
                values[12] = RECORD_SIZE_NLINES;
                values[13] = 0x0018;
                values[14] = 0x7FFF;
                values[15] = 0x0000;
                values[16] = 0x7FFF;
                values[17] = 0x0000;
                values[19] = values[4]
                    .wrapping_add(values[11].wrapping_mul(values[12]))
                    .wrapping_add(if has_common { values[13] } else { 0 })
                    .wrapping_add(values[17]);
            }

            CamBlock::Samp => {
                values[0] = 0x0500;
                values[1] = BLOCK_SIZE_SAMP as u16;
                values[11] = 0x0000;
                values[12] = 0x0000;
                values[13] = 0x7FFF;
                values[14] = 0x7FFF;
                values[15] = 0x0000;
                values[16] = 0x7FFF;
                values[17] = 0x0000;
                values[19] = 0x0A00;
            }

            CamBlock::Spec => {
                values[0] = 0x0500;
                values[1] = 0x0000;
                values[12] = 0x0004;
                values[11] = 0x0000;
                values[13] = 0x0000;
                values[14] = 0x0000;
                values[15] = 0x0000;
                values[16] = 0x01D0;
                values[17] = 0x0000;
                values[19] = 0x0001;

                let mut rounded: u32 = 0x200;
                while rounded < self.num_channels && rounded < 0x8000 {
                    rounded <<= 1;
                }
                if rounded < self.num_channels {
                    rounded = self.num_channels;
                }
                values[17] = (rounded & 0xFFFF) as u16;

                let spec_block_size = u32::from(values[4])
                    + u32::from(values[16])
                    + u32::from(values[17]) * u32::from(values[12]);
                values[1] = (spec_block_size & 0xFFFF) as u16;
                values[2] = ((spec_block_size >> 16) & 0xFFFF) as u16;
            }
        }

        let block_code = block.as_u32();
        header[0x00..0x04].copy_from_slice(&block_code.to_le_bytes());
        header[0x0A..0x0E].copy_from_slice(&(loc as u32).to_le_bytes());

        let mut header_index = 0x04usize;
        for &val in &values {
            if header_index == 0x0A {
                header_index += 0x04;
            }
            if header_index + 2 > header.len() {
                return Err(SpecUtilsError::SpecFile(format!(
                    "GenerateBlockHeader: value destination out of bounds (headerIndex={header_index})"
                )));
            }
            header[header_index..header_index + 2].copy_from_slice(&val.to_le_bytes());
            header_index += 0x02;
        }

        Ok(header)
    }

    // Ported from: src/CAMIO.cpp:CAMIO::GetNumLines
    fn get_num_lines(nucl_record: &[u8]) -> Result<u16> {
        let base_size = usize::from(RECORD_SIZE_NUCL);
        if nucl_record.len() < base_size {
            return Err(SpecUtilsError::SpecFile(
                "There are no Lines associated with this record".to_owned(),
            ));
        }
        Ok(((nucl_record.len() - base_size) / 3) as u16)
    }

    // Ported from: src/CAMIO.cpp:CAMIO::ComputeUncertainty
    fn compute_uncertainty(value: f32) -> f32 {
        let val_str = format!("{value:.6e}");
        let bytes = val_str.as_bytes();

        let mut index = 0usize;
        let mut exp_pos: Option<usize> = None;
        for (i, &ch) in bytes.iter().enumerate().skip(1) {
            if ch == b'E' || ch == b'e' {
                exp_pos = Some(i);
                break;
            }
            if ch != b'0' {
                index = i;
            }
        }

        let power = exp_pos
            .and_then(|pos| val_str.get(pos + 1..))
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0);

        if index == 0 {
            index = (power as usize).wrapping_add(1);
        }

        5.0_f32 * 10.0_f32.powi(power.wrapping_sub(index as i32))
    }

    // Ported from: src/CAMIO.cpp:CAMIO::AssignKeyLines
    fn assign_key_lines(&mut self) -> Result<()> {
        for n in 0..self.nucs.len() {
            let mut already_assigned = false;
            for line in &self.lines {
                let nuc_index = usize::from(read_u16(line, LINE_LOC_NUCLIDE_INDEX)?);
                if nuc_index.checked_sub(1) == Some(n) && line[LINE_LOC_IS_KEY_LINE] == 0x04 {
                    already_assigned = true;
                    break;
                }
            }
            if already_assigned {
                continue;
            }

            let no_line = self.lines.len();
            let mut largest_score_index = no_line;
            let mut last_index = no_line;
            let mut num_nucs = 0usize;
            let mut key_score = 0.0_f32;

            for (l, line) in self.lines.iter().enumerate() {
                let nuc_index = usize::from(read_u16(line, LINE_LOC_NUCLIDE_INDEX)?);
                if nuc_index.checked_sub(1) == Some(n) {
                    num_nucs += 1;
                    let abundance = read_cam_float(line, LINE_LOC_ABUNDANCE)?;
                    let energy = read_cam_float(line, LINE_LOC_ENERGY)?;
                    let score = energy / 1000.0 + abundance / 10.0;
                    if score > key_score {
                        key_score = score;
                        last_index = largest_score_index;
                        largest_score_index = l;
                    }
                }
            }

            if largest_score_index > 0 && largest_score_index + 1 < self.lines.len() && num_nucs > 1
            {
                let lower_e =
                    read_cam_float(&self.lines[largest_score_index - 1], LINE_LOC_ENERGY)?;
                let higher_e =
                    read_cam_float(&self.lines[largest_score_index + 1], LINE_LOC_ENERGY)?;
                let score_e = read_cam_float(&self.lines[largest_score_index], LINE_LOC_ENERGY)?;

                if last_index != no_line
                    && (lower_e >= (score_e - self.key_line_intf_limit)
                        || higher_e <= (score_e + self.key_line_intf_limit))
                {
                    largest_score_index = last_index;
                }
            }

            if largest_score_index == no_line {
                continue;
            }

            self.lines[largest_score_index][LINE_LOC_IS_KEY_LINE] = 0x04;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_le_u16(data: &mut [u8], off: usize, val: u16) {
        data[off..off + 2].copy_from_slice(&val.to_le_bytes());
    }

    fn write_le_u32(data: &mut [u8], off: usize, val: u32) {
        data[off..off + 4].copy_from_slice(&val.to_le_bytes());
    }

    #[test]
    fn vax_float_and_double_roundtrip() {
        for &v in &[0.0_f32, 1.0, -1.0, 0.035, 661.657, -7.0, 12345.625, 1.0e-6] {
            let vax = ieee_to_vax_f32(v);
            let back = vax_to_ieee_f32(vax);
            assert!((back - v).abs() <= v.abs() * 1e-6 + 1e-12);
        }
        // Known CAM float for 1.0: IEEE 4.0 is 0x40800000 -> LE [00, 00, 80, 40] -> swapped [80, 40, 00, 00]
        assert_eq!(ieee_to_vax_f32(1.0), [0x80, 0x40, 0x00, 0x00]);
        assert_eq!(vax_to_ieee_f32([0x80, 0x40, 0x00, 0x00]), 1.0);

        for &d in &[0.0_f64, 1.0, -122.4194, 37.7749, 1e12, -1e-9] {
            let vax = ieee_to_vax_f64(d);
            let back = vax_to_ieee_f64(vax);
            assert!((back - d).abs() <= d.abs() * 1e-14 + 1e-18);
        }
    }

    #[test]
    fn cam_datetime_and_duration_roundtrip() -> Result<()> {
        let Some(tp) = TimePoint::from_ymd_hms_micro(2023, 5, 17, 14, 22, 33, 456_789) else {
            return Err(SpecUtilsError::SpecFile("bad test date".to_owned()));
        };
        let encoded = time_point_to_cam_datetime(tp)?;
        assert_eq!(cam_datetime_to_time_point(encoded), tp);
        assert_eq!(cam_datetime_to_time_point([0u8; 8]), TimePoint::ZERO);
        assert!(time_point_to_cam_datetime(TimePoint::ZERO).is_err());

        for &dur in &[0.0_f32, 1.5, 300.0, 86400.0, 30.07 * 31_557_600.0] {
            let bytes = seconds_to_cam_duration(dur);
            let back = cam_duration_to_seconds(bytes);
            assert!((back - dur).abs() <= dur.abs() * 1e-5 + 1e-4);
        }

        // Very long duration (> i64::MAX / 1e7 seconds) -> years flag 0x80
        let long_years = 1.0e13_f32;
        let bytes = seconds_to_cam_duration(long_years);
        assert_eq!(bytes[7], 0x80);
        let back = cam_duration_to_seconds(bytes);
        assert!((back - long_years).abs() / long_years < 1e-4);

        // Extremely long duration (> i32::MAX years) -> million-years flags 0x80 + 0x01
        let huge_dur = 1.0e20_f32;
        let huge_bytes = seconds_to_cam_duration(huge_dur);
        assert_eq!(huge_bytes[7], 0x80);
        assert_eq!(huge_bytes[4], 0x01);
        let huge_back = cam_duration_to_seconds(huge_bytes);
        assert!((huge_back - huge_dur).abs() / huge_dur < 1e-4);

        Ok(())
    }

    fn make_cam_geometry_security_test_input(
        entry_size: u16,
        record_size: u16,
        records: u16,
    ) -> Vec<u8> {
        let block_pos = 0x800usize;
        let data_size = block_pos + 0x30 + usize::from(record_size) * usize::from(records);
        let mut data = vec![0u8; data_size.max(0x600)];

        write_le_u32(&mut data, 0x70, CamBlock::Geom.as_u32());
        write_le_u32(&mut data, 0x70 + 0x0A, block_pos as u32);
        write_le_u16(&mut data, block_pos + 0x04, 0x0700);
        write_le_u16(&mut data, block_pos + 0x10, 0x0030);
        write_le_u16(&mut data, block_pos + 0x1E, records);
        write_le_u16(&mut data, block_pos + 0x20, record_size);
        write_le_u16(&mut data, block_pos + 0x28, 0);
        write_le_u16(&mut data, block_pos + 0x2A, entry_size);
        data[block_pos + 0x30] = 1;
        data
    }

    #[test]
    fn cam_geometry_rejects_non_advancing_and_undersized_entries() -> Result<()> {
        for entry_size in [0u16, 12u16] {
            let mut reader = Camio::new();
            reader.read_file(&make_cam_geometry_security_test_input(entry_size, 64, 1))?;
            assert!(reader.get_efficiency_points().is_err());
        }

        let mut excessive_reader = Camio::new();
        let entry_size = 13u16;
        let record_size = u16::MAX;
        let records = 27u16;
        let mut excessive_input =
            make_cam_geometry_security_test_input(entry_size, record_size, records);
        let first_record = 0x800 + 0x30;
        for record in 0..usize::from(records) {
            let start = first_record + record * usize::from(record_size);
            let end = start + usize::from(record_size);
            let mut location = start;
            while location + usize::from(entry_size) <= end {
                excessive_input[location] = (record + 1) as u8;
                location += usize::from(entry_size);
            }
        }
        excessive_reader.read_file(&excessive_input)?;
        assert!(excessive_reader.get_efficiency_points().is_err());
        // Transactional: second call must still fail rather than return partial points.
        assert!(excessive_reader.get_efficiency_points().is_err());
        Ok(())
    }

    #[test]
    fn cam_energy_calibration_clamped_to_four_coefficients() -> Result<()> {
        let four_coefs = [1.0_f32, 3.0, 0.001, 0.0];
        let mut ten_coefs = four_coefs.to_vec();
        ten_coefs.resize(10, 9.0);

        let write_file = |coefs: &[f32]| -> Result<Vec<u8>> {
            let mut writer = Camio::new();
            writer.add_energy_calibration(coefs)?;
            writer.add_spectrum_u32(&vec![5u32; 128])?;
            Ok(writer.create_cam_file()?.to_vec())
        };

        let baseline = write_file(&four_coefs)?;
        let excessive = write_file(&ten_coefs)?;

        let count_occ = |data: &[u8], needle: &[u8]| -> usize {
            data.windows(needle.len()).filter(|w| *w == needle).count()
        };
        assert_eq!(count_occ(&baseline, b"keV"), 1);
        assert_eq!(count_occ(&excessive, b"keV"), 1);

        let acqp_count_word = |data: &[u8]| -> Result<u16> {
            for i in 0..28 {
                let block_id = read_u32(data, 0x70 + i * 0x30)?;
                if block_id != CamBlock::Acqp.as_u32() {
                    continue;
                }
                let block_pos = read_u32(data, 0x70 + i * 0x30 + 0x0A)? as usize;
                let head_size = usize::from(read_u16(data, block_pos + 0x10)?);
                return read_u16(data, block_pos + head_size + 0x46C);
            }
            Ok(0xFFFF)
        };

        assert_eq!(acqp_count_word(&baseline)?, 4);
        assert_eq!(acqp_count_word(&excessive)?, 4);

        let mut reader = Camio::new();
        reader.read_file(&excessive)?;
        assert_eq!(reader.get_energy_calibration()?.len(), 4);
        Ok(())
    }

    #[test]
    fn cam_spectrum_roundtrips_any_channel_count() -> Result<()> {
        for &nchannel in &[
            1usize, 100, 256, 300, 511, 512, 600, 1000, 5000, 16384, 40000, 65535,
        ] {
            let counts: Vec<u32> = (0..nchannel).map(|i| (i + 1) as u32).collect();
            let mut writer = Camio::new();
            writer.add_energy_calibration(&[0.0, 3.0])?;
            writer.add_spectrum_u32(&counts)?;
            let data = writer.create_cam_file()?.to_vec();

            let mut reader = Camio::new();
            reader.read_file(&data)?;
            assert_eq!(reader.get_num_channels_from_acqp() as usize, nchannel);
            assert_eq!(reader.get_spectrum()?, counts.as_slice());
        }

        let mut writer = Camio::new();
        assert!(writer.add_spectrum_u32(&vec![1u32; 65536]).is_err());

        // Pre-20261005 clobbered ACQP channel count low byte must not drop non-zero channels.
        let mut old_writer = Camio::new();
        old_writer.add_spectrum_u32(&vec![7u32; 1000])?;
        let mut old_file = old_writer.create_cam_file()?.to_vec();
        for i in 0..28 {
            let block_id = read_u32(&old_file, 0x70 + i * 0x30)?;
            if block_id != CamBlock::Acqp.as_u32() {
                continue;
            }
            let block_pos = read_u32(&old_file, 0x70 + i * 0x30 + 0x0A)? as usize;
            let head_size = usize::from(read_u16(&old_file, block_pos + 0x10)?);
            old_file[block_pos + head_size + 0x89] = 0; // 1000 -> 768
            break;
        }
        let mut old_reader = Camio::new();
        old_reader.read_file(&old_file)?;
        assert_eq!(old_reader.get_num_channels_from_acqp(), 768);
        let old_spec = old_reader.get_spectrum()?;
        assert_eq!(old_spec.len(), 1024);
        assert_eq!(&old_spec[..1000], vec![7u32; 1000].as_slice());
        Ok(())
    }

    #[test]
    fn cam_directory_entries_past_28_are_read() -> Result<()> {
        let counts: Vec<u32> = (0..1024).map(|i| (i % 17) as u32).collect();
        let mut writer = Camio::new();
        writer.add_energy_calibration(&[0.0, 3.0])?;
        writer.add_real_time(100.0)?;
        writer.add_live_time(99.0)?;
        writer.add_spectrum_u32(&counts)?;
        let data = writer.create_cam_file()?.to_vec();

        let mut spec_slot = 40usize;
        for i in 0..28 {
            if read_u32(&data, 0x70 + i * 0x30)? == CamBlock::Spec.as_u32() {
                spec_slot = i;
                break;
            }
        }
        assert!(spec_slot < 28);

        for new_slot in [29usize, 39usize] {
            let mut moved = data.clone();
            assert_eq!(read_u32(&moved, 0x70 + new_slot * 0x30)?, 0);
            let src_start = 0x70 + spec_slot * 0x30;
            let dst_start = 0x70 + new_slot * 0x30;
            let entry = data[src_start..src_start + 0x30].to_vec();
            moved[dst_start..dst_start + 0x30].copy_from_slice(&entry);
            moved[src_start..src_start + 0x30].fill(0);

            let mut reader = Camio::new();
            reader.read_file(&moved)?;
            assert_eq!(reader.get_spectrum()?, counts.as_slice());
        }
        Ok(())
    }

    #[test]
    fn cam_nuclide_library_peaks_efficiency_and_reuse() -> Result<()> {
        let mut cam = Camio::new();
        cam.add_detector_type("HPGe")?;
        cam.add_shape_calibration(0.85, 0.042)?;
        cam.add_low_tail_calibration(2.5, 0.001)?;
        cam.add_energy_calibration(&[-1.5, 0.5, 1.0e-6])?;

        // Nuclide library with multi-line nuclide and interference rollback test
        cam.add_line_and_nuclide(
            661.657, 85.1, "Cs-137", 30.07, "Y", false, -1.0, -1.0, -1.0, false,
        )?;
        cam.add_line_and_nuclide(
            1173.228, 99.85, "Co-60", 5.271, "Y", false, 0.01, 0.1, 0.01, false,
        )?;
        cam.add_line_and_nuclide(
            1332.492, 99.98, "Co-60", 5.271, "Y", false, 0.01, 0.1, 0.01, true,
        )?;

        cam.add_efficiency_model(EfficiencyModel::Empirical);
        cam.add_efficiency_point(81.0, 0.05, 0.002);
        cam.add_efficiency_point(661.7, 0.012, 0.0004);
        cam.add_efficiency_point(1332.5, 0.006, 0.0002);
        cam.add_efficiency_fit(&[-1.2, -0.7, 0.03], 1260.0, 1.15, "HPGe-1")?;

        let mut p1 = Peak::new(
            661.7,
            1326.0,
            0.05,
            1.9,
            Peak::NO_LOW_TAIL,
            50000.0,
            250.0,
            4000.0,
            120.0,
            500.0,
            0.5,
            1310,
            1342,
        );
        p1.efficiency = 0.012;
        p1.efficiency_uncertainty = 0.0004;
        p1.significance = 200.0;
        let p2 = Peak::new(
            1173.2,
            2349.0,
            0.08,
            2.3,
            Peak::NO_LOW_TAIL,
            20000.0,
            180.0,
            1500.0,
            90.0,
            200.0,
            0.9,
            2330,
            2380,
        );
        let p3 = Peak::new(
            1175.0,
            2353.0,
            0.12,
            2.3,
            Peak::NO_LOW_TAIL,
            5000.0,
            120.0,
            1500.0,
            90.0,
            50.0,
            2.4,
            2330,
            2380,
        );
        cam.add_peaks(&[p1, p2, p3]);

        let Some(tp) = TimePoint::from_ymd_hms_micro(2024, 3, 15, 8, 30, 0, 0) else {
            return Err(SpecUtilsError::SpecFile("bad test date".to_owned()));
        };
        cam.add_acquisition_time(tp)?;
        cam.add_real_time(120.0)?;
        cam.add_live_time(100.0)?;
        cam.add_sample_title("Full Feature Test")?;
        cam.add_gps_data_with_time(37.68, -121.70, 1.5, tp)?;
        cam.add_spectrum_u32(&vec![10u32; 4096])?;

        let bytes = cam.create_cam_file()?.to_vec();

        // Read everything back
        let mut reader = Camio::new();
        reader.read_file(&bytes)?;
        assert_eq!(reader.get_sample_title()?, "Full Feature Test");
        assert_eq!(reader.get_acquisition_time()?, tp);
        assert_eq!(reader.get_sample_time()?, tp);
        assert!((reader.get_real_time()? - 120.0).abs() < 1e-3);
        assert!((reader.get_live_time()? - 100.0).abs() < 1e-3);

        let shape = reader.get_shape_calibration()?;
        assert_eq!(shape.len(), 4);
        assert!((shape[0] - 0.85).abs() < 1e-4);
        assert!((shape[1] - 0.042).abs() < 1e-4);
        assert!((shape[2] - 2.5).abs() < 1e-4);
        assert!((shape[3] - 0.001).abs() < 1e-5);

        let ecal = reader.get_energy_calibration()?;
        assert!((ecal[0] - (-1.5)).abs() < 1e-4);
        assert!((ecal[1] - 0.5).abs() < 1e-4);

        let lines = reader.get_lines()?;
        assert_eq!(lines.len(), 3);
        assert!((lines[0].energy - 661.657).abs() < 1e-2);
        assert!(lines[0].is_key_line);
        assert!(!lines[1].is_key_line);
        assert!(lines[2].is_key_line); // explicit Co-60 key line preserved

        let nucs = reader.get_nuclides()?;
        assert_eq!(nucs.len(), 2);
        assert_eq!(nucs[0].name.trim(), "Cs-137");
        assert!((nucs[0].half_life - 30.07).abs() < 0.05);
        assert_eq!(nucs[1].name.trim(), "Co-60");
        assert!((nucs[1].half_life - 5.271).abs() < 0.01);

        let eff_pts = reader.get_efficiency_points()?.to_vec();
        assert_eq!(eff_pts.len(), 3);
        assert_eq!(reader.get_efficiency_model(), EfficiencyModel::Empirical);
        assert!((eff_pts[1].energy - 661.7).abs() < 1e-2);
        assert!((eff_pts[1].efficiency - 0.012).abs() < 1e-5);

        let peaks = reader.get_peaks()?;
        assert_eq!(peaks.len(), 3);
        assert!((peaks[0].energy - 661.7).abs() < 1e-2);
        assert_eq!(peaks[0].left_channel, 1310);
        assert_eq!(peaks[0].right_channel, 1342);
        assert_eq!(peaks[1].left_channel, 2330);
        assert_eq!(peaks[1].right_channel, 2380);
        assert_eq!(peaks[2].left_channel, 2330);
        assert_eq!(peaks[2].right_channel, 2380);

        let Some(gps) = reader.get_gps_data() else {
            return Err(SpecUtilsError::SpecFile("missing GPS".to_owned()));
        };
        assert!((gps.latitude - 37.68).abs() < 1e-6);
        assert!((gps.longitude - (-121.70)).abs() < 1e-6);
        assert!((gps.speed - 1.5).abs() < 1e-6);
        assert_eq!(gps.position_time, tp);

        // Reuse the same Camio instance for a minimal file: must not inherit previous state.
        cam.add_energy_calibration(&[0.0, 2.0])?;
        cam.add_spectrum_u32(&vec![1u32; 512])?;
        let bytes2 = cam.create_cam_file()?.to_vec();
        let mut reader2 = Camio::new();
        reader2.read_file(&bytes2)?;
        assert!(reader2.get_sample_title()?.is_empty());
        assert!(reader2.get_gps_data().is_none());
        assert!(reader2.get_peaks().is_err());
        assert!(reader2.get_nuclides().is_err());
        assert!(reader2.get_efficiency_points().is_err());

        Ok(())
    }

    #[test]
    fn cam_multi_block_nlines_chaining() -> Result<()> {
        let mut cam = Camio::new();
        // NLINE block holds ~126 lines (0x4200 - 0x30 - 0x18 = 16824; 16824 / 0x85 = 126).
        // Adding 150 lines forces two chained NLINES blocks with byte 0x0E patched.
        for i in 0..150 {
            let energy = 50.0 + (i as f32) * 10.0;
            cam.add_line_and_nuclide(
                energy, 10.0, "Eu-152", 13.517, "Y", false, 0.05, 0.1, 0.01, false,
            )?;
        }
        cam.add_energy_calibration(&[0.0, 1.0])?;
        cam.add_spectrum_u32(&vec![2u32; 512])?;
        let bytes = cam.create_cam_file()?.to_vec();

        let mut reader = Camio::new();
        reader.read_file(&bytes)?;
        let lines = reader.get_lines()?;
        assert_eq!(lines.len(), 150);
        let nucs = reader.get_nuclides()?;
        assert_eq!(nucs.len(), 1);
        assert_eq!(nucs[0].name.trim(), "Eu-152");
        Ok(())
    }
}
