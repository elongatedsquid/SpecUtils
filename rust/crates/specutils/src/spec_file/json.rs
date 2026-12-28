// Ported from: src/SpecFile_json.cpp

//! Bridgeport Instruments eMorpho JSON spectrum file parser (single or concatenated records).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use serde_json::Value;

use crate::energy_calibration::EnergyCalibration;
use crate::filesystem::file_size;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::cleanup_flags;
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{parse_float_bytes, split_to_floats_bytes};
use crate::{Result, SpecUtilsError};

const MIN_JSON_FILE_SIZE: usize = 1024;
const MAX_JSON_FILE_SIZE: usize = 5 * 1024 * 1024;

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Builds a [`Measurement`] from extracted Bridgeport eMorpho fields, applying the exact
/// validation warnings and digital-gain energy calibration checks from `SpecFile_json.cpp`.
fn build_json_measurement(
    counts: Vec<f32>,
    read_all_counts: bool,
    mut run_time: f32,
    mut dead_time: f32,
    digital_gain: f32,
    comment: String,
    serial_number: String,
) -> Result<(Arc<Measurement>, String)> {
    if counts.len() < 16 {
        return Err(SpecUtilsError::SpecFile(
            "Failed to read channel counts.".to_owned(),
        ));
    }

    let mut warnings = Vec::new();
    if !read_all_counts {
        warnings.push("All channel data may not have been read in".to_owned());
    }

    if run_time < f32::EPSILON {
        run_time = 0.0_f32;
        warnings.push("Didnt find realtime value".to_owned());
    }

    if dead_time < f32::EPSILON {
        dead_time = 0.0_f32;
        warnings.push("Didnt find deadtime".to_owned());
    }

    if dead_time > run_time {
        run_time = 0.0_f32;
        dead_time = 0.0_f32;
        warnings.push("Deadtime was larger than realtime, setting both to zero.".to_owned());
    }

    let mut energy_cal: Option<Arc<EnergyCalibration>> = None;
    if !digital_gain.is_nan() && !digital_gain.is_infinite() && digital_gain > 0.0_f32 {
        let mut cal = EnergyCalibration::new();
        if cal
            .set_polynomial(counts.len(), &[0.0_f32, digital_gain / 42070.8_f32], &[])
            .is_ok()
            && let Ok(upper_energy) = cal.energy_for_channel(counts.len() as f64)
        {
            let upper_f32 = upper_energy as f32;
            if (100.0_f32..=25_000.0_f32).contains(&upper_f32) {
                energy_cal = Some(Arc::new(cal));
            }
        }
    }

    let mut meas = Measurement::new();
    meas.set_gamma_counts(Some(Arc::new(counts)), run_time - dead_time, run_time);
    if !comment.is_empty() {
        meas.set_remarks(vec![comment]);
    }
    meas.set_parse_warnings(warnings);
    if let Some(cal) = energy_cal
        && cal.valid()
    {
        let _ = meas.set_energy_calibration(cal);
    }

    Ok((Arc::new(meas), serial_number))
}

