// Ported from: SpecUtils/SpecFile.h, src/SpecFile.cpp

use crate::{Result, SpecUtilsError};

/// Enum used to specify which spectrum parsing function to call when opening a spectrum file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum ParserType {
    /// All N42-2006 like variants (aka ICD1), as well as some ICD2 variants.
    N42_2006 = 0,
    /// All N42-2012 like variants.
    N42_2012,
    /// ASCII or binary (both integer based and float based) SPC formats.
    Spc,
    /// Exploranium GR-130, GR-135 v1 or v2 binary formats.
    Exploranium,
    /// GADRAS PCF binary format.
    Pcf,
    /// ORTEC binary CHN file.
    Chn,
    /// The IAEA SPE ascii format; includes a number of vendor extensions.
    SpeIaea,
    /// Catch all for CSV, TSV, TXT and similar variants.
    TxtOrCsv,
    /// Canberra binary CNF format.
    Cnf,
    /// Tracs MPS binary format.
    TracsMps,
    /// Aram TXT and XML hybrid format.
    Aram,
    /// Spectroscopic Portal Monitor Daily File.
    SPMDailyFile,
    /// Amptek MCA text-ish based format.
    AmptekMca,
    /// MicroRaider XML based format.
    MicroRaider,
    /// RadiaCode/BecqMoni XML format.
    RadiaCode,
    /// SpectraLine (LSRM, Russia) family: .spe, .spex, .spef, .sps, .iec.
    SpectraLine,
    /// ORTEC list mode (.lis) from digiBASE(-E) detectors.
    OrtecListMode,
    /// TKA text based format.
    Tka,
    /// MultiAct binary format.
    MultiAct,
    /// PHD text based format.
    Phd,
    /// LabZY XML based files.
    Lzs,
    /// Scan Data XML.
    ScanDataXml,
    /// Bridgeport MCA-3000 JSON files.
    Json,
    /// CAEN Hexagon MCA gxml format.
    CaenHexagonGXml,
    /// ASPECT (NPC "Aspect", Dubna, Russia) binary .spc format.
    AspectSpc,
    /// GADRAS-lineage ASCII (.asc/.ASC) format.
    Asc,
    /// The URI defined format; e.g., from a QR-code.
    #[cfg(feature = "uri-spectra")]
    Uri,
    /// FastComTec MPANT ASCII (.mpa) format.
    Mpa,
    /// Automatically determine format.
    Auto,
}

/// Output format enum for `SpecFile::write` / `SpecFile::write_to_file`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum SaveSpectrumAsType {
    Txt = 0,
    Csv,
    Pcf,
    N42_2006,
    N42_2012,
    Chn,
    SpcBinaryInt,
    SpcBinaryFloat,
    SpcAscii,
    ExploraniumGr130v0,
    ExploraniumGr135v2,
    SpeIaea,
    Cnf,
    Tka,
    Asc,
    #[cfg(feature = "d3-chart")]
    HtmlD3,
    #[cfg(feature = "templates")]
    Template,
    #[cfg(feature = "uri-spectra")]
    Uri,
    NumTypes,
}

/// Enum to identify the detection system used to create data in a spectrum file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(i32)]
pub enum DetectorType {
    Exploranium = 0,
    IdentiFinder,
    IdentiFinderNG,
    IdentiFinderLaBr3,
    IdentiFinderTungsten,
    IdentiFinderR425NaI,
    IdentiFinderR425LaBr,
    IdentiFinderR500NaI,
    IdentiFinderR500LaBr,
    IdentiFinderUnknown,
    DetectiveUnknown,
    DetectiveEx,
    DetectiveEx100,
    DetectiveEx200,
    DetectiveX,
    SAIC8,
    Falcon5000,
    MicroDetective,
    MicroRaider,
    RadiaCodeCsI10,
    RadiaCodeCsI14,
    RadiaCodeGAGG10,
    Raysid,
    Interceptor,
    RadHunterNaI,
    RadHunterLaBr3,
    Rsi701,
    Rsi705,
    AvidRsi,
    OrtecRadEagleNai,
    OrtecRadEagleCeBr2Inch,
    OrtecRadEagleCeBr3Inch,
    OrtecRadEagleLaBr,
    Sam940LaBr3,
    Sam940,
    Sam945,
    Srpm210,
    RIIDEyeNaI,
    RIIDEyeLaBr,
    RadSeekerNaI,
    RadSeekerLaBr,
    VerifinderNaI,
    VerifinderLaBr,
    H3D400,
    KromekD3S,
    KromekD5,
    KromekGR1,
    Fulcrum,
    Fulcrum40h,
    Sam950,
    #[default]
    Unknown,
}

/// Reported occupancy status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(i32)]
pub enum OccupancyStatus {
    NotOccupied = 0,
    Occupied = 1,
    #[default]
    Unknown = 2,
}

/// Reported source type for a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(i32)]
pub enum SourceType {
    IntrinsicActivity = 0,
    Calibration = 1,
    Background = 2,
    Foreground = 3,
    #[default]
    Unknown = 4,
}

