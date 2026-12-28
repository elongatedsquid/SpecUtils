// Ported from: SpecUtils/StringAlgo.h, src/StringAlgo.cpp

use std::collections::BTreeSet;

/// C `std::isspace` predicate (ASCII whitespace including `\v` and `\f`).
#[inline]
pub(crate) fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0b' | b'\x0c')
}

/// Removes leading and trailing ASCII whitespace (`" \f\n\r\t\v"`) and NUL bytes.
// Ported from: src/StringAlgo.cpp:trim
pub fn trim(s: &mut String) {
    // Replicate exact C++ `ltrim(rtrim(s))` order (whitespace then NULs on each end).
    // rtrim:
    let end_ws = s
        .as_bytes()
        .iter()
        .rposition(|&b| !is_c_space(b))
        .map_or(0, |i| i + 1);
    s.truncate(end_ws);
    let end_nul = s
        .as_bytes()
        .iter()
        .rposition(|&b| b != 0)
        .map_or(0, |i| i + 1);
    s.truncate(end_nul);

    // ltrim:
    let start_ws = s
        .as_bytes()
        .iter()
        .position(|&b| !is_c_space(b))
        .unwrap_or(s.len());
    if start_ws > 0 {
        s.drain(..start_ws);
    }
    if !s.is_empty() {
        let start_nul = s.as_bytes().iter().position(|&b| b != 0).unwrap_or(s.len());
        if start_nul > 0 {
            s.drain(..start_nul);
        }
    }
}

/// Byte-slice variant of [`trim`] for raw byte strings that may not be UTF-8.
pub fn trim_bytes(bytes: &[u8]) -> &[u8] {
    let end_ws = bytes
        .iter()
        .rposition(|&b| !is_c_space(b))
        .map_or(0, |i| i + 1);
    let s = &bytes[..end_ws];
    let end_nul = s.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    let s = &s[..end_nul];
    let start_ws = s.iter().position(|&b| !is_c_space(b)).unwrap_or(s.len());
    let s = &s[start_ws..];
    let start_nul = s.iter().position(|&b| b != 0).unwrap_or(s.len());
    &s[start_nul..]
}

/// Returns a trimmed copy of `s`.
// Ported from: src/StringAlgo.cpp:trim_copy
pub fn trim_copy(s: &str) -> String {
    let mut out = s.to_owned();
    trim(&mut out);
    out
}

/// Converts ASCII uppercase letters to lowercase in place.
// Ported from: src/StringAlgo.cpp:to_lower_ascii
pub fn to_lower_ascii(input: &mut str) {
    input.make_ascii_lowercase();
}

/// Returns an ASCII-lowercased copy of `input`.
// Ported from: src/StringAlgo.cpp:to_lower_ascii_copy
pub fn to_lower_ascii_copy(input: &str) -> String {
    input.to_ascii_lowercase()
}

/// Converts ASCII lowercase letters to uppercase in place.
// Ported from: src/StringAlgo.cpp:to_upper_ascii
pub fn to_upper_ascii(input: &mut str) {
    input.make_ascii_uppercase();
}

