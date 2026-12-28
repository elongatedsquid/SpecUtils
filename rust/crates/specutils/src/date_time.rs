// Ported from: SpecUtils/DateTime.h, src/DateTime.cpp

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

use crate::string_algo::{
    icontains, ireplace_all, is_c_space, parse_double, parse_int, to_upper_ascii, trim,
};
use crate::{Result, SpecUtilsError};

/// Microsecond-precision timestamp matching C++
/// `std::chrono::time_point<std::chrono::system_clock, std::chrono::microseconds>`.
///
/// A value of `0` (1970-01-01T00:00:00Z), `i64::MIN`, or `i64::MAX` is considered "special"
/// (unset/invalid) by [`TimePoint::is_special`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, serde::Serialize, serde::Deserialize)]
pub struct TimePoint(pub i64);

impl TimePoint {
    /// Unset / default sentinel (`0` microseconds since epoch).
    pub const ZERO: Self = Self(0);

    /// Creates a `TimePoint` from microseconds since Unix epoch.
    pub const fn from_micros(us: i64) -> Self {
        Self(us)
    }

    /// Returns microseconds since Unix epoch.
    pub const fn as_micros(self) -> i64 {
        self.0
    }

    /// Returns the current wall-clock UTC time truncated to microseconds.
    pub fn now() -> Self {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => Self(d.as_micros() as i64),
            Err(e) => Self(-(e.duration().as_micros() as i64)),
        }
    }

    /// Returns `true` if the timestamp is unset (`0`), `i64::MIN`, or `i64::MAX`.
    // Ported from: src/DateTime.cpp:is_special
    pub const fn is_special(self) -> bool {
        self.0 == 0 || self.0 == i64::MIN || self.0 == i64::MAX
    }

    /// Converts to a `chrono::NaiveDateTime` (UTC), returning `None` if out of chrono range.
    pub fn to_naive_datetime(self) -> Option<NaiveDateTime> {
        let secs = self.0.div_euclid(1_000_000);
        let micros = self.0.rem_euclid(1_000_000) as u32;
        chrono::DateTime::from_timestamp(secs, micros * 1000).map(|dt| dt.naive_utc())
    }

    /// Constructs from a `chrono::NaiveDateTime` (interpreted as UTC).
    pub fn from_naive_datetime(dt: NaiveDateTime) -> Self {
        let utc = dt.and_utc();
        Self(utc.timestamp_micros())
    }

    /// Constructs from calendar components `(year, month 1..=12, day 1..=31, hour, min, sec, microsec)`.
    pub fn from_ymd_hms_micro(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        min: u32,
        sec: u32,
        micro: u32,
    ) -> Option<Self> {
        let date = NaiveDate::from_ymd_opt(year, month, day)?;
        let time = NaiveTime::from_hms_micro_opt(hour, min, sec, micro)?;
        Some(Self::from_naive_datetime(date.and_time(time)))
    }
}

/// Alias matching C++ `SpecUtils::is_special`.
pub const fn is_special(t: TimePoint) -> bool {
    t.is_special()
}

fn month_number_to_str(month: u32) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "",
    }
}

/// Formats `t` as `"d-mmm-YYYY HH:MM:SS"` (24h) or `"d-mmm-YYYY HH:MM:SS AM/PM"`.
/// Returns `"not-a-date-time"` if `is_special(t)`.
// Ported from: src/DateTime.cpp:to_common_string
pub fn to_common_string(t: TimePoint, twenty_four_hour: bool) -> String {
    if is_special(t) {
        return "not-a-date-time".to_owned();
    }
    let Some(dt) = t.to_naive_datetime() else {
        return "not-a-date-time".to_owned();
    };

    let year = dt.year();
    let day = dt.day();
    let mut hour = dt.hour();
    let mins = dt.minute();
    let secs = dt.second();
    let is_pm = hour >= 12;

    if !twenty_four_hour {
        if is_pm {
            hour -= 12;
        }
        if hour == 0 {
            hour = 12;
        }
    }

    let month = month_number_to_str(dt.month());
    let suffix = if twenty_four_hour {
        ""
    } else if is_pm {
        " PM"
    } else {
        " AM"
    };

    format!("{day}-{month}-{year:04} {hour:02}:{mins:02}:{secs:02}{suffix}")
}

/// Formats `t` in the 23-character VAX format `"DD-MMM-YYYY HH:MM:SS.SS"`,
/// returning `""` if `is_special(t)`.
// Ported from: src/DateTime.cpp:to_vax_string
pub fn to_vax_string(t: TimePoint) -> String {
    if is_special(t) {
        return String::new();
    }

    let whole_secs = t.0.div_euclid(1_000_000);
    let microsecs = t.0.rem_euclid(1_000_000);
    let mut hundredth = ((microsecs as f64) / 10_000.0).round() as i32;
    let rounded_secs = if hundredth >= 100 {
        hundredth = 0;
        whole_secs + 1
    } else {
        whole_secs
    };

    let Some(dt) = TimePoint(rounded_secs * 1_000_000).to_naive_datetime() else {
        return String::new();
    };

    let year = dt.year();
    let day = dt.day();
    let hour = dt.hour();
    let mins = dt.minute();
    let secs = dt.second();
    let month = month_number_to_str(dt.month());

    format!("{day:02}-{month}-{year:04} {hour:02}:{mins:02}:{secs:02}.{hundredth:02}")
}

