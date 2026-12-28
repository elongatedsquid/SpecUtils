#![forbid(unsafe_code)]
//! Pure-Rust port of Sandia SpecUtils for opening, manipulating, and exporting
//! radiation spectrum files.

pub mod async_pool;
pub mod camio;
pub mod cubic_spline;
#[cfg(feature = "d3-chart")]
pub mod d3_export;
pub mod date_time;
pub mod energy_calibration;
pub mod filesystem;
pub mod location;
pub mod parse_utils;
pub mod serial_to_detector_model;
pub mod spec_file;
pub mod string_algo;
#[cfg(feature = "uri-spectra")]
pub mod uri_lossy_spectrum;
#[cfg(feature = "uri-spectra")]
pub mod uri_spectrum;
pub mod xml_dom;

use thiserror::Error;

/// Unified error type returned by SpecUtils operations.
#[derive(Debug, Error)]
pub enum SpecUtilsError {
    /// Error in cubic spline construction or evaluation.
    #[error("{0}")]
    CubicSpline(String),

    /// Error parsing date/time or duration strings.
    #[error("{0}")]
    DateTime(String),

    /// Error in parsing utilities (remarks, dose units, binary reads).
    #[error("{0}")]
    Parse(String),

    /// Filesystem I/O or path error.
    #[error("{0}")]
    Filesystem(String),

    /// Error in energy calibration construction, validation, or rebinning.
    #[error("{0}")]
    EnergyCalibration(String),

    /// Error in XML parsing or serialization.
    #[error("{0}")]
    Xml(String),

    /// Error in spectrum file parsing, manipulation, or export.
    #[error("{0}")]
    SpecFile(String),

    /// Error in URI spectrum encoding/decoding.
    #[error("{0}")]
    UriSpectrum(String),

    /// Error in equality comparison (`equal_enough`).
    #[error("{0}")]
    EqualityCheck(String),

    /// Underlying I/O error.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Convenience result alias for SpecUtils operations.
pub type Result<T> = std::result::Result<T, SpecUtilsError>;
