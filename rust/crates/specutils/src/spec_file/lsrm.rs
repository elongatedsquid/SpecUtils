// Ported from: src/SpecFile_lsrm.cpp

//! SpectraLine (LSRM, Russia) family spectrum file parsers:
//! - `.spe`  — Windows-1251 `KEY=VALUE` header + `SPECTR=` + little-endian `i32` counts
//! - `.spex` — UTF-16LE (BOM `FF FE`) `KEY=VALUE` header + UTF-16LE `SPECTR=` + raw `i32` counts
//! - `.spef` — multi-section `<START NAME>...<END NAME>` processing file (foreground + optional background)
//! - `.sps`  — GreenStar binary (1024-byte header + little-endian `i32` counts)
//! - `.iec`  — SpectraLine / IEC 61455 (`A004`) ASCII exchange format

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::date_time::{
    DateParseEndianType, TimePoint, is_special, time_from_string, to_extended_iso_string,
};
use crate::energy_calibration::{EnergyCalibration, SM_MAX_CHANNELS, SM_MIN_CHANNELS};
use crate::parse_utils::SafeLineReader;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{SourceType, cleanup_flags};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    cp1251_to_utf8, is_c_space, parse_float, parse_int, parse_int_bytes, split_to_floats,
    split_to_floats_bytes, to_lower_ascii, trim, trim_bytes,
};

const MAX_SPE_FILE_SIZE: usize = 16 * 1024 * 1024;
const MAX_SPEX_FILE_SIZE: usize = 32 * 1024 * 1024;
const MAX_SPEF_FILE_SIZE: usize = 32 * 1024 * 1024;
const MAX_IEC_FILE_SIZE: usize = 32 * 1024 * 1024;
const SPS_HEADER_BYTES: usize = 1024;
const SPECTR_UTF16LE: &[u8] = b"S\0P\0E\0C\0T\0R\0=\0";

#[inline]
fn read_u16le(slice: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = slice.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

#[inline]
fn read_i32le(slice: &[u8], off: usize) -> Option<i32> {
    let bytes: [u8; 4] = slice.get(off..off + 4)?.try_into().ok()?;
    Some(i32::from_le_bytes(bytes))
}

#[inline]
fn find_bytes(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    if start > haystack.len() || needle.is_empty() || needle.len() > haystack.len() - start {
        return None;
    }
    haystack[start..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|rel| start + rel)
}

/// Converts a buffer of UTF-16LE bytes (not NUL-terminated) to UTF-8.
/// Surrogate pairs are joined; lone or unpaired surrogates become U+FFFD.
// Ported from: src/SpecFile_lsrm.cpp:utf16le_bytes_to_utf8
fn utf16le_bytes_to_utf8(bytes: &[u8]) -> String {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes);
    let mut out = String::with_capacity(bytes.len());
    for ch in char::decode_utf16(units) {
        out.push(ch.unwrap_or('\u{FFFD}'));
    }
    out
}

/// Parses a `"KEY=value"` header text block into a map (last-write-wins).
/// `PEAKS=N` and `ZONES=N` skip the following `N` detail lines.
// Ported from: src/SpecFile_lsrm.cpp:parse_kv_block
fn parse_kv_block(block: &str, out: &mut BTreeMap<String, String>) {
    const MAX_LINES: usize = 100_000;
    let mut line_count = 0usize;
    let mut reader = SafeLineReader::new(Cursor::new(block.as_bytes()));
    let mut line = String::new();
    let mut skip_lines = 0usize;

    while reader.next_line_str(&mut line, 16_384).unwrap_or(false) {
        line_count += 1;
        if line_count > MAX_LINES {
            break;
        }
        if skip_lines > 0 {
            skip_lines -= 1;
            continue;
        }

        while line.ends_with('\r') || line.ends_with('\n') {
            line.pop();
        }
        if line.is_empty() {
            continue;
        }

        let Some(eq) = line.find('=') else {
            continue;
        };
        let mut key = line[..eq].to_owned();
        let mut val = line[eq + 1..].to_owned();
        trim(&mut key);
        trim(&mut val);
        if key.is_empty() {
            continue;
        }

        if key == "PEAKS" || key == "ZONES" {
            if let Some(n) = parse_int(&val)
                && (1..100_000).contains(&n)
            {
                skip_lines = n as usize;
            }
            out.insert(key, val);
            continue;
        }

        out.insert(key, val);
    }
}

fn remark_if_present(
    remarks: &mut Vec<String>,
    kv: &BTreeMap<String, String>,
    key: &str,
    label: &str,
) {
    if let Some(val) = kv.get(key)
        && !val.is_empty()
    {
        remarks.push(format!("{label}: {}", cp1251_to_utf8(val.as_bytes())));
    }
}

fn normalize_lsrm_date(s: &str) -> String {
    let scan_end = s.find(' ').unwrap_or(s.len());
    let mut out = String::with_capacity(s.len());
    for ch in s[..scan_end].chars() {
        out.push(if ch == '-' { '/' } else { ch });
    }
    out.push_str(&s[scan_end..]);
    out
}

#[derive(Debug, Default)]
struct ParsedSpectraLineHeader {
    start_time: TimePoint,
    has_start_time: bool,
    has_live_time: bool,
    has_real_time: bool,
    live_time: f32,
    real_time: f32,
    title: String,
    detector_id: String,
    instrument_model: String,
    energy_poly_coeffs: Vec<f32>,
    has_dose_rate: bool,
    dose_rate: f32,
    spectrsize: i32,
    meas_remarks: Vec<String>,
    meas_parse_warnings: Vec<String>,
    file_remarks: Vec<String>,
}

impl ParsedSpectraLineHeader {
    fn new() -> Self {
        Self {
            spectrsize: -1,
            ..Self::default()
        }
    }
}

/// Parses a SpectraLine KV header map into structured fields.
// Ported from: src/SpecFile_lsrm.cpp:parse_spectraline_header_kv
fn parse_spectraline_header_kv(kv: &BTreeMap<String, String>, p: &mut ParsedSpectraLineHeader) {
    let get = |key: &str| -> &str { kv.get(key).map_or("", String::as_str) };

    // Times: MEASBEGIN (falling back to DATE + optional TIME).
    {
        let startdate = get("MEASBEGIN");
        if !startdate.is_empty() {
            p.start_time = time_from_string(
                normalize_lsrm_date(startdate),
                DateParseEndianType::LittleEndianFirst,
            );
            p.has_start_time = !is_special(p.start_time);
        }

        if !p.has_start_time {
            let date = get("DATE");
            if !date.is_empty() {
                let time = get("TIME");
                let mut combined = normalize_lsrm_date(date);
                if !time.is_empty() {
                    combined.push(' ');
                    combined.push_str(time);
                }
                p.start_time = time_from_string(combined, DateParseEndianType::LittleEndianFirst);
                p.has_start_time = !is_special(p.start_time);
            }
        }

        let tlive = get("TLIVE");
        if !tlive.is_empty()
            && let Some(v) = parse_float(tlive)
        {
            p.live_time = v;
            p.has_live_time = true;
        }
        let treal = get("TREAL");
        if !treal.is_empty()
            && let Some(v) = parse_float(treal)
        {
            p.real_time = v;
            p.has_real_time = true;
        }
    }

    // Title (sample identifier) and instrument metadata.
    {
        let shifr = get("SHIFR");
        if !shifr.is_empty() {
            p.title = cp1251_to_utf8(shifr.as_bytes());
        }
        let detector = get("DETECTOR");
        if !detector.is_empty() {
            p.detector_id = cp1251_to_utf8(detector.as_bytes());
        }
        let config = get("CONFIGNAME");
        if !config.is_empty() {
            p.instrument_model = cp1251_to_utf8(config.as_bytes());
        }
    }

    // Energy calibration: ENERGY=order,c0,c1,...
    {
        let energy = get("ENERGY");
        if !energy.is_empty() {
            let mut coeffs = Vec::new();
            if split_to_floats(energy, &mut coeffs) && coeffs.len() >= 2 {
                if coeffs[0].floor() == coeffs[0]
                    && coeffs.len() >= 3
                    && coeffs[0] > 0.0
                    && coeffs[0].abs() < 1.0e6
                    && coeffs[2] > 0.0
                    && (coeffs[0] as usize) + 2 == coeffs.len()
                {
                    p.energy_poly_coeffs = coeffs[1..].to_vec();
                } else if coeffs[1] > 0.0 {
                    p.energy_poly_coeffs = coeffs;
                } else {
                    p.energy_poly_coeffs = coeffs[1..].to_vec();
                }
            }
        }
    }

    // SPECTRSIZE consistency hint.
    if let Some(val) = kv.get("SPECTRSIZE")
        && let Some(n) = parse_int(val)
        && n > 0
    {
        p.spectrsize = n;
    }

    // DOSERATE -> dose_rate (or fallback remark if unparsable).
    {
        let dr = get("DOSERATE");
        if !dr.is_empty() {
            if let Some(v) = parse_float(dr) {
                p.dose_rate = v;
                p.has_dose_rate = true;
            } else {
                p.meas_remarks.push(format!("DOSERATE={dr}"));
            }
        }
    }

    // Remarks (everything else, cp1251-decoded where applicable).
    let m_remarks = &mut p.meas_remarks;
    remark_if_present(m_remarks, kv, "MEASEND", "Measurement end time");
    remark_if_present(m_remarks, kv, "PREPBEGIN", "Sample preparation begin");
    remark_if_present(m_remarks, kv, "PREPEND", "Sample preparation end");
    remark_if_present(m_remarks, kv, "OPERATOR", "Operator");
    remark_if_present(m_remarks, kv, "NOMER", "Sample number");
    remark_if_present(m_remarks, kv, "TYPE", "Measurement type");
    remark_if_present(m_remarks, kv, "GEOMETRY", "Geometry");
    remark_if_present(m_remarks, kv, "SETTYPE", "Container set");
    remark_if_present(m_remarks, kv, "CONTTYPE", "Container type");
    remark_if_present(m_remarks, kv, "MATERIAL", "Sample material");
    remark_if_present(
        m_remarks,
        kv,
        "DISTANCE",
        "Source-to-detector distance (cm)",
    );
    remark_if_present(m_remarks, kv, "DETRADIUS", "Detector radius (cm)");
    remark_if_present(m_remarks, kv, "AMPLIFICATION", "Amplification");
    remark_if_present(m_remarks, kv, "RAWMASS", "Raw mass (g; value;uncertainty)");
    remark_if_present(
        m_remarks,
        kv,
        "PROBEMASS",
        "Probe mass (g; value;uncertainty)",
    );
    remark_if_present(
        m_remarks,
        kv,
        "SAMPLEMASS",
        "Sample mass (g; value;uncertainty)",
    );
    remark_if_present(
        m_remarks,
        kv,
        "RAWVOLUME",
        "Raw volume (mL; value;uncertainty)",
    );
    remark_if_present(
        m_remarks,
        kv,
        "PROBEVOLUME",
        "Probe volume (mL; value;uncertainty)",
    );
    remark_if_present(
        m_remarks,
        kv,
        "SAMPLEVOLUME",
        "Sample volume (mL; value;uncertainty)",
    );
    remark_if_present(
        m_remarks,
        kv,
        "ENERGY_QUALITY",
        "Energy calibration quality (chi-squared, integral, nonlinearity)",
    );
    remark_if_present(m_remarks, kv, "FWHM", "FWHM polynomial");
    remark_if_present(m_remarks, kv, "COMMENT", "Comment");

    // PROGVERSION -> file-level remark.
    let pv = get("PROGVERSION");
    if !pv.is_empty() {
        p.file_remarks.push(format!("SpectraLine version: {pv}"));
    }
}

