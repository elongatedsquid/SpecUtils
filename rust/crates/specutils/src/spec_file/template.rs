// Ported from: src/SpecFile_template.cpp

#![cfg(feature = "templates")]

//! Jinja/Inja-compatible template rendering for [`SpecFile`] export.
//!
//! Populates the exact JSON context structure and custom callbacks registered by
//! Sandia SpecUtils's C++ Inja template engine (`src/SpecFile_template.cpp`),
//! powered by [`minijinja`].

use std::borrow::Cow;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;

use chrono::DateTime;
use minijinja::value::ValueKind;
use minijinja::{AutoEscape, Environment, Error, ErrorKind, State, Value};
use rand::Rng;
use serde_json::{Map as JsonMap, Number as JsonNumber, Value as JsonValue};

use crate::date_time::{is_special, to_extended_iso_string};
use crate::parse_utils::compress_to_counted_zeros;
use crate::spec_file::SpecFile;
use crate::spec_file::analysis::{DetectorAnalysis, DetectorAnalysisResult};
use crate::spec_file::enums::{OccupancyStatus, SourceType};
use crate::spec_file::measurement::Measurement;

// ---------------------------------------------------------------------------
// JSON serialization helpers (exact match to src/SpecFile_template.cpp)
// ---------------------------------------------------------------------------

fn f64_to_json(v: f64) -> JsonValue {
    JsonNumber::from_f64(v).map_or(JsonValue::Null, JsonValue::Number)
}

fn f32_to_json(v: f32) -> JsonValue {
    f64_to_json(f64::from(v))
}

fn f32_slice_to_json(slice: &[f32]) -> JsonValue {
    JsonValue::Array(slice.iter().map(|&v| f32_to_json(v)).collect())
}

fn string_slice_to_json(slice: &[String]) -> JsonValue {
    JsonValue::Array(slice.iter().cloned().map(JsonValue::String).collect())
}

fn string_pairs_to_json(pairs: &[(String, String)]) -> JsonValue {
    JsonValue::Array(
        pairs
            .iter()
            .map(|(a, b)| {
                JsonValue::Array(vec![
                    JsonValue::String(a.clone()),
                    JsonValue::String(b.clone()),
                ])
            })
            .collect(),
    )
}

// Ported from: src/SpecFile_template.cpp:to_json(json&, shared_ptr<const Measurement>)
fn measurement_to_json(meas: &Measurement) -> JsonValue {
    let mut j = JsonMap::new();

    j.insert(
        "detector_ecal_coeffs".to_owned(),
        f32_slice_to_json(meas.calibration_coeffs()),
    );
    j.insert("real_time".to_owned(), f32_to_json(meas.real_time()));
    j.insert("live_time".to_owned(), f32_to_json(meas.live_time()));
    j.insert(
        "start_time_iso".to_owned(),
        JsonValue::String(to_extended_iso_string(meas.start_time())),
    );

    if !is_special(meas.start_time()) {
        // Matches std::chrono::system_clock::to_time_t(p->start_time())
        let start_time_raw = meas.start_time().as_micros() / 1_000_000;
        j.insert(
            "start_time_raw".to_owned(),
            JsonValue::Number(JsonNumber::from(start_time_raw)),
        );
    }

    let gamma_counts: &[f32] = meas.gamma_counts().map_or(&[], |gc| gc.as_slice());
    j.insert("gamma_counts".to_owned(), f32_slice_to_json(gamma_counts));
    j.insert(
        "neutron_counts".to_owned(),
        f32_slice_to_json(meas.neutron_counts()),
    );

    j.insert(
        "gamma_count_sum".to_owned(),
        f64_to_json(meas.gamma_count_sum()),
    );
    j.insert(
        "neutron_counts_sum".to_owned(),
        f64_to_json(meas.neutron_counts_sum()),
    );

    j.insert("remarks".to_owned(), string_slice_to_json(meas.remarks()));
    j.insert(
        "detector_name".to_owned(),
        JsonValue::String(meas.detector_name().to_owned()),
    );
    j.insert(
        "detector_type".to_owned(),
        JsonValue::String(meas.detector_type().to_owned()),
    );
    j.insert(
        "sample_number".to_owned(),
        JsonValue::Number(JsonNumber::from(meas.sample_number())),
    );

    let occupied_str = match meas.occupied() {
        OccupancyStatus::Occupied => "true",
        OccupancyStatus::NotOccupied => "false",
        OccupancyStatus::Unknown => "unknown",
    };
    j.insert(
        "occupied".to_owned(),
        JsonValue::String(occupied_str.to_owned()),
    );

    let source_type_str = match meas.source_type() {
        SourceType::Background => "Background",
        SourceType::Calibration => "Calibration",
        SourceType::Foreground => "Foreground",
        SourceType::IntrinsicActivity => "IntrinsicActivity",
        SourceType::Unknown => "Unknown",
    };
    j.insert(
        "source_type".to_owned(),
        JsonValue::String(source_type_str.to_owned()),
    );

    j.insert("latitude".to_owned(), f64_to_json(meas.latitude()));
    j.insert("longitude".to_owned(), f64_to_json(meas.longitude()));
    j.insert("speed".to_owned(), f32_to_json(meas.speed()));
    j.insert("dx".to_owned(), f64_to_json(0.1_f64 * f64::from(meas.dx())));
    j.insert("dy".to_owned(), f64_to_json(0.1_f64 * f64::from(meas.dy())));

    JsonValue::Object(j)
}

// Ported from: src/SpecFile_template.cpp:to_json(json&, DetectorAnalysisResult)
fn analysis_result_to_json(res: &DetectorAnalysisResult) -> JsonValue {
    let mut j = JsonMap::new();
    j.insert("remark".to_owned(), JsonValue::String(res.remark.clone()));
    j.insert("dose_rate".to_owned(), f32_to_json(res.dose_rate));
    j.insert(
        "dose_rate_units".to_owned(),
        JsonValue::String("uSv".to_owned()),
    );
    j.insert("real_time".to_owned(), f32_to_json(res.real_time));
    j.insert("distance".to_owned(), f32_to_json(res.distance));
    j.insert("nuclide".to_owned(), JsonValue::String(res.nuclide.clone()));
    j.insert(
        "nuclide_type".to_owned(),
        JsonValue::String(res.nuclide_type.clone()),
    );
    j.insert(
        "id_confidence".to_owned(),
        JsonValue::String(res.id_confidence.clone()),
    );
    JsonValue::Object(j)
}

// Ported from: src/SpecFile_template.cpp:to_json(json&, shared_ptr<const DetectorAnalysis>)
fn detector_analysis_to_json(ana: Option<&DetectorAnalysis>) -> JsonValue {
    let mut j = JsonMap::new();
    if let Some(p) = ana {
        j.insert(
            "results".to_owned(),
            JsonValue::Array(p.results.iter().map(analysis_result_to_json).collect()),
        );
        j.insert(
            "algorithm_creator".to_owned(),
            JsonValue::String(p.algorithm_creator.clone()),
        );
        j.insert(
            "algorithm_name".to_owned(),
            JsonValue::String(p.algorithm_name.clone()),
        );
        j.insert(
            "algorithm_description".to_owned(),
            JsonValue::String(p.algorithm_description.clone()),
        );
        j.insert(
            "algorithm_result_description".to_owned(),
            JsonValue::String(p.algorithm_result_description.clone()),
        );
        j.insert(
            "algorithm_version_components".to_owned(),
            string_pairs_to_json(&p.algorithm_component_versions),
        );
    } else {
        j.insert("results".to_owned(), JsonValue::Array(Vec::new()));
    }
    JsonValue::Object(j)
}

// ---------------------------------------------------------------------------
// Value conversion helpers matching nlohmann::json::get<T>()
// ---------------------------------------------------------------------------

fn value_to_f64(val: &Value, context: &str) -> Result<f64, Error> {
    f64::try_from(val.clone()).map_err(|_| {
        Error::new(
            ErrorKind::InvalidOperation,
            format!("{context}: expected numeric argument"),
        )
    })
}

fn value_to_f32(val: &Value, context: &str) -> Result<f32, Error> {
    value_to_f64(val, context).map(|f| f as f32)
}