/// Case-insensitive ASCII equality comparison.
// Ported from: src/StringAlgo.cpp:iequals_ascii
pub fn iequals_ascii(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Case-insensitive ASCII byte-slice equality comparison.
pub fn iequals_ascii_bytes(a: &[u8], b: &[u8]) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Returns whether `substr` is contained in `input` (returns `false` if `substr` is empty).
// Ported from: src/StringAlgo.cpp:contains
pub fn contains(input: &str, substr: &str) -> bool {
    if substr.is_empty() {
        return false;
    }
    input.contains(substr)
}

/// Case-insensitive ASCII substring check on byte slices (returns `false` if either slice is empty).
// Ported from: src/StringAlgo.cpp:icontains
pub fn icontains_bytes(input: &[u8], substr: &[u8]) -> bool {
    if input.is_empty() || substr.is_empty() || substr.len() > input.len() {
        return false;
    }
    input
        .windows(substr.len())
        .any(|w| w.eq_ignore_ascii_case(substr))
}

/// Case-insensitive ASCII substring check (returns `false` if either string is empty).
// Ported from: src/StringAlgo.cpp:icontains
pub fn icontains(input: &str, substr: &str) -> bool {
    icontains_bytes(input.as_bytes(), substr.as_bytes())
}

/// Returns whether `input` starts with `substr` (returns `false` if `substr` is empty).
// Ported from: src/StringAlgo.cpp:starts_with
pub fn starts_with(input: &str, substr: &str) -> bool {
    if substr.is_empty() || input.len() < substr.len() {
        return false;
    }
    input.as_bytes().starts_with(substr.as_bytes())
}

/// Case-insensitive ASCII prefix check (returns `false` if `label` is empty).
// Ported from: src/StringAlgo.cpp:istarts_with
pub fn istarts_with(line: &str, label: &str) -> bool {
    if label.is_empty() || line.len() < label.len() {
        return false;
    }
    line.as_bytes()[..label.len()].eq_ignore_ascii_case(label.as_bytes())
}

/// Case-insensitive ASCII suffix check (returns `false` if `label` is empty).
// Ported from: src/StringAlgo.cpp:iends_with
pub fn iends_with(line: &str, label: &str) -> bool {
    if label.is_empty() || line.len() < label.len() {
        return false;
    }
    line.as_bytes()[line.len() - label.len()..].eq_ignore_ascii_case(label.as_bytes())
}

/// Case-insensitive ASCII substring search returning byte offset, or `None` if not found or empty.
// Ported from: src/StringAlgo.cpp:ifind_substr_ascii
pub fn ifind_substr_ascii(input: &str, substr: &str) -> Option<usize> {
    let ib = input.as_bytes();
    let sb = substr.as_bytes();
    if sb.is_empty() || ib.len() < sb.len() {
        return None;
    }
    ib.windows(sb.len())
        .position(|w| w.eq_ignore_ascii_case(sb))
}

/// Removes every byte present in `chars_to_remove` from `line`.
// Ported from: src/StringAlgo.cpp:erase_any_character
pub fn erase_any_character(line: &mut String, chars_to_remove: &str) {
    if chars_to_remove.is_empty() {
        return;
    }
    let remove_bytes = chars_to_remove.as_bytes();
    line.retain(|c| {
        let mut buf = [0u8; 4];
        let encoded = c.encode_utf8(&mut buf).as_bytes();
        !(encoded.len() == 1 && remove_bytes.contains(&encoded[0]))
    });
}

/// Splits `input` by any byte in `delims`, ignoring leading/trailing delimiters and compressing
/// consecutive delimiters.
// Ported from: src/StringAlgo.cpp:split
pub fn split(input: &str, delims: &str) -> Vec<String> {
    let mut results = Vec::new();
    let bytes = input.as_bytes();
    let dbytes = delims.as_bytes();
    if bytes.is_empty() {
        return results;
    }
    if dbytes.is_empty() {
        results.push(input.to_owned());
        return results;
    }

    let mut pos = 0usize;
    while pos < bytes.len() {
        while pos < bytes.len() && dbytes.contains(&bytes[pos]) {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let start = pos;
        while pos < bytes.len() && !dbytes.contains(&bytes[pos]) {
            pos += 1;
        }
        results.push(input[start..pos].to_owned());
    }
    results
}

/// Splits `input` by any byte in `delims` without compressing consecutive delimiters.
// Ported from: src/StringAlgo.cpp:split_no_delim_compress
pub fn split_no_delim_compress(input: &str, delims: &str) -> Vec<String> {
    let mut results = Vec::new();
    let bytes = input.as_bytes();
    let dbytes = delims.as_bytes();
    if bytes.is_empty() {
        return results;
    }
    if dbytes.is_empty() {
        results.push(input.to_owned());
        return results;
    }

    let mut prev_delim_end = 0usize;
    while let Some(rel) = bytes[prev_delim_end..]
        .iter()
        .position(|b| dbytes.contains(b))
    {
        let delim_start = prev_delim_end + rel;
        results.push(input[prev_delim_end..delim_start].to_owned());
        prev_delim_end = delim_start + 1;
        if prev_delim_end >= bytes.len() {
            results.push(String::new());
            return results;
        }
    }
    if prev_delim_end < bytes.len() {
        results.push(input[prev_delim_end..].to_owned());
    }
    results
}

/// Case-insensitive ASCII replacement matching C++ `SpecUtils::ireplace_all` re-scanning semantics.
// Ported from: src/StringAlgo.cpp:ireplace_all
pub fn ireplace_all(input: &mut String, pattern: &str, replacement: &str) {
    if input.is_empty() || pattern.is_empty() {
        return;
    }

    let pat_bytes = pattern.as_bytes();
    let rep_bytes = replacement.as_bytes();
    let pat_len = pat_bytes.len();
    let replace_contains_pattern = icontains_bytes(rep_bytes, pat_bytes);

    if !icontains_bytes(input.as_bytes(), pat_bytes) {
        return;
    }

    let in_bytes = input.as_bytes();
    let input_len = in_bytes.len();
    let mut output: Vec<u8> = Vec::with_capacity(input_len);
    let mut pending: Vec<u8> = Vec::new();
    let mut pending_pos = 0usize;
    let mut in_pos = 0usize;

    loop {
        let npending = pending.len() - pending_pos;
        let remaining = npending + (input_len - in_pos);
        if remaining < pat_len {
            break;
        }

        if npending == 0 {
            let slice = &in_bytes[in_pos..];
            if let Some(rel) = slice
                .windows(pat_len)
                .position(|w| w.eq_ignore_ascii_case(pat_bytes))
            {
                output.extend_from_slice(&slice[..rel]);
                in_pos += rel;
            } else {
                output.extend_from_slice(slice);
                in_pos = input_len;
                break;
            }
        } else {
            let mut matches = true;
            for (j, &pb) in pat_bytes.iter().enumerate() {
                let ch = if j < npending {
                    pending[pending_pos + j]
                } else {
                    in_bytes[in_pos + (j - npending)]
                };
                if !ch.eq_ignore_ascii_case(&pb) {
                    matches = false;
                    break;
                }
            }
            if !matches {
                output.push(pending[pending_pos]);
                pending_pos += 1;
                if pending_pos >= pending.len() {
                    pending.clear();
                    pending_pos = 0;
                }
                continue;
            }
        }

        // Consume `pat_len` bytes from pending + input.
        let mut to_consume = pat_len;
        let from_pending = to_consume.min(pending.len() - pending_pos);
        pending_pos += from_pending;
        to_consume -= from_pending;
        in_pos += to_consume;
        if pending_pos >= pending.len() {
            pending.clear();
            pending_pos = 0;
        }

        if replace_contains_pattern {
            output.extend_from_slice(rep_bytes);
        } else {
            let mut new_pending =
                Vec::with_capacity(rep_bytes.len() + (pending.len() - pending_pos));
            new_pending.extend_from_slice(rep_bytes);
            new_pending.extend_from_slice(&pending[pending_pos..]);
            pending = new_pending;
            pending_pos = 0;
        }
    }

    if pending_pos < pending.len() {
        output.extend_from_slice(&pending[pending_pos..]);
    }
    if in_pos < input_len {
        output.extend_from_slice(&in_bytes[in_pos..]);
    }

    if let Ok(s) = String::from_utf8(output) {
        *input = s;
    }
}

/// Counts UTF-8 characters in a byte slice using C++ `utf8_str_len` bitmask rules.
// Ported from: src/StringAlgo.cpp:utf8_str_len
pub fn utf8_str_len(bytes: &[u8]) -> usize {
    let mut len = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        len += 1;
        i += 1;
        while i < bytes.len() {
            let c = bytes[i];
            let is_ascii = (c & 0x80) == 0;
            let is_utf8_start = (c & 0xC0) == 0xC0;
            if is_ascii || is_utf8_start {
                break;
            }
            i += 1;
        }
    }
    len
}

/// Computes the byte index `<= max_bytes - 1` at which `bytes` (length `num_in_bytes` including a
/// trailing NUL) can be cut without splitting a UTF-8 character.
// Ported from: src/StringAlgo.cpp:utf8_str_size_limit
pub fn utf8_str_size_limit(bytes: &[u8], max_bytes_with_nul: usize) -> usize {
    let num_in_bytes = bytes.len() + 1;
    if num_in_bytes <= 1 || max_bytes_with_nul <= 1 {
        return 0;
    }
    if num_in_bytes <= max_bytes_with_nul {
        return num_in_bytes - 1;
    }

    let mut index = max_bytes_with_nul - 1;
    while index != 0 {
        if (bytes[index - 1] & 0x80) == 0x00 {
            return index;
        }
        if (bytes[index] & 0xC0) == 0xC0 {
            return index;
        }
        if (bytes[index] & 0x80) == 0x00 {
            return index;
        }
        index -= 1;
    }
    0
}

/// Reduces `s` to at most `max_bytes` bytes on a UTF-8 character boundary.
// Ported from: src/StringAlgo.cpp:utf8_limit_str_size
pub fn utf8_limit_str_size(s: &mut String, max_bytes: usize) {
    let limit = utf8_str_size_limit(s.as_bytes(), max_bytes.saturating_add(1));
    s.truncate(limit);
}

/// Validates whether `bytes` is strictly valid UTF-8 (rejecting overlong encodings, surrogates,
/// and code points above `U+10FFFF`).
// Ported from: src/StringAlgo.cpp:valid_utf8
pub fn valid_utf8(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok()
}

/// Exact IEEE-754 `f32` powers of 10: `10^0` through `10^10` (`5^10 = 9_765_625 < 2^24`).
const POW10_F32: [f32; 11] = [
    1.0,
    10.0,
    100.0,
    1_000.0,
    10_000.0,
    100_000.0,
    1_000_000.0,
    10_000_000.0,
    100_000_000.0,
    1_000_000_000.0,
    10_000_000_000.0,
];

/// Exact IEEE-754 `f64` powers of 10: `10^0` through `10^22` (`5^22 < 2^53`).
const POW10_F64: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

/// Parses special `inf`/`infinity`/`nan`/`nan(...)` literals matching `std::from_chars`.
#[cold]
fn parse_special_float_len(bytes: &[u8], sign_len: usize) -> Option<(bool, usize)> {
    let rest = &bytes[sign_len..];
    if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case(b"inf") {
        if rest.len() >= 8 && rest[..8].eq_ignore_ascii_case(b"infinity") {
            return Some((false, sign_len + 8));
        }
        return Some((false, sign_len + 3));
    }
    if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case(b"nan") {
        let mut end = sign_len + 3;
        if end < bytes.len() && bytes[end] == b'(' {
            let mut j = end + 1;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b')' {
                end = j + 1;
            }
        }
        return Some((true, end));
    }
    None
}

#[cold]
#[inline(never)]
fn parse_f64_slow(bytes: &[u8], i: usize) -> Option<(f64, usize)> {
    let s = std::str::from_utf8(&bytes[..i]).ok()?;
    let val: f64 = s.parse().ok()?;
    if val.is_infinite() || val == 0.0 {
        return None;
    }
    Some((val, i))
}

#[inline]
fn parse_from_chars_f64(bytes: &[u8]) -> Option<(f64, usize)> {
    let len = bytes.len();
    if len == 0 {
        return None;
    }
    let mut i = 0usize;
    let neg = bytes[0] == b'-';
    if neg {
        i = 1;
        if i >= len {
            return None;
        }
    }

    let first = bytes[i];
    if !first.is_ascii_digit() && first != b'.' {
        let (is_nan, consumed) = parse_special_float_len(bytes, i)?;
        let val = if is_nan {
            if neg { -f64::NAN } else { f64::NAN }
        } else if neg {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
        return Some((val, consumed));
    }

    let mut mantissa: u64 = 0;
    let mut has_digits = false;

    while i < len {
        let d = bytes[i].wrapping_sub(b'0');
        if d > 9 {
            break;
        }
        has_digits = true;
        if mantissa <= 900_719_925_474_099 {
            mantissa = mantissa * 10 + u64::from(d);
        } else {
            mantissa = u64::MAX;
        }
        i += 1;
    }

    let mut frac_digits: i32 = 0;
    if i < len && bytes[i] == b'.' {
        i += 1;
        while i < len {
            let d = bytes[i].wrapping_sub(b'0');
            if d > 9 {
                break;
            }
            has_digits = true;
            if mantissa <= 900_719_925_474_099 {
                mantissa = mantissa * 10 + u64::from(d);
                frac_digits = frac_digits.saturating_add(1);
            } else {
                mantissa = u64::MAX;
            }
            i += 1;
        }
    }

    if !has_digits {
        return None;
    }

    let mut exp: i32 = 0;
    if i < len && matches!(bytes[i], b'e' | b'E') {
        let mut exp_i = i + 1;
        let mut exp_neg = false;
        if exp_i < len && matches!(bytes[exp_i], b'+' | b'-') {
            exp_neg = bytes[exp_i] == b'-';
            exp_i += 1;
        }
        let digit_start = exp_i;
        let mut exp_abs: i32 = 0;
        while exp_i < len {
            let d = bytes[exp_i].wrapping_sub(b'0');
            if d > 9 {
                break;
            }
            if exp_abs < 100_000 {
                exp_abs = exp_abs * 10 + i32::from(d);
            }
            exp_i += 1;
        }
        if exp_i > digit_start {
            i = exp_i;
            exp = if exp_neg { -exp_abs } else { exp_abs };
        }
    }

    if mantissa == 0 {
        return Some((if neg { -0.0 } else { 0.0 }, i));
    }

    if mantissa <= 9_007_199_254_740_992 {
        let net_exp = exp - frac_digits;
        if net_exp == 0 {
            let v = mantissa as f64;
            return Some((if neg { -v } else { v }, i));
        } else if (1..=22).contains(&net_exp) {
            let v = (mantissa as f64) * POW10_F64[net_exp as usize];
            return Some((if neg { -v } else { v }, i));
        } else if (-22..=-1).contains(&net_exp) {
            let v = (mantissa as f64) / POW10_F64[(-net_exp) as usize];
            return Some((if neg { -v } else { v }, i));
        }
    }

    parse_f64_slow(bytes, i)
}

#[inline]
fn parse_from_chars_f32(bytes: &[u8]) -> Option<(f32, usize)> {
    let len = bytes.len();
    if len == 0 {
        return None;
    }
    let mut i = 0usize;
    let neg = bytes[0] == b'-';
    if neg {
        i = 1;
        if i >= len {
            return None;
        }
    }

    let first = bytes[i];
    if !first.is_ascii_digit() && first != b'.' {
        let (is_nan, consumed) = parse_special_float_len(bytes, i)?;
        let val = if is_nan {
            if neg { -f32::NAN } else { f32::NAN }
        } else if neg {
            f32::NEG_INFINITY
        } else {
            f32::INFINITY
        };
        return Some((val, consumed));
    }

    let mut mantissa: u32 = 0;
    let mut has_digits = false;

    while i < len {
        let d = bytes[i].wrapping_sub(b'0');
        if d > 9 {
            break;
        }
        has_digits = true;
        if mantissa <= 1_677_721 {
            mantissa = mantissa * 10 + u32::from(d);
        } else {
            mantissa = u32::MAX;
        }
        i += 1;
    }

    let mut frac_digits: i32 = 0;
    if i < len && bytes[i] == b'.' {
        i += 1;
        while i < len {
            let d = bytes[i].wrapping_sub(b'0');
            if d > 9 {
                break;
            }
            has_digits = true;
            if mantissa <= 1_677_721 {
                mantissa = mantissa * 10 + u32::from(d);
                frac_digits = frac_digits.saturating_add(1);
            } else {
                mantissa = u32::MAX;
            }
            i += 1;
        }
    }

    if !has_digits {
        return None;
    }

    let mut has_exp = false;
    let mut exp: i32 = 0;
    if i < len && matches!(bytes[i], b'e' | b'E') {
        let mut exp_i = i + 1;
        let mut exp_neg = false;
        if exp_i < len && matches!(bytes[exp_i], b'+' | b'-') {
            exp_neg = bytes[exp_i] == b'-';
            exp_i += 1;
        }
        let digit_start = exp_i;
        let mut exp_abs: i32 = 0;
        while exp_i < len {
            let d = bytes[exp_i].wrapping_sub(b'0');
            if d > 9 {
                break;
            }
            if exp_abs < 100_000 {
                exp_abs = exp_abs * 10 + i32::from(d);
            }
            exp_i += 1;
        }
        if exp_i > digit_start {
            i = exp_i;
            exp = if exp_neg { -exp_abs } else { exp_abs };
            has_exp = true;
        }
    }

    if mantissa == 0 {
        return Some((if neg { -0.0 } else { 0.0 }, i));
    }

    // Clinger's fast path: both `mantissa as f32` (<= 2^24) and `POW10_F32[k]` (k <= 10)
    // are exact in IEEE-754 f32, so a single multiply/divide is provably bit-exact.
    if mantissa <= 16_777_216 {
        if !has_exp {
            if frac_digits == 0 {
                let v = mantissa as f32;
                return Some((if neg { -v } else { v }, i));
            }
            if frac_digits <= 10 {
                let v = (mantissa as f32) / POW10_F32[frac_digits as usize];
                return Some((if neg { -v } else { v }, i));
            }
        } else {
            let net_exp = exp - frac_digits;
            if net_exp == 0 {
                let v = mantissa as f32;
                return Some((if neg { -v } else { v }, i));
            } else if (1..=10).contains(&net_exp) {
                let v = (mantissa as f32) * POW10_F32[net_exp as usize];
                return Some((if neg { -v } else { v }, i));
            } else if (-10..=-1).contains(&net_exp) {
                let v = (mantissa as f32) / POW10_F32[(-net_exp) as usize];
                return Some((if neg { -v } else { v }, i));
            }
        }
    }

    let s = std::str::from_utf8(&bytes[..i]).ok()?;
    let val: f32 = s.parse().ok()?;
    if val.is_infinite() || val == 0.0 {
        return None;
    }
    Some((val, i))
}

#[inline]
fn parse_from_chars_i64(bytes: &[u8]) -> Option<(i64, usize)> {
    let len = bytes.len();
    if len == 0 {
        return None;
    }
    let mut i = 0usize;
    let neg = bytes[0] == b'-';
    if neg {
        i = 1;
    }
    let digit_start = i;
    let mut acc: u64 = 0;
    let limit: u64 = if neg {
        (i64::MAX as u64) + 1
    } else {
        i64::MAX as u64
    };
    while i < len {
        let d = bytes[i].wrapping_sub(b'0');
        if d > 9 {
            break;
        }
        acc = acc.checked_mul(10)?.checked_add(u64::from(d))?;
        if acc > limit {
            return None;
        }
        i += 1;
    }
    if i == digit_start {
        return None;
    }
    let val = if neg {
        if acc == (i64::MAX as u64) + 1 {
            i64::MIN
        } else {
            -(acc as i64)
        }
    } else {
        acc as i64
    };
    Some((val, i))
}

#[inline]
fn parse_from_chars_i32(bytes: &[u8]) -> Option<(i32, usize)> {
    let (v, len) = parse_from_chars_i64(bytes)?;
    let v32 = i32::try_from(v).ok()?;
    Some((v32, len))
}

fn skip_leading_delims_parse(bytes: &[u8]) -> &[u8] {
    let mut i = 0usize;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b',' | b'+') {
        i += 1;
    }
    &bytes[i..]
}

fn skip_before_number(bytes: &[u8], pos: usize) -> bool {
    match bytes[pos] {
        b' ' | b'\t' | b'\n' | b'\r' | b'\x0b' | b'\x0c' | b',' => true,
        b'+' => {
            pos + 1 < bytes.len() && (bytes[pos + 1].is_ascii_digit() || bytes[pos + 1] == b'.')
        }
        _ => false,
    }
}

/// Parses an ASCII `f32` from `bytes`, skipping leading `" \t\n\r,+"` and ignoring trailing text.
// Ported from: src/StringAlgo.cpp:parse_float
pub fn parse_float_bytes(bytes: &[u8]) -> Option<f32> {
    if bytes.is_empty() {
        return None;
    }
    let trimmed = skip_leading_delims_parse(bytes);
    parse_from_chars_f32(trimmed).map(|(v, _)| v)
}

/// Parses an ASCII `f32` from `input`.
// Ported from: src/StringAlgo.cpp:parse_float
pub fn parse_float(input: &str) -> Option<f32> {
    parse_float_bytes(input.as_bytes())
}

/// Parses an ASCII `f64` from `bytes`, skipping leading `" \t\n\r,+"` and ignoring trailing text.
// Ported from: src/StringAlgo.cpp:parse_double
pub fn parse_double_bytes(bytes: &[u8]) -> Option<f64> {
    if bytes.is_empty() {
        return None;
    }
    let trimmed = skip_leading_delims_parse(bytes);
    parse_from_chars_f64(trimmed).map(|(v, _)| v)
}

/// Parses an ASCII `f64` from `input`.
// Ported from: src/StringAlgo.cpp:parse_double
pub fn parse_double(input: &str) -> Option<f64> {
    parse_double_bytes(input.as_bytes())
}

/// Parses an ASCII `i32` from `bytes`, skipping leading `" \t\n\r,+"` and ignoring trailing text.
// Ported from: src/StringAlgo.cpp:parse_int
pub fn parse_int_bytes(bytes: &[u8]) -> Option<i32> {
    if bytes.is_empty() {
        return None;
    }
    let trimmed = skip_leading_delims_parse(bytes);
    parse_from_chars_i32(trimmed).map(|(v, _)| v)
}

/// Parses an ASCII `i32` from `input`.
// Ported from: src/StringAlgo.cpp:parse_int
pub fn parse_int(input: &str) -> Option<i32> {
    parse_int_bytes(input.as_bytes())
}

/// Parses ASCII floats separated by spaces, tabs, returns, newlines, vertical tabs, form feeds,
/// or commas. Returns `true` if the entire slice (or `max_results` floats if non-zero) parsed.
// Ported from: src/StringAlgo.cpp:split_to_floats(const char*, size_t, vector<float>&, size_t)
pub fn split_to_floats_bytes(bytes: &[u8], results: &mut Vec<f32>, max_results: usize) -> bool {
    results.clear();
    let mut guess = (bytes.len() / 2).clamp(1, 32768);
    if max_results != 0 && guess > max_results {
        guess = max_results;
    }
    results.reserve(guess);

    let len = bytes.len();
    let mut pos = 0usize;
    while pos < len && skip_before_number(bytes, pos) {
        pos += 1;
    }

    while pos < len {
        let Some((val, consumed)) = parse_from_chars_f32(&bytes[pos..]) else {
            return false;
        };
        results.push(val);
        if max_results != 0 && results.len() >= max_results {
            return true;
        }
        pos += consumed;
        if pos < len && bytes[pos] == b' ' {
            pos += 1;
            if pos < len && bytes[pos].is_ascii_digit() {
                continue;
            }
        }
        while pos < len && skip_before_number(bytes, pos) {
            pos += 1;
        }
    }

    true
}

/// Convenience wrapper for [`split_to_floats_bytes`].
// Ported from: src/StringAlgo.cpp:split_to_floats(const std::string&, vector<float>&)
pub fn split_to_floats(input: &str, results: &mut Vec<f32>) -> bool {
    split_to_floats_bytes(input.as_bytes(), results, 0)
}

/// Parses ASCII floats separated by custom `delims`, optionally applying the Cambio zero-compress
/// fix (`"0.0"` -> `f32::MIN_POSITIVE` while bare `"0"` stays `0.0`).
// Ported from: src/StringAlgo.cpp:split_to_floats(const char*, vector<float>&, const char*, bool, size_t)
pub fn split_to_floats_delim(
    input: &str,
    contents: &mut Vec<f32>,
    delims: &str,
    cambio_zero_compress_fix: bool,
    max_results: usize,
) -> bool {
    contents.clear();
    let bytes = input.as_bytes();
    let dbytes = delims.as_bytes();
    if bytes.is_empty() {
        return false;
    }

    let mut is_delim = [false; 256];
    let mut delims_overlap_float = false;
    for &b in dbytes {
        is_delim[usize::from(b)] = true;
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'(' | b')') {
            delims_overlap_float = true;
        }
    }

    let mut guess = (bytes.len() / 2).clamp(1, 32768);
    if max_results != 0 && guess > max_results {
        guess = max_results;
    }
    contents.reserve(guess);

    let len = bytes.len();
    let mut pos = 0usize;
    while pos < len {
        while pos < len && is_delim[usize::from(bytes[pos])] {
            pos += 1;
        }
        if pos >= len {
            return true;
        }

        let mut start_pos = pos;
        if bytes[start_pos] == b'+' {
            start_pos += 1;
            if start_pos >= len || !bytes[start_pos].is_ascii_digit() {
                return false;
            }
        }

        let (mut value, consumed, has_next_non_delim) = if !delims_overlap_float {
            let b0 = bytes[start_pos].wrapping_sub(b'0');
            if b0 <= 9 && (start_pos + 1 == len || is_delim[usize::from(bytes[start_pos + 1])]) {
                (f32::from(b0), 1usize, false)
            } else {
                let Some((val, c)) = parse_from_chars_f32(&bytes[start_pos..]) else {
                    return false;
                };
                let next_non_delim =
                    (start_pos + 1) < len && !is_delim[usize::from(bytes[start_pos + 1])];
                (val, c, next_non_delim)
            }
        } else {
            let mut end = start_pos;
            while end < len && !is_delim[usize::from(bytes[end])] {
                end += 1;
            }
            let Some((val, c)) = parse_from_chars_f32(&bytes[start_pos..end]) else {
                return false;
            };
            let next_non_delim = (start_pos + 1) < end;
            (val, c, next_non_delim)
        };
        pos = start_pos + consumed;

        if cambio_zero_compress_fix && value == 0.0 && has_next_non_delim {
            value = f32::MIN_POSITIVE;
        }

        contents.push(value);
        if max_results != 0 && contents.len() >= max_results {
            return true;
        }
    }

    pos >= len
}