/// Reads `nchannels` little-endian `i32` counts from `bytes` into `Vec<f32>`.
// Ported from: src/SpecFile_lsrm.cpp:read_int32le_spectrum
fn read_int32le_spectrum(bytes: &[u8], nchannels: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(nchannels);
    for i in 0..nchannels {
        let v = read_i32le(bytes, 4 * i).unwrap_or(0);
        out.push(v as f32);
    }
    out
}

fn find_spectr_marker(raw: &[u8], pos: usize) -> Option<usize> {
    find_bytes(raw, b"SPECTR=", pos)
}

fn find_spectr_marker_utf16le(raw: &[u8], pos: usize) -> Option<usize> {
    find_bytes(raw, SPECTR_UTF16LE, pos)
}

struct ParsedSpeBlock {
    channel_counts: Option<Arc<Vec<f32>>>,
    header: ParsedSpectraLineHeader,
}

impl ParsedSpeBlock {
    fn new() -> Self {
        Self {
            channel_counts: None,
            header: ParsedSpectraLineHeader::new(),
        }
    }
}

// Ported from: src/SpecFile_lsrm.cpp:apply_parsed_to_measurement
fn apply_parsed_to_measurement(
    meas: &mut Measurement,
    p: &ParsedSpeBlock,
    out_file_remarks: &mut Vec<String>,
    out_instrument_id: &mut String,
    out_instrument_model: &mut String,
) {
    out_file_remarks.extend(p.header.file_remarks.iter().cloned());
    if !p.header.detector_id.is_empty() {
        out_instrument_id.clone_from(&p.header.detector_id);
    }
    if !p.header.instrument_model.is_empty() {
        out_instrument_model.clone_from(&p.header.instrument_model);
    }

    if !p.header.title.is_empty() {
        meas.set_title(p.header.title.clone());
    }

    if p.header.has_start_time {
        meas.set_start_time(p.header.start_time);
    }

    if let Some(ref counts) = p.channel_counts {
        let lt = if p.header.has_live_time {
            p.header.live_time
        } else {
            0.0
        };
        let rt = if p.header.has_real_time {
            p.header.real_time
        } else {
            0.0
        };
        let _ = meas.set_energy_calibration(Arc::new(EnergyCalibration::new()));
        meas.set_gamma_counts(Some(Arc::clone(counts)), lt, rt);
    }

    let mut remarks = p.header.meas_remarks.clone();
    if p.header.has_dose_rate {
        // Match C++ `std::to_string(float)` (`%.6f`).
        remarks.push(format!("DOSERATE: {:.6}", f64::from(p.header.dose_rate)));
    }
    if !remarks.is_empty() {
        meas.set_remarks(remarks);
    }

    let mut pw = p.header.meas_parse_warnings.clone();
    if p.header.spectrsize > 0
        && let Some(ref counts) = p.channel_counts
        && (p.header.spectrsize as usize) != counts.len()
    {
        pw.push(format!(
            "SPECTRSIZE={} disagrees with computed channel count {}",
            p.header.spectrsize,
            counts.len()
        ));
    }

    if !p.header.energy_poly_coeffs.is_empty()
        && let Some(ref counts) = p.channel_counts
        && !counts.is_empty()
    {
        let mut cal = EnergyCalibration::new();
        match cal.set_polynomial(counts.len(), &p.header.energy_poly_coeffs, &[]) {
            Ok(()) => {
                if let Err(e) = meas.set_energy_calibration(Arc::new(cal)) {
                    pw.push(format!("Energy calibration invalid: {e}"));
                }
            }
            Err(e) => {
                pw.push(format!("Energy calibration invalid: {e}"));
            }
        }
    }

    if !pw.is_empty() {
        meas.set_parse_warnings(pw);
    }
}

// Ported from: src/SpecFile_lsrm.cpp:parse_spectraline_spe_block
fn parse_spectraline_spe_block(
    raw: &[u8],
    block_start: usize,
    mut block_end: usize,
) -> Option<ParsedSpeBlock> {
    if block_end > raw.len() {
        block_end = raw.len();
    }
    if block_end <= block_start {
        return None;
    }

    let spectr_pos = find_spectr_marker(raw, block_start)?;
    if spectr_pos >= block_end {
        return None;
    }

    let spec_start = spectr_pos + 7;
    if spec_start >= block_end {
        return None;
    }

    let spec_bytes = block_end - spec_start;
    let nchannels = spec_bytes / 4;
    if !(64..=SM_MAX_CHANNELS).contains(&nchannels) {
        return None;
    }

    let header_utf8 = cp1251_to_utf8(&raw[block_start..spectr_pos]);
    let mut kv = BTreeMap::new();
    parse_kv_block(&header_utf8, &mut kv);

    let mut out = ParsedSpeBlock::new();
    parse_spectraline_header_kv(&kv, &mut out.header);
    out.channel_counts = Some(Arc::new(read_int32le_spectrum(
        &raw[spec_start..],
        nchannels,
    )));
    Some(out)
}

struct SpefSection {
    name: Vec<u8>,
    body_start: usize,
    body_end: usize,
}

// Ported from: src/SpecFile_lsrm.cpp:scan_spef_sections
fn scan_spef_sections(raw: &[u8]) -> Vec<SpefSection> {
    const MAX_SECTIONS: usize = 256;
    const MAX_NAME_LEN: usize = 128;

    let mut out = Vec::new();
    let mut pos = 0usize;

    while pos < raw.len() && out.len() < MAX_SECTIONS {
        let Some(open_pos) = find_bytes(raw, b"<START ", pos) else {
            break;
        };
        let Some(rel_end) = raw[open_pos..].iter().position(|&b| b == b'>') else {
            break;
        };
        let open_end = open_pos + rel_end;
        let name_len = open_end - (open_pos + 7);
        if name_len > MAX_NAME_LEN {
            pos = open_end + 1;
            continue;
        }
        let name = trim_bytes(&raw[open_pos + 7..open_end]).to_vec();

        let mut body_start = open_end + 1;
        if body_start < raw.len() && raw[body_start] == b'\r' {
            body_start += 1;
        }
        if body_start < raw.len() && raw[body_start] == b'\n' {
            body_start += 1;
        }

        let mut close_tag = Vec::with_capacity(6 + name.len());
        close_tag.extend_from_slice(b"<END ");
        close_tag.extend_from_slice(&name);
        close_tag.push(b'>');

        let close_pos = find_bytes(raw, &close_tag, body_start);

        if let Some(cp) = close_pos {
            out.push(SpefSection {
                name,
                body_start,
                body_end: cp,
            });
            pos = cp + close_tag.len();
        } else {
            out.push(SpefSection {
                name,
                body_start,
                body_end: raw.len(),
            });
            break;
        }
    }

    out
}

