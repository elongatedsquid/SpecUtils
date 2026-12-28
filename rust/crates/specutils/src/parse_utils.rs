// Ported from: SpecUtils/ParseUtils.h, src/ParseUtils.cpp

use std::io::{BufRead, Read, Write};

use crate::string_algo::{
    icontains_bytes, iequals_ascii, ireplace_all, levenshtein_distance, parse_float, split,
    to_lower_ascii, trim,
};
use crate::{Result, SpecUtilsError};

/// Stateful line reader that mirrors C++ `while (SpecUtils::safe_get_line(is, line, max_len))`
/// EOF/failbit semantics identically (including yielding a trailing empty line after a final
/// newline).
#[derive(Debug)]
pub struct SafeLineReader<R> {
    reader: R,
    eof_reached: bool,
}

impl<R: BufRead> SafeLineReader<R> {
    /// Wraps a [`BufRead`] source.
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            eof_reached: false,
        }
    }

    /// Reads the next line into `out`, returning `Ok(true)` while the stream remains valid
    /// (matching C++ `static_cast<bool>(safe_get_line(is, t, max_length))`).
    pub fn next_line(&mut self, out: &mut Vec<u8>, max_length: usize) -> std::io::Result<bool> {
        out.clear();
        if self.eof_reached {
            return Ok(false);
        }

        loop {
            if max_length != 0 && out.len() >= max_length {
                return Ok(true);
            }
            let buf = self.reader.fill_buf()?;
            if buf.is_empty() {
                self.eof_reached = true;
                return Ok(true);
            }
            let b = buf[0];
            self.reader.consume(1);

            match b {
                b'\r' => {
                    let next = self.reader.fill_buf()?;
                    if next.first() == Some(&b'\n') {
                        self.reader.consume(1);
                    }
                    return Ok(true);
                }
                b'\n' => {
                    return Ok(true);
                }
                _ => {
                    out.push(b);
                    if max_length != 0 && out.len() == max_length {
                        let next = self.reader.fill_buf()?;
                        if next.is_empty() {
                            self.eof_reached = true;
                        } else if next[0] == b'\r' {
                            self.reader.consume(1);
                            let after_cr = self.reader.fill_buf()?;
                            if after_cr.first() == Some(&b'\n') {
                                self.reader.consume(1);
                            }
                        } else if next[0] == b'\n' {
                            self.reader.consume(1);
                        }
                        return Ok(true);
                    }
                }
            }
        }
    }

    /// Reads the next line as a `String` (lossy UTF-8 conversion).
    pub fn next_line_str(&mut self, out: &mut String, max_length: usize) -> std::io::Result<bool> {
        let mut bytes = Vec::new();
        let ok = self.next_line(&mut bytes, max_length)?;
        out.clear();
        if ok {
            match String::from_utf8(bytes) {
                Ok(s) => *out = s,
                Err(e) => *out = String::from_utf8_lossy(e.as_bytes()).into_owned(),
            }
        }
        Ok(ok)
    }
}

/// Reads a single line terminated by `\n`, `\r`, or `\r\n`, stopping at `max_length` bytes if
/// non-zero (and consuming any immediately following `\r\n`/`\r`/`\n` terminator when the limit is
/// hit, matching C++ `safe_get_line`).
///
/// Returns `Ok(true)` if data or a line ending was read (stream not yet at EOF prior to call),
/// or `Ok(false)` if EOF was hit before any bytes or newline were read.
// Ported from: src/ParseUtils.cpp:safe_get_line
pub fn safe_get_line<R: BufRead>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_length: usize,
) -> std::io::Result<bool> {
    out.clear();
    let mut hit_eof = false;

    loop {
        if max_length != 0 && out.len() >= max_length {
            break;
        }
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            hit_eof = true;
            break;
        }
        let b = buf[0];
        reader.consume(1);

        match b {
            b'\r' => {
                let next = reader.fill_buf()?;
                if next.first() == Some(&b'\n') {
                    reader.consume(1);
                }
                return Ok(true);
            }
            b'\n' => {
                return Ok(true);
            }
            _ => {
                out.push(b);
                if max_length != 0 && out.len() == max_length {
                    let next = reader.fill_buf()?;
                    if next.is_empty() {
                        hit_eof = true;
                    } else if next[0] == b'\r' {
                        reader.consume(1);
                        let after_cr = reader.fill_buf()?;
                        if after_cr.first() == Some(&b'\n') {
                            reader.consume(1);
                        }
                    } else if next[0] == b'\n' {
                        reader.consume(1);
                    }
                    return Ok(!hit_eof || !out.is_empty());
                }
            }
        }
    }

    Ok(!hit_eof || !out.is_empty())
}