fn value_to_i64(val: &Value, context: &str) -> Result<i64, Error> {
    if let Some(i) = val.as_i64() {
        return Ok(i);
    }
    if let Ok(f) = f64::try_from(val.clone()) {
        return Ok(f as i64);
    }
    Err(Error::new(
        ErrorKind::InvalidOperation,
        format!("{context}: expected integer argument"),
    ))
}

fn value_to_i32(val: &Value, context: &str) -> Result<i32, Error> {
    value_to_i64(val, context).map(|i| i as i32)
}

fn value_to_bool(val: &Value, context: &str) -> Result<bool, Error> {
    if val.kind() == ValueKind::Bool {
        Ok(val.is_true())
    } else {
        Err(Error::new(
            ErrorKind::InvalidOperation,
            format!("{context}: expected boolean argument"),
        ))
    }
}

fn value_to_f32_vec(val: &Value, context: &str) -> Result<Vec<f32>, Error> {
    let iter = val.try_iter().map_err(|_| {
        Error::new(
            ErrorKind::InvalidOperation,
            format!("{context}: expected array argument"),
        )
    })?;
    let mut out = Vec::new();
    for item in iter {
        out.push(value_to_f32(&item, context)?);
    }
    Ok(out)
}

fn f32_vec_to_value(vec: Vec<f32>) -> Value {
    Value::from(
        vec.into_iter()
            .map(|v| Value::from(f64::from(v)))
            .collect::<Vec<Value>>(),
    )
}

// ---------------------------------------------------------------------------
// Pure-Rust C printf float formatter (safe replacement for snprintf)
// ---------------------------------------------------------------------------