/// Finds the longest run of printable ASCII (32..=126) of length `>= min_len`.
// Ported from: src/SpecFile_lsrm.cpp:extract_longest_ascii
fn extract_longest_ascii(bytes: &[u8], min_len: usize) -> String {
    let mut best_pos = 0usize;
    let mut best_len = 0usize;
    let mut cur_pos = 0usize;
    let mut cur_len = 0usize;

    for (i, &b) in bytes.iter().enumerate() {
        if (32..=126).contains(&b) {
            if cur_len == 0 {
                cur_pos = i;
            }
            cur_len += 1;
            if cur_len > best_len {
                best_len = cur_len;
                best_pos = cur_pos;
            }
        } else {
            cur_len = 0;
        }
    }

    if best_len < min_len {
        return String::new();
    }
    bytes[best_pos..best_pos + best_len]
        .iter()
        .map(|&b| b as char)
        .collect()
}

/// Decodes 6 little-endian `u16` values (Y, M, D, h, m, s) into a [`TimePoint`].
// Ported from: src/SpecFile_lsrm.cpp:parse_sps_dt6
fn parse_sps_dt6(bytes: &[u8]) -> Option<TimePoint> {
    let y = read_u16le(bytes, 0)?;
    let mo = read_u16le(bytes, 2)?;
    let d = read_u16le(bytes, 4)?;
    let h = read_u16le(bytes, 6)?;
    let m = read_u16le(bytes, 8)?;
    let s = read_u16le(bytes, 10)?;

    if !(1990..=2100).contains(&y)
        || !(1..=12).contains(&mo)
        || !(1..=31).contains(&d)
        || h > 23
        || m > 59
        || s > 60
    {
        return None;
    }

    let formatted = format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}");
    let tp = time_from_string(formatted, DateParseEndianType::MiddleEndianFirst);
    if is_special(tp) { None } else { Some(tp) }
}

fn read_remaining_bounded<R: Read + Seek>(
    input: &mut R,
    orig_pos: u64,
    min_size: usize,
    max_size: usize,
) -> std::result::Result<Vec<u8>, ()> {
    let eof_pos = input.seek(SeekFrom::End(0)).map_err(|_| ())?;
    input.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;
    if eof_pos < orig_pos {
        return Err(());
    }
    let filesize = usize::try_from(eof_pos - orig_pos).map_err(|_| ())?;
    if filesize < min_size || filesize > max_size {
        return Err(());
    }
    let mut raw = vec![0u8; filesize];
    input.read_exact(&mut raw).map_err(|_| ())?;
    Ok(raw)
}

fn rstrip_spaces(s: &str) -> String {
    s.trim_end_matches(' ').to_owned()
}

impl SpecFile {
    /// Loads a SpectraLine (LSRM) family file (`.spe`, `.spex`, `.spef`, `.sps`, `.iec`) from disk.
    // Ported from: src/SpecFile_lsrm.cpp:SpecFile::load_spectraline_file
    pub fn load_spectraline_file(&mut self, filename: &str) -> bool {
        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);

        let mut ext = String::new();
        if let Some(dot) = filename.rfind('.') {
            ext = filename[dot + 1..].to_owned();
            to_lower_ascii(&mut ext);
        }

        // Sniff the first 16 bytes once.
        let mut head = [0u8; 16];
        let mut head_n = 0usize;
        while head_n < head.len() {
            match reader.read(&mut head[head_n..]) {
                Ok(0) => break,
                Ok(n) => head_n += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let _ = reader.seek(SeekFrom::Start(0));

        #[derive(Clone, Copy)]
        enum Kind {
            Spe,
            Spex,
            Spef,
            Sps,
            Iec,
            Unknown,
        }

        let primary = if ext == "spex" {
            Kind::Spex
        } else if ext == "spef" {
            Kind::Spef
        } else if ext == "sps" {
            Kind::Sps
        } else if ext == "iec" {
            Kind::Iec
        } else if ext == "spe" || ext == "txt" {
            Kind::Spe
        } else if head_n >= 2 && head[0] == 0xFF && head[1] == 0xFE {
            Kind::Spex
        } else if head_n >= 16 && &head[..16] == b"<START SPECTRUM " {
            Kind::Spef
        } else if head_n >= 4 && head[..4] == [0x00, 0x04, 0x00, 0x00] {
            Kind::Sps
        } else if head_n >= 4 && &head[..4] == b"A004" {
            Kind::Iec
        } else {
            Kind::Unknown
        };

        let mut try_load = |spec: &mut Self, f: fn(&mut Self, &mut BufReader<File>) -> bool| {
            if reader.seek(SeekFrom::Start(0)).is_err() {
                return false;
            }
            f(spec, &mut reader)
        };

        let success = match primary {
            Kind::Spex => {
                try_load(self, Self::load_from_spectraline_spex)
                    || try_load(self, Self::load_from_spectraline_spe)
                    || try_load(self, Self::load_from_spectraline_spef)
            }
            Kind::Spef => {
                try_load(self, Self::load_from_spectraline_spef)
                    || try_load(self, Self::load_from_spectraline_spe)
                    || try_load(self, Self::load_from_spectraline_spex)
            }
            Kind::Sps => try_load(self, Self::load_from_spectraline_sps),
            Kind::Iec => try_load(self, Self::load_from_spectraline_iec),
            Kind::Spe | Kind::Unknown => {
                try_load(self, Self::load_from_spectraline_spe)
                    || try_load(self, Self::load_from_spectraline_spex)
                    || try_load(self, Self::load_from_spectraline_spef)
                    || try_load(self, Self::load_from_spectraline_sps)
                    || try_load(self, Self::load_from_spectraline_iec)
            }
        };

        if success {
            self.filename = filename.to_owned();
        }

        success
    }

    /// Loads a SpectraLine `.spe` spectrum from a seekable stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_lsrm.cpp:SpecFile::load_from_spectraline_spe
    pub fn load_from_spectraline_spe<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: std::result::Result<(), ()> = (|| {
            let raw = read_remaining_bounded(input, orig_pos, 64, MAX_SPE_FILE_SIZE)?;

            // Line-anchored quick check in the first 4096 bytes.
            let peek = &raw[..raw.len().min(4096)];
            let line_starts_with = |needle: &[u8]| -> bool {
                if peek.starts_with(needle) {
                    return true;
                }
                let mut p = 0usize;
                while p < peek.len() {
                    let Some(rel_nl) = peek[p..].iter().position(|&b| b == b'\n') else {
                        return false;
                    };
                    p += rel_nl + 1;
                    if p >= peek.len() {
                        return false;
                    }
                    if peek[p..].starts_with(needle) {
                        return true;
                    }
                }
                false
            };

            if !line_starts_with(b"PROGVERSION=")
                && !line_starts_with(b"SHIFR=")
                && !line_starts_with(b"MEASBEGIN=")
                && !line_starts_with(b"DATE=")
                && !line_starts_with(b"TLIVE=")
            {
                return Err(());
            }

            let pb = parse_spectraline_spe_block(&raw, 0, raw.len()).ok_or(())?;

            let mut meas = Measurement::new();
            let mut file_remarks_to_add = Vec::new();
            let mut instr_id = String::new();
            let mut instr_model = String::new();
            apply_parsed_to_measurement(
                &mut meas,
                &pb,
                &mut file_remarks_to_add,
                &mut instr_id,
                &mut instr_model,
            );

            if !instr_id.is_empty() && self.instrument_id.is_empty() {
                self.set_instrument_id(instr_id);
            }
            if !instr_model.is_empty() && self.instrument_model.is_empty() {
                self.set_instrument_model(instr_model);
            }
            for r in file_remarks_to_add {
                self.add_remark(r);
            }

            if self.manufacturer.is_empty() {
                self.set_manufacturer("LSRM");
            }
            if self.instrument_model.is_empty() {
                self.set_instrument_model("SpectraLine");
            }

            self.measurements.push(Arc::new(meas));
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .map_err(|_| ())?;
            Ok(())
        })();

        if result.is_err() {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            return false;
        }

        true
    }