/// String wrapper around [`safe_get_line`] (lossily converting invalid UTF-8 bytes).
pub fn safe_get_line_str<R: BufRead>(
    reader: &mut R,
    out: &mut String,
    max_length: usize,
) -> std::io::Result<bool> {
    let mut bytes = Vec::new();
    let ok = safe_get_line(reader, &mut bytes, max_length)?;
    out.clear();
    match String::from_utf8(bytes) {
        Ok(s) => *out = s,
        Err(e) => *out = String::from_utf8_lossy(e.as_bytes()).into_owned(),
    }
    Ok(ok)
}

/// Expands N42 counted-zeros compression (`0.0, N` -> `N` zeros) in two fast passes:
/// pass 1 validates and computes exact output length; pass 2 allocates a single zeroed buffer
/// and writes only non-zero values (optionally clamping `<= 2 * f32::MIN_POSITIVE` to `0.0`
/// and accumulating the exact `f64` sum in the same pass).
pub(crate) fn expand_counted_zeros_fast(
    data: &[f32],
    clamp_cambio_min_positive: bool,
) -> Result<(Vec<f32>, f64)> {
    let ninput = data.len();

    // Pass 1: validate and compute exact output length (touches only the compact input slice).
    let mut total_len = 0usize;
    let mut i = 0usize;
    while i < ninput {
        let val = data[i];
        if val != 0.0 || i + 1 == ninput || data[i + 1] == 0.0 {
            total_len += 1;
        } else {
            i += 1;
            let count_f = data[i];
            if count_f.is_nan() || count_f.is_infinite() {
                return Err(SpecUtilsError::Parse(
                    "Invalid counted zeros: inf or NaN number of elements specified".to_owned(),
                ));
            }
            if count_f <= 0.5 {
                return Err(SpecUtilsError::Parse(
                    "Invalid counted zeros: less than one number of zeros".to_owned(),
                ));
            }
            if count_f > 65537.0 {
                return Err(SpecUtilsError::Parse(
                    "Invalid counted zeros: too large number of zeros".to_owned(),
                ));
            }
            let nzeroes = (count_f + 0.5).floor() as usize;
            if total_len + nzeroes > 131072 {
                return Err(SpecUtilsError::Parse(
                    "Invalid counted zeros: too many total elements".to_owned(),
                ));
            }
            total_len += nzeroes;
        }

        if total_len > 131072 {
            return Err(SpecUtilsError::Parse(
                "Too many total elements when expanding zeros".to_owned(),
            ));
        }
        i += 1;
    }

    // Pass 2: single zeroed allocation (`calloc`), writing only non-zero entries.
    let mut answer = vec![0.0_f32; total_len];
    let mut sum = 0.0_f64;
    let mut out_idx = 0usize;
    let mut i = 0usize;
    let min_pos_thresh = 2.0 * f32::MIN_POSITIVE;
    while i < ninput {
        let mut val = data[i];
        if val != 0.0 || i + 1 == ninput || data[i + 1] == 0.0 {
            if clamp_cambio_min_positive && val > 0.0 && val <= min_pos_thresh {
                val = 0.0;
            }
            if val != 0.0 {
                answer[out_idx] = val;
                sum += f64::from(val);
            }
            out_idx += 1;
        } else {
            i += 1;
            let nzeroes = (data[i] + 0.5).floor() as usize;
            out_idx += nzeroes;
        }
        i += 1;
    }

    Ok((answer, sum))
}