/// Parses ASCII `f64` values separated by spaces, tabs, returns, newlines, vertical tabs, form
/// feeds, or commas. Returns `true` if the entire slice (or `max_results` values if non-zero)
/// parsed.
pub fn split_to_doubles_bytes(bytes: &[u8], results: &mut Vec<f64>, max_results: usize) -> bool {
    results.clear();
    let mut guess = (bytes.len() / 2).clamp(1, 32768);
    if max_results != 0 && guess > max_results {
        guess = max_results;
    }
    results.reserve(guess);

    let len = bytes.len();
    let mut pos = 0usize;
    while pos < len && skip_before_number(bytes, pos) {
        pos += 1;
    }

    while pos < len {
        let Some((val, consumed)) = parse_from_chars_f64(&bytes[pos..]) else {
            return false;
        };
        results.push(val);
        if max_results != 0 && results.len() >= max_results {
            return true;
        }
        pos += consumed;
        if pos < len && bytes[pos] == b' ' {
            pos += 1;
            if pos < len && bytes[pos].is_ascii_digit() {
                continue;
            }
        }
        while pos < len && skip_before_number(bytes, pos) {
            pos += 1;
        }
    }

    true
}

/// Convenience wrapper for [`split_to_doubles_bytes`].
pub fn split_to_doubles(input: &str, results: &mut Vec<f64>) -> bool {
    split_to_doubles_bytes(input.as_bytes(), results, 0)
}