/// Detector quality status reported in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(i32)]
pub enum QualityStatus {
    Good = 0,
    Suspect = 1,
    Bad = 2,
    #[default]
    Missing = 3,
}

/// Spectrum display type (used by D3 plotting and InterSpec).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(i32)]
pub enum SpectrumType {
    Foreground = 0,
    SecondForeground = 1,
    Background = 2,
}

/// Bitmask flags describing derived-data properties of a [`Measurement`](super::Measurement).
pub mod derived_data_properties {
    pub const IS_DERIVED: u32 = 1 << 0;
    pub const ITEM_OF_INTEREST_SUM: u32 = 1 << 1;
    pub const USED_FOR_ANALYSIS: u32 = 1 << 2;
    pub const PROCESSED_FURTHER: u32 = 1 << 3;
    pub const BACKGROUND_SUBTRACTED: u32 = 1 << 4;
    pub const IS_BACKGROUND: u32 = 1 << 5;
    pub const SUM_OF_OTHER_DETECTORS: u32 = 1 << 6;
}

/// Bitmask flags for [`SpecFile::cleanup_after_load`](super::SpecFile::cleanup_after_load).
pub mod cleanup_flags {
    pub const STANDARD_CLEANUP: u32 = 0x0;
    pub const REBIN_TO_COMMON_BINNING: u32 = 0x1;
    pub const DONT_CHANGE_OR_REORDER_SAMPLES: u32 = 0x2;
    pub const REORDER_SAMPLES_BY_TIME: u32 = 0x4;
}

/// Internal property flags computed during `cleanup_after_load`.
pub mod measurement_properties {
    pub const PASSTHROUGH_OR_SEARCH_MODE: u32 = 1 << 0;
    pub const HAS_COMMON_BINNING: u32 = 1 << 1;
    pub const REBINNED_TO_COMMON_BINNING: u32 = 1 << 2;
    pub const ALL_SPECTRA_SAME_NUMBER_CHANNELS: u32 = 1 << 3;
    pub const NOT_TIME_SORTED_ORDER: u32 = 1 << 4;
    pub const NOT_SAMPLE_DETECTOR_TIME_SORTED: u32 = 1 << 5;
    pub const NOT_UNIQUE_SAMPLE_DETECTOR_NUMBERS: u32 = 1 << 6;
    pub const NON_DERIVED_DATA_MEASUREMENTS: u32 = 1 << 7;
    pub const DERIVED_DATA_MEASUREMENTS: u32 = 1 << 8;
}

/// Enum to indicate which derived-data variant to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DerivedVariantToKeep {
    NonDerived,
    Derived,
}

/// Enum specifying the binary SPC format type to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpcBinaryType {
    IntegerSpcType,
    FloatSpcType,
}

/// Returns human-readable description for a [`SpectrumType`].
pub fn spectrum_type_description(kind: SpectrumType) -> &'static str {
    match kind {
        SpectrumType::Foreground => "Foreground",
        SpectrumType::SecondForeground => "Secondary",
        SpectrumType::Background => "Background",
    }
}

/// Inverse of [`spectrum_type_description`].
pub fn spectrum_type_from_description(descrip: &str) -> Result<SpectrumType> {
    match descrip {
        "Foreground" => Ok(SpectrumType::Foreground),
        "Secondary" => Ok(SpectrumType::SecondForeground),
        "Background" => Ok(SpectrumType::Background),
        _ => Err(SpecUtilsError::SpecFile(format!(
            "spectrumTypeFromDescription(...): invalid descrip: {descrip}"
        ))),
    }
}

/// Returns suggested lowercase file name ending (without leading `.`) for `format`.
pub fn suggested_name_ending(format: SaveSpectrumAsType) -> &'static str {
    match format {
        SaveSpectrumAsType::Txt => "txt",
        SaveSpectrumAsType::Csv => "csv",
        SaveSpectrumAsType::Pcf => "pcf",
        SaveSpectrumAsType::N42_2006 | SaveSpectrumAsType::N42_2012 => "n42",
        SaveSpectrumAsType::Chn => "chn",
        SaveSpectrumAsType::SpcBinaryInt
        | SaveSpectrumAsType::SpcBinaryFloat
        | SaveSpectrumAsType::SpcAscii => "spc",
        SaveSpectrumAsType::ExploraniumGr130v0 | SaveSpectrumAsType::ExploraniumGr135v2 => "dat",
        SaveSpectrumAsType::SpeIaea => "spe",
        SaveSpectrumAsType::Cnf => "cnf",
        SaveSpectrumAsType::Tka => "tka",
        SaveSpectrumAsType::Asc => "asc",
        #[cfg(feature = "d3-chart")]
        SaveSpectrumAsType::HtmlD3 => "html",
        #[cfg(feature = "templates")]
        SaveSpectrumAsType::Template => "tmplt",
        #[cfg(feature = "uri-spectra")]
        SaveSpectrumAsType::Uri => "uri",
        SaveSpectrumAsType::NumTypes => "",
    }
}