/// Expands N42 counted-zeros compression (`0.0, N` -> `N` zeros).
// Ported from: src/ParseUtils.cpp:expand_counted_zeros
pub fn expand_counted_zeros(data: &[f32]) -> Result<Vec<f32>> {
    expand_counted_zeros_fast(data, false).map(|(v, _)| v)
}

/// Performs N42 counted-zero compression (treating values with `|x| < 10*f32::MIN_POSITIVE` as 0).
// Ported from: src/ParseUtils.cpp:compress_to_counted_zeros
pub fn compress_to_counted_zeros(input: &[f32]) -> Vec<f32> {
    let mut results = Vec::new();
    let epsilon = 10.0_f32 * f32::MIN_POSITIVE;
    let nbin = input.len();
    let mut bin = 0usize;

    while bin < nbin {
        let is_zero = input[bin].abs() < epsilon;
        if !is_zero {
            results.push(input[bin]);
            bin += 1;
        } else {
            results.push(0.0);
            let mut nbin_zeroes = 0usize;
            while bin < nbin && input[bin].abs() < epsilon {
                nbin_zeroes += 1;
                bin += 1;
            }
            results.push(nbin_zeroes as f32);
        }
    }

    results
}

fn remove_deg_min_sec_words(s: &str) -> String {
    const WORDS: [&str; 6] = ["degree", "minute", "second", "deg", "min", "sec"];
    let bytes = s.as_bytes();
    let mut answer = String::with_capacity(s.len());
    let mut pos = 0usize;

    while pos < bytes.len() {
        let matched = WORDS.iter().find(|&&w| {
            let end = (pos + w.len()).min(bytes.len());
            bytes[pos..end].eq_ignore_ascii_case(w.as_bytes())
        });

        let Some(&word) = matched else {
            answer.push(bytes[pos] as char);
            pos += 1;
            continue;
        };

        answer.push(' ');
        pos += word.len();
        let has_s = pos < bytes.len()
            && (bytes[pos] == b's' || (bytes[pos] == b'S' && bytes[pos - 1].is_ascii_uppercase()));
        let is_south = {
            let end = (pos + 5).min(bytes.len());
            bytes[pos..end].eq_ignore_ascii_case(b"south")
        };
        if has_s && !is_south {
            pos += 1;
        }
    }

    answer
}

/// Parses `"25°47\"17.820' N"` style degrees-minutes-seconds into decimal degrees and direction.
/// Returns `(-999.9, '\0')` on failure.
// Ported from: src/ParseUtils.cpp:conventional_lat_or_long_str_to_flt
pub fn conventional_lat_or_long_str_to_flt_with_dir(input: &str) -> (f64, char) {
    let mut cleaned: String = input
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'.' {
                b as char
            } else {
                ' '
            }
        })
        .collect();
    trim(&mut cleaned);

    // Match `sscanf("%lf %lf %lf %c", &degrees, &minutes, &seconds, &dir)`:
    let mut rest = cleaned.as_str();
    let Some((degrees, r1)) = parse_sscanf_f64(rest) else {
        return (-999.9, '\0');
    };
    rest = r1;
    let Some((minutes, r2)) = parse_sscanf_f64(rest) else {
        return (-999.9, '\0');
    };
    rest = r2;
    let Some((seconds, r3)) = parse_sscanf_f64(rest) else {
        return (-999.9, '\0');
    };
    let r3 =
        r3.trim_start_matches(|c: char| c.is_ascii() && crate::string_algo::is_c_space(c as u8));
    let Some(dir_byte) = r3.bytes().next() else {
        return (-999.9, '\0');
    };

    let value = degrees + (minutes / 60.0) + (seconds / 3600.0);
    let direction = dir_byte.to_ascii_uppercase() as char;
    match direction {
        'N' | 'E' => (value, direction),
        'S' | 'W' => (-value, direction),
        _ => (-999.9, '\0'),
    }
}

fn parse_sscanf_f64(s: &str) -> Option<(f64, &str)> {
    let s = s.trim_start_matches(|c: char| c.is_ascii() && crate::string_algo::is_c_space(c as u8));
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut i = 0usize;
    if matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let mut has_digits = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digits = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            has_digits = true;
            i += 1;
        }
    }
    if !has_digits {
        return None;
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        let dstart = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > dstart {
            i = j;
        }
    }
    let val: f64 = s[..i].parse().ok()?;
    Some((val, &s[i..]))
}