/// Parses ASCII `f64` values separated by custom `delims`, optionally applying the Cambio
/// zero-compress fix (`"0.0"` -> `f64::MIN_POSITIVE` while bare `"0"` stays `0.0`).
pub fn split_to_doubles_delim(
    input: &str,
    contents: &mut Vec<f64>,
    delims: &str,
    cambio_zero_compress_fix: bool,
    max_results: usize,
) -> bool {
    contents.clear();
    let bytes = input.as_bytes();
    let dbytes = delims.as_bytes();
    if bytes.is_empty() {
        return false;
    }

    let mut is_delim = [false; 256];
    let mut delims_overlap_float = false;
    for &b in dbytes {
        is_delim[usize::from(b)] = true;
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'(' | b')') {
            delims_overlap_float = true;
        }
    }

    let mut guess = (bytes.len() / 2).clamp(1, 32768);
    if max_results != 0 && guess > max_results {
        guess = max_results;
    }
    contents.reserve(guess);

    let len = bytes.len();
    let mut pos = 0usize;
    while pos < len {
        while pos < len && is_delim[usize::from(bytes[pos])] {
            pos += 1;
        }
        if pos >= len {
            return true;
        }

        let mut start_pos = pos;
        if bytes[start_pos] == b'+' {
            start_pos += 1;
            if start_pos >= len || !bytes[start_pos].is_ascii_digit() {
                return false;
            }
        }

        let (mut value, consumed, has_next_non_delim) = if !delims_overlap_float {
            let b0 = bytes[start_pos].wrapping_sub(b'0');
            if b0 <= 9 && (start_pos + 1 == len || is_delim[usize::from(bytes[start_pos + 1])]) {
                (f64::from(b0), 1usize, false)
            } else {
                let Some((val, c)) = parse_from_chars_f64(&bytes[start_pos..]) else {
                    return false;
                };
                let next_non_delim =
                    (start_pos + 1) < len && !is_delim[usize::from(bytes[start_pos + 1])];
                (val, c, next_non_delim)
            }
        } else {
            let mut end = start_pos;
            while end < len && !is_delim[usize::from(bytes[end])] {
                end += 1;
            }
            let Some((val, c)) = parse_from_chars_f64(&bytes[start_pos..end]) else {
                return false;
            };
            let next_non_delim = (start_pos + 1) < end;
            (val, c, next_non_delim)
        };
        pos = start_pos + consumed;

        if cambio_zero_compress_fix && value == 0.0 && has_next_non_delim {
            value = f64::MIN_POSITIVE;
        }

        contents.push(value);
        if max_results != 0 && contents.len() >= max_results {
            return true;
        }
    }

    pos >= len
}