fn print_to_iso_str(t: TimePoint, extended: bool) -> String {
    if is_special(t) {
        return "not-a-date-time".to_owned();
    }
    let Some(dt) = t.to_naive_datetime() else {
        return "not-a-date-time".to_owned();
    };

    let year = dt.year();
    let month = dt.month();
    let day = dt.day();
    let hour = dt.hour();
    let mins = dt.minute();
    let secs = dt.second();
    let microsecs = dt.nanosecond() / 1000;

    let mut s = if extended {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{mins:02}:{secs:02}.{microsecs:06}")
    } else {
        format!("{year:04}{month:02}{day:02}T{hour:02}{mins:02}{secs:02}.{microsecs:06}")
    };

    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

/// Converts `t` to compact ISO-8601 format (`"20140414T141201.621543"`).
// Ported from: src/DateTime.cpp:to_iso_string
pub fn to_iso_string(t: TimePoint) -> String {
    print_to_iso_str(t, false)
}

/// Converts `t` to extended ISO-8601 format (`"2014-04-14T14:12:01.621543"`).
// Ported from: src/DateTime.cpp:to_extended_iso_string
pub fn to_extended_iso_string(t: TimePoint) -> String {
    print_to_iso_str(t, true)
}

/// Order in which ambiguous numeric dates (`MM/DD/YYYY` vs `DD/MM/YYYY`) are attempted.
// Ported from: SpecUtils/DateTime.h:DateParseEndianType
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DateParseEndianType {
    /// Try middle-endian (month first) before little-endian (day first).
    MiddleEndianFirst,
    /// Try little-endian (day first) before middle-endian (month first).
    LittleEndianFirst,
    /// Only try middle-endian on ambiguous formats.
    MiddleEndianOnly,
    /// Only try little-endian on ambiguous formats.
    LittleEndianOnly,
}

#[derive(Default)]
struct ParsedFields {
    year: Option<i32>,
    year2: Option<i32>,
    month: Option<u32>,
    day: Option<u32>,
    hour24: Option<u32>,
    hour12: Option<u32>,
    minute: Option<u32>,
    second: Option<u32>,
    microsecond: u32,
    is_pm: Option<bool>,
}

fn read_uint_range(bytes: &[u8], pos: &mut usize, min_d: usize, max_d: usize) -> Option<u32> {
    let start = *pos;
    let mut val = 0u32;
    let mut count = 0usize;
    while *pos < bytes.len() && count < max_d && bytes[*pos].is_ascii_digit() {
        val = val
            .checked_mul(10)?
            .checked_add(u32::from(bytes[*pos] - b'0'))?;
        *pos += 1;
        count += 1;
    }
    if count < min_d {
        *pos = start;
        return None;
    }
    Some(val)
}

fn read_signed_year(bytes: &[u8], pos: &mut usize) -> Option<i32> {
    let start = *pos;
    let neg = if *pos < bytes.len() && bytes[*pos] == b'-' {
        *pos += 1;
        true
    } else if *pos < bytes.len() && bytes[*pos] == b'+' {
        *pos += 1;
        false
    } else {
        false
    };
    let Some(u) = read_uint_range(bytes, pos, 1, 4) else {
        *pos = start;
        return None;
    };
    let y = u as i32;
    Some(if neg { -y } else { y })
}

fn read_month_name(bytes: &[u8], pos: &mut usize) -> Option<u32> {
    const MONTHS: [(&[u8], &[u8], u32); 12] = [
        (b"JANUARY", b"JAN", 1),
        (b"FEBRUARY", b"FEB", 2),
        (b"MARCH", b"MAR", 3),
        (b"APRIL", b"APR", 4),
        (b"MAY", b"MAY", 5),
        (b"JUNE", b"JUN", 6),
        (b"JULY", b"JUL", 7),
        (b"AUGUST", b"AUG", 8),
        (b"SEPTEMBER", b"SEP", 9),
        (b"OCTOBER", b"OCT", 10),
        (b"NOVEMBER", b"NOV", 11),
        (b"DECEMBER", b"DEC", 12),
    ];
    let rem = &bytes[*pos..];
    for &(full, abbr, num) in &MONTHS {
        if rem.len() >= full.len() && rem[..full.len()].eq_ignore_ascii_case(full) {
            *pos += full.len();
            return Some(num);
        }
        if rem.len() >= abbr.len() && rem[..abbr.len()].eq_ignore_ascii_case(abbr) {
            *pos += abbr.len();
            return Some(num);
        }
    }
    None
}

fn hh_date_parse_fmt(bytes: &[u8], pos: &mut usize, fmt: &[u8], f: &mut ParsedFields) -> bool {
    let mut fi = 0usize;
    while fi < fmt.len() {
        if fmt[fi] == b'%' && fi + 1 < fmt.len() {
            let spec = fmt[fi + 1];
            fi += 2;
            match spec {
                b'Y' => {
                    let Some(y) = read_signed_year(bytes, pos) else {
                        return false;
                    };
                    if let Some(prev) = f.year
                        && prev != y
                    {
                        return false;
                    }
                    f.year = Some(y);
                }
                b'y' => {
                    let Some(y2) = read_uint_range(bytes, pos, 1, 2) else {
                        return false;
                    };
                    let y2 = y2 as i32;
                    if let Some(prev) = f.year2
                        && prev != y2
                    {
                        return false;
                    }
                    f.year2 = Some(y2);
                }
                b'm' => {
                    let Some(m) = read_uint_range(bytes, pos, 1, 2) else {
                        return false;
                    };
                    if !(1..=12).contains(&m) {
                        return false;
                    }
                    if let Some(prev) = f.month
                        && prev != m
                    {
                        return false;
                    }
                    f.month = Some(m);
                }
                b'd' => {
                    let Some(d) = read_uint_range(bytes, pos, 1, 2) else {
                        return false;
                    };
                    if !(1..=31).contains(&d) {
                        return false;
                    }
                    if let Some(prev) = f.day
                        && prev != d
                    {
                        return false;
                    }
                    f.day = Some(d);
                }
                b'b' => {
                    let Some(m) = read_month_name(bytes, pos) else {
                        return false;
                    };
                    if let Some(prev) = f.month
                        && prev != m
                    {
                        return false;
                    }
                    f.month = Some(m);
                }
                b'H' => {
                    let Some(h) = read_uint_range(bytes, pos, 1, 2) else {
                        return false;
                    };
                    if h > 23 {
                        return false;
                    }
                    f.hour24 = Some(h);
                }
                b'I' => {
                    let Some(h) = read_uint_range(bytes, pos, 1, 2) else {
                        return false;
                    };
                    if !(1..=12).contains(&h) {
                        return false;
                    }
                    f.hour12 = Some(h);
                }
                b'M' => {
                    let Some(m) = read_uint_range(bytes, pos, 1, 2) else {
                        return false;
                    };
                    if m > 59 {
                        return false;
                    }
                    f.minute = Some(m);
                }
                b'S' => {
                    let Some(s) = read_uint_range(bytes, pos, 1, 2) else {
                        return false;
                    };
                    if s > 60 {
                        return false;
                    }
                    f.second = Some(s);
                    // Parse optional fractional seconds `.dddddd` (HH `date::parse` reads up to 6
                    // microsecond digits; fails if decimal point has no digits or >6 digits?
                    // Note `time_from_string` already truncates >6 digits before calling parse).
                    if *pos < bytes.len() && bytes[*pos] == b'.' {
                        let dot_pos = *pos;
                        *pos += 1;
                        let frac_start = *pos;
                        while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
                            *pos += 1;
                        }
                        let ndigits = *pos - frac_start;
                        if ndigits == 0 {
                            // HH `date` fails if a decimal point is not followed by digits.
                            *pos = dot_pos;
                            return false;
                        }
                        let mut us = 0u64;
                        let mut scale = 100_000u64;
                        for &b in &bytes[frac_start..*pos] {
                            if scale > 0 {
                                us += u64::from(b - b'0') * scale;
                                scale /= 10;
                            }
                        }
                        f.microsecond = us as u32;
                    }
                }
                b'p' => {
                    let rem = &bytes[*pos..];
                    if rem.len() >= 2 && rem[..2].eq_ignore_ascii_case(b"AM") {
                        *pos += 2;
                        f.is_pm = Some(false);
                    } else if rem.len() >= 2 && rem[..2].eq_ignore_ascii_case(b"PM") {
                        *pos += 2;
                        f.is_pm = Some(true);
                    } else {
                        return false;
                    }
                }
                b'r' => {
                    if !hh_date_parse_fmt(bytes, pos, b"%I:%M:%S %p", f) {
                        return false;
                    }
                }
                b'n' | b't' if *pos < bytes.len() && is_c_space(bytes[*pos]) => {
                    *pos += 1;
                }
                b'n' | b't' => {
                    return false;
                }
                _ => {
                    // Unknown specifier (e.g., `%s` in `"%d.%m.%y%n%H:%ML%s"`): fail.
                    return false;
                }
            }
        } else {
            let expected = fmt[fi];
            fi += 1;
            if is_c_space(expected) {
                while *pos < bytes.len() && is_c_space(bytes[*pos]) {
                    *pos += 1;
                }
            } else if *pos < bytes.len() && bytes[*pos].eq_ignore_ascii_case(&expected) {
                *pos += 1;
            } else {
                return false;
            }
        }
    }
    true
}