    /// Loads a SpectraLine UTF-16LE `.spex` spectrum from a seekable stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_lsrm.cpp:SpecFile::load_from_spectraline_spex
    pub fn load_from_spectraline_spex<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: std::result::Result<(), ()> = (|| {
            let raw = read_remaining_bounded(input, orig_pos, 64, MAX_SPEX_FILE_SIZE)?;

            // UTF-16LE BOM check.
            if raw.len() < 2 || raw[0] != 0xFF || raw[1] != 0xFE {
                return Err(());
            }

            let tag_pos = find_spectr_marker_utf16le(&raw, 2).ok_or(())?;
            let mut spec_start = tag_pos + SPECTR_UTF16LE.len();

            // Skip optional UTF-16LE CR/LF following the tag. A lone CR or LF is not skipped if
            // the remaining byte count is already a multiple of 4 (which could be channel 0 = 13 or 10).
            if spec_start + 4 <= raw.len() && &raw[spec_start..spec_start + 4] == b"\r\0\n\0" {
                spec_start += 4;
            } else if spec_start + 2 <= raw.len()
                && !(raw.len() - spec_start).is_multiple_of(4)
                && (raw[spec_start] == b'\r' || raw[spec_start] == b'\n')
                && raw[spec_start + 1] == 0
            {
                spec_start += 2;
            }

            if spec_start >= raw.len() {
                return Err(());
            }

            let spec_bytes = raw.len() - spec_start;
            let nchannels = spec_bytes / 4;
            if !(64..=SM_MAX_CHANNELS).contains(&nchannels) {
                return Err(());
            }

            let header_utf8 = utf16le_bytes_to_utf8(&raw[2..tag_pos]);
            let mut kv = BTreeMap::new();
            parse_kv_block(&header_utf8, &mut kv);

            let mut pb = ParsedSpeBlock::new();
            parse_spectraline_header_kv(&kv, &mut pb.header);
            pb.channel_counts = Some(Arc::new(read_int32le_spectrum(
                &raw[spec_start..],
                nchannels,
            )));

            let mut meas = Measurement::new();
            let mut file_remarks_to_add = Vec::new();
            let mut instr_id = String::new();
            let mut instr_model = String::new();
            apply_parsed_to_measurement(
                &mut meas,
                &pb,
                &mut file_remarks_to_add,
                &mut instr_id,
                &mut instr_model,
            );

            if !instr_id.is_empty() && self.instrument_id.is_empty() {
                self.set_instrument_id(instr_id);
            }
            if !instr_model.is_empty() && self.instrument_model.is_empty() {
                self.set_instrument_model(instr_model);
            }
            for r in file_remarks_to_add {
                self.add_remark(r);
            }

            if self.manufacturer.is_empty() {
                self.set_manufacturer("LSRM");
            }
            if self.instrument_model.is_empty() {
                self.set_instrument_model("SpectraLine");
            }

            self.measurements.push(Arc::new(meas));
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .map_err(|_| ())?;
            Ok(())
        })();

        if result.is_err() {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            return false;
        }