/// Parses ASCII `i32` values separated by whitespace or commas.
// Ported from: src/StringAlgo.cpp:split_to_ints
pub fn split_to_ints_bytes(bytes: &[u8], results: &mut Vec<i32>) -> bool {
    results.clear();
    let guess = (bytes.len() / 3).clamp(1, 32768);
    results.reserve(guess);
    if bytes.is_empty() {
        return true;
    }

    let mut pos = 0usize;
    while pos < bytes.len() && skip_before_number(bytes, pos) {
        pos += 1;
    }

    while pos < bytes.len() {
        let Some((val, consumed)) = parse_from_chars_i32(&bytes[pos..]) else {
            return false;
        };
        results.push(val);
        pos += consumed;
        while pos < bytes.len() && skip_before_number(bytes, pos) {
            pos += 1;
        }
    }

    true
}

/// Convenience wrapper for [`split_to_ints_bytes`].
pub fn split_to_ints(input: &str, results: &mut Vec<i32>) -> bool {
    split_to_ints_bytes(input.as_bytes(), results)
}

/// Parses ASCII `i64` values separated by whitespace or commas.
// Ported from: src/StringAlgo.cpp:split_to_long_longs
pub fn split_to_long_longs_bytes(bytes: &[u8], results: &mut Vec<i64>) -> bool {
    results.clear();
    let guess = (bytes.len() / 3).clamp(1, 32768);
    results.reserve(guess);
    if bytes.is_empty() {
        return true;
    }

    let mut pos = 0usize;
    while pos < bytes.len() && skip_before_number(bytes, pos) {
        pos += 1;
    }

    while pos < bytes.len() {
        let Some((val, consumed)) = parse_from_chars_i64(&bytes[pos..]) else {
            return false;
        };
        results.push(val);
        pos += consumed;
        while pos < bytes.len() && skip_before_number(bytes, pos) {
            pos += 1;
        }
    }

    true
}