/// Parses a single DMS coordinate string into decimal degrees, returning `-999.9` on failure.
// Ported from: src/ParseUtils.cpp:conventional_lat_or_long_str_to_flt
pub fn conventional_lat_or_long_str_to_flt(input: &str) -> f64 {
    conventional_lat_or_long_str_to_flt_with_dir(input).0
}

/// Parses a latitude and longitude pair in either order.
// Ported from: src/ParseUtils.cpp:conventional_lat_and_long_strs_to_flt
pub fn conventional_lat_and_long_strs_to_flt(first: &str, second: &str) -> Option<(f64, f64)> {
    let (mut lat, first_dir) = conventional_lat_or_long_str_to_flt_with_dir(first);
    let (mut lon, second_dir) = conventional_lat_or_long_str_to_flt_with_dir(second);

    let is_lat = |dir: char| matches!(dir, 'N' | 'S');
    if first_dir == '\0' || second_dir == '\0' || is_lat(first_dir) == is_lat(second_dir) {
        return None;
    }
    if !is_lat(first_dir) {
        std::mem::swap(&mut lat, &mut lon);
    }
    if valid_longitude(lon) && valid_latitude(lat) {
        Some((lat, lon))
    } else {
        None
    }
}

/// Checks whether `|latitude| <= 90.0` and finite.
// Ported from: src/ParseUtils.cpp:valid_latitude
pub fn valid_latitude(latitude: f64) -> bool {
    latitude.is_finite() && latitude.abs() <= 90.0
}

/// Checks whether `|longitude| <= 180.0` and finite.
// Ported from: src/ParseUtils.cpp:valid_longitude
pub fn valid_longitude(longitude: f64) -> bool {
    longitude.is_finite() && longitude.abs() <= 180.0
}

/// Parses `"25°47\"17.820' N / 80°19\"25.500' W"` into `(lat, lon)`.
// Ported from: src/ParseUtils.cpp:parse_deg_min_sec_lat_lon
pub fn parse_deg_min_sec_lat_lon(input: &str) -> Option<(f64, f64)> {
    let slash_pos = input.find('/')?;
    let clean = |part: &str| -> String {
        let mut s: String = part
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b == b'.' {
                    b as char
                } else {
                    ' '
                }
            })
            .collect();
        s = remove_deg_min_sec_words(&s);
        ireplace_all(&mut s, "  ", " ");
        s
    };

    let latstr = clean(&input[..slash_pos]);
    let lonstr = clean(&input[slash_pos + 1..]);
    conventional_lat_and_long_strs_to_flt(&latstr, &lonstr)
}

/// Extracts sample number from a remark string (e.g. `"Survey = 5"`), returning `-1` on failure.
// Ported from: src/ParseUtils.cpp:sample_num_from_remark
pub fn sample_num_from_remark(remark: &str) -> i32 {
    let lower = remark.to_ascii_lowercase();
    let Some(pos) = lower.find("survey").or_else(|| lower.find("sample")) else {
        return -1;
    };
    let rest = &lower[pos + 6..];
    let rest = rest.trim_start_matches([' ', '\t', '=']);
    if rest.is_empty() {
        return -1;
    }
    // Match `stringstream >> int`: optional sign + digits (clamping/failing on overflow like iostream).
    parse_iostream_i32(rest).unwrap_or(-1)
}

fn parse_iostream_i32(s: &str) -> Option<i32> {
    let s = s.trim_start_matches(|c: char| c.is_ascii() && crate::string_algo::is_c_space(c as u8));
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut i = 0usize;
    if matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return None;
    }
    s[..i].parse::<i32>().ok()
}