fn find_first_string_key<'a>(val: &'a Value, key: &str) -> Option<&'a str> {
    match val {
        Value::Object(map) => {
            if let Some(v) = map.get(key).and_then(Value::as_str) {
                return Some(v);
            }
            for child in map.values() {
                if let Some(found) = find_first_string_key(child, key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for item in arr {
                if let Some(found) = find_first_string_key(item, key) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn value_as_f32(v: &Value) -> Option<f32> {
    v.as_f64().map(|x| x as f32)
}

/// Extracts `digital_gain`, `run_time`, and `dead_time` from a parsed JSON document, checking
/// standard Bridgeport paths (`fpga_ctrl.user.digital_gain`, `rates.user.bank_0.{run_time,dead_time}`)
/// as well as any `"user"` object matching the C++ search logic.
fn extract_user_timing_and_gain(root: &Value) -> (f32, f32, f32) {
    let mut run_time = 0.0_f32;
    let mut dead_time = 0.0_f32;
    let mut digital_gain = -1.0_f32;

    if let Some(dg) = root
        .get("fpga_ctrl")
        .and_then(|v| v.get("user"))
        .and_then(|v| v.get("digital_gain"))
        .and_then(value_as_f32)
    {
        digital_gain = dg;
    }

    let mut found_times = false;
    if let Some(bank0) = root
        .get("rates")
        .and_then(|v| v.get("user"))
        .and_then(|v| v.get("bank_0"))
        && let (Some(rt), Some(dt)) = (
            bank0.get("run_time").and_then(value_as_f32),
            bank0.get("dead_time").and_then(value_as_f32),
        )
    {
        run_time = rt;
        dead_time = dt;
        found_times = true;
    }

    if !found_times || digital_gain < 0.0_f32 {
        fn visit_users(
            val: &Value,
            run_time: &mut f32,
            dead_time: &mut f32,
            digital_gain: &mut f32,
            found_times: &mut bool,
        ) {
            if let Value::Object(map) = val {
                if let Some(user_obj) = map.get("user").and_then(Value::as_object) {
                    if *digital_gain < 0.0_f32
                        && let Some(dg) = user_obj.get("digital_gain").and_then(value_as_f32)
                    {
                        *digital_gain = dg;
                    }
                    if !*found_times
                        && let Some(bank0) = user_obj.get("bank_0").and_then(Value::as_object)
                        && let (Some(rt), Some(dt)) = (
                            bank0.get("run_time").and_then(value_as_f32),
                            bank0.get("dead_time").and_then(value_as_f32),
                        )
                    {
                        *run_time = rt;
                        *dead_time = dt;
                        *found_times = true;
                    }
                }
                for child in map.values() {
                    visit_users(child, run_time, dead_time, digital_gain, found_times);
                }
            } else if let Value::Array(arr) = val {
                for item in arr {
                    visit_users(item, run_time, dead_time, digital_gain, found_times);
                }
            }
        }

        visit_users(
            root,
            &mut run_time,
            &mut dead_time,
            &mut digital_gain,
            &mut found_times,
        );
    }

    (run_time, dead_time, digital_gain)
}

fn find_histo_registers(val: &Value) -> Option<&Vec<Value>> {
    match val {
        Value::Object(map) => {
            if let Some(regs) = map
                .get("histo")
                .and_then(|h| h.get("registers"))
                .and_then(Value::as_array)
            {
                return Some(regs);
            }
            for child in map.values() {
                if let Some(found) = find_histo_registers(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for item in arr {
                if let Some(found) = find_histo_registers(item) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

/// Parses one Bridgeport eMorpho spectrum record from a `serde_json::Value`.
fn parse_json_spectrum_value(data: &Value) -> Result<(Arc<Measurement>, String)> {
    let comment = find_first_string_key(data, "comment")
        .unwrap_or("")
        .to_owned();
    let serial_number = find_first_string_key(data, "serial_number")
        .unwrap_or("")
        .to_owned();

    let (run_time, dead_time, digital_gain) = extract_user_timing_and_gain(data);

    let registers = find_histo_registers(data)
        .ok_or_else(|| SpecUtilsError::SpecFile("Missing histo.registers array.".to_owned()))?;

    let mut counts = Vec::with_capacity(registers.len());
    let mut read_all_counts = true;
    for elem in registers {
        if let Some(v) = value_as_f32(elem) {
            counts.push(v);
        } else {
            read_all_counts = false;
            break;
        }
    }

    build_json_measurement(
        counts,
        read_all_counts,
        run_time,
        dead_time,
        digital_gain,
        comment,
        serial_number,
    )
}

/// Fallback sloppy string-search parser matching C++ `USE_NLOHMANN_JSON_IMP == 0` for
/// non-strict JSON records (e.g. trailing commas or non-standard tokens).
fn parse_json_spectrum_raw(filedata: &[u8]) -> Result<(Arc<Measurement>, String)> {
    let find_after = |search: &[u8], start_pos: usize, max_dist: usize| -> Result<usize> {
        if start_pos >= filedata.len() {
            return Err(SpecUtilsError::SpecFile(
                "Unexpected end of JSON".to_owned(),
            ));
        }
        let max_start_offset = max_dist.saturating_add(search.len());
        let window_len =
            (filedata.len() - start_pos).min(max_start_offset.saturating_add(search.len()));
        let window = &filedata[start_pos..start_pos + window_len];
        let rel = find_bytes(window, search)
            .ok_or_else(|| SpecUtilsError::SpecFile("Missing JSON token".to_owned()))?;
        if rel > max_start_offset {
            return Err(SpecUtilsError::SpecFile(
                "JSON token out of range".to_owned(),
            ));
        }
        Ok(start_pos + rel)
    };

    let is_sep = |b: u8| matches!(b, b' ' | b'\t' | b':' | b'\n' | b'\r');

    let str_value = |key: &[u8], start_pos: usize, max_dist: usize| -> Result<String> {
        let mut pos = find_after(key, start_pos, max_dist)?;
        pos += key.len();
        while pos < filedata.len() && is_sep(filedata[pos]) {
            pos += 1;
        }
        if filedata.len() < 2 || pos >= filedata.len() - 2 || filedata[pos] != b'"' {
            return Err(SpecUtilsError::SpecFile(
                "Missing JSON string value".to_owned(),
            ));
        }
        pos += 1;
        let rel_end = filedata[pos..]
            .iter()
            .position(|&b| b == b'"')
            .ok_or_else(|| SpecUtilsError::SpecFile("Unterminated JSON string".to_owned()))?;
        Ok(String::from_utf8_lossy(&filedata[pos..pos + rel_end]).into_owned())
    };

    let float_value = |key: &[u8], start_pos: usize, max_dist: usize| -> Result<f32> {
        let mut pos = find_after(key, start_pos, max_dist)?;
        pos += key.len();
        while pos < filedata.len() && is_sep(filedata[pos]) {
            pos += 1;
        }
        if pos >= filedata.len() {
            return Err(SpecUtilsError::SpecFile(
                "Missing JSON float value".to_owned(),
            ));
        }
        let rel_end = filedata[pos..]
            .iter()
            .position(|&b| matches!(b, b',' | b']' | b'}' | b'"' | b'\n' | b'\r'))
            .ok_or_else(|| SpecUtilsError::SpecFile("Unterminated JSON float".to_owned()))?;
        parse_float_bytes(&filedata[pos..pos + rel_end])
            .ok_or_else(|| SpecUtilsError::SpecFile("Invalid JSON float".to_owned()))
    };

    let comment = str_value(b"\"comment\"", 0, filedata.len()).unwrap_or_default();
    let serial_number = str_value(b"\"serial_number\"", 0, filedata.len()).unwrap_or_default();

    let mut run_time = 0.0_f32;
    let mut dead_time = 0.0_f32;
    let mut digital_gain = -1.0_f32;

    let mut user_pos = 0usize;
    while let Ok(pos) = find_after(b"\"user\"", user_pos, filedata.len()) {
        if let Ok(dg) = float_value(b"\"digital_gain\"", pos, 256) {
            digital_gain = dg;
        }

        if let Ok(bank_0_pos) = find_after(b"\"bank_0\"", pos, 16)
            && let Ok(rt) = float_value(b"\"run_time\"", bank_0_pos, 64)
            && let Ok(dt) = float_value(b"\"dead_time\"", bank_0_pos, 128)
        {
            run_time = rt;
            dead_time = dt;
            break;
        }
        user_pos = pos + 6;
    }

    let mut pos = find_after(b"\"histo\"", 0, filedata.len())?;
    pos = find_after(b"\"registers\"", pos, 16)?;
    let counts_start = find_after(b"[", pos, 16)?;
    let counts_end = find_after(b"]", counts_start, filedata.len())?;

    let mut counts = Vec::new();
    let read_all_counts =
        split_to_floats_bytes(&filedata[counts_start + 1..counts_end], &mut counts, 0);

    build_json_measurement(
        counts,
        read_all_counts,
        run_time,
        dead_time,
        digital_gain,
        comment,
        serial_number,
    )
}

/// Splits concatenated JSON objects using C++'s `}` + whitespace + (`{` | EOF) heuristic,
/// parsing each record via `serde_json` with fallback to `parse_json_spectrum_raw`.
fn parse_concatenated_json_fallback(rawdata: &[u8]) -> (Vec<Arc<Measurement>>, String) {
    let mut measurements = Vec::new();
    let mut serial_number = String::new();
    let mut pos = 0usize;

    while pos < rawdata.len() {
        let mut found_json_end = false;
        let rec_start = pos;
        while pos < rawdata.len() && !found_json_end {
            let ch = rawdata[pos];
            pos += 1;
            if ch == b'}' {
                while pos < rawdata.len() && matches!(rawdata[pos], b' ' | b'\t' | b'\n' | b'\r') {
                    pos += 1;
                }
                found_json_end = pos >= rawdata.len() || rawdata[pos] == b'{';
            }
        }

        let slice = &rawdata[rec_start..pos];
        let parsed = match serde_json::from_slice::<Value>(slice) {
            Ok(val) => parse_json_spectrum_value(&val),
            Err(_) => parse_json_spectrum_raw(slice),
        };
        if let Ok((meas, sn)) = parsed {
            serial_number = sn;
            measurements.push(meas);
        }
    }

    (measurements, serial_number)
}

impl SpecFile {
    /// Loads a Bridgeport Instruments eMorpho JSON spectrum file from disk.
    // Ported from: src/SpecFile_json.cpp:SpecFile::load_json_file
    pub fn load_json_file(&mut self, filename: &str) -> bool {
        self.reset();

        if file_size(filename) > MAX_JSON_FILE_SIZE {
            return false;
        }

        let Ok(mut file) = File::open(filename) else {
            return false;
        };

        let loaded = self.load_from_json(&mut file);
        if loaded {
            self.filename = filename.to_owned();
        }
        loaded
    }

    /// Parses one or more concatenated Bridgeport Instruments eMorpho JSON spectra from a seekable reader.
    ///
    /// On failure, resets `self` and seeks `input` back to its original stream position.
    // Ported from: src/SpecFile_json.cpp:SpecFile::load_from_json
    pub fn load_from_json<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(start_pos) = input.stream_position() else {
            return false;
        };

        if self.load_from_json_inner(input, start_pos).is_err() {
            self.reset();
            let _ = input.seek(SeekFrom::Start(start_pos));
            return false;
        }
        true
    }

    fn load_from_json_inner<R: Read + Seek>(
        &mut self,
        input: &mut R,
        start_pos: u64,
    ) -> Result<()> {
        let end_pos = input.seek(SeekFrom::End(0))?;
        input.seek(SeekFrom::Start(start_pos))?;

        let file_size = end_pos.saturating_sub(start_pos) as usize;
        if !(MIN_JSON_FILE_SIZE..=MAX_JSON_FILE_SIZE).contains(&file_size) {
            return Err(SpecUtilsError::SpecFile(
                "JSON file size out of expected bounds.".to_owned(),
            ));
        }

        let mut rawdata = vec![0u8; file_size];
        input.read_exact(&mut rawdata[..64])?;

        // C++: `if (rawdata.find("{") > 8)` (true if missing or found at index > 8).
        let open_brace = rawdata[..64].iter().position(|&b| b == b'{');
        if open_brace.is_none_or(|p| p > 8) {
            return Err(SpecUtilsError::SpecFile(
                "Does not look like JSON (no '{' near start).".to_owned(),
            ));
        }

        input.read_exact(&mut rawdata[64..])?;

        // Strip trailing NUL padding if present so StreamDeserializer finishes cleanly at EOF.
        let parse_slice = match rawdata.iter().rposition(|&b| b != 0) {
            Some(last) => &rawdata[..=last],
            None => &rawdata[..0],
        };

        let mut parsed_measurements: Vec<Arc<Measurement>> = Vec::new();
        let mut serial_number = String::new();
        let mut stream_had_syntax_error = false;

        let stream = serde_json::Deserializer::from_slice(parse_slice).into_iter::<Value>();
        for item in stream {
            match item {
                Ok(val) => {
                    if let Ok((meas, sn)) = parse_json_spectrum_value(&val) {
                        serial_number = sn;
                        parsed_measurements.push(meas);
                    }
                }
                Err(_) => {
                    stream_had_syntax_error = true;
                    break;
                }
            }
        }

        if stream_had_syntax_error {
            let (fb_meass, fb_sn) = parse_concatenated_json_fallback(parse_slice);
            parsed_measurements = fb_meass;
            serial_number = fb_sn;
        }

        if parsed_measurements.is_empty() {
            return Err(SpecUtilsError::SpecFile(
                "No valid JSON spectrum measurements found.".to_owned(),
            ));
        }

        self.measurements = parsed_measurements;
        self.instrument_type = String::new();
        self.manufacturer = "Bridgeport Instruments".to_owned();
        self.instrument_model = "eMorpho".to_owned();
        self.instrument_id = serial_number;

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn make_emorpho_record(serial: &str, comment: &str, rt: f32, dt: f32, gain: f32) -> String {
        let regs: String = (0..256)
            .map(|i| (i % 20).to_string())
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            r#"{{
  "serial_number": "{serial}",
  "comment": "{comment}",
  "fpga_ctrl": {{
    "user": {{
      "digital_gain": {gain}
    }}
  }},
  "rates": {{
    "user": {{
      "bank_0": {{
        "run_time": {rt},
        "dead_time": {dt}
      }}
    }}
  }},
  "histo": {{
    "registers": [{regs}]
  }}
}}"#
        )
    }

    #[test]
    fn json_single_and_concatenated_records() {
        let rec1 = make_emorpho_record("EM-001", "First spectrum", 100.0, 2.5, 42070.8);
        let rec2 = make_emorpho_record("EM-002", "Second spectrum", 50.0, 1.0, 42070.8);
        let combined = format!("{rec1}\n\n{rec2}\n");
        assert!(combined.len() >= 1024);

        let mut sf = SpecFile::new();
        let mut cursor = Cursor::new(combined.as_bytes());
        assert!(sf.load_from_json(&mut cursor));
        assert_eq!(sf.num_measurements(), 2);
        assert_eq!(sf.manufacturer(), "Bridgeport Instruments");
        assert_eq!(sf.instrument_model(), "eMorpho");
        assert_eq!(sf.instrument_id(), "EM-002");

        if let Ok(m0) = sf.measurement_at_index(0) {
            assert_eq!(m0.num_gamma_channels(), 256);
            assert!((m0.real_time() - 100.0).abs() < 1e-4);
            assert!((m0.live_time() - 97.5).abs() < 1e-4);
            assert_eq!(m0.remarks(), &["First spectrum".to_owned()]);
            assert!(m0.energy_calibration().valid());
            assert!((m0.calibration_coeffs()[1] - 1.0).abs() < 1e-4);
        }
        if let Ok(m1) = sf.measurement_at_index(1) {
            assert!((m1.real_time() - 50.0).abs() < 1e-4);
            assert!((m1.live_time() - 49.0).abs() < 1e-4);
            assert_eq!(m1.remarks(), &["Second spectrum".to_owned()]);
        }
    }

    #[test]
    fn json_deadtime_exceeds_realtime_warning() {
        let rec = make_emorpho_record("EM-WARN", "", 10.0, 15.0, -1.0);
        assert!(rec.len() >= 1024);

        let mut sf = SpecFile::new();
        let mut cursor = Cursor::new(rec.as_bytes());
        assert!(sf.load_from_json(&mut cursor));
        if let Ok(m) = sf.measurement_at_index(0) {
            assert_eq!(m.real_time(), 0.0);
            assert_eq!(m.live_time(), 0.0);
            assert!(
                m.parse_warnings()
                    .iter()
                    .any(|w| w.contains("Deadtime was larger than realtime"))
            );
        }
    }

    #[test]
    fn json_sloppy_fallback_with_trailing_comma() {
        let regs: String = (0..512)
            .map(|i| (i % 10).to_string())
            .collect::<Vec<_>>()
            .join(", ");
        // Trailing comma makes this invalid RFC 8259 JSON, exercising the C++ string-search fallback.
        let sloppy = format!(
            r#"{{
  "serial_number": "EM-SLOPPY",
  "comment": "Fallback test",
  "fpga_ctrl": {{ "user": {{ "digital_gain": 42070.8, }} }},
  "rates": {{ "user": {{ "bank_0": {{ "run_time": 40.0, "dead_time": 1.5, }} }} }},
  "histo": {{ "registers": [{regs}] }},
}}"#
        );
        assert!(sloppy.len() >= 1024);

        let mut sf = SpecFile::new();
        let mut cursor = Cursor::new(sloppy.as_bytes());
        assert!(sf.load_from_json(&mut cursor));
        assert_eq!(sf.num_measurements(), 1);
        assert_eq!(sf.instrument_id(), "EM-SLOPPY");
        if let Ok(m) = sf.measurement_at_index(0) {
            assert_eq!(m.num_gamma_channels(), 512);
            assert!((m.real_time() - 40.0).abs() < 1e-4);
            assert!((m.live_time() - 38.5).abs() < 1e-4);
            assert!(m.energy_calibration().valid());
        }
    }

    #[test]
    fn json_failure_resets_and_rewinds() {
        let data = vec![b' '; 2048];
        let mut cursor = Cursor::new(data.as_slice());
        assert!(cursor.seek(SeekFrom::Start(12)).is_ok());

        let mut sf = SpecFile::new();
        sf.set_manufacturer("Before");
        assert!(!sf.load_from_json(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(cursor.position(), 12);
    }
}