/// Convenience wrapper for [`split_to_long_longs_bytes`].
pub fn split_to_long_longs(input: &str, results: &mut Vec<i64>) -> bool {
    split_to_long_longs_bytes(input.as_bytes(), results)
}

const CP1251_HI: [u16; 128] = [
    0x0402, 0x0403, 0x201A, 0x0453, 0x201E, 0x2026, 0x2020, 0x2021, // 80-87
    0x20AC, 0x2030, 0x0409, 0x2039, 0x040A, 0x040C, 0x040B, 0x040F, // 88-8F
    0x0452, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, // 90-97
    0xFFFF, 0x2122, 0x0459, 0x203A, 0x045A, 0x045C, 0x045B, 0x045F, // 98-9F
    0x00A0, 0x040E, 0x045E, 0x0408, 0x00A4, 0x0490, 0x00A6, 0x00A7, // A0-A7
    0x0401, 0x00A9, 0x0404, 0x00AB, 0x00AC, 0x00AD, 0x00AE, 0x0407, // A8-AF
    0x00B0, 0x00B1, 0x0406, 0x0456, 0x0491, 0x00B5, 0x00B6, 0x00B7, // B0-B7
    0x0451, 0x2116, 0x0454, 0x00BB, 0x0458, 0x0405, 0x0455, 0x0457, // B8-BF
    0x0410, 0x0411, 0x0412, 0x0413, 0x0414, 0x0415, 0x0416, 0x0417, // C0-C7
    0x0418, 0x0419, 0x041A, 0x041B, 0x041C, 0x041D, 0x041E, 0x041F, // C8-CF
    0x0420, 0x0421, 0x0422, 0x0423, 0x0424, 0x0425, 0x0426, 0x0427, // D0-D7
    0x0428, 0x0429, 0x042A, 0x042B, 0x042C, 0x042D, 0x042E, 0x042F, // D8-DF
    0x0430, 0x0431, 0x0432, 0x0433, 0x0434, 0x0435, 0x0436, 0x0437, // E0-E7
    0x0438, 0x0439, 0x043A, 0x043B, 0x043C, 0x043D, 0x043E, 0x043F, // E8-EF
    0x0440, 0x0441, 0x0442, 0x0443, 0x0444, 0x0445, 0x0446, 0x0447, // F0-F7
    0x0448, 0x0449, 0x044A, 0x044B, 0x044C, 0x044D, 0x044E, 0x044F, // F8-FF
];