/// Extracts speed in m/s from a remark string (e.g. `"Speed = 5 mph"` or `"V=221.14cm/s"`).
// Ported from: src/ParseUtils.cpp:speed_from_remark
pub fn speed_from_remark(remark: &str) -> Result<f32> {
    let mut lower = remark.to_owned();
    to_lower_ascii(&mut lower);

    let speedstr = if let Some(pos) = lower.find("speed") {
        let rest = lower[pos + 5..].trim_start_matches(['=', ' ', '\t']);
        if rest.is_empty() {
            return Ok(0.0);
        }
        rest
    } else if let Some(pos) = lower.find("v=") {
        let rest = lower[pos + 2..].trim_start_matches([' ', '\t']);
        if rest.is_empty() {
            return Err(SpecUtilsError::Parse("not found".to_owned()));
        }
        rest
    } else {
        return Err(SpecUtilsError::Parse("not found".to_owned()));
    };

    let Some(speed) = parse_float(speedstr) else {
        return Err(SpecUtilsError::Parse(format!(
            "invalid speed value ('{speedstr}')."
        )));
    };

    for (i, b) in speedstr.bytes().enumerate() {
        if !b.is_ascii_digit() && !matches!(b, b' ' | b'\t' | b'.') {
            let unitstr = &speedstr[i..];
            let conversion = if unitstr.starts_with("m/s") {
                1.0_f32
            } else if unitstr.starts_with("mph") {
                0.44704_f32
            } else if unitstr.starts_with("cm/s") {
                0.01_f32
            } else {
                0.0_f32
            };
            return Ok(conversion * speed);
        }
    }

    Err(SpecUtilsError::Parse(
        "Failed to find speed units.".to_owned(),
    ))
}

/// Extracts detector name from a remark string (e.g. `"Det=Aa1"` or `"Ba2"`).
// Ported from: src/ParseUtils.cpp:detector_name_from_remark
pub fn detector_name_from_remark(remark: &str) -> String {
    let lower = remark.to_ascii_lowercase();
    if let Some(pos) = lower.find("det") {
        let sub = &remark[pos..];
        if let Some(sep) = sub.find(['=', ' ']) {
            let mut det_identifier = sub[..sep].to_ascii_lowercase();
            trim(&mut det_identifier);
            if det_identifier == "det"
                || det_identifier == "detector"
                || levenshtein_distance(&det_identifier, "detector", 128) < 3
            {
                let after = sub[sep..].trim_start_matches([' ', '=']);
                let end = after.find(' ').unwrap_or(after.len());
                return after[..end].to_owned();
            }
        }
    }

    for field in split(remark, ", \t\r\n") {
        let fb = field.as_bytes();
        if fb.len() < 3 || fb.len() > 4 || !fb[fb.len() - 1].is_ascii_digit() || fb[1] != b'a' {
            continue;
        }
        if !matches!(fb[0], b'A' | b'B' | b'C' | b'D') {
            continue;
        }
        return field;
    }

    String::new()
}

fn pos_from_remark_helper(remark: &str, label: &str) -> Result<f32> {
    let lower = remark.to_ascii_lowercase();
    let Some(pos) = lower.find(label) else {
        return Err(SpecUtilsError::Parse("Not found".to_owned()));
    };
    let rest = lower[pos + label.len()..].trim_start_matches([' ', '\t']);
    if rest.is_empty() {
        return Err(SpecUtilsError::Parse(format!(
            "No characters after '{label}'"
        )));
    }
    parse_float(rest).ok_or_else(|| SpecUtilsError::Parse(format!("'{rest}' not numeric value.")))
}

/// Extracts `dx=` value from a remark string.
// Ported from: src/ParseUtils.cpp:dx_from_remark
pub fn dx_from_remark(remark: &str) -> Result<f32> {
    pos_from_remark_helper(remark, "dx=")
}

/// Extracts `dy=` value from a remark string.
// Ported from: src/ParseUtils.cpp:dy_from_remark
pub fn dy_from_remark(remark: &str) -> Result<f32> {
    pos_from_remark_helper(remark, "dy=")
}

/// Extracts `dz=` value from a remark string.
// Ported from: src/ParseUtils.cpp:dz_from_remark
pub fn dz_from_remark(remark: &str) -> Result<f32> {
    pos_from_remark_helper(remark, "dz=")
}