fn try_hh_date_parse(input: &str, fmt: &str) -> Option<TimePoint> {
    if fmt.is_empty() {
        return None;
    }
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut f = ParsedFields::default();
    if !hh_date_parse_fmt(bytes, &mut pos, fmt.as_bytes(), &mut f) {
        return None;
    }

    let year = match (f.year, f.year2) {
        (Some(y), _) => y,
        (None, Some(y2)) => {
            if y2 >= 69 {
                1900 + y2
            } else {
                2000 + y2
            }
        }
        (None, None) => return None,
    };

    if year < 1000 {
        return None;
    }

    let month = f.month?;
    let day = f.day?;
    let date = NaiveDate::from_ymd_opt(year, month, day)?;

    let hour = match (f.hour24, f.hour12, f.is_pm) {
        (Some(h), _, _) => h,
        (None, Some(h12), Some(is_pm)) => {
            let mut h = if h12 == 12 { 0 } else { h12 };
            if is_pm {
                h += 12;
            }
            h
        }
        (None, Some(_), None) => return None,
        (None, None, _) => 0,
    };
    let minute = f.minute.unwrap_or(0);
    let second = f.second.unwrap_or(0);

    let (time, extra_sec) = if second == 60 {
        (
            NaiveTime::from_hms_micro_opt(hour, minute, 59, f.microsecond)?,
            1i64,
        )
    } else {
        (
            NaiveTime::from_hms_micro_opt(hour, minute, second, f.microsecond)?,
            0i64,
        )
    };

    let tp = TimePoint::from_naive_datetime(date.and_time(time));
    Some(TimePoint(tp.0 + extra_sec * 1_000_000))
}

