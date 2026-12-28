// Ported from: SpecUtils/SpecFile.h, src/SpecFile.cpp

use serde::{Deserialize, Serialize};

use crate::date_time::TimePoint;

/// Individual nuclide or dose-rate analysis result from a detector.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectorAnalysisResult {
    pub remark: String,
    pub nuclide: String,
    /// Activity in becquerels (`1.0 == 1 Bq`); negative if unset.
    pub activity: f64,
    pub nuclide_type: String,
    pub id_confidence: String,
    /// Distance in millimeters (`1.0 == 1 mm`); negative if unset.
    pub distance: f64,
    /// Dose rate in microsieverts per hour (`1.0 == 1 uSv/h`); negative if unset.
    pub dose_rate: f64,
    /// Real time in seconds; negative if unset.
    pub real_time: f64,
    pub detector: String,
}

impl Default for DetectorAnalysisResult {
    fn default() -> Self {
        Self::new()
    }
}

impl DetectorAnalysisResult {
    pub fn new() -> Self {
        Self {
            remark: String::new(),
            nuclide: String::new(),
            activity: -1.0,
            nuclide_type: String::new(),
            id_confidence: String::new(),
            distance: -1.0,
            dose_rate: -1.0,
            real_time: -1.0,
            detector: String::new(),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn is_empty(&self) -> bool {
        self.remark.is_empty()
            && self.nuclide.is_empty()
            && self.nuclide_type.is_empty()
            && self.id_confidence.is_empty()
            && self.dose_rate <= 0.0
            && self.activity <= 0.0
            && self.distance <= 0.0
    }
}

/// Detector analysis block (equivalent of N42-2012 `<AnalysisResults>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectorAnalysis {
    pub remarks: Vec<String>,
    pub algorithm_name: String,
    pub algorithm_component_versions: Vec<(String, String)>,
    pub algorithm_creator: String,
    pub algorithm_description: String,
    pub analysis_start_time: TimePoint,
    pub analysis_computation_duration: f64,
    pub algorithm_result_description: String,
    pub results: Vec<DetectorAnalysisResult>,
}

impl Default for DetectorAnalysis {
    fn default() -> Self {
        Self::new()
    }
}

impl DetectorAnalysis {
    pub fn new() -> Self {
        Self {
            remarks: Vec::new(),
            algorithm_name: String::new(),
            algorithm_component_versions: Vec::new(),
            algorithm_creator: String::new(),
            algorithm_description: String::new(),
            analysis_start_time: TimePoint::default(),
            analysis_computation_duration: 0.0,
            algorithm_result_description: String::new(),
            results: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn is_empty(&self) -> bool {
        self.remarks.is_empty()
            && self.algorithm_name.is_empty()
            && self.algorithm_component_versions.is_empty()
            && self.algorithm_creator.is_empty()
            && self.algorithm_description.is_empty()
            && self.algorithm_result_description.is_empty()
            && self.results.is_empty()
    }
}

/// Encoding of raw multimedia bytes stored in [`MultimediaData`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MultimediaEncodingType {
    #[default]
    BinaryUTF8,
    BinaryHex,
    BinaryBase64,
}

/// Multimedia data (e.g., images) included within a spectrum file (N42-2012 `<MultimediaData>`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MultimediaData {
    pub remark: String,
    pub descriptions: String,
    pub data: Vec<u8>,
    pub data_encoding: MultimediaEncodingType,
    pub capture_start_time: TimePoint,
    pub file_uri: String,
    pub mime_type: String,
}