/// Finds `@<number> <units>` distance text in a PCF title string.
// Ported from: src/ParseUtils.cpp:distance_from_pcf_title
pub fn distance_from_pcf_title(remark: &str) -> String {
    let Some(pos) = remark.find('@') else {
        return String::new();
    };
    let rest = remark[pos + 1..].trim_start_matches([' ', '\t']);
    if rest.is_empty() {
        return String::new();
    }
    let Some((dist, after)) = parse_sscanf_f64(rest) else {
        return String::new();
    };
    let after =
        after.trim_start_matches(|c: char| c.is_ascii() && crate::string_algo::is_c_space(c as u8));
    let unit_end = after
        .bytes()
        .position(crate::string_algo::is_c_space)
        .unwrap_or(after.len());
    let units = &after[..unit_end];
    // C++ `std::to_string(double)` prints with `%.6f`.
    format!("{dist:.6} {units}")
}

/// Returns dose-rate unit conversion factor relative to `1.0 uSv/h`.
// Ported from: src/ParseUtils.cpp:dose_units_usvPerH
pub fn dose_units_usv_per_h(bytes: &[u8]) -> Result<f32> {
    if bytes.is_empty() {
        return Err(SpecUtilsError::Parse("no dose units specified.".to_owned()));
    }

    if icontains_bytes(bytes, b"uSv") || icontains_bytes(bytes, b"\xc2\xb5Sv") {
        return Ok(1.0);
    }

    if (icontains_bytes(bytes, b"sv") || icontains_bytes(bytes, b"siev"))
        && (icontains_bytes(bytes, b"micro")
            || icontains_bytes(bytes, b"\xc2\xb5")
            || bytes[0] == 194)
    {
        return Ok(1.0);
    }

    if icontains_bytes(bytes, b"nSv") {
        return Ok(0.001);
    }

    if icontains_bytes(bytes, b"rem") {
        if icontains_bytes(bytes, b"&#xB5;")
            || icontains_bytes(bytes, b"uRem")
            || icontains_bytes(bytes, b"micro")
        {
            return Ok(0.01);
        }
        if icontains_bytes(bytes, b"milli") || icontains_bytes(bytes, b"mRem") {
            return Ok(10.0);
        }
    }

    Err(SpecUtilsError::Parse(format!(
        "Unrecognized dose units '{}'",
        String::from_utf8_lossy(bytes)
    )))
}

/// Converts N42-2006 instrument types to N42-2012 `RadInstrumentClassCode` strings.
// Ported from: src/ParseUtils.cpp:convert_n42_instrument_type_from_2006_to_2012
pub fn convert_n42_instrument_type_from_2006_to_2012(classcode: &str) -> &str {
    if iequals_ascii(classcode, "PortalMonitor") || iequals_ascii(classcode, "PVT Portal") {
        "Portal Monitor"
    } else if iequals_ascii(classcode, "SpecPortal") {
        "Spectroscopic Portal Monitor"
    } else if iequals_ascii(classcode, "RadionuclideIdentifier") {
        "Radionuclide Identifier"
    } else if iequals_ascii(classcode, "PersonalRadiationDetector")
        || iequals_ascii(classcode, "Spectrometer")
    {
        "Spectroscopic Personal Radiation Detector"
    } else if iequals_ascii(classcode, "SurveyMeter") {
        "Backpack or Personal Radiation Scanner"
    } else {
        classcode
    }
}

/// Rounds and clamps a `f32` to the nearest representable `u32`, matching C++
/// `SpecUtils::float_to_integral<uint32_t>` (NaN/Inf/negative -> `0`, `>= 2^32` -> `u32::MAX`).
// Ported from: SpecUtils/ParseUtils.h:float_to_integral
pub fn float_to_u32(val: f32) -> u32 {
    if val.is_nan() || val.is_infinite() {
        return 0;
    }
    let rounded = val.round();
    if rounded.is_sign_negative() {
        return 0;
    }
    // `2^32` as f32 is exact (`4294967296.0`); anything `< 2^32` fits in `u32`.
    if rounded >= 4_294_967_296.0_f32 {
        return u32::MAX;
    }
    rounded as u32
}