const CP1252_80_9F: [u16; 32] = [
    0x20AC, 0xFFFF, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, // 80-87
    0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0xFFFF, 0x017D, 0xFFFF, // 88-8F
    0xFFFF, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, // 90-97
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0xFFFF, 0x017E, 0x0178, // 98-9F
];

/// Converts Windows-1251 bytes to UTF-8, preserving inputs that are already valid multi-byte UTF-8.
// Ported from: src/StringAlgo.cpp:cp1251_to_utf8
pub fn cp1251_to_utf8(src: &[u8]) -> String {
    let has_non_ascii = src.iter().any(|&b| b >= 0x80);
    if has_non_ascii && let Ok(s) = std::str::from_utf8(src) {
        return s.to_owned();
    }

    let mut out = String::with_capacity(src.len());
    for &b in src {
        if b < 0x80 {
            out.push(b as char);
        } else {
            let cp = CP1251_HI[(b - 0x80) as usize];
            let ch = if cp == 0xFFFF {
                '\u{FFFD}'
            } else {
                char::from_u32(u32::from(cp)).unwrap_or('\u{FFFD}')
            };
            out.push(ch);
        }
    }
    out
}

/// Converts Windows-1252 bytes to UTF-8, preserving inputs that are already valid UTF-8.
// Ported from: src/StringAlgo.cpp:cp1252_to_utf8
pub fn cp1252_to_utf8(src: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(src) {
        return s.to_owned();
    }

    let mut out = String::with_capacity(src.len() + src.len() / 4);
    for &b in src {
        if b < 0x80 {
            out.push(b as char);
        } else if b < 0xA0 {
            let cp = CP1252_80_9F[(b - 0x80) as usize];
            let ch = if cp == 0xFFFF {
                '\u{FFFD}'
            } else {
                char::from_u32(u32::from(cp)).unwrap_or('\u{FFFD}')
            };
            out.push(ch);
        } else {
            out.push(char::from(b));
        }
    }
    out
}

/// Converts a UTF-16 slice to a UTF-8 `String`, returning an empty string on invalid UTF-16.
// Ported from: src/StringAlgo.cpp:convert_from_utf16_to_utf8
pub fn convert_from_utf16_to_utf8(winput: &[u16]) -> String {
    String::from_utf16(winput).unwrap_or_default()
}

/// Converts a UTF-8 string to UTF-16 code units.
// Ported from: src/StringAlgo.cpp:convert_from_utf8_to_utf16
pub fn convert_from_utf8_to_utf16(input: &str) -> Vec<u16> {
    input.encode_utf16().collect()
}

fn round_at_pos(mut input: Vec<u8>, pos: usize) -> Vec<u8> {
    if pos >= input.len() {
        return input;
    }

    let mut is_tie = input[pos] == b'5';
    let mut nsig = 0usize;
    let mut i = 0usize;
    while is_tie && i <= pos + 2 && i < input.len() && nsig < 15 {
        if !input[i].is_ascii_digit() || (nsig == 0 && input[i] == b'0') {
            i += 1;
            continue;
        }
        nsig += 1;
        is_tie = i <= pos || input[i] == b'0';
        i += 1;
    }

    for b in &mut input[(pos + 1)..] {
        *b = b'0';
    }

    let mut no_round = input[pos] < b'5';
    if is_tie {
        let prevchar = if pos > 0 && input[pos - 1] != b'.' {
            input[pos - 1]
        } else if pos > 1 {
            input[pos - 2]
        } else {
            0
        };
        let digval = (prevchar as i32) - (b'0' as i32);
        no_round = (digval % 2) == 0;
    }

    input.truncate(pos);
    if no_round {
        return input;
    }

    let is_negative = input.first() == Some(&b'-');
    if is_negative {
        input.remove(0);
    }

    if input.is_empty() {
        return if is_negative {
            b"-0".to_vec()
        } else {
            b"0".to_vec()
        };
    }

    if input.len() > 1 {
        for index in (1..input.len()).rev() {
            if input[index] != b'.' {
                if input[index] != b'9' {
                    input[index] += 1;
                    break;
                }
                input[index] = b'0';
            }

            if index == 1 {
                if input[0] == b'.' {
                    input.insert(0, b'1');
                } else if input[0] != b'9' {
                    input[0] += 1;
                } else {
                    input[0] = b'0';
                    input.insert(0, b'1');
                    break;
                }
            }
        }
    }

    if is_negative {
        input.insert(0, b'-');
    }
    input
}