fn format_printf_float(fmt_str: &str, value_f32: f32) -> String {
    let bytes = fmt_str.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + 16);
    let mut i = 0usize;
    let mut consumed = false;

    while i < len {
        if bytes[i] != b'%' {
            let start = i;
            while i < len && bytes[i] != b'%' {
                i += 1;
            }
            if let Ok(s) = std::str::from_utf8(&bytes[start..i]) {
                out.push_str(s);
            }
            continue;
        }

        if i + 1 < len && bytes[i + 1] == b'%' {
            out.push('%');
            i += 2;
            continue;
        }

        if consumed {
            out.push('%');
            i += 1;
            continue;
        }

        let spec_start = i;
        i += 1;

        let mut left_align = false;
        let mut plus = false;
        let mut space = false;
        let mut zero_pad = false;
        let mut alt_form = false;

        while i < len {
            match bytes[i] {
                b'-' => left_align = true,
                b'+' => plus = true,
                b' ' => space = true,
                b'0' => zero_pad = true,
                b'#' => alt_form = true,
                _ => break,
            }
            i += 1;
        }

        let mut width: usize = 0;
        while i < len && bytes[i].is_ascii_digit() {
            width = width
                .saturating_mul(10)
                .saturating_add(usize::from(bytes[i] - b'0'));
            i += 1;
        }

        let mut precision: Option<usize> = None;
        if i < len && bytes[i] == b'.' {
            i += 1;
            let mut p: usize = 0;
            while i < len && bytes[i].is_ascii_digit() {
                p = p
                    .saturating_mul(10)
                    .saturating_add(usize::from(bytes[i] - b'0'));
                i += 1;
            }
            precision = Some(p);
        }

        // Skip optional C length modifiers (l, ll, L, h, hh, z, j, t)
        while i < len && matches!(bytes[i], b'l' | b'L' | b'h' | b'z' | b'j' | b't') {
            i += 1;
        }

        if i >= len {
            if let Ok(s) = std::str::from_utf8(&bytes[spec_start..len]) {
                out.push_str(s);
            }
            break;
        }

        let conv = bytes[i];
        i += 1;

        match conv {
            b'f' | b'F' | b'e' | b'E' | b'g' | b'G' => {
                consumed = true;
                let formatted = format_single_float(
                    f64::from(value_f32),
                    conv,
                    left_align,
                    plus,
                    space,
                    zero_pad,
                    alt_form,
                    width,
                    precision,
                );
                out.push_str(&formatted);
            }
            b'd' | b'i' => {
                consumed = true;
                let formatted = format_single_int(
                    value_f32 as i64,
                    left_align,
                    plus,
                    space,
                    zero_pad,
                    width,
                    precision,
                );
                out.push_str(&formatted);
            }
            _ => {
                if let Ok(s) = std::str::from_utf8(&bytes[spec_start..i]) {
                    out.push_str(s);
                }
            }
        }
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn format_single_float(
    val: f64,
    conv: u8,
    left_align: bool,
    plus: bool,
    space: bool,
    zero_pad: bool,
    alt_form: bool,
    width: usize,
    precision: Option<usize>,
) -> String {
    let upper = matches!(conv, b'F' | b'E' | b'G');
    let sign_str = if val.is_sign_negative() {
        "-"
    } else if plus {
        "+"
    } else if space {
        " "
    } else {
        ""
    };

    if val.is_nan() || val.is_infinite() {
        let body = if val.is_nan() {
            if upper { "NAN" } else { "nan" }
        } else if upper {
            "INF"
        } else {
            "inf"
        };
        return apply_padding(sign_str, body, width, left_align, false);
    }

    let abs_val = val.abs();
    let body = match conv {
        b'f' | b'F' => {
            let prec = precision.unwrap_or(6);
            let mut s = format!("{abs_val:.prec$}");
            if alt_form && prec == 0 && !s.contains('.') {
                s.push('.');
            }
            s
        }
        b'e' | b'E' => {
            let prec = precision.unwrap_or(6);
            let raw = format!("{abs_val:.prec$e}");
            format_scientific_from_rust(&raw, upper, alt_form, false)
        }
        b'g' | b'G' => {
            let p = precision.unwrap_or(6).max(1);
            let raw = format!("{abs_val:.prec$e}", prec = p - 1);
            let exp = parse_rust_exp(&raw);
            if exp < -4 || exp >= p as i32 {
                format_scientific_from_rust(&raw, upper, alt_form, !alt_form)
            } else {
                let frac_digits = (p as i32 - 1 - exp).max(0) as usize;
                let mut s = format!("{abs_val:.frac_digits$}");
                if alt_form {
                    if !s.contains('.') {
                        s.push('.');
                    }
                } else if s.contains('.') {
                    while s.ends_with('0') {
                        s.pop();
                    }
                    if s.ends_with('.') {
                        s.pop();
                    }
                }
                s
            }
        }
        _ => String::new(),
    };

    apply_padding(sign_str, &body, width, left_align, zero_pad && !left_align)
}

fn format_single_int(
    val: i64,
    left_align: bool,
    plus: bool,
    space: bool,
    zero_pad: bool,
    width: usize,
    precision: Option<usize>,
) -> String {
    let sign_str = if val < 0 {
        "-"
    } else if plus {
        "+"
    } else if space {
        " "
    } else {
        ""
    };
    let mag = val.unsigned_abs();
    let mut digits = if precision == Some(0) && mag == 0 {
        String::new()
    } else {
        mag.to_string()
    };
    if let Some(prec) = precision
        && digits.len() < prec
    {
        let pad = prec - digits.len();
        digits = format!("{}{digits}", "0".repeat(pad));
    }
    let use_zero_pad = zero_pad && !left_align && precision.is_none();
    apply_padding(sign_str, &digits, width, left_align, use_zero_pad)
}

fn parse_rust_exp(raw_sci: &str) -> i32 {
    raw_sci
        .split_once('e')
        .and_then(|(_, e)| e.parse::<i32>().ok())
        .unwrap_or(0)
}

fn format_scientific_from_rust(
    raw_sci: &str,
    upper: bool,
    alt_form: bool,
    strip_trailing_zeros: bool,
) -> String {
    let (mantissa, exp_str) = raw_sci.split_once('e').unwrap_or((raw_sci, "0"));
    let exp = exp_str.parse::<i32>().unwrap_or(0);
    let mut m = mantissa.to_owned();

    if strip_trailing_zeros {
        if m.contains('.') {
            while m.ends_with('0') {
                m.pop();
            }
            if m.ends_with('.') {
                m.pop();
            }
        }
    } else if alt_form && !m.contains('.') {
        m.push('.');
    }

    let e_char = if upper { 'E' } else { 'e' };
    let exp_sign = if exp < 0 { '-' } else { '+' };
    let exp_abs = exp.unsigned_abs();
    let _ = write!(m, "{e_char}{exp_sign}{exp_abs:02}");
    m
}

fn apply_padding(
    sign_str: &str,
    body: &str,
    width: usize,
    left_align: bool,
    zero_pad: bool,
) -> String {
    let total_len = sign_str.len() + body.len();
    if total_len >= width {
        return format!("{sign_str}{body}");
    }
    let pad = width - total_len;
    if left_align {
        format!("{sign_str}{body}{}", " ".repeat(pad))
    } else if zero_pad {
        format!("{sign_str}{}{body}", "0".repeat(pad))
    } else {
        format!("{}{sign_str}{body}", " ".repeat(pad))
    }
}

// ---------------------------------------------------------------------------
// Custom SpecUtils callbacks (exact match to src/SpecFile_template.cpp)
// ---------------------------------------------------------------------------

fn cb_format(fmt: String, value: Value) -> Result<String, Error> {
    let v = value_to_f32(&value, "format")?;
    Ok(format_printf_float(&fmt, v))
}

fn cb_format_time(fmt: String, value: Value) -> Result<String, Error> {
    let secs = value_to_i64(&value, "format_time")?;
    let dt = DateTime::from_timestamp(secs, 0).ok_or_else(|| {
        Error::new(
            ErrorKind::InvalidOperation,
            "format_time: could not convert time value",
        )
    })?;
    let mut out = String::new();
    write!(&mut out, "{}", dt.format(&fmt)).map_err(|_| {
        Error::new(
            ErrorKind::InvalidOperation,
            "format_time: invalid strftime format string",
        )
    })?;
    Ok(out)
}

fn cb_pt_min_sec(value: Value, precision: Value) -> Result<String, Error> {
    let value_in_seconds = value_to_f32(&value, "pt_min_sec")?;
    let seconds_precision = value_to_i32(&precision, "pt_min_sec")?;
    let minutes = (value_in_seconds / 60.0_f32) as i32;
    let remaining_seconds = value_in_seconds - (60 * minutes) as f32;
    let sec_fmt = format!("%0.{seconds_precision}f");
    let formatted_sec = format_printf_float(&sec_fmt, remaining_seconds);
    Ok(format!("PT{minutes}M{formatted_sec}S"))
}

fn cb_hr_min_sec(value: Value, precision: Value) -> Result<String, Error> {
    let value_in_seconds = value_to_f32(&value, "hr_min_sec")?;
    let seconds_precision = value_to_i32(&precision, "hr_min_sec")?;
    let hours = (value_in_seconds / 3600.0_f32) as i32;
    let mut remaining_seconds = value_in_seconds - (60 * 60 * hours) as f32;
    let minutes = (remaining_seconds / 60.0_f32) as i32;
    remaining_seconds -= (60 * minutes) as f32;
    let width = seconds_precision + 3;
    let sec_fmt = format!("%0{width}.{seconds_precision}f");
    let formatted_sec = format_printf_float(&sec_fmt, remaining_seconds);
    Ok(format!("{hours:02}:{minutes:02}:{formatted_sec}"))
}

fn cb_compress_countedzeros(counts: Value) -> Result<Value, Error> {
    let input = value_to_f32_vec(&counts, "compress_countedzeros")?;
    let compressed = compress_to_counted_zeros(&input);
    Ok(f32_vec_to_value(compressed))
}

fn cb_sum_arrays(a_val: Value, b_val: Value) -> Result<Value, Error> {
    let a = value_to_f32_vec(&a_val, "sum_arrays")?;
    let b = value_to_f32_vec(&b_val, "sum_arrays")?;
    if a.len() != b.len() {
        return Err(Error::new(
            ErrorKind::InvalidOperation,
            format!(
                "sum_arrays: arrays have different lengths ({} vs {})",
                a.len(),
                b.len()
            ),
        ));
    }
    let result: Vec<f32> = a.iter().zip(b.iter()).map(|(&x, &y)| x + y).collect();
    Ok(f32_vec_to_value(result))
}

fn cb_add(v1: Value, v2: Value) -> Result<f64, Error> {
    let a = value_to_f32(&v1, "add")?;
    let b = value_to_f32(&v2, "add")?;
    Ok(f64::from(a + b))
}

fn cb_subtract(v1: Value, v2: Value) -> Result<f64, Error> {
    let a = value_to_f32(&v1, "subtract")?;
    let b = value_to_f32(&v2, "subtract")?;
    Ok(f64::from(a - b))
}

fn cb_multiply(v1: Value, v2: Value) -> Result<f64, Error> {
    let a = value_to_f32(&v1, "multiply")?;
    let b = value_to_f32(&v2, "multiply")?;
    Ok(f64::from(a * b))
}

fn cb_divide(v1: Value, v2: Value) -> Result<f64, Error> {
    let a = value_to_f32(&v1, "divide")?;
    let b = value_to_f32(&v2, "divide")?;
    Ok(f64::from(a / b))
}

fn cb_sqrt(v1: Value) -> Result<f64, Error> {
    let a = value_to_f32(&v1, "sqrt")?;
    Ok(f64::from(a.sqrt()))
}

fn cb_pow(v1: Value, v2: Value) -> Result<f64, Error> {
    let a = value_to_f32(&v1, "pow")?;
    let b = value_to_f32(&v2, "pow")?;
    Ok(f64::from(a.powf(b)))
}

fn cb_modulus(v1: Value, v2: Value) -> Result<i32, Error> {
    let a = value_to_i32(&v1, "modulus")?;
    let b = value_to_i32(&v2, "modulus")?;
    if b == 0 {
        return Err(Error::new(
            ErrorKind::InvalidOperation,
            "modulus: divide by zero",
        ));
    }
    if b == -1 {
        return Ok(0);
    }
    Ok(a % b)
}

fn cb_rand(v1: Value, v2: Value) -> Result<i32, Error> {
    let a = value_to_i32(&v1, "rand")?;
    let b = value_to_i32(&v2, "rand")?;
    let range = i64::from(b) - i64::from(a) + 1;
    if range == 0 {
        return Err(Error::new(ErrorKind::InvalidOperation, "rand: empty range"));
    }
    let mut rng = rand::rng();
    let sample = i64::from(rng.random::<u32>() & 0x7fff_ffff);
    Ok(((sample % range) + i64::from(a)) as i32)
}

fn cb_increment(v1: Value) -> Result<i32, Error> {
    let a = value_to_i32(&v1, "increment")?;
    Ok(a.wrapping_add(1))
}

fn cb_decrement(v1: Value) -> Result<i32, Error> {
    let a = value_to_i32(&v1, "decrement")?;
    Ok(a.wrapping_sub(1))
}

fn cb_truncate(v1: Value) -> Result<i32, Error> {
    let a = value_to_f32(&v1, "truncate")?;
    Ok(a as i32)
}

fn cb_filter(data: Value, filter_prop: String, filter_value: String) -> Result<Value, Error> {
    let iter = data.try_iter().map_err(|_| {
        Error::new(
            ErrorKind::InvalidOperation,
            "filter: first argument must be an array",
        )
    })?;
    let prop_key = Value::from(filter_prop);
    let mut filtered = Vec::new();
    for element in iter {
        if let Ok(prop_val) = element.get_item(&prop_key)
            && prop_val.as_str() == Some(filter_value.as_str())
        {
            filtered.push(element);
        }
    }
    Ok(Value::from(filtered))
}

fn cb_reslice_data(
    data: Value,
    n_samples_val: Value,
    source_filter: String,
    samples_in_order_val: Value,
) -> Result<Value, Error> {
    let n_samples = value_to_i32(&n_samples_val, "reslice_data")?;
    if n_samples < 0 {
        return Err(Error::new(
            ErrorKind::InvalidOperation,
            "reslice_data: nSamples must be non-negative",
        ));
    }
    let samples_in_order = value_to_bool(&samples_in_order_val, "reslice_data")?;

    let items: Vec<Value> = data
        .try_iter()
        .map_err(|_| {
            Error::new(
                ErrorKind::InvalidOperation,
                "reslice_data: first argument must be an array",
            )
        })?
        .collect();

    let mut organized: Vec<Vec<Value>> = (0..(n_samples as usize)).map(|_| Vec::new()).collect();
    let source_type_key = Value::from("source_type");

    let mut num_data_points: i32 = 0;
    if samples_in_order {
        let mut filtered_sample_count: i32 = 0;
        for element in &items {
            let st_val = element.get_item(&source_type_key)?;
            let st = st_val.as_str().ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidOperation,
                    "reslice_data: element missing string source_type",
                )
            })?;
            if st == source_filter {
                filtered_sample_count += 1;
            }
        }
        if n_samples == 0 {
            eprintln!("Number of samples is zero!");
        } else {
            num_data_points = filtered_sample_count / n_samples;
        }
    }

    let mut sample_counter: i32 = 0;
    let mut row_counter: i32 = 0;

    for element in items {
        let st_val = element.get_item(&source_type_key)?;
        let st = st_val.as_str().ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidOperation,
                "reslice_data: element missing string source_type",
            )
        })?;
        if st != source_filter {
            continue;
        }

        if samples_in_order {
            let idx = row_counter as usize;
            if idx >= organized.len() {
                organized.resize_with(idx + 1, Vec::new);
            }
            organized[idx].push(element);

            if num_data_points != 0 && (sample_counter % num_data_points == num_data_points - 1) {
                row_counter += 1;
            }
        } else {
            let idx = if n_samples != 0 {
                (sample_counter % n_samples) as usize
            } else {
                sample_counter as usize
            };
            if idx >= organized.len() {
                organized.resize_with(idx + 1, Vec::new);
            }
            organized[idx].push(element);
        }

        sample_counter += 1;
    }

    let outer: Vec<Value> = organized.into_iter().map(Value::from).collect();
    Ok(Value::from(outer))
}