/// Returns human-readable description for a [`SaveSpectrumAsType`].
pub fn save_format_description(format: SaveSpectrumAsType) -> &'static str {
    match format {
        SaveSpectrumAsType::Txt => "TXT",
        SaveSpectrumAsType::Csv => "CSV",
        SaveSpectrumAsType::Pcf => "PCF",
        SaveSpectrumAsType::N42_2006 => "2006 N42",
        SaveSpectrumAsType::N42_2012 => "2012 N42",
        SaveSpectrumAsType::Chn => "CHN",
        SaveSpectrumAsType::SpcBinaryInt => "Integer SPC",
        SaveSpectrumAsType::SpcBinaryFloat => "Float SPC",
        SaveSpectrumAsType::SpcAscii => "ASCII SPC",
        SaveSpectrumAsType::ExploraniumGr130v0 => "GR130 DAT",
        SaveSpectrumAsType::ExploraniumGr135v2 => "GR135v2 DAT",
        SaveSpectrumAsType::SpeIaea => "IAEA SPE",
        SaveSpectrumAsType::Cnf => "CNF",
        SaveSpectrumAsType::Tka => "TKA",
        SaveSpectrumAsType::Asc => "ASC",
        #[cfg(feature = "d3-chart")]
        SaveSpectrumAsType::HtmlD3 => "HTML",
        #[cfg(feature = "templates")]
        SaveSpectrumAsType::Template => "tmplt",
        #[cfg(feature = "uri-spectra")]
        SaveSpectrumAsType::Uri => "URI",
        SaveSpectrumAsType::NumTypes => "",
    }
}

/// Returns the InterSpec string name for a [`DetectorType`].
pub fn detector_type_to_string(det_type: DetectorType) -> &'static str {
    match det_type {
        DetectorType::Exploranium => "GR135",
        DetectorType::IdentiFinderNG => "IdentiFINDER-NG",
        DetectorType::IdentiFinder => "IdentiFINDER",
        DetectorType::IdentiFinderLaBr3 => "IdentiFINDER-LaBr3",
        DetectorType::IdentiFinderTungsten => "IdentiFINDER-T",
        DetectorType::IdentiFinderR500NaI => "IdentiFINDER-R500-NaI",
        DetectorType::IdentiFinderR425NaI => "IdentiFinder-R425-NaI",
        DetectorType::IdentiFinderR425LaBr => "IdentiFinder-R425-LaBr",
        DetectorType::IdentiFinderR500LaBr => "IdentiFINDER-R500-LaBr3",
        DetectorType::IdentiFinderUnknown => "IdentiFINDER-Unknown",
        DetectorType::DetectiveUnknown => "Detective",
        DetectorType::DetectiveEx => "Detective-EX",
        DetectorType::DetectiveEx100 => "Detective-EX100",
        DetectorType::DetectiveEx200 => "Detective-EX200",
        DetectorType::DetectiveX => "Detective X",
        DetectorType::SAIC8 => "SAIC8",
        DetectorType::Falcon5000 => "Falcon 5000",
        DetectorType::Unknown => "Unknown",
        DetectorType::MicroDetective => "MicroDetective",
        DetectorType::MicroRaider => "MicroRaider",
        DetectorType::RadiaCodeCsI10 => "RadiaCode-10X",
        DetectorType::RadiaCodeCsI14 => "RadiaCode-110",
        DetectorType::RadiaCodeGAGG10 => "RadiaCode-103G",
        DetectorType::Interceptor => "Interceptor",
        DetectorType::Sam940 => "SAM940",
        DetectorType::Sam945 => "SAM945",
        DetectorType::Srpm210 => "SRPM-210",
        DetectorType::RIIDEyeNaI => "RIIDEye-NaI",
        DetectorType::RIIDEyeLaBr => "RIIDEye-LaBr3",
        DetectorType::Sam940LaBr3 => "SAM940LaBr3",
        DetectorType::Rsi701 => "RS-701",
        DetectorType::RadHunterNaI => "RadHunterNaI",
        DetectorType::RadHunterLaBr3 => "RadHunterLaBr3",
        DetectorType::Rsi705 => "RS-705",
        DetectorType::AvidRsi => "RSI-Unspecified",
        DetectorType::OrtecRadEagleNai => "RadEagle NaI 3x1",
        DetectorType::OrtecRadEagleCeBr2Inch => "RadEagle CeBr3 2x1",
        DetectorType::OrtecRadEagleCeBr3Inch => "RadEagle CeBr3 3x0.8",
        DetectorType::OrtecRadEagleLaBr => "RadEagle LaBr3 2x1",
        DetectorType::RadSeekerNaI => "RadSeeker-CS",
        DetectorType::RadSeekerLaBr => "RadSeeker-CL",
        DetectorType::VerifinderNaI => "Verifinder-NaI",
        DetectorType::VerifinderLaBr => "Verifinder-LaBr",
        DetectorType::H3D400 => "H3D-400",
        DetectorType::KromekD3S => "Kromek D3S",
        DetectorType::KromekD5 => "Kromek D5",
        DetectorType::KromekGR1 => "Kromek GR1",
        DetectorType::Raysid => "Raysid",
        DetectorType::Fulcrum => "Fulcrum",
        DetectorType::Fulcrum40h => "Fulcrum-40h",
        DetectorType::Sam950 => "Sam-950",
    }
}