fn print_compact_trial(val: f64, mut precision: usize, use_scientific: bool) -> String {
    if precision == 0 {
        precision = 1;
    }

    let formatted = if use_scientific {
        let nsig = (precision + 1).max((precision + 3).min(15));
        format!("{val:.prec$E}", prec = nsig - 1)
    } else {
        let mut ndec = precision + 2;
        let abs_val = val.abs();
        if abs_val < 1.0 && abs_val > f64::from(f32::MIN_POSITIVE) {
            ndec = 2 + precision + abs_val.log10().abs().ceil() as usize;
        }
        format!("{val:.ndec$}")
    };

    let (dec_str, mut power) = match formatted.find('E') {
        Some(e_pos) => (&formatted[..e_pos], formatted[e_pos..].to_owned()),
        None => (formatted.as_str(), String::new()),
    };

    let mut decimal = dec_str.as_bytes().to_vec();
    if decimal.contains(&b'.') {
        while decimal.last() == Some(&b'0') {
            decimal.pop();
        }
        if decimal.last() == Some(&b'.') {
            decimal.pop();
        }
    }

    let mut hit_dec = false;
    let mut hit_nonzero = false;
    let mut num_digit = 0usize;
    let mut i = 0usize;
    while i < decimal.len() {
        let ch = decimal[i];
        if ch == b'-' {
            i += 1;
            continue;
        }
        if ch == b'.' {
            hit_dec = true;
            if num_digit >= precision && hit_nonzero && (i + 1) < decimal.len() {
                decimal = round_at_pos(decimal, i + 1);
                break;
            }
            i += 1;
            continue;
        }
        if ch != b'0' {
            hit_nonzero = true;
        }
        if !hit_nonzero {
            i += 1;
            continue;
        }
        num_digit += 1;
        if num_digit >= precision {
            if i + 1 == decimal.len() {
                break;
            }
            if hit_dec {
                decimal = round_at_pos(decimal, i + 1);
                break;
            }
        }
        i += 1;
    }

    if decimal.contains(&b'.') {
        while decimal.last() == Some(&b'0') {
            decimal.pop();
        }
        if decimal.last() == Some(&b'.') {
            decimal.pop();
        }
    }

    if !power.is_empty() {
        let mut intpow = parse_int(&power[1..]).unwrap_or(0);
        if !decimal.contains(&b'.') && decimal.len() >= 2 {
            let mut ndecdigit = decimal.len();
            if decimal.first() == Some(&b'-') {
                ndecdigit -= 1;
            }
            if ndecdigit > 0 && decimal.last() == Some(&b'0') {
                intpow += 1;
                decimal.pop();
            }
        }
        power = format!("E{intpow}");
    }

    let mut out = String::from_utf8(decimal).unwrap_or_default();
    out.push_str(&power);
    out
}

/// Prints a floating-point value in its most compact form with at least `sig_figs` significant
/// figures, using round-to-nearest ties-to-even.
// Ported from: src/StringAlgo.cpp:printCompact
pub fn print_compact(val: f64, sig_figs: usize) -> String {
    if val.is_nan() {
        return "nan".to_owned();
    }
    if val.is_infinite() {
        return "inf".to_owned();
    }

    let as_science = print_compact_trial(val, sig_figs, true);
    let as_fixed = print_compact_trial(val, sig_figs, false);
    if as_fixed.len() <= as_science.len() {
        as_fixed
    } else {
        as_science
    }
}

/// Converts a sorted set of sample numbers into a brief range string (e.g. `"1-5,10,99-102,200"`).
// Ported from: src/StringAlgo.cpp:sequencesToBriefString
pub fn sequences_to_brief_string(sample_numbers: &BTreeSet<i32>) -> String {
    use std::fmt::Write;
    let Some(&first) = sample_numbers.first() else {
        return String::new();
    };

    let mut out = String::new();
    let mut added = 0usize;
    let mut first_in_range = first;
    let mut previous = first;

    for &thisval in sample_numbers {
        if i64::from(thisval) > i64::from(previous) + 1 {
            if added > 0 {
                out.push(',');
            }
            if previous == first_in_range {
                let _ = write!(out, "{previous}");
            } else if i64::from(previous) == i64::from(first_in_range) + 1 {
                let _ = write!(out, "{first_in_range},{previous}");
            } else {
                let _ = write!(out, "{first_in_range}-{previous}");
            }
            added += 1;
            first_in_range = thisval;
        }
        previous = thisval;
    }

    if added > 0 {
        out.push(',');
    }
    if previous == first_in_range {
        let _ = write!(out, "{previous}");
    } else if i64::from(previous) == i64::from(first_in_range) + 1 {
        let _ = write!(out, "{first_in_range},{previous}");
    } else {
        let _ = write!(out, "{first_in_range}-{previous}");
    }

    out
}

/// Computes the case-insensitive Damerau-Levenshtein-like edit distance between `source` and
/// `target`, capped at `max_str_len` bytes (default 128 in C++).
// Ported from: src/StringAlgo.cpp:levenshtein_distance
pub fn levenshtein_distance(source: &str, target: &str, max_str_len: usize) -> u32 {
    if max_str_len == 0 {
        return 0;
    }

    let sb = source.as_bytes();
    let tb = target.as_bytes();
    let n = sb.len().min(max_str_len);
    let m = tb.len().min(max_str_len);
    if n == 0 {
        return m as u32;
    }
    if m == 0 {
        return n as u32;
    }

    let mut matrix = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in matrix.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in matrix[0].iter_mut().enumerate().take(m + 1) {
        *cell = j;
    }

    for i in 1..=n {
        let s_i = sb[i - 1].to_ascii_uppercase();
        for j in 1..=m {
            let t_j = tb[j - 1].to_ascii_uppercase();
            let cost = usize::from(s_i != t_j);

            let above = matrix[i - 1][j];
            let left = matrix[i][j - 1];
            let diag = matrix[i - 1][j - 1];
            let mut cell = (above + 1).min((left + 1).min(diag + cost));

            // Preserved C++ quirk: `i > 2 && j > 2` and comparing raw `sb[i-2]` vs `t_j`
            // and `s_i` vs raw `tb[j-2]`.
            if i > 2 && j > 2 {
                let mut trans = matrix[i - 2][j - 2] + 1;
                if sb[i - 2] != t_j {
                    trans += 1;
                }
                if s_i != tb[j - 2] {
                    trans += 1;
                }
                if cell > trans {
                    cell = trans;
                }
            }

            matrix[i][j] = cell;
        }
    }

    matrix[n][m] as u32
}