fn cb_sum_counts_in_window(
    counts_val: Value,
    lld_val: Value,
    uld_val: Value,
) -> Result<f64, Error> {
    let counts = value_to_f32_vec(&counts_val, "sum_counts_in_window")?;
    let lld = value_to_f32(&lld_val, "sum_counts_in_window")?;
    let uld = value_to_f32(&uld_val, "sum_counts_in_window")?;

    let mut sum: f32 = 0.0;
    let mut chn_last: f32 = 0.0;

    for (i, &chn) in counts.iter().enumerate() {
        let chn_nbr = (i + 1) as f32;
        if chn_nbr >= lld && chn_nbr < uld {
            let mut lld_extra: f32 = 0.0;
            let mut uld_minus: f32 = 0.0;

            let lld_interp = chn_nbr - lld;
            let uld_interp = uld - chn_nbr;

            if lld_interp < 1.0 && lld_interp > 0.0 {
                lld_extra = lld_interp * chn_last;
            }
            if uld_interp < 1.0 && uld_interp > 0.0 {
                uld_minus = (1.0 - uld_interp) * chn;
            }

            sum += chn + lld_extra - uld_minus;
            chn_last = chn;
        }
    }

    Ok(f64::from(sum))
}

fn cb_init_queue(size_val: Value) -> Result<Value, Error> {
    let size = value_to_i32(&size_val, "init_queue")?;
    let count = size.max(0) as usize;
    Ok(Value::from(vec![0_i32; count]))
}

fn cb_push_queue(arr_val: Value, new_val: Value) -> Result<Value, Error> {
    let mut items: Vec<Value> = arr_val
        .try_iter()
        .map_err(|_| {
            Error::new(
                ErrorKind::InvalidOperation,
                "push_queue: first argument must be an array",
            )
        })?
        .collect();
    if items.is_empty() {
        return Err(Error::new(
            ErrorKind::InvalidOperation,
            "push_queue: cannot push into an empty queue",
        ));
    }
    let val = value_to_f32(&new_val, "push_queue")?;
    items.remove(0);
    items.push(Value::from(f64::from(val)));
    Ok(Value::from(items))
}

fn cb_sum_queue(arr_val: Value) -> Result<f64, Error> {
    let iter = arr_val.try_iter().map_err(|_| {
        Error::new(
            ErrorKind::InvalidOperation,
            "sum_queue: argument must be an array",
        )
    })?;
    let mut sum = 0.0_f64;
    for elem in iter {
        sum += value_to_f64(&elem, "sum_queue")?;
    }
    Ok(f64::from(sum as f32))
}

fn cb_template_error(message: String) -> String {
    eprintln!("Template Error: {message}");
    message
}

// ---------------------------------------------------------------------------
// Inja built-in function shims (so Inja function-call syntax works alongside
// standard Jinja2 pipe filters)
// ---------------------------------------------------------------------------

fn inja_at(container: Value, key: Value) -> Result<Value, Error> {
    let item = container.get_item(&key)?;
    if item.is_undefined() {
        return Err(Error::new(
            ErrorKind::InvalidOperation,
            format!("at: key/index '{key}' not found"),
        ));
    }
    Ok(item)
}

fn inja_exists(state: &State<'_, '_>, name: String) -> bool {
    let mut parts = name.split(['.', '/']).filter(|p| !p.is_empty());
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(mut current) = state.lookup(first) else {
        return false;
    };
    if current.is_undefined() {
        return false;
    }
    for part in parts {
        let key = part
            .parse::<usize>()
            .map_or_else(|_| Value::from(part), Value::from);
        match current.get_item(&key) {
            Ok(v) if !v.is_undefined() => current = v,
            _ => return false,
        }
    }
    true
}

fn inja_exists_in(obj: Value, key: Value) -> bool {
    obj.get_item(&key).is_ok_and(|v| !v.is_undefined())
}

fn inja_default(val: Value, fallback: Value) -> Value {
    if val.is_undefined() || val.is_none() {
        fallback
    } else {
        val
    }
}

fn inja_length(val: Value) -> Result<usize, Error> {
    minijinja::filters::length(&val)
}

fn inja_first(val: Value) -> Result<Value, Error> {
    minijinja::filters::first(&val)
}

fn inja_last(val: Value) -> Result<Value, Error> {
    minijinja::filters::last(val)
}

fn inja_upper(s: String) -> String {
    s.to_uppercase()
}

fn inja_lower(s: String) -> String {
    s.to_lowercase()
}

fn inja_capitalize(s: String) -> String {
    minijinja::filters::capitalize(std::borrow::Cow::Owned(s))
}

fn inja_replace(s: String, from: String, to: String) -> String {
    s.replace(&from, &to)
}

fn inja_join(seq: Value, sep: String) -> Result<String, Error> {
    minijinja::filters::join(&seq, Some(std::borrow::Cow::Owned(sep)))
}

fn inja_round(val: Value, precision: Value) -> Result<Value, Error> {
    let p = value_to_i32(&precision, "round")?;
    minijinja::filters::round(val, Some(p))
}

fn inja_sort(state: &State<'_, '_>, seq: Value) -> Result<Value, Error> {
    minijinja::filters::sort(
        state,
        seq,
        minijinja::value::Kwargs::from_iter(std::iter::empty::<(&str, Value)>()),
    )
}

fn inja_min(state: &State<'_, '_>, seq: Value) -> Result<Value, Error> {
    minijinja::filters::min(state, seq)
}

fn inja_max(state: &State<'_, '_>, seq: Value) -> Result<Value, Error> {
    minijinja::filters::max(state, seq)
}

fn inja_int(val: Value) -> Result<Value, Error> {
    minijinja::filters::int(&val)
}

fn inja_float(val: Value) -> Result<Value, Error> {
    minijinja::filters::float(&val)
}

fn inja_divisible_by(val: Value, divisor: Value) -> Result<bool, Error> {
    let a = value_to_i64(&val, "divisibleBy")?;
    let b = value_to_i64(&divisor, "divisibleBy")?;
    if b == 0 {
        return Err(Error::new(
            ErrorKind::InvalidOperation,
            "divisibleBy: divide by zero",
        ));
    }
    Ok(a % b == 0)
}

fn inja_even(val: Value) -> Result<bool, Error> {
    let a = value_to_i64(&val, "even")?;
    Ok(a % 2 == 0)
}

fn inja_odd(val: Value) -> Result<bool, Error> {
    let a = value_to_i64(&val, "odd")?;
    Ok(a % 2 != 0)
}

fn inja_is_array(val: Value) -> bool {
    val.kind() == ValueKind::Seq
}