/// Fast zero-allocation parser for standard ISO-8601 timestamps
/// (`YYYY-MM-DD[T|t| ]HH:MM:SS[.frac][Z|[+-]HH:?MM]`).
/// Returns `None` for any non-standard input so the caller falls back to full `time_from_string`.
fn try_parse_iso_datetime_fast(input: &str) -> Option<TimePoint> {
    let b = crate::string_algo::trim_bytes(input.as_bytes());
    if b.len() < 19 {
        return None;
    }
    if b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }

    let d = |idx: usize| -> Option<u32> {
        let v = b[idx].wrapping_sub(b'0');
        (v <= 9).then_some(u32::from(v))
    };
    let year = (d(0)? * 1000 + d(1)? * 100 + d(2)? * 10 + d(3)?) as i32;
    if year < 1000 {
        return None;
    }
    let month = d(5)? * 10 + d(6)?;
    let day = d(8)? * 10 + d(9)?;
    let hour = d(11)? * 10 + d(12)?;
    let minute = d(14)? * 10 + d(15)?;
    let second = d(17)? * 10 + d(18)?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }

    let mut pos = 19usize;
    let mut microsecond = 0u32;
    if pos < b.len() && b[pos] == b'.' {
        pos += 1;
        let frac_start = pos;
        let mut scale = 100_000u32;
        while pos < b.len() && b[pos].is_ascii_digit() {
            if scale > 0 {
                microsecond += u32::from(b[pos] - b'0') * scale;
                scale /= 10;
            }
            pos += 1;
        }
        if pos == frac_start {
            return None;
        }
    }

    // Remainder must be empty, `'Z'`/`'z'`, or a pure GMT offset `[+-][0-9:+-]*`
    // (no AM/PM or other trailing tokens that could match a different format).
    let rem = &b[pos..];
    if !rem.is_empty() {
        let valid_tz = if rem.len() == 1 && matches!(rem[0], b'Z' | b'z') {
            true
        } else {
            matches!(rem[0], b'+' | b'-')
                && rem[1..]
                    .iter()
                    .all(|&c| matches!(c, b'0'..=b'9' | b':' | b'+' | b'-'))
        };
        if !valid_tz {
            return None;
        }
    }

    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let (time, extra_sec) = if second == 60 {
        (
            NaiveTime::from_hms_micro_opt(hour, minute, 59, microsecond)?,
            1i64,
        )
    } else {
        (
            NaiveTime::from_hms_micro_opt(hour, minute, second, microsecond)?,
            0i64,
        )
    };
    let tp = TimePoint::from_naive_datetime(date.and_time(time));
    Some(TimePoint(tp.0 + extra_sec * 1_000_000))
}

/// Zero-allocation slice variant of [`time_from_string`].
pub fn time_from_str(time_str: &str, endian: DateParseEndianType) -> TimePoint {
    if let Some(tp) = try_parse_iso_datetime_fast(time_str) {
        return tp;
    }
    time_from_string(time_str.to_owned(), endian)
}

