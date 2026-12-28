// Ported from: SpecUtils/SerialToDetectorModel.h, src/SerialToDetectorModel.cpp

use std::collections::hash_map::DefaultHasher;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::BufReader;
use std::sync::{Arc, LazyLock, Mutex};

use crate::parse_utils::safe_get_line_str;
use crate::string_algo::{icontains, iequals_ascii, split_no_delim_compress, trim};

/// CSV format major version.
pub const CURRENT_MAJOR_VERSION: i32 = 0;
/// CSV format minor version.
pub const CURRENT_MINOR_VERSION: i32 = 0;

/// Detector models supported by `SerialToDetectorModel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum DetectorModel {
    /// Input CSV has not been set or was invalid.
    NotInitialized = 0,
    /// Serial number was not found in the CSV file.
    UnknownSerialNumber = 1,
    /// Serial number was listed as `Unknown` in the CSV file.
    Unknown = 2,
    /// Detective-DX, Detective-EX, or MicroDetective.
    DetectiveEx = 3,
    /// MicroDetective.
    MicroDetective = 4,
    /// Detective-EX100.
    DetectiveEx100 = 5,
    /// Detective-200.
    Detective200 = 6,
    /// Detective-X.
    DetectiveX = 7,
}

impl DetectorModel {
    /// Returns the string representation matching C++ `SerialToDetectorModel::to_str`.
    // Ported from: src/SerialToDetectorModel.cpp:to_str
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotInitialized => "NotInitialized",
            Self::UnknownSerialNumber => "UnknownSerialNumber",
            Self::Unknown => "Unknown",
            Self::DetectiveEx => "DetectiveEx",
            Self::MicroDetective => "MicroDetective",
            Self::DetectiveEx100 => "DetectiveEx100",
            Self::Detective200 => "Detective200",
            Self::DetectiveX => "DetectiveX",
        }
    }
}

/// Entry parsed from the serial-to-model CSV file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectorModelInfo {
    /// Numeric serial number (or 32-bit hash for non-ASCII serials).
    pub serial: u32,
    /// Associated detector model.
    pub model: DetectorModel,
}

struct SerialStore {
    filename: String,
    data: Option<Arc<Vec<DetectorModelInfo>>>,
}

static STORE: LazyLock<Mutex<SerialStore>> = LazyLock::new(|| {
    Mutex::new(SerialStore {
        filename: String::new(),
        data: None,
    })
});

/// Sets the CSV file path to read the serial-number-to-detector-model mapping from.
// Ported from: src/SerialToDetectorModel.cpp:set_detector_model_input_csv
pub fn set_detector_model_input_csv(filename: &str) {
    let Ok(mut guard) = STORE.lock() else {
        return;
    };
    if guard.filename == filename {
        return;
    }
    guard.data = None;
    guard.filename = filename.to_owned();
}

fn parse_detective_model_csv(filename: &str) -> Option<Arc<Vec<DetectorModelInfo>>> {
    if filename.is_empty() {
        return None;
    }
    let file = File::open(filename).ok()?;
    let mut reader = BufReader::new(file);
    let mut newdata = Vec::new();
    let mut line = String::new();

    while safe_get_line_str(&mut reader, &mut line, 16384).unwrap_or(false) {
        if line.len() > 16380 {
            return None;
        }
        trim(&mut line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let mut fields = split_no_delim_compress(&line, ",");
        if fields.len() < 2 {
            continue;
        }
        trim(&mut fields[0]);
        trim(&mut fields[1]);

        if newdata.is_empty() && fields[0] == "SerialToDetectorModelVersion" {
            continue;
        }

        let serial = if let Ok(v) = fields[0].parse::<u64>() {
            v as u32
        } else {
            let contains_utf8 = fields[0].bytes().any(|b| (b & 0xC0) != 0);
            if contains_utf8 {
                let mut hasher = DefaultHasher::new();
                fields[0].hash(&mut hasher);
                hasher.finish() as u32
            } else {
                continue;
            }
        };

        let model = match fields[1].as_str() {
            "Unknown" => DetectorModel::Unknown,
            "DetectiveEx" => DetectorModel::DetectiveEx,
            "MicroDetective" => DetectorModel::MicroDetective,
            "DetectiveEx100" => DetectorModel::DetectiveEx100,
            "Detective200" => DetectorModel::Detective200,
            "DetectiveX" => DetectorModel::DetectiveX,
            _ => continue,
        };

        newdata.push(DetectorModelInfo { serial, model });
    }

    if newdata.len() < 2 {
        return None;
    }

    newdata.sort_by_key(|info| info.serial);
    Some(Arc::new(newdata))
}

/// Extracts candidate serial numbers from an instrument ID string.
// Ported from: src/SerialToDetectorModel.cpp:candidate_serial_nums_from_str
pub fn candidate_serial_nums_from_str(instrument_id: &str) -> Vec<u32> {
    let mut answer = Vec::new();
    let bytes = instrument_id.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() || bytes[i] == b'0' {
            i += 1;
            continue;
        }
        let mut j = 1usize;
        while i + j < bytes.len() && bytes[i + j].is_ascii_digit() {
            j += 1;
        }
        let strval = &instrument_id[i..i + j];
        i += j;

        if j <= 2 || strval == "100" {
            continue;
        }

        let Ok(tmp_val) = strval.parse::<u64>() else {
            continue;
        };
        let val = tmp_val as u32;
        if strval.len() >= 2 && val < 100 {
            continue;
        }
        answer.push(val);
    }

    answer
}