fn inja_is_boolean(val: Value) -> bool {
    val.kind() == ValueKind::Bool
}

fn inja_is_float(val: Value) -> bool {
    minijinja::tests::is_float(&val)
}

fn inja_is_integer(val: Value) -> bool {
    minijinja::tests::is_integer(&val)
}

fn inja_is_number(val: Value) -> bool {
    val.is_number()
}

fn inja_is_object(val: Value) -> bool {
    val.kind() == ValueKind::Map
}

fn inja_is_string(val: Value) -> bool {
    val.kind() == ValueKind::String
}

// ---------------------------------------------------------------------------
// Environment construction
// ---------------------------------------------------------------------------

fn build_template_env<'source>(strip_blocks: bool) -> Environment<'source> {
    let mut env = Environment::new();
    env.set_trim_blocks(strip_blocks);
    env.set_lstrip_blocks(strip_blocks);
    env.set_keep_trailing_newline(true);
    env.set_auto_escape_callback(|_| AutoEscape::None);

    // SpecUtils custom callbacks from src/SpecFile_template.cpp
    env.add_function("format", cb_format);
    env.add_function("format_time", cb_format_time);
    env.add_function("pt_min_sec", cb_pt_min_sec);
    env.add_function("hr_min_sec", cb_hr_min_sec);
    env.add_function("compress_countedzeros", cb_compress_countedzeros);
    env.add_function("sum_arrays", cb_sum_arrays);
    env.add_function("add", cb_add);
    env.add_function("subtract", cb_subtract);
    env.add_function("multiply", cb_multiply);
    env.add_function("divide", cb_divide);
    env.add_function("sqrt", cb_sqrt);
    env.add_function("pow", cb_pow);
    env.add_function("modulus", cb_modulus);
    env.add_function("rand", cb_rand);
    env.add_function("increment", cb_increment);
    env.add_function("decrement", cb_decrement);
    env.add_function("truncate", cb_truncate);
    env.add_function("filter", cb_filter);
    env.add_function("reslice_data", cb_reslice_data);
    env.add_function("sum_counts_in_window", cb_sum_counts_in_window);
    env.add_function("init_queue", cb_init_queue);
    env.add_function("push_queue", cb_push_queue);
    env.add_function("sum_queue", cb_sum_queue);
    env.add_function("template_error", cb_template_error);

    // Inja built-in global functions for compatibility with Inja templates
    env.add_function("at", inja_at);
    env.add_function("capitalize", inja_capitalize);
    env.add_function("default", inja_default);
    env.add_function("divisibleBy", inja_divisible_by);
    env.add_function("even", inja_even);
    env.add_function("exists", inja_exists);
    env.add_function("existsIn", inja_exists_in);
    env.add_function("first", inja_first);
    env.add_function("float", inja_float);
    env.add_function("int", inja_int);
    env.add_function("isArray", inja_is_array);
    env.add_function("isBoolean", inja_is_boolean);
    env.add_function("isFloat", inja_is_float);
    env.add_function("isInteger", inja_is_integer);
    env.add_function("isNumber", inja_is_number);
    env.add_function("isObject", inja_is_object);
    env.add_function("isString", inja_is_string);
    env.add_function("join", inja_join);
    env.add_function("last", inja_last);
    env.add_function("length", inja_length);
    env.add_function("lower", inja_lower);
    env.add_function("max", inja_max);
    env.add_function("min", inja_min);
    env.add_function("odd", inja_odd);
    env.add_function("replace", inja_replace);
    env.add_function("round", inja_round);
    env.add_function("sort", inja_sort);
    env.add_function("upper", inja_upper);

    env
}

// ---------------------------------------------------------------------------
// Inja syntax normalization (dot-number indexing: `a.0.b` -> `a[0].b`)
// ---------------------------------------------------------------------------

/// Rewrites Inja's `.N` array index syntax inside `{{ ... }}` and `{% ... %}` tags
/// (e.g., `measurements.0.detector_name` -> `measurements[0].detector_name`) so existing
/// SpecUtils Inja templates work directly in MiniJinja alongside Jinja2 `[0]` syntax.
fn normalize_inja_dot_indices(src: &str) -> Cow<'_, str> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::new();
    let mut i = 0usize;
    let mut changed = false;
    let mut last_copied = 0usize;

    while i + 1 < len {
        if bytes[i] == b'{' && bytes[i + 1] == b'#' {
            // Skip Jinja comment `{# ... #}` verbatim
            i += 2;
            while i + 1 < len && !(bytes[i] == b'#' && bytes[i + 1] == b'}') {
                i += 1;
            }
            if i + 1 < len {
                i += 2;
            }
            continue;
        }

        if bytes[i] == b'{' && (bytes[i + 1] == b'{' || bytes[i + 1] == b'%') {
            let close_first = if bytes[i + 1] == b'{' { b'}' } else { b'%' };
            i += 2;

            while i < len {
                if i + 1 < len && bytes[i] == close_first && bytes[i + 1] == b'}' {
                    i += 2;
                    break;
                }

                let b = bytes[i];
                if b == b'\'' || b == b'"' {
                    // Copy string literal verbatim
                    let quote = b;
                    i += 1;
                    while i < len {
                        if bytes[i] == b'\\' && i + 1 < len {
                            i += 2;
                        } else if bytes[i] == quote {
                            i += 1;
                            break;
                        } else {
                            i += 1;
                        }
                    }
                    continue;
                }

                if b.is_ascii_digit() {
                    // Numeric literal (including floats like 3.14) — never rewrite
                    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                        i += 1;
                    }
                    continue;
                }

                let is_indexable_end = if b.is_ascii_alphabetic() || b == b'_' {
                    i += 1;
                    while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                        i += 1;
                    }
                    true
                } else if b == b')' || b == b']' {
                    i += 1;
                    true
                } else {
                    i += 1;
                    false
                };

                if is_indexable_end {
                    while i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                        let dot_pos = i;
                        let mut d = i + 1;
                        while d < len && bytes[d].is_ascii_digit() {
                            d += 1;
                        }
                        if d < len && (bytes[d].is_ascii_alphabetic() || bytes[d] == b'_') {
                            break;
                        }
                        if !changed {
                            out.reserve(len + 16);
                            changed = true;
                        }
                        out.push_str(&src[last_copied..dot_pos]);
                        out.push('[');
                        out.push_str(&src[(dot_pos + 1)..d]);
                        out.push(']');
                        last_copied = d;
                        i = d;
                    }
                }
            }
            continue;
        }

        i += 1;
    }

    if !changed {
        Cow::Borrowed(src)
    } else {
        out.push_str(&src[last_copied..]);
        Cow::Owned(out)
    }
}

// ---------------------------------------------------------------------------
// SpecFile template export API
// ---------------------------------------------------------------------------

impl SpecFile {
    /// Builds the JSON context object passed to templates, matching `SpecFile_template.cpp`.
    // Ported from: src/SpecFile_template.cpp:write_template (STEP 2)
    pub fn to_template_json(&self) -> JsonValue {
        let mut data = JsonMap::new();

        data.insert(
            "instrument_type".to_owned(),
            JsonValue::String(self.instrument_type().to_owned()),
        );
        data.insert(
            "manufacturer".to_owned(),
            JsonValue::String(self.manufacturer().to_owned()),
        );
        data.insert(
            "instrument_model".to_owned(),
            JsonValue::String(self.instrument_model().to_owned()),
        );
        data.insert(
            "instrument_id".to_owned(),
            JsonValue::String(self.instrument_id().to_owned()),
        );
        data.insert(
            "version_components".to_owned(),
            string_pairs_to_json(self.component_versions()),
        );

        let measurements_json: Vec<JsonValue> = self
            .measurements()
            .iter()
            .map(|m| measurement_to_json(m))
            .collect();
        data.insert(
            "measurements".to_owned(),
            JsonValue::Array(measurements_json),
        );

        data.insert(
            "gamma_live_time".to_owned(),
            f32_to_json(self.gamma_live_time()),
        );
        data.insert(
            "gamma_real_time".to_owned(),
            f32_to_json(self.gamma_real_time()),
        );
        data.insert(
            "gamma_count_sum".to_owned(),
            f64_to_json(self.gamma_count_sum()),
        );
        data.insert(
            "neutron_counts_sum".to_owned(),
            f64_to_json(self.neutron_counts_sum()),
        );

        data.insert(
            "detector_analysis".to_owned(),
            detector_analysis_to_json(self.detectors_analysis().map(|a| a.as_ref())),
        );
        data.insert("remarks".to_owned(), string_slice_to_json(self.remarks()));

        JsonValue::Object(data)
    }