/// Parses a spectrum-file date/time string into a [`TimePoint`], returning [`TimePoint::ZERO`] on
/// failure. Discards any timezone offset.
// Ported from: src/DateTime.cpp:time_from_string
pub fn time_from_string(mut time_string: String, endian: DateParseEndianType) -> TimePoint {
    if let Some(tp) = try_parse_iso_datetime_fast(&time_string) {
        return tp;
    }
    to_upper_ascii(&mut time_string);
    ireplace_all(&mut time_string, ",", " ");
    ireplace_all(&mut time_string, "  ", " ");
    ireplace_all(&mut time_string, "_T", "T");
    trim(&mut time_string);

    // Replace 'T' surrounded by digits with ' '.
    {
        let mut bytes = time_string.into_bytes();
        for i in 1..bytes.len().saturating_sub(1) {
            if bytes[i] == b'T' && bytes[i - 1].is_ascii_digit() && bytes[i + 1].is_ascii_digit() {
                bytes[i] = b' ';
            }
        }
        time_string = String::from_utf8(bytes).unwrap_or_default();
    }

    // Strip GMT offset after first ':'.
    if let Some(offsetcolon) = time_string.find(':')
        && let Some(rel_sign) = time_string[offsetcolon + 1..].find(['-', '+'])
    {
        let signpos = offsetcolon + 1 + rel_sign;
        let endoffset = time_string[signpos + 1..]
            .find(|c: char| !matches!(c, ':' | '0'..='9' | '+' | '-'))
            .map(|r| signpos + 1 + r);
        let mut normal = time_string[..signpos].to_owned();
        if let Some(eo) = endoffset {
            normal.push_str(&time_string[eo..]);
        }
        time_string = normal;
    }

    // Truncate sub-microsecond fractional digits.
    let mut fraccolon = time_string.rfind(':');
    if fraccolon.is_none()
        && let Some(seppos) = time_string.find(' ')
        && seppos > 6
    {
        fraccolon = Some(seppos);
    }

    if let Some(fc) = fraccolon
        && let Some(period) = time_string.rfind('.')
        && period > 0
    {
        let mut aftertime = false;
        let bytes = time_string.as_bytes();
        for pos in (0..=period).rev() {
            if is_c_space(bytes[pos]) {
                aftertime = (period - pos) > 5;
                break;
            }
        }

        if period > fc + 1
            && aftertime
            && period + 1 < bytes.len()
            && bytes[period - 1].is_ascii_digit()
            && bytes[period + 1].is_ascii_digit()
        {
            let last = time_string[period + 1..]
                .find(|c: char| !c.is_ascii_digit())
                .map(|r| period + 1 + r);
            match last {
                None => {
                    if time_string.len() - period - 1 > 6 {
                        time_string.truncate(period + 7);
                    }
                }
                Some(l) if l - period > 6 => {
                    time_string.drain((period + 7)..l);
                }
                _ => {}
            }
        }
    }

    let has_am_pm = icontains(&time_string, "AM") || icontains(&time_string, "PM");
    let middle = matches!(
        endian,
        DateParseEndianType::MiddleEndianFirst | DateParseEndianType::MiddleEndianOnly
    );
    let only = matches!(
        endian,
        DateParseEndianType::MiddleEndianOnly | DateParseEndianType::LittleEndianOnly
    );

    let formats: [(bool, &str); 91] = [
        (true, "%Y-%m-%d%n%I:%M:%S%n%p"),
        (false, "%Y-%m-%d%n%H:%M:%SZ"),
        (false, "%Y-%m-%d%n%H:%M:%S"),
        (false, "%Y%m%d%n%H%M%S"),
        (true, "%d-%b-%Y%n%r"),
        (true, "%d-%b-%y%n%r"),
        (false, "%Y%m%d%n%H:%M:%S"),
        (
            true,
            if middle {
                "%m/%d/%Y%n%I:%M%n%p"
            } else {
                "%d/%m/%Y%n%I:%M%n%p"
            },
        ),
        (
            true,
            if only {
                ""
            } else if middle {
                "%d/%m/%Y%n%I:%M%n%p"
            } else {
                "%m/%d/%Y%n%I:%M%n%p"
            },
        ),
        (
            true,
            if middle {
                "%m/%d/%Y%n%r"
            } else {
                "%d/%m/%Y%n%r"
            },
        ),
        (
            true,
            if only {
                ""
            } else if middle {
                "%d/%m/%Y%n%r"
            } else {
                "%m/%d/%Y%n%r"
            },
        ),
        (
            false,
            if middle {
                "%m/%d/%Y%n%H:%M:%S"
            } else {
                "%d/%m/%Y%n%H:%M:%S"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d/%m/%Y%n%H:%M:%S"
            } else {
                "%m/%d/%Y%n%H:%M:%S"
            },
        ),
        (
            false,
            if middle {
                "%m/%d/%Y%n%H:%M"
            } else {
                "%d/%m/%Y%n%H:%M"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d/%m/%Y%n%H:%M"
            } else {
                "%m/%d/%Y%n%H:%M"
            },
        ),
        (
            true,
            if middle {
                "%m-%d-%Y%n%I:%M%n%p"
            } else {
                "%d-%m-%Y%n%I:%M%n%p"
            },
        ),
        (
            true,
            if only {
                ""
            } else if middle {
                "%d-%m-%Y%n%I:%M%n%p"
            } else {
                "%m-%d-%Y%n%I:%M%n%p"
            },
        ),
        (
            true,
            if middle {
                "%m-%d-%Y%n%I:%M:%S%n%p"
            } else {
                "%d-%m-%Y%n%I:%M:%S%n%p"
            },
        ),
        (
            true,
            if only {
                ""
            } else if middle {
                "%d-%m-%Y%n%I:%M:%S%n%p"
            } else {
                "%m-%d-%Y%n%I:%M:%S%n%p"
            },
        ),
        (
            false,
            if middle {
                "%m-%d-%Y%n%H:%M:%S"
            } else {
                "%d-%m-%Y%n%H:%M:%S"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d-%m-%Y%n%H:%M:%S"
            } else {
                "%m-%d-%Y%n%H:%M:%S"
            },
        ),
        (
            false,
            if middle {
                "%m-%d-%Y%n%H:%M"
            } else {
                "%d-%m-%Y%n%H:%M"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d-%m-%Y%n%H:%M"
            } else {
                "%m-%d-%Y%n%H:%M"
            },
        ),
        (
            false,
            if middle {
                "%m%n%d%n%Y%n%H:%M:%S"
            } else {
                "%d%n%m%n%Y%n%H:%M:%S"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d%n%m%n%Y%n%H:%M:%S"
            } else {
                "%m%n%d%n%Y%n%H:%M:%S"
            },
        ),
        (false, "%d-%b-%y%n%H:%M:%S"),
        (true, "%d-%b-%Y%n%I:%M:%S%n%p"),
        (true, "%d %b %Y%n%I:%M:%S%n%p"),
        (true, "%b %d %Y%n%I:%M:%S%n%p"),
        (false, "%d-%b-%Y%n%H:%M:%S"),
        (false, "%d %b %Y%n%H:%M:%S"),
        (false, "%d-%b-%Y%n%H:%M:%S%nZ"),
        (
            false,
            if middle {
                "%m-%m-%Y%n%H:%M:%S"
            } else {
                "%d-%m-%Y%n%H:%M:%S"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d-%m-%Y%n%H:%M:%S"
            } else {
                "%m-%m-%Y%n%H:%M:%S"
            },
        ),
        (false, "%d.%m.%y%n%H:%M:%S"),
        (false, "%d.%m.%Y%n%H:%M:%S"),
        (false, "%b. %d %Y%n%H:%M:%S"),
        (
            false,
            if middle {
                "%m.%d.%y%n%H:%M:%S"
            } else {
                "%d.%m.%y%n%H:%M:%S"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d.%m.%y%n%H:%M:%S"
            } else {
                "%m.%d.%y%n%H:%M:%S"
            },
        ),
        (
            false,
            if middle {
                "%m.%d.%Y%n%H:%M:%S"
            } else {
                "%d.%m.%Y%n%H:%M:%S"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d.%m.%Y%n%H:%M:%S"
            } else {
                "%m.%d.%Y%n%H:%M:%S"
            },
        ),
        (false, "%d.%m.%y%n%H:%M:%S"),
        (false, "%Y.%m.%d%n%H:%M:%S"),
        (false, "%d.%b.%Y%n%H:%M:%S"),
        (false, "%Y%m%d%n%H:%M:%S"),
        (false, "%Y-%b-%d%n%H:%M:%S"),
        (false, "%Y/%m/%d%n%H:%M:%S"),
        (false, "%Y/%m/%d%n%H:%M"),
        (false, "%Y-%m-%d%n%H-%M-%S"),
        (false, "%Y%m%d%n%H%M"),
        (
            true,
            if middle {
                "%m/%d/%y%n%r"
            } else {
                "%d/%m/%y%n%r"
            },
        ),
        (
            true,
            if only {
                ""
            } else if middle {
                "%d/%m/%y%n%r"
            } else {
                "%m/%d/%y%n%r"
            },
        ),
        (
            false,
            if middle {
                "%m/%d/%y%n%H:%M:%S"
            } else {
                "%d/%m/%y%n%H:%M:%S"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d/%m/%y%n%H:%M:%S"
            } else {
                "%m/%d/%y%n%H:%M:%S"
            },
        ),
        (
            true,
            if middle {
                "%m-%d-%y%n%I:%M%n%p"
            } else {
                "%d-%m-%y%n%I:%M%n%p"
            },
        ),
        (
            true,
            if only {
                ""
            } else if middle {
                "%d-%m-%y%n%I:%M%n%p"
            } else {
                "%m-%d-%y%n%I:%M%n%p"
            },
        ),
        (
            true,
            if middle {
                "%m/%d/%y%n%I:%M%n%p"
            } else {
                "%d/%m/%y%n%I:%M%n%p"
            },
        ),
        (
            true,
            if only {
                ""
            } else if middle {
                "%d/%m/%y%n%I:%M%n%p"
            } else {
                "%m/%d/%y%n%I:%M%n%p"
            },
        ),
        (
            false,
            if middle {
                "%m/%d/%y%n%H:%M"
            } else {
                "%d/%m/%y%n%H:%M"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d/%m/%y%n%H:%M"
            } else {
                "%m/%d/%y%n%H:%M"
            },
        ),
        (true, "%b %d %Y%n%I:%M%n%p"),
        (false, "%b %d %Y%n%H:%M:%S"),
        (false, "%b %d %Y%n%H:%M"),
        (true, "%d-%b-%Y%n%I.%M.%S%n%p"),
        (true, "%d-%b-%y%n%I.%M.%S%n%p"),
        (false, "%d-%b-%Y%n%H.%M.%S"),
        (
            true,
            if middle {
                "%m-%d-%y%n%I:%M:%S%n%p"
            } else {
                "%d-%m-%y%n%I:%M:%S%n%p"
            },
        ),
        (
            true,
            if only {
                ""
            } else if middle {
                "%d-%m-%y%n%I:%M:%S%n%p"
            } else {
                "%m-%d-%y%n%I:%M:%S%n%p"
            },
        ),
        (true, "%Y-%m-%d%n%I:%M%n%p"),
        (false, "%Y-%m-%d%n%H:%M"),
        (true, "%d/%b/%Y%n%I:%M:%S%n%p"),
        (true, "%d/%b/%Y%n%I:%M%n%p"),
        (false, "%d/%b/%Y%n%H:%M:%S"),
        (true, "%d/%b/%y%n%I:%M%n%p"),
        (false, "%d/%b/%y%n%H:%M:%S"),
        (false, "%d.%b.%Y%n%H%M%S"),
        (false, "%b.%n%d%n%Y%n%H%M%S"),
        (false, "%d.%m.%y%n%H:%ML%s"),
        (false, "%d.%m.%y%n%H:%M"),
        (
            false,
            if middle {
                "%m-%d-%y%n%H:%M:%S"
            } else {
                "%d-%m-%y%n%H:%M:%S"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d-%m-%y%n%H:%M:%S"
            } else {
                "%m-%d-%y%n%H:%M:%S"
            },
        ),
        (
            false,
            if middle {
                "%m-%d-%y%n%H:%M"
            } else {
                "%d-%m-%y%n%H:%M"
            },
        ),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d-%m-%y%n%H:%M"
            } else {
                "%m-%d-%y%n%H:%M"
            },
        ),
        (false, "%y-%m-%d%n%H:%M"),
        (false, "%d/%b/%y%n%H.%M.%S"),
        (false, "%d/%m/%y%n%H.%M"),
        (false, if middle { "%m/%d/%Y" } else { "%d/%m/%Y" }),
        (
            false,
            if only {
                ""
            } else if middle {
                "%d/%m/%Y"
            } else {
                "%m/%d/%Y"
            },
        ),
        (false, "%d-%b-%Y"),
        (false, "%Y/%m/%d"),
        (false, "%Y-%m-%d"),
    ];
    let tail_formats: [(bool, &str); 6] = [
        (false, "%Y%m%d"),
        (false, "%b%n%d%n%Y"),
        (false, "%b%n%d%n%y"),
        (false, "%b.%d.%Y"),
        (false, "%b.%d.%y"),
        (false, "%d/%m/%y"),
    ];

    for &(fmt_is_am_pm, fmt) in formats.iter().chain(tail_formats.iter()) {
        if has_am_pm != fmt_is_am_pm || fmt.is_empty() {
            continue;
        }
        if let Some(tp) = try_hh_date_parse(&time_string, fmt) {
            return tp;
        }
    }

    TimePoint::ZERO
}