/// Rounds and clamps a `f32` to the nearest representable `i32`, matching C++
/// `SpecUtils::float_to_integral<int32_t>`.
// Ported from: SpecUtils/ParseUtils.h:float_to_integral
pub fn float_to_i32(val: f32) -> i32 {
    if val.is_nan() || val.is_infinite() {
        return 0;
    }
    let rounded = val.round();
    // `frexp` exponent check: `|rounded| < 2^31` fits; `>= 2^31` clamps to MIN or MAX.
    if rounded.abs() >= 2_147_483_648.0_f32 {
        return if rounded.is_sign_negative() {
            i32::MIN
        } else {
            i32::MAX
        };
    }
    rounded as i32
}

/// Rounds and clamps a `f32` to the nearest representable `u16`.
pub fn float_to_u16(val: f32) -> u16 {
    if val.is_nan() || val.is_infinite() {
        return 0;
    }
    let rounded = val.round();
    if rounded.is_sign_negative() {
        return 0;
    }
    if rounded >= 65_536.0_f32 {
        return u16::MAX;
    }
    rounded as u16
}

/// Reads a little-endian `u16` from `reader`.
pub fn read_le_u16<R: Read>(reader: &mut R) -> std::io::Result<u16> {
    let mut buf = [0u8; 2];
    reader.read_exact(&mut buf)?;
    Ok(u16::from_le_bytes(buf))
}

/// Reads a little-endian `i16` from `reader`.
pub fn read_le_i16<R: Read>(reader: &mut R) -> std::io::Result<i16> {
    let mut buf = [0u8; 2];
    reader.read_exact(&mut buf)?;
    Ok(i16::from_le_bytes(buf))
}

/// Reads a little-endian `u32` from `reader`.
pub fn read_le_u32<R: Read>(reader: &mut R) -> std::io::Result<u32> {
    let mut buf = [0u8; 4];
    reader.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

/// Reads a little-endian `i32` from `reader`.
pub fn read_le_i32<R: Read>(reader: &mut R) -> std::io::Result<i32> {
    let mut buf = [0u8; 4];
    reader.read_exact(&mut buf)?;
    Ok(i32::from_le_bytes(buf))
}

/// Reads a little-endian `f32` from `reader`.
pub fn read_le_f32<R: Read>(reader: &mut R) -> std::io::Result<f32> {
    let mut buf = [0u8; 4];
    reader.read_exact(&mut buf)?;
    Ok(f32::from_le_bytes(buf))
}

/// Reads a little-endian `f64` from `reader`.
pub fn read_le_f64<R: Read>(reader: &mut R) -> std::io::Result<f64> {
    let mut buf = [0u8; 8];
    reader.read_exact(&mut buf)?;
    Ok(f64::from_le_bytes(buf))
}

/// Writes a little-endian `u16` to `writer`.
pub fn write_le_u16<W: Write>(writer: &mut W, val: u16) -> std::io::Result<usize> {
    writer.write_all(&val.to_le_bytes())?;
    Ok(2)
}

/// Writes a little-endian `i16` to `writer`.
pub fn write_le_i16<W: Write>(writer: &mut W, val: i16) -> std::io::Result<usize> {
    writer.write_all(&val.to_le_bytes())?;
    Ok(2)
}

/// Writes a little-endian `u32` to `writer`.
pub fn write_le_u32<W: Write>(writer: &mut W, val: u32) -> std::io::Result<usize> {
    writer.write_all(&val.to_le_bytes())?;
    Ok(4)
}

/// Writes a little-endian `i32` to `writer`.
pub fn write_le_i32<W: Write>(writer: &mut W, val: i32) -> std::io::Result<usize> {
    writer.write_all(&val.to_le_bytes())?;
    Ok(4)
}

/// Writes a little-endian `f32` to `writer`.
pub fn write_le_f32<W: Write>(writer: &mut W, val: f32) -> std::io::Result<usize> {
    writer.write_all(&val.to_le_bytes())?;
    Ok(4)
}

/// Writes a little-endian `f64` to `writer`.
pub fn write_le_f64<W: Write>(writer: &mut W, val: f64) -> std::io::Result<usize> {
    writer.write_all(&val.to_le_bytes())?;
    Ok(8)
}