        true
    }

    /// Loads a SpectraLine multi-section `.spef` file from a seekable stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_lsrm.cpp:SpecFile::load_from_spectraline_spef
    pub fn load_from_spectraline_spef<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: std::result::Result<(), ()> = (|| {
            let raw = read_remaining_bounded(input, orig_pos, 64, MAX_SPEF_FILE_SIZE)?;

            if !raw.starts_with(b"<START ") {
                return Err(());
            }

            let sections = scan_spef_sections(&raw);
            if sections.is_empty() {
                return Err(());
            }

            let mut header_sec: Option<&SpefSection> = None;
            let mut data_sec: Option<&SpefSection> = None;
            let mut bg_sec: Option<&SpefSection> = None;
            let mut aux_present = false;
            for s in &sections {
                if s.name == b"SPECTRUM HEADER" {
                    header_sec = Some(s);
                } else if s.name == b"SPECTRUM DATA" {
                    data_sec = Some(s);
                } else if s.name == b"BACKGROUND" {
                    bg_sec = Some(s);
                } else {
                    aux_present = true;
                }
            }

            let mut fg_pb: Option<ParsedSpeBlock> = None;
            if let Some(ds) = data_sec
                && let Some(mut pb) = parse_spectraline_spe_block(&raw, ds.body_start, ds.body_end)
            {
                if let Some(hs) = header_sec {
                    let hdr_utf8 = cp1251_to_utf8(&raw[hs.body_start..hs.body_end]);
                    let mut kv = BTreeMap::new();
                    parse_kv_block(&hdr_utf8, &mut kv);
                    let mut meta = ParsedSpectraLineHeader::new();
                    parse_spectraline_header_kv(&kv, &mut meta);

                    if !pb.header.has_start_time && meta.has_start_time {
                        pb.header.start_time = meta.start_time;
                        pb.header.has_start_time = true;
                    }
                    if !pb.header.has_live_time && meta.has_live_time {
                        pb.header.live_time = meta.live_time;
                        pb.header.has_live_time = true;
                    }
                    if !pb.header.has_real_time && meta.has_real_time {
                        pb.header.real_time = meta.real_time;
                        pb.header.has_real_time = true;
                    }
                    if pb.header.title.is_empty() {
                        pb.header.title = meta.title;
                    }
                    if pb.header.detector_id.is_empty() {
                        pb.header.detector_id = meta.detector_id;
                    }
                    if pb.header.instrument_model.is_empty() {
                        pb.header.instrument_model = meta.instrument_model;
                    }
                    if pb.header.energy_poly_coeffs.is_empty() {
                        pb.header.energy_poly_coeffs = meta.energy_poly_coeffs;
                    }
                    if pb.header.spectrsize <= 0 {
                        pb.header.spectrsize = meta.spectrsize;
                    }
                    if !pb.header.has_dose_rate && meta.has_dose_rate {
                        pb.header.dose_rate = meta.dose_rate;
                        pb.header.has_dose_rate = true;
                    }
                    pb.header.meas_remarks.extend(meta.meas_remarks);
                    pb.header
                        .meas_parse_warnings
                        .extend(meta.meas_parse_warnings);
                    pb.header.file_remarks.extend(meta.file_remarks);
                }
                fg_pb = Some(pb);
            }

            if fg_pb.is_none()
                && let Some(hs) = header_sec
            {
                fg_pb = parse_spectraline_spe_block(&raw, hs.body_start, hs.body_end);
            }

            let fg_pb = fg_pb.ok_or(())?;

            let mut fg_meas = Measurement::new();
            {
                let mut file_remarks_to_add = Vec::new();
                let mut instr_id = String::new();
                let mut instr_model = String::new();
                apply_parsed_to_measurement(
                    &mut fg_meas,
                    &fg_pb,
                    &mut file_remarks_to_add,
                    &mut instr_id,
                    &mut instr_model,
                );
                if !instr_id.is_empty() && self.instrument_id.is_empty() {
                    self.set_instrument_id(instr_id);
                }
                if !instr_model.is_empty() && self.instrument_model.is_empty() {
                    self.set_instrument_model(instr_model);
                }
                for r in file_remarks_to_add {
                    self.add_remark(r);
                }
            }

            fg_meas.set_source_type(SourceType::Foreground);

            if self.manufacturer.is_empty() {
                self.set_manufacturer("LSRM");
            }
            if self.instrument_model.is_empty() {
                self.set_instrument_model("SpectraLine");
            }

            let fg_meas = Arc::new(fg_meas);
            self.measurements.push(Arc::clone(&fg_meas));

            // Optional background; failure here is non-fatal.
            if let Some(bs) = bg_sec
                && let Some(bg_pb) = parse_spectraline_spe_block(&raw, bs.body_start, bs.body_end)
            {
                let mut bg_meas = Measurement::new();
                let mut file_rems_unused = Vec::new();
                let mut id_unused = String::new();
                let mut model_unused = String::new();
                apply_parsed_to_measurement(
                    &mut bg_meas,
                    &bg_pb,
                    &mut file_rems_unused,
                    &mut id_unused,
                    &mut model_unused,
                );

                let mut bg_ok = true;
                if !bg_meas.energy_calibration().valid()
                    && fg_meas.energy_calibration().valid()
                    && bg_meas.num_gamma_channels() == fg_meas.num_gamma_channels()
                    && bg_meas
                        .set_energy_calibration(Arc::clone(fg_meas.energy_calibration()))
                        .is_err()
                {
                    bg_ok = false;
                }
                if bg_ok {
                    bg_meas.set_source_type(SourceType::Background);
                    self.measurements.push(Arc::new(bg_meas));
                }
            }

            if aux_present {
                let bg_note = if bg_sec.is_some() {
                    " and background"
                } else {
                    ""
                };
                self.add_remark(format!(
                    "SpectraLine .spef: auxiliary sections (CNF / CPT / ZONES / LIBRARY / SRC / EFA) were present but are not parsed; only the foreground{bg_note} spectra were extracted."
                ));
            }

            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .map_err(|_| ())?;
            Ok(())
        })();

        if result.is_err() {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            return false;
        }

        true
    }

    /// Loads a SpectraLine GreenStar binary `.sps` spectrum from a seekable stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_lsrm.cpp:SpecFile::load_from_spectraline_sps
    pub fn load_from_spectraline_sps<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: std::result::Result<(), ()> = (|| {
            let eof_pos = input.seek(SeekFrom::End(0)).map_err(|_| ())?;
            input.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;
            if eof_pos < orig_pos {
                return Err(());
            }
            let filesize = usize::try_from(eof_pos - orig_pos).map_err(|_| ())?;

            if filesize <= SPS_HEADER_BYTES {
                return Err(());
            }
            if !(filesize - SPS_HEADER_BYTES).is_multiple_of(4) {
                return Err(());
            }

            let nchannels = (filesize - SPS_HEADER_BYTES) / 4;
            if !(64..=SM_MAX_CHANNELS).contains(&nchannels) {
                return Err(());
            }

            let mut raw = vec![0u8; filesize];
            input.read_exact(&mut raw).map_err(|_| ())?;

            let magic = read_i32le(&raw, 0).ok_or(())? as u32;
            if magic != 0x400 {
                return Err(());
            }

            let mut meas = Measurement::new();

            // Dates at offsets 0x100 and 0x10C (6 x u16 LE: Y/M/D/h/m/s).
            let t_prep = raw.get(0x100..0x100 + 12).and_then(parse_sps_dt6);
            let t_meas = raw.get(0x10C..0x10C + 12).and_then(parse_sps_dt6);
            if let Some(tm) = t_meas {
                meas.set_start_time(tm);
            }

            if let Some(tp) = t_prep
                && !is_special(tp)
            {
                meas.set_remarks(vec![format!(
                    "Sample preparation end: {}",
                    to_extended_iso_string(tp)
                )]);
            }

            // Detector model: longest ASCII run in [0x180, 0x200).
            if let Some(det_slice) = raw.get(0x180..0x200) {
                let det = extract_longest_ascii(det_slice, 8);
                if !det.is_empty() && self.instrument_id.is_empty() {
                    self.set_instrument_id(det);
                }
            }

            let channel_counts =
                Arc::new(read_int32le_spectrum(&raw[SPS_HEADER_BYTES..], nchannels));
            let _ = meas.set_energy_calibration(Arc::new(EnergyCalibration::new()));
            meas.set_gamma_counts(Some(channel_counts), 0.0, 0.0);

            if self.manufacturer.is_empty() {
                self.set_manufacturer("LSRM");
            }
            if self.instrument_model.is_empty() {
                self.set_instrument_model("SpectraLine GreenStar");
            }

            meas.set_parse_warnings(vec![
                "SpectraLine GreenStar .sps: only the spectrum, two date fields, and the detector model string are decoded.  Header bytes 0x004-0x0FF, 0x118-0x17F, and 0x1A0-0x3FF are not yet documented."
                    .to_owned(),
            ]);

            self.measurements.push(Arc::new(meas));
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .map_err(|_| ())?;
            Ok(())
        })();

        if result.is_err() {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            return false;
        }

        true
    }

    /// Loads a SpectraLine / IEC 61455 (`A004`) ASCII spectrum from a seekable stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_lsrm.cpp:SpecFile::load_from_spectraline_iec
    pub fn load_from_spectraline_iec<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: std::result::Result<(), ()> = (|| {
            let eof_pos = input.seek(SeekFrom::End(0)).map_err(|_| ())?;
            input.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;
            if eof_pos < orig_pos {
                return Err(());
            }
            let filesize = usize::try_from(eof_pos - orig_pos).map_err(|_| ())?;
            if !(16..=MAX_IEC_FILE_SIZE).contains(&filesize) {
                return Err(());
            }

            // Read first line to verify the A004 prefix before reading the whole file.
            let mut first = Vec::new();
            {
                let mut first_reader = SafeLineReader::new(BufReader::new(&mut *input));
                if !first_reader.next_line(&mut first, 256).map_err(|_| ())? {
                    return Err(());
                }
            }
            if first.len() < 4 || &first[..4] != b"A004" {
                return Err(());
            }

            input.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;

            let max_lines = 5 * SM_MAX_CHANNELS + 1024;
            let mut lines: Vec<Vec<u8>> = Vec::new();
            {
                let mut line_reader = SafeLineReader::new(BufReader::new(&mut *input));
                let mut line = Vec::new();
                while line_reader.next_line(&mut line, 256).map_err(|_| ())? {
                    if line.is_empty() {
                        continue;
                    }
                    if lines.len() >= max_lines {
                        return Err(());
                    }
                    if line.len() < 4 || &line[..4] != b"A004" {
                        return Err(());
                    }
                    let mut payload = line[4..].to_vec();
                    if payload.first() == Some(&b' ') {
                        payload.remove(0);
                    }
                    while matches!(payload.last(), Some(b'\r' | b'\n')) {
                        payload.pop();
                    }
                    while payload.last() == Some(&b' ') {
                        payload.pop();
                    }
                    lines.push(payload);
                }
            }

            if lines.len() < 6 {
                return Err(());
            }

            let mut meas = Measurement::new();
            let mut meas_remarks: Vec<String> = Vec::new();
            let mut meas_parse_warnings: Vec<String> = Vec::new();
            let mut instrument_id_local = String::new();
            let mut instrument_model_local = String::new();
            let mut digital_offset: i32 = 0;

            // Record 1 (IEC 1455 §4.1-4.5): fixed-width fields on raw `first` (keeping leading spaces).
            {
                let mut r1 = first[4..].to_vec();
                while matches!(r1.last(), Some(b'\r' | b'\n' | b' ')) {
                    r1.pop();
                }

                let field = |off: usize, len: usize| -> &[u8] {
                    if off >= r1.len() {
                        return &[];
                    }
                    let end = (off + len).min(r1.len());
                    &r1[off..end]
                };

                let sys_id = rstrip_spaces(&cp1251_to_utf8(field(0, 8)));
                let mut subsys_id = rstrip_spaces(&cp1251_to_utf8(field(8, 8)));
                let mut adc_bytes = trim_bytes(field(16, 4)).to_vec();
                let mut seg_bytes = trim_bytes(field(20, 4)).to_vec();
                let mut off_bytes = trim_bytes(field(24, 6)).to_vec();

                // Over-long identifications (>8 chars) can push ADC/segment/offset past col 30.
                if r1.len() > 30 {
                    let mut pos = r1.len();
                    let mut nums: [&[u8]; 3] = [&[], &[], &[]];
                    let mut all_ints = true;
                    for k in (0..3).rev() {
                        if !all_ints {
                            break;
                        }
                        while pos > 0 && r1[pos - 1] == b' ' {
                            pos -= 1;
                        }
                        let token_end = pos;
                        while pos > 0 && r1[pos - 1] != b' ' {
                            pos -= 1;
                        }
                        let tok = &r1[pos..token_end];
                        nums[k] = tok;
                        all_ints = !tok.is_empty() && tok.iter().all(u8::is_ascii_digit);
                    }

                    if all_ints && pos >= 16 {
                        subsys_id = cp1251_to_utf8(&r1[8..pos]);
                        trim(&mut subsys_id);
                        adc_bytes = nums[0].to_vec();
                        seg_bytes = nums[1].to_vec();
                        off_bytes = nums[2].to_vec();
                    }
                }

                if !sys_id.is_empty() {
                    instrument_model_local.clone_from(&sys_id);
                }
                if !subsys_id.is_empty() {
                    instrument_id_local.clone_from(&subsys_id);
                }
                if !sys_id.is_empty() || !subsys_id.is_empty() {
                    let title = if sys_id.is_empty() {
                        subsys_id
                    } else if subsys_id.is_empty() {
                        sys_id
                    } else {
                        format!("{sys_id} {subsys_id}")
                    };
                    meas.set_title(title);
                }

                if !adc_bytes.is_empty()
                    && let Some(adc) = parse_int_bytes(&adc_bytes)
                    && adc != 0
                {
                    meas_remarks.push(format!("ADC number: {adc}"));
                }
                if !seg_bytes.is_empty()
                    && let Some(seg) = parse_int_bytes(&seg_bytes)
                    && seg != 0
                {
                    meas_remarks.push(format!("Segment number: {seg}"));
                }
                if !off_bytes.is_empty()
                    && let Some(off_val) = parse_int_bytes(&off_bytes)
                {
                    digital_offset = off_val;
                }
            }

            // Record 2 (IEC 1455 §4.6-4.8): live time, real time, declared number of channels.
            let (live_time_val, real_time_val, declared_nchannels) = {
                let mut nums = Vec::new();
                if !split_to_floats_bytes(&lines[1], &mut nums, 0) || nums.len() < 3 {
                    return Err(());
                }
                let declared = nums[2];
                if !declared.is_finite()
                    || declared < (SM_MIN_CHANNELS as f32)
                    || declared > (SM_MAX_CHANNELS as f32)
                    || declared.floor() != declared
                {
                    return Err(());
                }
                (nums[0], nums[1], declared as usize)
            };

            // Record 3: up to two datetimes "DD/MM/YY HH:MM:SS".
            {
                let mut tok: Vec<String> = Vec::new();
                let mut i = 0usize;
                let line3 = &lines[2];
                while i < line3.len() {
                    while i < line3.len() && is_c_space(line3[i]) {
                        i += 1;
                    }
                    let start = i;
                    while i < line3.len() && !is_c_space(line3[i]) {
                        i += 1;
                    }
                    if i > start {
                        tok.push(String::from_utf8_lossy(&line3[start..i]).into_owned());
                    }
                }
                if tok.len() >= 2 {
                    let s = format!("{} {}", tok[0], tok[1]);
                    let start = time_from_string(s, DateParseEndianType::LittleEndianFirst);
                    if !is_special(start) {
                        meas.set_start_time(start);
                    }
                }
                if tok.len() >= 4 {
                    let s2 = format!("{} {}", tok[2], tok[3]);
                    let t2 = time_from_string(s2, DateParseEndianType::LittleEndianFirst);
                    if !is_special(t2) {
                        meas_remarks.push(format!(
                            "Sample preparation end: {}",
                            to_extended_iso_string(t2)
                        ));
                    }
                }
            }

            // Record 4: energy polynomial coefficients (c0, c1, c2, c3).
            let mut energy_coeffs = Vec::new();
            let _ = split_to_floats_bytes(&lines[3], &mut energy_coeffs, 0);

            // Record 5 (IEC 1455 §4.12): FWHM polynomial coefficients.
            if !lines[4].is_empty() {
                meas_remarks.push(format!(
                    "FWHM polynomial coefficients: {}",
                    String::from_utf8_lossy(&lines[4])
                ));
            }

            // Records 6-9 (IEC 1455 §4.13): four 64-char sample description lines.
            for rec in 6..=9 {
                let Some(line) = lines.get(rec - 1) else {
                    break;
                };
                let desc = rstrip_spaces(&cp1251_to_utf8(line));
                if !desc.is_empty() {
                    meas_remarks.push(format!("Sample description {}: {desc}", rec - 5));
                }
            }

            // Records 47-58 (IEC 1455 §4.18): twelve 64-char user-defined text lines.
            for rec in 47..=58 {
                let Some(line) = lines.get(rec - 1) else {
                    break;
                };
                let ud = rstrip_spaces(&cp1251_to_utf8(line));
                if ud.is_empty()
                    || ud == "USER RECORDS"
                    || ud == "ENREGISTREMENTS POUR UTILISATEURS"
                {
                    continue;
                }
                meas_remarks.push(format!("User record {}: {ud}", rec - 46));
            }

            if digital_offset != 0 {
                meas_parse_warnings.push(format!(
                    "IEC 1455 digital_offset={digital_offset} is non-zero; energy calibration polynomial coefficients are in the ADC channel frame and may not match stored channel indices."
                ));
            }

            // Spectrum data rows: starting channel followed by up to 5 counts.
            let mut channel_counts = Vec::with_capacity(declared_nchannels);
            let mut last_seen_channel: i32 = -1;
            let mut vals = Vec::new();
            for ln in &lines[5..] {
                if ln.is_empty() {
                    continue;
                }
                if !split_to_floats_bytes(ln, &mut vals, 0) {
                    continue;
                }
                if !(2..=6).contains(&vals.len()) {
                    continue;
                }
                if !vals[0].is_finite() || vals[0] < 0.0 || vals[0] >= (SM_MAX_CHANNELS as f32) {
                    continue;
                }
                let ch = vals[0] as i32;
                let ncounts = vals.len() - 1;
                let full_row = vals.len() == 6;
                let reaches_end = (ch as usize) + ncounts >= declared_nchannels;
                if !full_row && !reaches_end {
                    continue;
                }
                if last_seen_channel < 0 && ch != 0 {
                    continue;
                }
                if last_seen_channel >= 0 && ch != last_seen_channel + 5 {
                    continue;
                }
                last_seen_channel = ch;
                channel_counts.extend_from_slice(&vals[1..]);
                if reaches_end {
                    break;
                }
            }

            if channel_counts.len() < 64 {
                return Err(());
            }

            if channel_counts.len() > declared_nchannels {
                channel_counts.truncate(declared_nchannels);
            }

            if channel_counts.len() < declared_nchannels {
                meas_parse_warnings.push(format!(
                    "Spectrum declares {declared_nchannels} channels, but only {} were found; the file appears truncated.",
                    channel_counts.len()
                ));
            }

            let nchan = channel_counts.len();
            let _ = meas.set_energy_calibration(Arc::new(EnergyCalibration::new()));
            meas.set_gamma_counts(Some(Arc::new(channel_counts)), live_time_val, real_time_val);

            if !energy_coeffs.is_empty() {
                let mut newcal = EnergyCalibration::new();
                match newcal.set_polynomial(nchan, &energy_coeffs, &[]) {
                    Ok(()) => {
                        if let Err(e) = meas.set_energy_calibration(Arc::new(newcal)) {
                            meas_parse_warnings.push(format!("Energy calibration invalid: {e}"));
                        }
                    }
                    Err(e) => {
                        meas_parse_warnings.push(format!("Energy calibration invalid: {e}"));
                    }
                }
            }

            if !meas_remarks.is_empty() {
                meas.set_remarks(meas_remarks);
            }
            if !meas_parse_warnings.is_empty() {
                meas.set_parse_warnings(meas_parse_warnings);
            }

            if self.instrument_id.is_empty() && !instrument_id_local.is_empty() {
                self.set_instrument_id(instrument_id_local);
            }
            if self.instrument_model.is_empty() && !instrument_model_local.is_empty() {
                self.set_instrument_model(instrument_model_local);
            }

            self.measurements.push(Arc::new(meas));
            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .map_err(|_| ())?;
            Ok(())
        })();

        if result.is_err() {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            return false;
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::io::{Cursor, Seek, SeekFrom};

    use super::{extract_longest_ascii, utf16le_bytes_to_utf8};
    use crate::date_time::to_extended_iso_string;
    use crate::energy_calibration::{EnergyCalType, SM_MAX_CHANNELS};
    use crate::spec_file::SpecFile;
    use crate::spec_file::enums::SourceType;

    fn append_i32le_channels(buf: &mut Vec<u8>, n: usize, scale: i32) {
        for i in 0..n {
            let v = ((i as i32) + 1) * scale;
            buf.extend_from_slice(&v.to_le_bytes());
        }
    }

    fn make_spe_bytes(nchan: usize) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"PROGVERSION=SpectraLineGP 1.6\r\n");
        // CP-1251 "Тест" = 0xD2, 0xE5, 0xF1, 0xF2
        buf.extend_from_slice(b"SHIFR=");
        buf.extend_from_slice(&[0xD2, 0xE5, 0xF1, 0xF2]);
        buf.extend_from_slice(b"\r\n");
        buf.extend_from_slice(b"MEASBEGIN=15-03-23 14:25:36\r\n");
        buf.extend_from_slice(b"TLIVE=120.5\r\n");
        buf.extend_from_slice(b"TREAL=125.0\r\n");
        buf.extend_from_slice(b"DETECTOR=HPGe-01\r\n");
        buf.extend_from_slice(b"CONFIGNAME=CFG-A\r\n");
        buf.extend_from_slice(b"ENERGY=2 -1.0 0.5 0.0001\r\n");
        buf.extend_from_slice(format!("SPECTRSIZE={nchan}\r\n").as_bytes());
        buf.extend_from_slice(b"DOSERATE=1.25\r\n");
        buf.extend_from_slice(b"PEAKS=2\r\n");
        buf.extend_from_slice(b"DETECTOR=SHOULD_BE_SKIPPED\r\n");
        buf.extend_from_slice(b"TLIVE=9999\r\n");
        buf.extend_from_slice(b"OPERATOR=Ivan\r\n");
        buf.extend_from_slice(b"SPECTR=");
        append_i32le_channels(&mut buf, nchan, 2);
        buf
    }

    fn make_spex_bytes(nchan: usize, trailing_crlf: &[u8]) -> Vec<u8> {
        let header = format!(
            "PROGVERSION=SpectraLine 2.0\r\nSHIFR=Проба-1\r\nDATE=02-11-24\r\nTIME=09:10:11\r\nTLIVE=60\r\nTREAL=62\r\nENERGY=0.0 2.5\r\nSPECTRSIZE={nchan}\r\nSPECTR="
        );
        let mut buf = vec![0xFFu8, 0xFE];
        for u in header.encode_utf16() {
            buf.extend_from_slice(&u.to_le_bytes());
        }
        buf.extend_from_slice(trailing_crlf);
        append_i32le_channels(&mut buf, nchan, 3);
        buf
    }

    fn make_spef_bytes(nchan: usize, with_bg: bool, with_aux: bool) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"<START SPECTRUM HEADER>\r\n");
        buf.extend_from_slice(b"PROGVERSION=SL 2.0\r\n");
        buf.extend_from_slice(b"SHIFR=SampleF\r\n");
        buf.extend_from_slice(b"MEASBEGIN=20-05-22 08:00:00\r\n");
        buf.extend_from_slice(b"TLIVE=300\r\n");
        buf.extend_from_slice(b"TREAL=310\r\n");
        buf.extend_from_slice(b"ENERGY=1 0.5 1.25\r\n");
        buf.extend_from_slice(b"OPERATOR=Alice\r\n");
        buf.extend_from_slice(b"<END SPECTRUM HEADER>\r\n");

        if with_aux {
            buf.extend_from_slice(b"<START ZONES>\r\n1 10 20\r\n<END ZONES>\r\n");
        }

        if with_bg {
            buf.extend_from_slice(b"<START BACKGROUND>\r\n");
            buf.extend_from_slice(b"TLIVE=600\r\nTREAL=605\r\nSPECTR=");
            append_i32le_channels(&mut buf, nchan, 1);
            buf.extend_from_slice(b"<END BACKGROUND>\r\n");
        }

        buf.extend_from_slice(b"<START SPECTRUM DATA>\r\n");
        buf.extend_from_slice(b"SPECTR=");
        append_i32le_channels(&mut buf, nchan, 5);
        // Intentionally omit closing tag on final section to test EOF tolerance.
        buf
    }

    fn make_sps_bytes(nchan: usize) -> Vec<u8> {
        let mut buf = vec![0u8; 1024 + nchan * 4];
        buf[0..4].copy_from_slice(&0x0000_0400_u32.to_le_bytes());

        let write_dt = |b: &mut [u8], off: usize, vals: [u16; 6]| {
            for (i, v) in vals.into_iter().enumerate() {
                b[off + 2 * i..off + 2 * i + 2].copy_from_slice(&v.to_le_bytes());
            }
        };
        write_dt(&mut buf, 0x100, [2023, 4, 10, 9, 15, 0]);
        write_dt(&mut buf, 0x10C, [2023, 4, 11, 12, 30, 45]);

        let det = b"GreenStar-NaI";
        buf[0x190..0x190 + det.len()].copy_from_slice(det);

        for i in 0..nchan {
            let v = ((i as i32) + 1) * 4;
            buf[1024 + 4 * i..1024 + 4 * i + 4].copy_from_slice(&v.to_le_bytes());
        }
        buf
    }

    fn make_iec_test_input(declaration: &str, count: usize, first_channel: usize) -> String {
        let mut out = String::new();
        out.push_str("A004 SYSTEM  SUBSYS  00000000000000\n");
        let _ = writeln!(out, "A004 1 1 {declaration}");
        out.push_str("A004 01/01/24 00:00:00 01/01/24 00:00:01\n");
        out.push_str("A004 0 1 0 0\n");
        out.push_str("A004 1 0 0 0 0.5\n");

        let mut offset = 0usize;
        while offset < count {
            let _ = write!(out, "A004 {}", first_channel + offset);
            let row_count = 5.min(count - offset);
            for _ in 0..row_count {
                out.push_str(" 1");
            }
            out.push('\n');
            offset += 5;
        }
        out
    }

    #[test]
    fn utf16le_surrogates_and_odd_length() {
        // 'A', valid surrogate pair U+1F600 (D83D DE00), lone high surrogate D800,
        // lone low surrogate DC00, trailing odd byte 0x42 (ignored).
        let units: [u16; 5] = [0x0041, 0xD83D, 0xDE00, 0xD800, 0xDC00];
        let mut bytes = Vec::new();
        for u in units {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        // Make high surrogate followed by high surrogate then low surrogate, plus trailing byte.
        let mut bytes2 = Vec::new();
        for u in [0x0041u16, 0xD83D, 0xDE00, 0xD800, 0xD800, 0xDC00, 0xDC01] {
            bytes2.extend_from_slice(&u.to_le_bytes());
        }
        bytes2.push(0x42);
        assert_eq!(utf16le_bytes_to_utf8(&bytes), "A\u{1F600}\u{10000}");
        assert_eq!(
            utf16le_bytes_to_utf8(&bytes2),
            "A\u{1F600}\u{FFFD}\u{10000}\u{FFFD}"
        );
    }

    #[test]
    fn longest_ascii_helper() {
        assert_eq!(
            extract_longest_ascii(b"\0\x01abc\0HelloWorld!\x7fxy", 8),
            "HelloWorld!"
        );
        assert_eq!(extract_longest_ascii(b"\0short\0", 8), "");
    }

    #[test]
    fn load_valid_spe_and_metadata() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let bytes = make_spe_bytes(128);
        let mut cur = Cursor::new(bytes.as_slice());
        let mut sf = SpecFile::new();
        assert!(sf.load_from_spectraline_spe(&mut cur));
        assert_eq!(sf.manufacturer(), "LSRM");
        assert_eq!(sf.instrument_model(), "CFG-A");
        assert_eq!(sf.instrument_id(), "HPGe-01");
        assert_eq!(sf.remarks(), &["SpectraLine version: SpectraLineGP 1.6"]);

        let m = sf.measurement_at_index(0)?;
        assert_eq!(m.title(), "Тест");
        assert_eq!(m.num_gamma_channels(), 128);
        assert_eq!(m.live_time(), 120.5);
        assert_eq!(m.real_time(), 125.0);
        assert_eq!(
            to_extended_iso_string(m.start_time()),
            "2023-03-15T14:25:36"
        );
        assert_eq!(m.energy_calibration_model(), EnergyCalType::Polynomial);
        assert_eq!(m.calibration_coeffs(), &[-1.0_f32, 0.5, 0.0001]);
        assert!(m.remarks().contains(&"Operator: Ivan".to_owned()));
        assert!(m.remarks().contains(&"DOSERATE: 1.250000".to_owned()));
        assert!(m.parse_warnings().is_empty());
        Ok(())
    }

    #[test]
    fn load_valid_spex_with_and_without_crlf() -> std::result::Result<(), Box<dyn std::error::Error>>
    {
        for sep in [b"".as_slice(), b"\r\0\n\0".as_slice(), b"\n\0".as_slice()] {
            let bytes = make_spex_bytes(64, sep);
            let mut cur = Cursor::new(bytes.as_slice());
            let mut sf = SpecFile::new();
            assert!(sf.load_from_spectraline_spex(&mut cur));
            assert_eq!(sf.manufacturer(), "LSRM");
            assert_eq!(sf.instrument_model(), "SpectraLine");
            let m = sf.measurement_at_index(0)?;
            assert_eq!(m.title(), "Проба-1");
            assert_eq!(m.num_gamma_channels(), 64);
            assert_eq!(m.gamma_channel_content(0), 3.0);
            assert_eq!(m.gamma_channel_content(63), 192.0);
            assert_eq!(
                to_extended_iso_string(m.start_time()),
                "2024-11-02T09:10:11"
            );
            assert_eq!(m.calibration_coeffs(), &[0.0_f32, 2.5]);
        }
        Ok(())
    }

    #[test]
    fn load_valid_spef_foreground_background_and_aux()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let bytes = make_spef_bytes(64, true, true);
        let mut cur = Cursor::new(bytes.as_slice());
        let mut sf = SpecFile::new();
        assert!(sf.load_from_spectraline_spef(&mut cur));
        assert_eq!(sf.num_measurements(), 2);

        let fg = sf.measurement_at_index(0)?;
        let bg = sf.measurement_at_index(1)?;
        assert_eq!(fg.source_type(), SourceType::Foreground);
        assert_eq!(bg.source_type(), SourceType::Background);
        assert_eq!(fg.title(), "SampleF");
        assert_eq!(fg.live_time(), 300.0);
        assert_eq!(fg.real_time(), 310.0);
        assert_eq!(fg.calibration_coeffs(), &[0.5_f32, 1.25]);
        // Background inherited foreground's calibration because channel counts match.
        assert_eq!(bg.calibration_coeffs(), &[0.5_f32, 1.25]);
        assert!(
            sf.remarks()
                .iter()
                .any(|r| r.contains("auxiliary sections") && r.contains("and background"))
        );
        Ok(())
    }

    #[test]
    fn load_valid_sps() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let bytes = make_sps_bytes(64);
        let mut cur = Cursor::new(bytes.as_slice());
        let mut sf = SpecFile::new();
        assert!(sf.load_from_spectraline_sps(&mut cur));
        assert_eq!(sf.manufacturer(), "LSRM");
        assert_eq!(sf.instrument_model(), "SpectraLine GreenStar");
        assert_eq!(sf.instrument_id(), "GreenStar-NaI");
        let m = sf.measurement_at_index(0)?;
        assert_eq!(m.num_gamma_channels(), 64);
        assert_eq!(m.gamma_channel_content(0), 4.0);
        assert_eq!(
            to_extended_iso_string(m.start_time()),
            "2023-04-11T12:30:45"
        );
        assert_eq!(
            m.remarks(),
            &["Sample preparation end: 2023-04-10T09:15:00"]
        );
        assert_eq!(m.parse_warnings().len(), 1);
        Ok(())
    }

    #[test]
    fn iec_declarations_bounded_and_match_retained_data()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        for decl in ["9999999", "131073", "64.5", "nan"] {
            let mut sf = SpecFile::new();
            let text = make_iec_test_input(decl, 64, 0);
            let mut cur = Cursor::new(text.as_bytes());
            assert!(!sf.load_from_spectraline_iec(&mut cur));
        }

        // Truncated spectrum accepted with warning.
        {
            let mut sf = SpecFile::new();
            let text = make_iec_test_input("128", 65, 0);
            let mut cur = Cursor::new(text.as_bytes());
            assert!(sf.load_from_spectraline_iec(&mut cur));
            assert_eq!(sf.num_measurements(), 1);
            let m = sf.measurement_at_index(0)?;
            assert_eq!(m.num_gamma_channels(), 65);
            assert!(m.parse_warnings().iter().any(|w| w.contains("truncated")));
        }

        // Non-zero first channel rejected.
        {
            let mut sf = SpecFile::new();
            let text = make_iec_test_input("128", 125, 5);
            let mut cur = Cursor::new(text.as_bytes());
            assert!(!sf.load_from_spectraline_iec(&mut cur));
        }

        // Exact 64 channels accepted.
        {
            let mut sf = SpecFile::new();
            let text = make_iec_test_input("64", 64, 0);
            let mut cur = Cursor::new(text.as_bytes());
            assert!(sf.load_from_spectraline_iec(&mut cur));
            assert_eq!(sf.measurement_at_index(0)?.num_gamma_channels(), 64);
        }

        // Maximum channel count accepted.
        {
            let mut sf = SpecFile::new();
            let text = make_iec_test_input(&SM_MAX_CHANNELS.to_string(), SM_MAX_CHANNELS, 0);
            let mut cur = Cursor::new(text.as_bytes());
            assert!(sf.load_from_spectraline_iec(&mut cur));
            assert_eq!(
                sf.measurement_at_index(0)?.num_gamma_channels(),
                SM_MAX_CHANNELS
            );
        }
        Ok(())
    }

    #[test]
    fn iec_record1_overlong_identification() -> std::result::Result<(), Box<dyn std::error::Error>>
    {
        let mut out = String::new();
        out.push_str("A004        Scionix2x2   1   1     0\r\n");
        out.push_str("A004    298.330000    300.000000  1024\r\n");
        out.push_str("A00413/02/15 10:41:39 13/02/15 10:41:39\r\n");
        out.push_str("A004           -10        1.4959      6.4e-005             0\r\n");
        out.push_str("A004\r\n");
        let mut channel = 0usize;
        while channel < 1024 {
            let _ = writeln!(
                out,
                "A004{channel:6}         1         2         3         4         5\r"
            );
            channel += 5;
        }

        let mut sf = SpecFile::new();
        let mut cur = Cursor::new(out.as_bytes());
        assert!(sf.load_from_spectraline_iec(&mut cur));
        assert_eq!(sf.num_measurements(), 1);
        let m = sf.measurement_at_index(0)?;
        assert_eq!(sf.instrument_id(), "Scionix2x2");
        assert!(sf.instrument_model().is_empty());
        assert!(sf.manufacturer().is_empty());
        assert_eq!(m.title(), "Scionix2x2");
        assert!(m.parse_warnings().is_empty());
        assert_eq!(
            m.remarks().iter().filter(|r| *r == "ADC number: 1").count(),
            1
        );
        assert_eq!(m.num_gamma_channels(), 1024);
        assert!((m.live_time() - 298.33).abs() < 1.0e-3);
        Ok(())
    }

    #[test]
    fn failure_resets_and_rewinds_all_loaders()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut payload = vec![0u8; 7];
        payload.extend_from_slice(&[b'X'; 128]);

        let check_loader =
            |loader: fn(&mut SpecFile, &mut Cursor<Vec<u8>>) -> bool| -> std::result::Result<(), Box<dyn std::error::Error>> {
                let mut cur = Cursor::new(payload.clone());
                cur.seek(SeekFrom::Start(7))?;
                let mut sf = SpecFile::new();
                sf.set_manufacturer("Prev");
                assert!(!loader(&mut sf, &mut cur));
                assert_eq!(cur.stream_position()?, 7);
                assert!(sf.manufacturer().is_empty());
                assert_eq!(sf.num_measurements(), 0);
                Ok(())
            };

        check_loader(SpecFile::load_from_spectraline_spe)?;
        check_loader(SpecFile::load_from_spectraline_spex)?;
        check_loader(SpecFile::load_from_spectraline_spef)?;
        check_loader(SpecFile::load_from_spectraline_sps)?;
        check_loader(SpecFile::load_from_spectraline_iec)?;
        Ok(())
    }

    #[test]
    fn spe_edge_cases_spectrsize_doserate_and_zones()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"SHIFR=Edge\r\n");
        buf.extend_from_slice(b"SPECTRSIZE=999\r\n");
        buf.extend_from_slice(b"DOSERATE=bad_float\r\n");
        buf.extend_from_slice(b"ZONES=1\r\n");
        buf.extend_from_slice(b"SHIFR=SKIPPED\r\n");
        buf.extend_from_slice(b"ENERGY=1 0.0 -5.0\r\n");
        buf.extend_from_slice(b"SPECTR=");
        append_i32le_channels(&mut buf, 64, 1);

        let mut cur = Cursor::new(buf.as_slice());
        let mut sf = SpecFile::new();
        assert!(sf.load_from_spectraline_spe(&mut cur));
        let m = sf.measurement_at_index(0)?;
        assert_eq!(m.title(), "Edge");
        assert!(m.remarks().contains(&"DOSERATE=bad_float".to_owned()));
        assert!(
            m.parse_warnings()
                .iter()
                .any(|w| w.contains("SPECTRSIZE=999 disagrees"))
        );
        assert!(
            m.parse_warnings()
                .iter()
                .any(|w| w.contains("Energy calibration invalid"))
        );
        Ok(())
    }

    #[test]
    fn spex_does_not_skip_channel0_val_10_or_13()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let header = "PROGVERSION=SL\r\nTLIVE=10\r\nTREAL=10\r\nSPECTR=";
        let mut buf = vec![0xFFu8, 0xFE];
        for u in header.encode_utf16() {
            buf.extend_from_slice(&u.to_le_bytes());
        }
        // Channel 0 = 10 (0x0A, 0x00, 0x00, 0x00) — total remaining bytes is 64*4 (multiple of 4),
        // so the leading `\n\0` must NOT be skipped as a line ending.
        buf.extend_from_slice(&10_i32.to_le_bytes());
        for i in 1_i32..64 {
            buf.extend_from_slice(&i.to_le_bytes());
        }

        let mut cur = Cursor::new(buf.as_slice());
        let mut sf = SpecFile::new();
        assert!(sf.load_from_spectraline_spex(&mut cur));
        let m = sf.measurement_at_index(0)?;
        assert_eq!(m.num_gamma_channels(), 64);
        assert_eq!(m.gamma_channel_content(0), 10.0);
        assert_eq!(m.gamma_channel_content(1), 1.0);
        Ok(())
    }

    #[test]
    fn iec_cp1251_descriptions_user_records_and_digital_offset()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut raw = Vec::new();
        // Record 1: sys="SYS     ", subsys="DET     ", adc="   2", seg="   3", offset="    16"
        raw.extend_from_slice(b"A004SYS     DET        2   3    16\n");
        raw.extend_from_slice(b"A004 10 12 64\n");
        raw.extend_from_slice(b"A004 15/03/23 10:20:30 14/03/23 09:00:00\n");
        raw.extend_from_slice(b"A004 0 1.5 0 0\n");
        raw.extend_from_slice(b"A004 1.0 0.5 0 0 0.5\n");
        // Record 6: CP-1251 "Проба"
        raw.extend_from_slice(b"A004 ");
        raw.extend_from_slice(&[0xCF, 0xF0, 0xEE, 0xE1, 0xE0]);
        raw.extend_from_slice(b"\n");
        // Records 7..=46 (40 filler lines)
        for _ in 7..=46 {
            raw.extend_from_slice(b"A004 \n");
        }
        // Record 47: filler "USER RECORDS" (skipped)
        raw.extend_from_slice(b"A004 USER RECORDS\n");
        // Record 48: French filler (skipped)
        raw.extend_from_slice(b"A004 ENREGISTREMENTS POUR UTILISATEURS\n");
        // Record 49: real user record
        raw.extend_from_slice(b"A004 Custom Note\n");
        // Records 50..=58
        for _ in 50..=58 {
            raw.extend_from_slice(b"A004 \n");
        }
        // Records 59+: 64 channels
        let mut ch = 0usize;
        while ch < 64 {
            let n = 5.min(64 - ch);
            let mut line = format!("A004 {ch}");
            for _ in 0..n {
                line.push_str(" 7");
            }
            line.push('\n');
            raw.extend_from_slice(line.as_bytes());
            ch += 5;
        }

        let mut cur = Cursor::new(raw.as_slice());
        let mut sf = SpecFile::new();
        assert!(sf.load_from_spectraline_iec(&mut cur));
        assert_eq!(sf.instrument_model(), "SYS");
        assert_eq!(sf.instrument_id(), "DET");
        let m = sf.measurement_at_index(0)?;
        assert_eq!(m.title(), "SYS DET");
        assert_eq!(
            to_extended_iso_string(m.start_time()),
            "2023-03-15T10:20:30"
        );
        assert!(m.remarks().contains(&"ADC number: 2".to_owned()));
        assert!(m.remarks().contains(&"Segment number: 3".to_owned()));
        assert!(
            m.remarks()
                .contains(&"Sample preparation end: 2023-03-14T09:00:00".to_owned())
        );
        assert!(
            m.remarks()
                .contains(&"Sample description 1: Проба".to_owned())
        );
        assert!(
            m.remarks()
                .contains(&"User record 3: Custom Note".to_owned())
        );
        assert!(
            !m.remarks()
                .iter()
                .any(|r| r.contains("USER RECORDS") || r.contains("ENREGISTREMENTS"))
        );
        assert!(
            m.parse_warnings()
                .iter()
                .any(|w| w.contains("digital_offset=16"))
        );
        Ok(())
    }

    #[test]
    fn load_spectraline_file_dispatches_by_ext_and_content()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;

        let cases: [(&str, Vec<u8>); 5] = [
            ("test.spe", make_spe_bytes(64)),
            ("test.spex", make_spex_bytes(64, b"\r\0\n\0")),
            ("test.spef", make_spef_bytes(64, false, false)),
            ("test.sps", make_sps_bytes(64)),
            ("test.dat", make_iec_test_input("64", 64, 0).into_bytes()),
        ];

        for (name, data) in cases {
            let path = dir.path().join(name);
            std::fs::write(&path, &data)?;
            let path_str = path.to_string_lossy().into_owned();
            let mut sf = SpecFile::new();
            assert!(sf.load_spectraline_file(&path_str), "failed for {name}");
            assert_eq!(sf.filename(), path_str);
            assert!(sf.num_measurements() >= 1);
        }
        Ok(())
    }
}