    /// Renders a template file from disk using this [`SpecFile`]'s data and writes
    /// the result to `output`.
    ///
    /// Returns `true` on success, or `false` if reading, parsing, rendering, or writing fails.
    // Ported from: src/SpecFile_template.cpp:SpecFile::write_template
    pub fn write_template<W: Write>(
        &self,
        output: &mut W,
        template_file: &str,
        strip_blocks: bool,
    ) -> bool {
        let Ok(template_content) = fs::read_to_string(template_file) else {
            return false;
        };
        self.write_template_named_str(output, template_file, &template_content, strip_blocks)
    }

    /// Renders a template string directly using this [`SpecFile`]'s data and writes
    /// the result to `output`.
    ///
    /// Returns `true` on success, or `false` if parsing, rendering, or writing fails.
    pub fn write_template_str<W: Write>(
        &self,
        output: &mut W,
        template_content: &str,
        strip_blocks: bool,
    ) -> bool {
        self.write_template_named_str(output, "<string>", template_content, strip_blocks)
    }

    fn write_template_named_str<W: Write>(
        &self,
        output: &mut W,
        template_name: &str,
        template_content: &str,
        strip_blocks: bool,
    ) -> bool {
        let env = build_template_env(strip_blocks);
        let normalized = normalize_inja_dot_indices(template_content);
        let Ok(tmpl) = env.template_from_named_str(template_name, &normalized) else {
            return false;
        };
        let data = self.to_template_json();
        tmpl.render_to_write(&data, output).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::date_time::TimePoint;
    use crate::energy_calibration::EnergyCalibration;
    use crate::location::{CoordinateType, LocationState, RelativeLocation, StateType};

    fn make_sample_spec_file() -> SpecFile {
        let mut sf = SpecFile::new();
        sf.set_instrument_type("PortalMonitor");
        sf.set_manufacturer("Sandia");
        sf.set_instrument_model("SpecModel-1");
        sf.set_instrument_id("SN-12345");
        sf.component_versions = vec![
            ("Firmware".to_owned(), "1.2.3".to_owned()),
            ("Hardware".to_owned(), "RevB".to_owned()),
        ];
        sf.set_remarks(vec!["File remark 1".to_owned(), "File remark 2".to_owned()]);

        let mut m1 = Measurement::new();
        m1.set_gamma_counts(
            Some(Arc::new(vec![0.0, 0.0, 0.0, 10.0, 20.0, 30.0, 0.0, 5.0])),
            120.5,
            125.5,
        );
        m1.set_neutron_counts(vec![1.0, 2.0, 3.0], 125.5);
        m1.set_detector_name("DetA");
        m1.detector_description = "NaI 2x2".to_owned();
        m1.set_sample_number(1);
        m1.set_occupancy_status(OccupancyStatus::Occupied);
        m1.set_source_type(SourceType::Foreground);
        m1.set_remarks(vec!["Meas remark".to_owned()]);
        if let Some(tp) = TimePoint::from_ymd_hms_micro(2023, 6, 15, 14, 30, 45, 500_000) {
            m1.set_start_time(tp);
        }
        let mut cal = EnergyCalibration::new();
        let _ = cal.set_polynomial(8, &[10.0, 3.0, 0.001], &[]);
        let _ = m1.set_energy_calibration(Arc::new(cal));

        let mut loc = LocationState {
            state_type: StateType::Instrument,
            speed: 12.5,
            relative_location: Some(Arc::new(RelativeLocation {
                coord_type: CoordinateType::Cartesian,
                coordinates: [10.0, 20.0, 0.0],
                ..RelativeLocation::default()
            })),
            ..LocationState::default()
        };
        m1.set_position(-106.6504, 35.0844, TimePoint::ZERO);
        if let Some(existing) = m1.location_state() {
            loc.geo_location = existing.geo_location.clone();
        }
        m1.location = Some(Arc::new(loc));

        let mut m2 = Measurement::new();
        m2.set_gamma_counts(
            Some(Arc::new(vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0])),
            60.0,
            62.0,
        );
        m2.set_detector_name("DetA");
        m2.set_sample_number(2);
        m2.set_occupancy_status(OccupancyStatus::NotOccupied);
        m2.set_source_type(SourceType::Background);

        let _ = sf.add_measurement(m1, true);
        let _ = sf.add_measurement(m2, true);

        let mut ana = DetectorAnalysis::new();
        ana.algorithm_creator = "Sandia".to_owned();
        ana.algorithm_name = "GADRAS".to_owned();
        ana.algorithm_description = "ID algo".to_owned();
        ana.algorithm_result_description = "OK".to_owned();
        ana.algorithm_component_versions = vec![("Core".to_owned(), "18.8".to_owned())];
        ana.results.push(DetectorAnalysisResult {
            remark: "Strong peak".to_owned(),
            nuclide: "Cs137".to_owned(),
            activity: 100.0,
            nuclide_type: "Industrial".to_owned(),
            id_confidence: "High".to_owned(),
            distance: 1000.0,
            dose_rate: 0.25,
            real_time: 125.5,
            detector: "DetA".to_owned(),
        });
        sf.set_detectors_analysis(ana);

        sf
    }

    fn render(sf: &SpecFile, tmpl: &str, strip_blocks: bool) -> String {
        let mut buf = Vec::new();
        let ok = sf.write_template_str(&mut buf, tmpl, strip_blocks);
        assert!(ok, "template failed to render: {tmpl}");
        String::from_utf8(buf).unwrap_or_default()
    }

    #[test]
    fn json_context_structure_matches_cpp() {
        let sf = make_sample_spec_file();
        let json = sf.to_template_json();

        assert_eq!(json["instrument_type"], "PortalMonitor");
        assert_eq!(json["manufacturer"], "Sandia");
        assert_eq!(json["instrument_model"], "SpecModel-1");
        assert_eq!(json["instrument_id"], "SN-12345");
        assert_eq!(json["version_components"][0][0], "Firmware");
        assert_eq!(json["version_components"][0][1], "1.2.3");
        assert_eq!(json["remarks"][0], "File remark 1");

        let m0 = &json["measurements"][0];
        assert_eq!(m0["detector_name"], "DetA");
        assert_eq!(m0["detector_type"], "NaI 2x2");
        assert_eq!(m0["occupied"], "true");
        assert_eq!(m0["source_type"], "Foreground");
        assert_eq!(m0["start_time_iso"], "2023-06-15T14:30:45.5");
        assert_eq!(m0["start_time_raw"], 1_686_839_445_i64);
        assert_eq!(m0["sample_number"], 1);
        assert_eq!(m0["detector_ecal_coeffs"][0], 10.0);
        assert_eq!(m0["latitude"], 35.0844);
        assert_eq!(m0["longitude"], -106.6504);
        assert_eq!(m0["speed"], 12.5);
        assert_eq!(m0["dx"], 1.0);
        assert_eq!(m0["dy"], 2.0);

        // m1 has special (unset) start time -> start_time_raw must be absent
        let m1 = &json["measurements"][1];
        assert_eq!(m1["start_time_iso"], "not-a-date-time");
        assert!(m1.get("start_time_raw").is_none());
        assert_eq!(m1["occupied"], "false");
        assert_eq!(m1["source_type"], "Background");

        // Analysis fields
        let ana = &json["detector_analysis"];
        assert_eq!(ana["algorithm_creator"], "Sandia");
        assert_eq!(ana["algorithm_name"], "GADRAS");
        assert_eq!(ana["algorithm_version_components"][0][0], "Core");
        assert_eq!(ana["results"][0]["nuclide"], "Cs137");
        assert_eq!(ana["results"][0]["dose_rate_units"], "uSv");

        // Empty analysis produces {"results": []}
        let empty_sf = SpecFile::new();
        let empty_json = empty_sf.to_template_json();
        assert_eq!(
            empty_json["detector_analysis"]["results"],
            JsonValue::Array(Vec::new())
        );
        assert!(
            empty_json["detector_analysis"]
                .get("algorithm_name")
                .is_none()
        );
    }