/// Looks up the [`DetectorModel`] for `instrument_id` in the configured CSV mapping.
// Ported from: src/SerialToDetectorModel.cpp:detective_model_from_serial
pub fn detective_model_from_serial(instrument_id: &str) -> DetectorModel {
    let data = {
        let Ok(mut guard) = STORE.lock() else {
            return DetectorModel::NotInitialized;
        };
        if guard.data.is_none() {
            let parsed = parse_detective_model_csv(&guard.filename);
            if parsed.is_none() {
                return DetectorModel::NotInitialized;
            }
            guard.data = parsed;
        }
        guard.data.clone()
    };

    let Some(data) = data else {
        return DetectorModel::NotInitialized;
    };

    for serial in candidate_serial_nums_from_str(instrument_id) {
        for info in data.iter() {
            if info.serial == serial {
                return info.model;
            }
        }
    }

    DetectorModel::UnknownSerialNumber
}

/// Heuristic guess of a Detective model from its instrument ID / serial string.
// Ported from: src/SerialToDetectorModel.cpp:guess_detective_model_from_serial
pub fn guess_detective_model_from_serial(instrument_id: &str) -> DetectorModel {
    if icontains(instrument_id, "Micro")
        || icontains(instrument_id, "uDet")
        || icontains(instrument_id, "HX")
        || icontains(instrument_id, "uDX")
        || icontains(instrument_id, "\u{03BC}") // 0xCE 0xBC
        || icontains(instrument_id, "\u{039C}") // 0xCE 0x9C
        || icontains(instrument_id, "\u{00B5}")
    // 0xC2 0xB5
    {
        return DetectorModel::MicroDetective;
    }

    if icontains(instrument_id, "Detective X") || iequals_ascii(instrument_id, "DetectiveX") {
        return DetectorModel::DetectiveX;
    }

    let has_model_number = |num: &str| -> bool {
        let bytes = instrument_id.as_bytes();
        let mut search_from = 0usize;
        while let Some(rel) = instrument_id[search_from..].find(num) {
            let pos = search_from + rel;
            let end_pos = pos + num.len();
            let digit_before = pos > 0 && bytes[pos - 1].is_ascii_digit();
            let digit_after = end_pos < bytes.len() && bytes[end_pos].is_ascii_digit();
            let after_ex_dx = pos > 1
                && (bytes[pos - 2..pos].eq_ignore_ascii_case(b"EX")
                    || bytes[pos - 2..pos].eq_ignore_ascii_case(b"DX"));
            if after_ex_dx || (!digit_before && !digit_after) {
                return true;
            }
            search_from = pos + 1;
        }
        false
    };

    if has_model_number("100") {
        return DetectorModel::DetectiveEx100;
    }
    if has_model_number("200") {
        return DetectorModel::Detective200;
    }

    for val in candidate_serial_nums_from_str(instrument_id) {
        if (500..4000).contains(&val) {
            return DetectorModel::DetectiveEx;
        }
        if (4000..5000).contains(&val) {
            return DetectorModel::DetectiveEx100;
        }
    }

    DetectorModel::UnknownSerialNumber
}