/// Parses ISO-8601-like duration strings (`"PT16M44S"`, `"13H82M49.33S"`) into seconds.
// Ported from: src/DateTime.cpp:time_duration_string_to_seconds
pub fn time_duration_string_to_seconds(duration: &str) -> f64 {
    time_duration_bytes_to_seconds(duration.as_bytes())
}

/// Byte-slice variant of [`time_duration_string_to_seconds`].
pub fn time_duration_bytes_to_seconds(bytes: &[u8]) -> f64 {
    let mut total = 0.0_f64;
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && !bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let num_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
            i += 1;
        }
        let num_end = i;
        let unitchar = if num_end < bytes.len() {
            bytes[num_end]
        } else {
            b's'
        };
        let unit = match unitchar {
            b's' | b'S' => 1.0_f64,
            b'm' | b'M' => 60.0_f64,
            b'h' | b'H' => 3600.0_f64,
            _ => 1.0_f64,
        };
        if let Ok(num_str) = std::str::from_utf8(&bytes[num_start..num_end])
            && let Some(num_val) = parse_double(num_str)
        {
            total += num_val * unit;
        } else {
            return total;
        }
    }
    total
}

/// Converts `"[-]h[h][:mm][:ss][.fff]"` to seconds.
// Ported from: src/DateTime.cpp:delimited_duration_string_to_seconds
pub fn delimited_duration_string_to_seconds(input: &str) -> Result<f64> {
    let bytes = input.as_bytes();
    let mut str_len = bytes.len();
    while str_len > 0 && is_c_space(bytes[str_len - 1]) {
        str_len -= 1;
    }

    let mut field_start = 0usize;
    while field_start < str_len && is_c_space(bytes[field_start]) {
        field_start += 1;
    }

    let is_neg = field_start < str_len && bytes[field_start] == b'-';
    let has_plus = field_start < str_len && bytes[field_start] == b'+';
    if is_neg || has_plus {
        field_start += 1;
        while field_start < str_len && is_c_space(bytes[field_start]) {
            field_start += 1;
        }
    }

    if field_start >= str_len {
        return Err(SpecUtilsError::DateTime("empty input".to_owned()));
    }
    if matches!(bytes[field_start], b'-' | b'+') {
        return Err(SpecUtilsError::DateTime(
            "Multiple leading + or - signs.".to_owned(),
        ));
    }

    let mut answer = 0.0_f64;
    let mut fieldnum = 0usize;

    loop {
        let next_delim = bytes[field_start..str_len]
            .iter()
            .position(|&b| b == b':')
            .map_or(str_len, |rel| field_start + rel);
        let field = &input[field_start..next_delim];

        match fieldnum {
            0 | 1 => {
                for b in field.bytes() {
                    if !b.is_ascii_digit() && !matches!(b, b'-' | b'+') {
                        return Err(SpecUtilsError::DateTime(format!(
                            "Invalid character ('{}')",
                            b as char
                        )));
                    }
                }
                let Some(value) = parse_int(field) else {
                    return Err(SpecUtilsError::DateTime(format!(
                        "Invalid hours or minutes field: '{field}'"
                    )));
                };
                if value < 0 {
                    return Err(SpecUtilsError::DateTime(format!(
                        "Invalid hours or minutes field: '{field}'"
                    )));
                }
                if fieldnum == 1 && value >= 60 {
                    return Err(SpecUtilsError::DateTime(format!(
                        "Hours or Minutes is larger than 60 ({value})"
                    )));
                }
                answer += f64::from(value) * if fieldnum == 0 { 3600.0 } else { 60.0 };
            }
            2 => {
                let value = parse_strict_stod(field).ok_or_else(|| {
                    SpecUtilsError::DateTime(format!("Invalid second field: '{field}'"))
                })?;
                if value >= 60.0 {
                    return Err(SpecUtilsError::DateTime(format!(
                        "Seconds is larger than 60 ({value})"
                    )));
                }
                if value < 0.0 {
                    return Err(SpecUtilsError::DateTime(format!(
                        "Seconds value is negative ({value})"
                    )));
                }
                answer += value;
            }
            _ => {
                return Err(SpecUtilsError::DateTime("to many fields".to_owned()));
            }
        }

        fieldnum += 1;
        field_start = next_delim + 1;
        if field_start == str_len {
            return Err(SpecUtilsError::DateTime("trailing delimiter".to_owned()));
        }
        if field_start >= str_len {
            break;
        }
    }

    if fieldnum < 2 {
        return Err(SpecUtilsError::DateTime("no delimiters found".to_owned()));
    }
    if is_neg {
        answer = -answer;
    }
    Ok(answer)
}

fn parse_strict_stod(field: &str) -> Option<f64> {
    let trimmed = field.trim_start_matches(|c: char| c.is_ascii() && is_c_space(c as u8));
    if trimmed.is_empty() {
        return None;
    }
    // Reject trailing whitespace (`stod` end_idx == str_end check).
    if trimmed.bytes().last().is_some_and(is_c_space) {
        return None;
    }
    let val: f64 = trimmed.parse().ok()?;
    if val.is_nan() || val.is_infinite() {
        return None;
    }
    Some(val)
}

static PROCESS_START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

/// Returns monotonic wall time in seconds.
// Ported from: src/DateTime.cpp:get_wall_time
pub fn get_wall_time() -> f64 {
    PROCESS_START.elapsed().as_secs_f64()
}

/// Returns approximate process CPU/elapsed time in seconds (pure safe Rust fallback).
// Ported from: src/DateTime.cpp:get_cpu_time
pub fn get_cpu_time() -> f64 {
    PROCESS_START.elapsed().as_secs_f64()
}