    #[test]
    fn format_and_time_callbacks() {
        let sf = make_sample_spec_file();
        assert_eq!(render(&sf, "{{ format('%.2f', 3.14159) }}", false), "3.14");
        assert_eq!(
            render(&sf, "{{ format('%08.3f', 1.5) }}", false),
            "0001.500"
        );
        assert_eq!(render(&sf, "{{ format('%+.1f', 2.5) }}", false), "+2.5");
        assert_eq!(
            render(&sf, "{{ format('%-6.1f|', 2.5) }}", false),
            "2.5   |"
        );
        assert_eq!(
            render(&sf, "{{ format('%.2e', 1234.5) }}", false),
            "1.23e+03"
        );
        assert_eq!(
            render(&sf, "{{ format('%.2E', 0.005) }}", false),
            "5.00E-03"
        );
        assert_eq!(render(&sf, "{{ format('%g', 100.0) }}", false), "100");
        assert_eq!(
            render(&sf, "{{ format('100%% = %.0f', 1.0) }}", false),
            "100% = 1"
        );

        assert_eq!(
            render(
                &sf,
                "{{ format_time('%Y-%m-%d %H:%M:%S', measurements[0].start_time_raw) }}",
                false
            ),
            "2023-06-15 14:30:45"
        );

        assert_eq!(
            render(&sf, "{{ pt_min_sec(125.5, 2) }}", false),
            "PT2M5.50S"
        );
        assert_eq!(render(&sf, "{{ pt_min_sec(65.0, 0) }}", false), "PT1M5S");
        assert_eq!(
            render(&sf, "{{ hr_min_sec(3665.5, 2) }}", false),
            "01:01:05.50"
        );
        assert_eq!(render(&sf, "{{ hr_min_sec(5.0, 0) }}", false), "00:00:005");
    }

    #[test]
    fn math_array_and_queue_callbacks() {
        let sf = make_sample_spec_file();
        assert_eq!(
            render(&sf, "{{ format('%.1f', add(1.5, 2.5)) }}", false),
            "4.0"
        );
        assert_eq!(
            render(&sf, "{{ format('%.1f', subtract(5.0, 1.5)) }}", false),
            "3.5"
        );
        assert_eq!(
            render(&sf, "{{ format('%.1f', multiply(3.0, 4.0)) }}", false),
            "12.0"
        );
        assert_eq!(
            render(&sf, "{{ format('%.1f', divide(9.0, 2.0)) }}", false),
            "4.5"
        );
        assert_eq!(
            render(&sf, "{{ format('%.1f', sqrt(16.0)) }}", false),
            "4.0"
        );
        assert_eq!(
            render(&sf, "{{ format('%.1f', pow(2.0, 3.0)) }}", false),
            "8.0"
        );
        assert_eq!(render(&sf, "{{ modulus(10, 3) }}", false), "1");
        assert_eq!(render(&sf, "{{ increment(4) }}", false), "5");
        assert_eq!(render(&sf, "{{ decrement(4) }}", false), "3");
        assert_eq!(render(&sf, "{{ truncate(4.9) }}", false), "4");

        // rand within [5, 5] must return 5
        assert_eq!(render(&sf, "{{ rand(5, 5) }}", false), "5");

        // compress_countedzeros
        assert_eq!(
            render(
                &sf,
                "{% for v in compress_countedzeros(measurements[0].gamma_counts) %}{{ format('%.0f', v) }} {% endfor %}",
                false
            ),
            "0 3 10 20 30 0 1 5 "
        );

        // sum_arrays
        assert_eq!(
            render(
                &sf,
                "{% for v in sum_arrays([1, 2, 3], [4, 5, 6]) %}{{ format('%.0f', v) }},{% endfor %}",
                false
            ),
            "5,7,9,"
        );

        // sum_counts_in_window
        assert_eq!(
            render(
                &sf,
                "{{ format('%.2f', sum_counts_in_window([10, 20, 30, 40], 1.5, 3.5)) }}",
                false
            ),
            "35.00"
        );

        // queue helpers
        assert_eq!(
            render(
                &sf,
                "{% set q = init_queue(3) %}{% set q = push_queue(q, 2.0) %}{% set q = push_queue(q, 3.5) %}{{ format('%.1f', sum_queue(q)) }}",
                false
            ),
            "5.5"
        );
    }

    #[test]
    fn filter_reslice_and_file_render() {
        let sf = make_sample_spec_file();

        assert_eq!(
            render(
                &sf,
                "{{ length(filter(measurements, 'source_type', 'Foreground')) }}",
                false
            ),
            "1"
        );
        assert_eq!(
            render(
                &sf,
                "{{ length(filter(measurements, 'source_type', 'Calibration')) }}",
                false
            ),
            "0"
        );

        // reslice_data (both modes)
        let mut ts_sf = SpecFile::new();
        for s in 1..=4 {
            let mut m = Measurement::new();
            m.set_gamma_counts(Some(Arc::new(vec![s as f32])), 1.0, 1.0);
            m.set_detector_name("D1");
            m.set_sample_number(s);
            m.set_source_type(SourceType::Foreground);
            let _ = ts_sf.add_measurement(m, true);
        }
        assert_eq!(
            render(
                &ts_sf,
                "{% for row in reslice_data(measurements, 2, 'Foreground', true) %}[{% for m in row %}{{ m.sample_number }}{% endfor %}]{% endfor %}",
                false
            ),
            "[12][34]"
        );
        assert_eq!(
            render(
                &ts_sf,
                "{% for row in reslice_data(measurements, 2, 'Foreground', false) %}[{% for m in row %}{{ m.sample_number }}{% endfor %}]{% endfor %}",
                false
            ),
            "[13][24]"
        );

        // File-based write_template + XML no auto-escape + strip_blocks
        let dir = tempfile::tempdir();
        assert!(dir.is_ok());
        if let Ok(dir) = dir {
            let tmpl_path = dir.path().join("report.xml");
            let write_res = fs::write(
                &tmpl_path,
                "<Report>\n{% if manufacturer == 'Sandia' %}\n  <Mfg>{{ manufacturer }}</Mfg>\n{% endif %}\n</Report>\n",
            );
            assert!(write_res.is_ok());

            let mut out = Vec::new();
            let path_str = tmpl_path.to_string_lossy();
            assert!(sf.write_template(&mut out, &path_str, true));
            let rendered = String::from_utf8(out).unwrap_or_default();
            assert_eq!(rendered, "<Report>\n  <Mfg>Sandia</Mfg>\n</Report>\n");
        }
    }

    #[test]
    fn error_handling_returns_false() {
        let sf = make_sample_spec_file();
        let mut buf = Vec::new();
        assert!(!sf.write_template(&mut buf, "/nonexistent/path/template.inja", false));
        assert!(!sf.write_template_str(&mut buf, "{{ modulus(10, 0) }}", false));
        assert!(!sf.write_template_str(&mut buf, "{{ sum_arrays([1, 2], [1]) }}", false));
        assert!(!sf.write_template_str(&mut buf, "{{ unclosed", false));
    }

    #[test]
    fn matches_cpp_inja_oracle_byte_for_byte() {
        let sf = make_sample_spec_file();
        let tmpl = concat!(
            "inst={{ instrument_type }}|{{ manufacturer }}|{{ instrument_model }}|{{ instrument_id }}\n",
            "remarks={% for r in remarks %}[{{ r }}]{% endfor %}\n",
            "glt={{ format(\"%.2f\", gamma_live_time) }} grt={{ format(\"%.2f\", gamma_real_time) }} gsum={{ format(\"%.1f\", gamma_count_sum) }} nsum={{ format(\"%.1f\", neutron_counts_sum) }}\n",
            "m0_det={{ measurements.0.detector_name }}|{{ measurements.0.occupied }}|{{ measurements.0.source_type }}|{{ measurements.0.sample_number }}\n",
            "m0_time={{ measurements.0.start_time_iso }}|{{ measurements.0.start_time_raw }}|{{ format_time(\"%Y-%m-%d %H:%M:%S\", measurements.0.start_time_raw) }}\n",
            "m0_gps={{ format(\"%.4f\", measurements.0.latitude) }},{{ format(\"%.4f\", measurements.0.longitude) }}\n",
            "m1_time={{ measurements.1.start_time_iso }}|exists_raw={{ existsIn(measurements.1, \"start_time_raw\") }}\n",
            "ana={{ detector_analysis.algorithm_creator }}|{{ detector_analysis.algorithm_name }}|{{ detector_analysis.results.0.nuclide }}|{{ detector_analysis.results.0.dose_rate_units }}|{{ format(\"%.2f\", detector_analysis.results.0.dose_rate) }}\n",
            "fmt_f={{ format(\"%.2f\", 3.14159) }}|{{ format(\"%08.3f\", 1.5) }}|{{ format(\"%+.1f\", 2.5) }}|{{ format(\"%-6.1f|\", 2.5) }}|{{ format(\"%06.2f\", -1.2) }}|{{ format(\"%#.0f\", 2.5) }}\n",
            "fmt_e={{ format(\"%.2e\", 1234.5) }}|{{ format(\"%.2E\", 0.005) }}|{{ format(\"%.1e\", 9.99) }}\n",
            "fmt_g={{ format(\"%g\", 100.0) }}|{{ format(\"%#g\", 100.0) }}|{{ format(\"%.2g\", 99.9) }}|{{ format(\"%g\", 0.00001) }}|{{ format(\"%g\", 0.0001) }}|{{ format(\"%g\", 0.0) }}\n",
            "pt={{ pt_min_sec(125.5, 2) }}|{{ pt_min_sec(65.0, 0) }}|{{ pt_min_sec(5.5, 3) }}\n",
            "hms={{ hr_min_sec(3665.5, 2) }}|{{ hr_min_sec(5.0, 0) }}|{{ hr_min_sec(7322.125, 3) }}\n",
            "ccz={% for v in compress_countedzeros(measurements.0.gamma_counts) %}{{ format(\"%.0f\", v) }} {% endfor %}\n",
            "sumarr={% for v in sum_arrays(measurements.0.gamma_counts, measurements.1.gamma_counts) %}{{ format(\"%.0f\", v) }} {% endfor %}\n",
            "math={{ format(\"%.2f\", add(1.5, 2.5)) }}|{{ format(\"%.2f\", subtract(5.0, 1.5)) }}|{{ format(\"%.2f\", multiply(3.0, 4.0)) }}|{{ format(\"%.2f\", divide(9.0, 2.0)) }}|{{ format(\"%.2f\", sqrt(16.0)) }}|{{ format(\"%.2f\", pow(2.0, 3.0)) }}|{{ modulus(10, 3) }}|{{ modulus(-10, 3) }}|{{ increment(4) }}|{{ decrement(4) }}|{{ truncate(4.9) }}|{{ truncate(-4.9) }}|{{ rand(7, 7) }}\n",
            "win={{ format(\"%.4f\", sum_counts_in_window(measurements.0.gamma_counts, 3.5, 6.5)) }}|{{ format(\"%.4f\", sum_counts_in_window(measurements.1.gamma_counts, 1.5, 4.5)) }}|{{ format(\"%.4f\", sum_counts_in_window(measurements.1.gamma_counts, 2.0, 5.0)) }}\n",
            "filt={{ length(filter(measurements, \"source_type\", \"Foreground\")) }}|{{ length(filter(measurements, \"source_type\", \"Background\")) }}\n",
            "reslice_t={% for row in reslice_data(measurements, 1, \"Foreground\", true) %}[{% for m in row %}{{ m.sample_number }}{% endfor %}]{% endfor %}\n",
            "reslice_f={% for row in reslice_data(measurements, 1, \"Foreground\", false) %}[{% for m in row %}{{ m.sample_number }}{% endfor %}]{% endfor %}\n",
            "queue={% set q = init_queue(3) %}{% set q = push_queue(q, 1.5) %}{% set q = push_queue(q, 2.5) %}{% set q = push_queue(q, 3.0) %}{% set q = push_queue(q, 4.0) %}{{ format(\"%.2f\", sum_queue(q)) }}\n",
        );

        let expected_cpp_output = concat!(
            "inst=PortalMonitor|Sandia|SpecModel-1|SN-12345\n",
            "remarks=[File remark 1][File remark 2]\n",
            "glt=180.50 grt=187.50 gsum=101.0 nsum=6.0\n",
            "m0_det=DetA|true|Foreground|1\n",
            "m0_time=2023-06-15T14:30:45.5|1686839445|2023-06-15 14:30:45\n",
            "m0_gps=35.0844,-106.6504\n",
            "m1_time=not-a-date-time|exists_raw=false\n",
            "ana=Sandia|GADRAS|Cs137|uSv|0.25\n",
            "fmt_f=3.14|0001.500|+2.5|2.5   ||-01.20|2.\n",
            "fmt_e=1.23e+03|5.00E-03|1.0e+01\n",
            "fmt_g=100|100.000|1e+02|1e-05|0.0001|0\n",
            "pt=PT2M5.50S|PT1M5S|PT0M5.500S\n",
            "hms=01:01:05.50|00:00:005|02:02:02.125\n",
            "ccz=0 3 10 20 30 0 1 5 \n",
            "sumarr=1 2 3 14 25 36 7 13 \n",
            "math=4.00|3.50|12.00|4.50|4.00|8.00|1|-1|5|3|4|-4|7\n",
            "win=45.0000|7.0000|9.0000\n",
            "filt=1|1\n",
            "reslice_t=[1]\n",
            "reslice_f=[1]\n",
            "queue=9.50\n",
        );

        assert_eq!(render(&sf, tmpl, false), expected_cpp_output);

        let strip_tmpl = "<Report>\n  {% if manufacturer == \"Sandia\" %}\n  <Mfg>{{ manufacturer }}</Mfg>\n  {% endif %}\n</Report>\n";
        let expected_strip = "<Report>\n  <Mfg>Sandia</Mfg>\n</Report>\n";
        assert_eq!(render(&sf, strip_tmpl, true), expected_strip);
    }

    #[test]
    fn inja_builtin_compat_functions() {
        let sf = make_sample_spec_file();
        assert_eq!(render(&sf, "{{ at(remarks, 1) }}", false), "File remark 2");
        assert_eq!(
            render(&sf, "{{ first(remarks) }}|{{ last(remarks) }}", false),
            "File remark 1|File remark 2"
        );
        assert_eq!(
            render(
                &sf,
                "{{ upper(manufacturer) }}|{{ lower(manufacturer) }}|{{ capitalize('hello') }}",
                false
            ),
            "SANDIA|sandia|Hello"
        );
        assert_eq!(
            render(&sf, "{{ replace('a-b-c', '-', '_') }}", false),
            "a_b_c"
        );
        assert_eq!(
            render(&sf, "{{ join(remarks, ', ') }}", false),
            "File remark 1, File remark 2"
        );
        assert_eq!(render(&sf, "{{ round(3.14159, 2) }}", false), "3.14");
        assert_eq!(
            render(&sf, "{{ min([3, 1, 2]) }}|{{ max([3, 1, 2]) }}", false),
            "1|3"
        );
        assert_eq!(
            render(&sf, "{{ join(sort([3, 1, 2]), ',') }}", false),
            "1,2,3"
        );
        assert_eq!(
            render(&sf, "{{ int('42') }}|{{ float('3.5') }}", false),
            "42|3.5"
        );
        assert_eq!(
            render(
                &sf,
                "{{ exists('manufacturer') }}|{{ exists('nope') }}",
                false
            ),
            "true|false"
        );
        assert_eq!(
            render(&sf, "{{ default(missing_var, 'fallback') }}", false),
            "fallback"
        );
        assert_eq!(
            render(
                &sf,
                "{{ even(4) }}|{{ odd(3) }}|{{ divisibleBy(12, 4) }}",
                false
            ),
            "true|true|true"
        );
        assert_eq!(
            render(
                &sf,
                "{{ isArray(remarks) }}|{{ isBoolean(true) }}|{{ isInteger(5) }}|{{ isFloat(1.5) }}|{{ isNumber(5) }}|{{ isObject(detector_analysis) }}|{{ isString(manufacturer) }}",
                false
            ),
            "true|true|true|true|true|true|true"
        );
        assert_eq!(
            render(&sf, "{{ template_error('test msg') }}", false),
            "test msg"
        );
    }
}
