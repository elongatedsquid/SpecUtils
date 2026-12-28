// Ported from: SpecUtils/UriSpectrum.h, src/UriSpectrum.cpp

//! URI and QR-code gamma radiation spectrum encoding and decoding.

#![cfg(feature = "uri-spectra")]

use std::io::Write;
use std::sync::Arc;

use flate2::write::ZlibEncoder;
use flate2::{Compression, Decompress, FlushDecompress, Status};

use crate::date_time::{
    DateParseEndianType, TimePoint, is_special, time_from_string, to_iso_string,
};
use crate::energy_calibration::{
    EnergyCalType, EnergyCalibration, fullrangefraction_coef_to_polynomial,
};
use crate::parse_utils::{float_to_i32, float_to_u32, valid_latitude, valid_longitude};
use crate::spec_file::enums::{SourceType, cleanup_flags};
use crate::spec_file::{Measurement, SpecFile};
use crate::string_algo::{
    ireplace_all, parse_double, parse_int_bytes, print_compact, split, split_to_floats_delim,
    split_to_long_longs_bytes, trim_bytes, utf8_limit_str_size,
};
use crate::uri_lossy_spectrum::{decompress_spectrum, deserialize_compressed};
use crate::{Result, SpecUtilsError};

const SM_HEX_DIGITS: &[u8; 16] = b"0123456789ABCDEF";

// From: https://datatracker.ietf.org/doc/rfc9285/ , table 1
const SM_BASE45_CHARS: &[u8; 45] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

// RFC 4648 section 5 URL-safe base64 alphabet
const SM_BASE64URL_PADDING: u8 = b'=';
const SM_BASE64URL_CHARS: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Maximum size we will decompress spectrum URI data to (4 MiB), preventing decompression bombs.
const SM_MAX_URI_DECOMPRESSED_SIZE: usize = 4 * 1024 * 1024;

/// Bitflag options controlling how spectrum data is encoded in a URI.
// Ported from: SpecUtils/UriSpectrum.h:EncodeOptions
pub mod encode_options {
    /// Do not apply zlib-based DEFLATE compression.
    pub const NO_DEFLATE: u8 = 0x01;
    /// Do not encode data (after optional DEFLATE) as base-45 or url-safe-base-64.
    pub const NO_BASE_X_ENCODING: u8 = 0x02;
    /// Keep channel data as text-based numbers (`$` or `,` separated).
    pub const CSV_CHANNEL_DATA: u8 = 0x04;
    /// Do not zero-compress channel data.
    pub const NO_ZERO_COMPRESS_COUNTS: u8 = 0x08;
    /// Use URL-safe base-64 encoding instead of base-45.
    pub const USE_URL_SAFE_BASE64: u8 = 0x10;
    /// Format as a `mailto:` URI with RFC 6068 email encoding.
    pub const AS_MAIL_TO_URI: u8 = 0x20;
    /// Channel data is wavelet-compressed (lossy).
    pub const WAVELET_COMPRESSED: u8 = 0x40;
}

/// Options to skip parts of encoding or metadata when combining multiple spectra into a URI.
// Ported from: SpecUtils/UriSpectrum.h:SkipForEncoding
pub mod skip_for_encoding {
    /// Skip DEFLATE, base-45/url-safe-base-64, and URL encoding.
    pub const ENCODING: u32 = 0x01;
    /// Skip energy calibration coefficients and deviation pairs.
    pub const ENERGY_CAL: u32 = 0x02;
    /// Skip detector model and serial number.
    pub const DETECTOR_MODEL: u32 = 0x04;
    /// Skip GPS coordinates.
    pub const GPS: u32 = 0x08;
    /// Skip operator notes / title.
    pub const TITLE: u32 = 0x10;
    /// Skip just URL encoding.
    pub const URL_ENCODING: u32 = 0x20;
}

/// Represents spectrum information that can be encoded into or decoded from a spectrum URI.
// Ported from: SpecUtils/UriSpectrum.h:UrlSpectrum
#[derive(Debug, Clone, PartialEq)]
pub struct UrlSpectrum {
    pub source_type: SourceType,
    pub energy_cal_coeffs: Vec<f32>,
    pub dev_pairs: Vec<(f32, f32)>,
    pub model: String,
    pub serial_number: String,
    pub title: String,
    pub start_time: TimePoint,
    pub latitude: f64,
    pub longitude: f64,
    /// Neutron count; negative if not present.
    pub neut_sum: i32,
    pub live_time: f32,
    pub real_time: f32,
    pub channel_data: Vec<u32>,
}

impl Default for UrlSpectrum {
    fn default() -> Self {
        Self {
            source_type: SourceType::Unknown,
            energy_cal_coeffs: Vec::new(),
            dev_pairs: Vec::new(),
            model: String::new(),
            serial_number: String::new(),
            title: String::new(),
            start_time: TimePoint::ZERO,
            latitude: -999.9,
            longitude: -999.9,
            neut_sum: -1,
            live_time: -1.0,
            real_time: -1.0,
            channel_data: Vec::new(),
        }
    }
}

/// Parsed header and payload information extracted from a single spectrum URI.
// Ported from: SpecUtils/UriSpectrum.h:EncodedSpectraInfo
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EncodedSpectraInfo {
    /// See [`encode_options`] for bit meanings.
    pub encode_options: u8,
    pub num_spectra: u8,
    /// Zero-based part index.
    pub url_num: u8,
    pub number_urls: u8,
    /// CRC-16/ARC value provided in the URI (non-zero for multi-part URIs).
    pub crc: u16,
    /// Original URL (not URL-encoded) before manipulation.
    pub orig_url: Vec<u8>,
    /// Payload after header/CRC, before un-base-X and un-Deflate.
    pub raw_data: Vec<u8>,
    /// Payload after un-base-X and un-Deflate.
    pub data: Vec<u8>,
}

fn uri_err(msg: impl Into<String>) -> SpecUtilsError {
    SpecUtilsError::UriSpectrum(msg.into())
}

fn b45_to_dec(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'A'..=b'Z' => Ok(b - b'A' + 10),
        b'a'..=b'z' => Ok(b - b'a' + 10),
        b' ' => Ok(36),
        b'$' => Ok(37),
        b'%' => Ok(38),
        b'*' => Ok(39),
        b'+' => Ok(40),
        b'-' => Ok(41),
        b'.' => Ok(42),
        b'/' => Ok(43),
        b':' => Ok(44),
        _ => Err(uri_err(format!(
            "Invalid base-45 character with decimal value {b}"
        ))),
    }
}

fn hex_to_dec(v: u8) -> Result<u8> {
    match v {
        b'0'..=b'9' => Ok(v - b'0'),
        b'A'..=b'F' => Ok(v - b'A' + 10),
        b'a'..=b'f' => Ok(v - b'a' + 10),
        _ => Err(uri_err(format!("Invalid hex-digit '{}'", v as char))),
    }
}

fn url_or_email_encode_bytes(input: &[u8], invalid_chars: &[u8]) -> String {
    let mut answer = String::with_capacity(input.len().saturating_mul(2));
    for &c in input {
        if c <= 31 || c >= 127 || invalid_chars.contains(&c) {
            answer.push('%');
            answer.push(SM_HEX_DIGITS[((c >> 4) & 0x0F) as usize] as char);
            answer.push(SM_HEX_DIGITS[(c & 0x0F) as usize] as char);
        } else {
            answer.push(c as char);
        }
    }
    answer
}

fn url_encode_non_base45(input: &[u8]) -> Vec<u8> {
    let mut answer = Vec::with_capacity(input.len());
    for &c in input {
        if c == b'%' || c == b'+' || !SM_BASE45_CHARS.contains(&c) {
            answer.push(b'%');
            answer.push(SM_HEX_DIGITS[((c >> 4) & 0x0F) as usize]);
            answer.push(SM_HEX_DIGITS[(c & 0x0F) as usize]);
        } else {
            answer.push(c);
        }
    }
    answer
}

/// Performs percent-encoding of `url`, escaping non-ASCII bytes and
/// `" $&+,:;=?@'\"<>#%{}|\\^~[]`/"` using uppercase hex digits.
// Ported from: src/UriSpectrum.cpp:url_encode
pub fn url_encode(url: impl AsRef<[u8]>) -> String {
    const INVALID_CHARS: &[u8] = b" $&+,:;=?@'\"<>#%{}|\\^~[]`/";
    url_or_email_encode_bytes(url.as_ref(), INVALID_CHARS)
}

/// Performs RFC 6068 email percent-encoding of `url`, escaping non-ASCII bytes and
/// `"%&;=/?#[]"` using uppercase hex digits.
// Ported from: src/UriSpectrum.cpp:email_encode
pub fn email_encode(url: impl AsRef<[u8]>) -> String {
    const INVALID_CHARS: &[u8] = b"%&;=/?#[]";
    url_or_email_encode_bytes(url.as_ref(), INVALID_CHARS)
}

/// Byte-level percent-decoding matching C++ `SpecUtils::url_decode`.
///
/// Turns `'+'` into `' '`, leaves non-ASCII bytes unchanged, and leaves `%XY` unchanged if
/// either `X` or `Y` is not an ASCII hex digit.
// Ported from: src/UriSpectrum.cpp:url_decode
pub fn url_decode_bytes(input: impl AsRef<[u8]>) -> Vec<u8> {
    let bytes = input.as_ref();
    let mut answer = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
            && let (Ok(hi), Ok(lo)) = (hex_to_dec(bytes[i + 1]), hex_to_dec(bytes[i + 2]))
        {
            answer.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        if c == b'+' {
            answer.push(b' ');
        } else {
            answer.push(c);
        }
        i += 1;
    }
    answer
}

/// String wrapper around [`url_decode_bytes`].
// Ported from: src/UriSpectrum.cpp:url_decode
pub fn url_decode(url: &str) -> String {
    let decoded = url_decode_bytes(url.as_bytes());
    match String::from_utf8(decoded) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    }
}

/// Implements RFC 9285 Base45 encoding.
// Ported from: src/UriSpectrum.cpp:base45_encode
pub fn base45_encode(input: impl AsRef<[u8]>) -> String {
    let bytes = input.as_ref();
    let input_size = bytes.len();
    let dest_bytes = 3 * (input_size / 2) + if input_size.is_multiple_of(2) { 0 } else { 2 };
    let mut answer = String::with_capacity(dest_bytes);

    let mut i = 0usize;
    while i < input_size {
        if i + 1 < input_size {
            let mut n = (u16::from(bytes[i]) << 8) + u16::from(bytes[i + 1]);
            let e = (n / (45 * 45)) as usize;
            n %= 45 * 45;
            let d = (n / 45) as usize;
            let c = (n % 45) as usize;
            answer.push(SM_BASE45_CHARS[c] as char);
            answer.push(SM_BASE45_CHARS[d] as char);
            answer.push(SM_BASE45_CHARS[e] as char);
        } else {
            let a = bytes[i];
            let d = (a / 45) as usize;
            let c = (a % 45) as usize;
            answer.push(SM_BASE45_CHARS[c] as char);
            answer.push(SM_BASE45_CHARS[d] as char);
        }
        i += 2;
    }

    answer
}

/// Performs the reverse of [`base45_encode`].
// Ported from: src/UriSpectrum.cpp:base45_decode
pub fn base45_decode(input: impl AsRef<[u8]>) -> Result<Vec<u8>> {
    let bytes = input.as_ref();
    let input_size = bytes.len();

    if input_size == 1 || (input_size % 3 == 1) {
        return Err(uri_err(format!(
            "base45_decode: invalid input size ({input_size})"
        )));
    }

    let output_size = 2 * (input_size / 3) + usize::from(!input_size.is_multiple_of(3));
    let mut answer = Vec::with_capacity(output_size);

    let mut i = 0usize;
    while i < input_size {
        let c = u32::from(b45_to_dec(bytes[i])?);
        let d = u32::from(b45_to_dec(bytes[i + 1])?);
        let mut n = c + 45 * d;

        if i + 2 < input_size {
            let e = u32::from(b45_to_dec(bytes[i + 2])?);
            n += e * 45 * 45;
            if n >= 65_536 {
                let seq = String::from_utf8_lossy(&bytes[i..i + 3]);
                return Err(uri_err(format!(
                    "base45_decode: Invalid three character sequence ('{seq}' -> {n})"
                )));
            }
            answer.push((n / 256) as u8);
            n %= 256;
        } else if n > 255 {
            let seq = String::from_utf8_lossy(&bytes[i..i + 2]);
            return Err(uri_err(format!(
                "base45_decode: Invalid two character sequence ('{seq}' -> {n})"
            )));
        }

        answer.push(n as u8);
        i += 3;
    }

    Ok(answer)
}

/// Performs RFC 4648 section 5 `base64url` encoding.
// Ported from: src/UriSpectrum.cpp:base64url_encode
pub fn base64url_encode(input: impl AsRef<[u8]>, use_padding: bool) -> String {
    let bytes = input.as_ref();
    let num_out_bytes = 4 * bytes.len().div_ceil(3);
    let mut answer = String::with_capacity(num_out_bytes);

    let mut index = 0usize;
    while index < bytes.len() {
        let mut value: u32 = 0;
        let bytes_read = (bytes.len() - index).min(3);
        for i in 0..bytes_read {
            value = (value << 8) + u32::from(bytes[index + i]);
        }
        index += bytes_read;

        let mut bits = (bytes_read * 8) as i32;
        while bits > 0 {
            bits -= 6;
            let idx = if bits < 0 {
                (value << (-bits)) & 0x3F
            } else {
                (value >> bits) & 0x3F
            };
            answer.push(SM_BASE64URL_CHARS[idx as usize] as char);
        }
    }

    if use_padding {
        while !answer.len().is_multiple_of(4) {
            answer.push(SM_BASE64URL_PADDING as char);
        }
    }

    answer
}

/// Decodes a `base64url` encoded string, ignoring non-alphabet characters and stopping at `'='`.
// Ported from: src/UriSpectrum.cpp:base64url_decode
pub fn base64url_decode(input: impl AsRef<[u8]>) -> Vec<u8> {
    let bytes = input.as_ref();
    let mut answer = Vec::with_capacity(2 + 3 * (bytes.len() / 4));
    let mut index = 0usize;

    while index < bytes.len() {
        let mut input_bytes = [0u8; 4];
        let mut num_chars = 0usize;

        while num_chars < 4 && index < bytes.len() {
            let ch = bytes[index];
            index += 1;
            if ch == SM_BASE64URL_PADDING {
                index = bytes.len();
                break;
            }
            if let Some(pos) = SM_BASE64URL_CHARS.iter().position(|&c| c == ch) {
                input_bytes[num_chars] = pos as u8;
                num_chars += 1;
            }
        }

        if num_chars >= 2 {
            answer.push((input_bytes[0] << 2) | (input_bytes[1] >> 4));
            if num_chars >= 3 {
                answer.push((input_bytes[1] << 4) | (input_bytes[2] >> 2));
                if num_chars >= 4 {
                    answer.push((input_bytes[2] << 6) | input_bytes[3]);
                }
            }
        }
    }

    answer
}

/// Performs zlib-wrapped DEFLATE compression (matching C++ `compress2` with `Z_BEST_COMPRESSION`).
// Ported from: src/UriSpectrum.cpp:deflate_compress
pub fn deflate_compress(in_data: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(in_data)
        .map_err(|e| uri_err(format!("Error compressing data: {e}")))?;
    let out = encoder
        .finish()
        .map_err(|e| uri_err(format!("Error compressing data: {e}")))?;
    if out.is_empty() {
        return Err(uri_err("Error compressing data"));
    }
    Ok(out)
}

fn deflate_decompress_internal(in_data: &[u8], raw: bool, max_out_size: usize) -> Result<Vec<u8>> {
    if in_data.is_empty() {
        return Err(uri_err("deflate_decompress: empty input data"));
    }
    let mut decompressor = Decompress::new(!raw);
    let mut result = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    let mut in_pos = 0usize;

    loop {
        let before_in = decompressor.total_in();
        let before_out = decompressor.total_out();
        let status = decompressor
            .decompress(&in_data[in_pos..], &mut buffer, FlushDecompress::None)
            .map_err(|e| uri_err(format!("deflate_decompress: Error decompressing: {e}")))?;

        let consumed = (decompressor.total_in() - before_in) as usize;
        let produced = (decompressor.total_out() - before_out) as usize;
        in_pos += consumed;

        if produced > 0 {
            if result.len().saturating_add(produced) > max_out_size {
                return Err(uri_err(format!(
                    "deflate_decompress: decompressed size exceeds maximum allowed ({max_out_size} bytes)"
                )));
            }
            result.extend_from_slice(&buffer[..produced]);
        }

        match status {
            Status::StreamEnd => return Ok(result),
            Status::Ok => {
                if consumed == 0 && produced == 0 {
                    return Err(uri_err(
                        "deflate_decompress: truncated or corrupt stream (no progress)",
                    ));
                }
            }
            Status::BufError => {
                if consumed == 0 && produced == 0 {
                    return Err(uri_err(
                        "deflate_decompress: buffer error / truncated stream",
                    ));
                }
            }
        }
    }
}

/// Performs zlib-wrapped DEFLATE decompression with a 4 MiB output limit.
// Ported from: src/UriSpectrum.cpp:deflate_decompress
pub fn deflate_decompress(in_data: &[u8]) -> Result<Vec<u8>> {
    deflate_decompress_internal(in_data, false, SM_MAX_URI_DECOMPRESSED_SIZE)
}

/// Decompresses raw DEFLATE data (without zlib header/trailer, as in ZIP members).
// Ported from: src/UriSpectrum.cpp:raw_deflate_decompress
pub fn raw_deflate_decompress(in_data: &[u8], max_out_size: usize) -> Result<Vec<u8>> {
    deflate_decompress_internal(in_data, true, max_out_size)
}

/// Encodes `input` using StreamVByte prepended with a little-endian `u16` entry count.
// Ported from: src/UriSpectrum.cpp:encode_stream_vbyte
pub fn encode_stream_vbyte(input: &[u32]) -> Result<Vec<u8>> {
    let count = input.len();
    if count > usize::from(u16::MAX) {
        return Err(uri_err("encode_stream_vbyte: input too large"));
    }

    let num_cntl_bytes = count.div_ceil(4);
    let mut answer = Vec::with_capacity((2 * count).max(num_cntl_bytes + 2));
    answer.resize(num_cntl_bytes + 2, 0u8);

    let ncount = count as u16;
    let count_bytes = ncount.to_le_bytes();
    answer[0] = count_bytes[0];
    answer[1] = count_bytes[1];

    for (i, &val) in input.iter().enumerate() {
        let ctrl_val: u8;
        answer.push((val & 0x0000_00FF) as u8);
        if val < 256 {
            ctrl_val = 0;
        } else if val < 65_536 {
            ctrl_val = 1;
            answer.push(((val & 0x0000_FF00) >> 8) as u8);
        } else if val < 16_777_216 {
            ctrl_val = 2;
            answer.push(((val & 0x0000_FF00) >> 8) as u8);
            answer.push(((val & 0x00FF_0000) >> 16) as u8);
        } else {
            ctrl_val = 3;
            answer.push(((val & 0x0000_FF00) >> 8) as u8);
            answer.push(((val & 0x00FF_0000) >> 16) as u8);
            answer.push(((val & 0xFF00_0000) >> 24) as u8);
        }

        let ctrl_byte = i / 4;
        let ctrl_shift = 2 * (i % 4);
        answer[2 + ctrl_byte] |= ctrl_val << ctrl_shift;
    }

    Ok(answer)
}

/// Decodes a StreamVByte buffer prepended with a little-endian `u16` entry count.
///
/// Returns `(decoded_values, bytes_consumed)`.
// Ported from: src/UriSpectrum.cpp:decode_stream_vbyte
pub fn decode_stream_vbyte(inbuff: &[u8]) -> Result<(Vec<u32>, usize)> {
    if inbuff.len() < 2 {
        return Err(uri_err(
            "decode_stream_vbyte: input isnt long enough to give num integers.",
        ));
    }

    let nints = usize::from(u16::from_le_bytes([inbuff[0], inbuff[1]]));
    let num_cntl_bytes = nints.div_ceil(4);

    if inbuff.len() < num_cntl_bytes + 2 {
        return Err(uri_err(
            "decode_stream_vbyte: input isnt long enough for control bytes.",
        ));
    }

    let ctrl_slice = &inbuff[2..2 + num_cntl_bytes];
    let mut data_pos = 2 + num_cntl_bytes;
    let mut answer = Vec::with_capacity(nints);

    for i in 0..nints {
        let ctrl_byte = i / 4;
        let ctrl_shift = 2 * (i % 4);
        let ctrl_val = (ctrl_slice[ctrl_byte] >> ctrl_shift) & 0x03;
        let needed = usize::from(ctrl_val) + 1;

        if data_pos + needed > inbuff.len() {
            return Err(uri_err(
                "decode_stream_vbyte: input shorter than needed for specified number of integers",
            ));
        }

        let mut val = u32::from(inbuff[data_pos]);
        data_pos += 1;
        if ctrl_val >= 1 {
            val += u32::from(inbuff[data_pos]) << 8;
            data_pos += 1;
        }
        if ctrl_val >= 2 {
            val += u32::from(inbuff[data_pos]) << 16;
            data_pos += 1;
        }
        if ctrl_val == 3 {
            val += u32::from(inbuff[data_pos]) << 24;
            data_pos += 1;
        }
        answer.push(val);
    }

    Ok((answer, data_pos))
}

/// Calculates CRC-16/ARC (poly `0x8005` reflected `0xA001`, init `0x0000`, xorout `0x0000`).
// Ported from: src/UriSpectrum.cpp:calc_CRC16_ARC
pub fn calc_crc16_arc(input: impl AsRef<[u8]>) -> u16 {
    let mut crc: u16 = 0;
    for &val in input.as_ref() {
        crc ^= u16::from(val);
        for _ in 0..8 {
            crc = if (crc & 0x0001) != 0 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

fn compress_to_counted_zeros_internal(input: &[u32]) -> Vec<u32> {
    let mut results = Vec::new();
    let nbin = input.len();
    let mut bin = 0usize;
    while bin < nbin {
        let val = input[bin];
        results.push(val);
        if val == 0 {
            let mut n_bin_zeroes: u32 = 0;
            while bin < nbin && input[bin] == 0 {
                n_bin_zeroes = n_bin_zeroes.saturating_add(1);
                bin += 1;
            }
            results.push(n_bin_zeroes);
        } else {
            bin += 1;
        }
    }
    results
}

fn zero_compress_expand(input: &[u32]) -> Result<Vec<u32>> {
    let mut expanded = Vec::new();
    let mut i = 0usize;
    while i < input.len() {
        let val = input[i];
        if val != 0 || i + 1 == input.len() {
            if expanded.len() >= 131_072 {
                return Err(uri_err("Invalid counted zeros: too many total elements"));
            }
            expanded.push(val);
        } else {
            i += 1;
            let n_zeroes = input[i] as usize;
            if n_zeroes == 0 {
                return Err(uri_err(
                    "Invalid counted zeros: less than one number of zeros",
                ));
            }
            if expanded.len().saturating_add(n_zeroes) > 131_072 {
                return Err(uri_err("Invalid counted zeros: too many total elements"));
            }
            expanded.resize(expanded.len() + n_zeroes, 0);
        }
        i += 1;
    }
    Ok(expanded)
}

/// Rounds a lossy (wavelet) reconstructed channel value to a `u32` count.
fn lossy_value_to_count(v: f32) -> u32 {
    if v.is_nan() || v <= 0.0 {
        return 0;
    }
    if v >= 4_294_967_296.0_f32 {
        return u32::MAX;
    }
    (v + 0.5_f32) as u32
}

fn remove_field_delimiters(input: &str) -> Vec<u8> {
    let mut bytes = input.as_bytes().to_vec();
    let mut pos = 0usize;
    while pos + 1 < bytes.len() {
        let Some(rel) = bytes[pos + 1..].iter().position(|&b| b == b':') else {
            break;
        };
        pos = pos + 1 + rel;

        let prev_char = if pos > 0 { bytes[pos - 1] } else { b' ' };
        let next_char = if pos + 1 < bytes.len() {
            bytes[pos + 1]
        } else {
            b'A'
        };

        if prev_char == b' ' && next_char.is_ascii_uppercase() {
            bytes[pos] = b' ';
        }
        if pos >= 2 && bytes[pos - 2] == b' ' && prev_char.is_ascii_uppercase() {
            bytes[pos] = b' ';
        }
    }
    bytes
}

pub(crate) fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn istarts_with_bytes(haystack: &[u8], prefix: &[u8]) -> bool {
    haystack.len() >= prefix.len() && haystack[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// Encodes a single [`UrlSpectrum`] into `num_parts` payload byte vectors (without the
/// `"RADDATA://G0/..."` prefix).
// Ported from: src/UriSpectrum.cpp:url_encode_spectrum
pub fn url_encode_spectrum(
    m: &UrlSpectrum,
    encode_options: u8,
    num_parts: usize,
    skip_encode_options: u32,
) -> Result<Vec<Vec<u8>>> {
    if num_parts == 0 || num_parts > 9 {
        return Err(uri_err(
            "url_encode_spectrum: invalid number of URL portions.",
        ));
    }
    if m.channel_data.is_empty() {
        return Err(uri_err(
            "url_encode_spectrum: invalid Measurement passed in.",
        ));
    }
    if m.channel_data.len() < num_parts {
        return Err(uri_err(
            "url_encode_spectrum: more parts requested than channels.",
        ));
    }
    if (encode_options & encode_options::NO_BASE_X_ENCODING) != 0
        && (encode_options & encode_options::USE_URL_SAFE_BASE64) != 0
    {
        return Err(uri_err(
            "url_encode_spectrum: cant specify NoBaseXEncoding and UseUrlSafeBase64",
        ));
    }

    let use_deflate = (encode_options & encode_options::NO_DEFLATE) == 0;
    let use_base_x_encoding = (encode_options & encode_options::NO_BASE_X_ENCODING) == 0
        && (encode_options & encode_options::USE_URL_SAFE_BASE64) == 0;
    let use_url_safe_base64 = (encode_options & encode_options::USE_URL_SAFE_BASE64) != 0;

    let skip_url_encode = (skip_encode_options & skip_for_encoding::URL_ENCODING) != 0;
    let use_bin_chan_data = (encode_options & encode_options::CSV_CHANNEL_DATA) == 0;
    let zero_compress = (encode_options & encode_options::NO_ZERO_COMPRESS_COUNTS) == 0;

    let skip_encoding = (skip_encode_options & skip_for_encoding::ENCODING) != 0;
    let skip_energy = (skip_encode_options & skip_for_encoding::ENERGY_CAL) != 0;
    let skip_model = (skip_encode_options & skip_for_encoding::DETECTOR_MODEL) != 0;
    let skip_gps = (skip_encode_options & skip_for_encoding::GPS) != 0;
    let skip_title = (skip_encode_options & skip_for_encoding::TITLE) != 0;

    let comma = if use_deflate || use_url_safe_base64 || use_base_x_encoding || use_bin_chan_data {
        ","
    } else {
        "$"
    };

    let mut answer: Vec<Vec<u8>> = (0..num_parts).map(|_| Vec::new()).collect();
    {
        let first_url = &mut answer[0];
        first_url.reserve(100 + 3 * m.channel_data.len());

        match m.source_type {
            SourceType::IntrinsicActivity => first_url.extend_from_slice(b"I:I "),
            SourceType::Calibration => first_url.extend_from_slice(b"I:C "),
            SourceType::Background => first_url.extend_from_slice(b"I:B "),
            SourceType::Foreground => first_url.extend_from_slice(b"I:F "),
            SourceType::Unknown => {}
        }

        let lt = if m.live_time > 0.0 {
            m.live_time
        } else {
            m.real_time
        };
        let rt = if m.real_time > 0.0 {
            m.real_time
        } else {
            m.live_time
        };
        first_url.extend_from_slice(b"T:");
        first_url.extend_from_slice(print_compact(f64::from(rt), 6).as_bytes());
        first_url.push(b',');
        first_url.extend_from_slice(print_compact(f64::from(lt), 6).as_bytes());
        first_url.push(b' ');

        if !skip_energy && !m.energy_cal_coeffs.is_empty() {
            first_url.extend_from_slice(b"C:");
            for (i, &c) in m.energy_cal_coeffs.iter().enumerate() {
                if i > 0 {
                    first_url.extend_from_slice(comma.as_bytes());
                }
                first_url.extend_from_slice(print_compact(f64::from(c), 7).as_bytes());
            }
            first_url.push(b' ');

            if !m.dev_pairs.is_empty() {
                first_url.extend_from_slice(b"D:");
                for (i, &(e, o)) in m.dev_pairs.iter().enumerate() {
                    if i > 0 {
                        first_url.extend_from_slice(comma.as_bytes());
                    }
                    first_url.extend_from_slice(print_compact(f64::from(e), 5).as_bytes());
                    first_url.extend_from_slice(comma.as_bytes());
                    first_url.extend_from_slice(print_compact(f64::from(o), 5).as_bytes());
                }
                first_url.push(b' ');
            }
        }

        let need_non_b45_encode =
            !use_deflate && !use_base_x_encoding && !use_url_safe_base64 && !use_bin_chan_data;

        if !skip_model {
            let mut det_model = remove_field_delimiters(&m.model);
            if det_model.len() > 30 {
                det_model.truncate(30);
            }
            let trimmed = trim_bytes(&det_model);
            if !trimmed.is_empty() {
                first_url.extend_from_slice(b"M:");
                if need_non_b45_encode {
                    first_url.extend_from_slice(&url_encode_non_base45(trimmed));
                } else {
                    first_url.extend_from_slice(trimmed);
                }
                first_url.push(b' ');
            }
        }

        if !skip_model && !m.serial_number.is_empty() {
            let mut serial = remove_field_delimiters(&m.serial_number);
            if serial.len() > 30 {
                serial.truncate(30);
            }
            let trimmed = trim_bytes(&serial);
            if !trimmed.is_empty() {
                first_url.extend_from_slice(b"E:");
                if need_non_b45_encode {
                    first_url.extend_from_slice(&url_encode_non_base45(trimmed));
                } else {
                    first_url.extend_from_slice(trimmed);
                }
                first_url.push(b' ');
            }
        }

        if !is_special(m.start_time) {
            let mut t = to_iso_string(m.start_time);
            if let Some(dec_pos) = t.find('.') {
                t.truncate(dec_pos);
            }
            first_url.extend_from_slice(b"P:");
            first_url.extend_from_slice(t.as_bytes());
            first_url.push(b' ');
        }

        if !skip_gps && valid_longitude(m.longitude) && valid_latitude(m.latitude) {
            first_url.extend_from_slice(b"G:");
            first_url.extend_from_slice(print_compact(m.latitude, 7).as_bytes());
            first_url.extend_from_slice(comma.as_bytes());
            first_url.extend_from_slice(print_compact(m.longitude, 7).as_bytes());
            first_url.push(b' ');
        }

        if m.neut_sum >= 0 {
            first_url.extend_from_slice(b"N:");
            first_url.extend_from_slice(m.neut_sum.to_string().as_bytes());
            first_url.push(b' ');
        }

        if !skip_title && !m.title.is_empty() {
            let mut operator_notes = remove_field_delimiters(&m.title);
            if operator_notes.len() > 60 {
                operator_notes.truncate(60);
            }
            first_url.extend_from_slice(b"O:");
            if need_non_b45_encode {
                first_url.extend_from_slice(&url_encode_non_base45(&operator_notes));
            } else {
                first_url.extend_from_slice(&operator_notes);
            }
            first_url.push(b' ');
        }

        first_url.extend_from_slice(b"S:");
    }

    let channel_counts = if zero_compress {
        compress_to_counted_zeros_internal(&m.channel_data)
    } else {
        m.channel_data.clone()
    };

    let num_channel_per_part = channel_counts.len() / num_parts;
    if num_channel_per_part == 0 {
        return Err(uri_err(
            "url_encode_spectrum: more url-parts requested than channels after zero-compressing.",
        ));
    }

    for (msg_num, url_data) in answer.iter_mut().enumerate() {
        let start_int_index = num_channel_per_part * msg_num;
        let end_int_index = if msg_num + 1 == num_parts {
            channel_counts.len()
        } else {
            start_int_index + num_channel_per_part
        };

        if use_bin_chan_data {
            let slice = &channel_counts[start_int_index..end_int_index];
            if slice.len() > 65_535 {
                return Err(uri_err(
                    "url_encode_spectrum: a max of 65535 channels are supported.",
                ));
            }
            let encoded_bytes = encode_stream_vbyte(slice)?;
            url_data.extend_from_slice(&encoded_bytes);
        } else {
            for (offset, &val) in channel_counts[start_int_index..end_int_index]
                .iter()
                .enumerate()
            {
                if offset > 0 {
                    url_data.extend_from_slice(comma.as_bytes());
                }
                url_data.extend_from_slice(val.to_string().as_bytes());
            }
        }
    }

    if use_deflate && !skip_encoding {
        for url_data in &mut answer {
            *url_data = deflate_compress(url_data)?;
        }
    }

    if use_base_x_encoding && !skip_encoding {
        for url_data in &mut answer {
            *url_data = base45_encode(&*url_data).into_bytes();
        }
    }

    if use_url_safe_base64 && !skip_encoding {
        for url_data in &mut answer {
            *url_data = base64url_encode(&*url_data, false).into_bytes();
        }
    }

    if !skip_encoding && !skip_url_encode {
        for url_data in &mut answer {
            *url_data = url_encode(&*url_data).into_bytes();
        }
    }

    Ok(answer)
}

/// Extracts header metadata and un-base-X / un-Deflate decodes the payload of a spectrum URI.
///
/// Expects the input URI to have already been URL-decoded.
// Ported from: src/UriSpectrum.cpp:get_spectrum_url_info
pub fn get_spectrum_url_info(url: impl AsRef<[u8]>) -> Result<EncodedSpectraInfo> {
    let orig = url.as_ref();
    let mut answer = EncodedSpectraInfo {
        orig_url: orig.to_vec(),
        ..EncodedSpectraInfo::default()
    };

    let mut rem = if istarts_with_bytes(orig, b"RADDATA://G0/") {
        &orig[13..]
    } else if istarts_with_bytes(orig, b"INTERSPEC://G0/") {
        &orig[15..]
    } else if istarts_with_bytes(orig, b"RADDATA:G0/") {
        &orig[11..]
    } else {
        return Err(uri_err(
            "get_spectrum_url_info: URL does not start with 'RADDATA://G0/'",
        ));
    };

    if rem.len() < 4 {
        return Err(uri_err("get_spectrum_url_info: URL too short"));
    }

    let mut parse_header = || -> Result<usize> {
        let has_email_opt = rem[3] != b'/';
        if has_email_opt {
            if rem.len() < 5 || rem[4] != b'/' {
                return Err(uri_err("options not terminated with a '/' character."));
            }
            answer.encode_options = (hex_to_dec(rem[0])? << 4) + hex_to_dec(rem[1])?;
        } else {
            answer.encode_options = hex_to_dec(rem[0])?;
        }

        let allowed_bits = encode_options::NO_DEFLATE
            | encode_options::NO_BASE_X_ENCODING
            | encode_options::CSV_CHANNEL_DATA
            | encode_options::NO_ZERO_COMPRESS_COUNTS
            | encode_options::USE_URL_SAFE_BASE64
            | encode_options::AS_MAIL_TO_URI
            | encode_options::WAVELET_COMPRESSED;
        let non_allowed_bits = !allowed_bits;
        if (answer.encode_options & non_allowed_bits) != 0 {
            let mut msg = String::from("Encoding option had invalid bit set (option value 0x");
            if !has_email_opt {
                msg.push('0');
            }
            msg.push(rem[0] as char);
            if has_email_opt {
                msg.push(rem[1] as char);
            }
            msg.push_str(" but bits 0x");
            msg.push(SM_HEX_DIGITS[((non_allowed_bits >> 4) & 0x0F) as usize] as char);
            msg.push(SM_HEX_DIGITS[(non_allowed_bits & 0x0F) as usize] as char);
            msg.push_str(" not allowed)");
            return Err(uri_err(msg));
        }

        let num_urls = hex_to_dec(rem[if has_email_opt { 2 } else { 1 }])? + 1;
        if num_urls > 16 {
            return Err(uri_err("Invalid number of total URLs specified"));
        }
        answer.number_urls = num_urls;

        if answer.number_urls > 1 {
            answer.num_spectra = 1;
            answer.url_num = hex_to_dec(rem[if has_email_opt { 3 } else { 2 }])?;
            if answer.url_num >= answer.number_urls {
                return Err(uri_err("Spectrum number larger than total number URLs"));
            }
        } else {
            answer.url_num = 0;
            answer.num_spectra = hex_to_dec(rem[if has_email_opt { 3 } else { 2 }])? + 1;
            if answer.num_spectra > 16 {
                return Err(uri_err("Invalid number of spectra in URL."));
            }
        }

        Ok(if has_email_opt { 5 } else { 4 })
    };

    let header_len = parse_header().map_err(|e| {
        uri_err(format!(
            "get_spectrum_url_info: options portion (three or four hex digits after the //G0/) of url is invalid: {e}"
        ))
    })?;
    rem = &rem[header_len..];

    if answer.number_urls > 1 {
        let Some(pos) = rem.iter().position(|&b| b == b'/') else {
            return Err(uri_err(
                "get_spectrum_url_info: missing or invalid CRC-16 for multi-url spectrum",
            ));
        };
        if pos > 5 {
            return Err(uri_err(
                "get_spectrum_url_info: missing or invalid CRC-16 for multi-url spectrum",
            ));
        }
        let crc_slice = &rem[..pos];
        let Some(crc_val) = parse_int_bytes(crc_slice) else {
            let crc_str = String::from_utf8_lossy(crc_slice);
            return Err(uri_err(format!(
                "get_spectrum_url_info: CRC-16 portion of URL ('{crc_str}') was not int"
            )));
        };
        if !(0..=i32::from(u16::MAX)).contains(&crc_val) {
            let crc_str = String::from_utf8_lossy(crc_slice);
            return Err(uri_err(format!(
                "get_spectrum_url_info: CRC-16 portion of URL ('{crc_str}') was not a uint16_t"
            )));
        }
        answer.crc = crc_val as u16;
        rem = &rem[pos + 1..];
    }

    answer.raw_data = rem.to_vec();

    let base_x_encoded = (answer.encode_options & encode_options::NO_BASE_X_ENCODING) == 0;
    let base64url_encoded = (answer.encode_options & encode_options::USE_URL_SAFE_BASE64) != 0;
    let deflate_compressed = (answer.encode_options & encode_options::NO_DEFLATE) == 0;

    let mut data = rem.to_vec();

    if base_x_encoded {
        let raw = if base64url_encoded {
            base64url_decode(&data)
        } else {
            data.retain(|&c| b45_to_dec(c).is_ok());

            // Account for extra trailing spaces added by some Android QR scanner apps
            let mut decoded_raw = Vec::new();
            let mut b45_decoded = false;
            while !b45_decoded && !data.is_empty() {
                let attempt = base45_decode(&data).and_then(|decoded| {
                    if deflate_compressed {
                        let _ = deflate_decompress(&decoded)?;
                    }
                    Ok(decoded)
                });
                match attempt {
                    Ok(decoded) => {
                        decoded_raw = decoded;
                        b45_decoded = true;
                    }
                    Err(e) => {
                        if data.last() == Some(&b' ') {
                            data.pop();
                        } else {
                            return Err(e);
                        }
                    }
                }
            }
            decoded_raw
        };

        if raw.is_empty() {
            return Err(uri_err(
                "get_spectrum_url_info: base-X decoding produced empty result",
            ));
        }
        data = raw;
    }

    if deflate_compressed {
        data = deflate_decompress(&data)?;
    }

    answer.data = data;
    Ok(answer)
}

fn spectrum_decode_first_url_data(
    url_data: &[u8],
    info: &EncodedSpectraInfo,
    recursion_depth: usize,
) -> Result<Vec<UrlSpectrum>> {
    const MAX_EMBEDDED_SPECTRUM_DEPTH: usize = 16;
    if recursion_depth >= MAX_EMBEDDED_SPECTRUM_DEPTH {
        return Err(uri_err(
            "spectrum_decode_first_url: more embedded spectra than allowed.",
        ));
    }

    let Some(s_pos) = find_subslice(url_data, b" S:") else {
        return Err(uri_err(
            "spectrum_decode_first_url: No ' S:' marker (i.e. the channel counts) found",
        ));
    };

    let mut metainfo = Vec::with_capacity(s_pos + 1);
    metainfo.push(b' ');
    metainfo.extend_from_slice(&url_data[..s_pos]);
    let counts_bytes = &url_data[s_pos + 3..];

    if find_subslice(&metainfo, b":0A:").is_some() {
        return Err(uri_err(
            "Found the measurement delimiter in pre-information - probably means a missing channel counts.",
        ));
    }

    let mut spec = UrlSpectrum {
        source_type: SourceType::Unknown,
        ..UrlSpectrum::default()
    };

    if let Some(i_pos) = find_subslice(&metainfo, b" I:")
        && i_pos + 4 < metainfo.len()
    {
        spec.source_type = match metainfo[i_pos + 3] {
            b'I' => SourceType::IntrinsicActivity,
            b'C' => SourceType::Calibration,
            b'B' => SourceType::Background,
            b'F' => SourceType::Foreground,
            _ => {
                return Err(uri_err("Invalid source type character following ' I:'"));
            }
        };
    }

    let get_str_field = |val: u8| -> &[u8] {
        let key = [b' ', val, b':'];
        let Some(index) = find_subslice(&metainfo, &key) else {
            return &[];
        };
        let start_pos = index + 3;
        let mut end_pos = start_pos;
        while end_pos < metainfo.len() {
            if metainfo[end_pos] == b' '
                && end_pos + 2 < metainfo.len()
                && metainfo[end_pos + 1].is_ascii_uppercase()
                && metainfo[end_pos + 2] == b':'
            {
                break;
            }
            end_pos += 1;
        }
        &metainfo[start_pos..end_pos]
    };

    let cal_bytes = get_str_field(b'C');
    if !cal_bytes.is_empty() {
        let mut cal_str = String::from_utf8_lossy(cal_bytes).into_owned();
        ireplace_all(&mut cal_str, "$", ",");
        if !split_to_floats_delim(&cal_str, &mut spec.energy_cal_coeffs, ", ", false, 0) {
            return Err(uri_err("Invalid CSV for energy calibration coefficients."));
        }
        if spec.energy_cal_coeffs.len() < 2 {
            return Err(uri_err("Not enough energy calibration coefficients."));
        }
    }

    let dev_pair_bytes = get_str_field(b'D');
    if !dev_pair_bytes.is_empty() {
        let mut dev_pair_str = String::from_utf8_lossy(dev_pair_bytes).into_owned();
        ireplace_all(&mut dev_pair_str, "$", ",");
        let mut dev_pairs = Vec::new();
        if !split_to_floats_delim(&dev_pair_str, &mut dev_pairs, ", ", false, 0) {
            return Err(uri_err("Invalid CSV for deviation pairs."));
        }
        if !dev_pairs.len().is_multiple_of(2) {
            return Err(uri_err("Not an even number of deviation pairs."));
        }
        for &[e, o] in dev_pairs.as_chunks::<2>().0 {
            spec.dev_pairs.push((e, o));
        }
        spec.dev_pairs.sort_by(|lhs, rhs| {
            lhs.0
                .partial_cmp(&rhs.0)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }

    let double_url_encoded_text = (info.encode_options & encode_options::NO_DEFLATE) != 0
        && (info.encode_options & encode_options::NO_BASE_X_ENCODING) != 0
        && (info.encode_options & encode_options::CSV_CHANNEL_DATA) != 0;

    let decode_text_field = |raw: &[u8]| -> String {
        if double_url_encoded_text {
            let decoded = url_decode_bytes(raw);
            match String::from_utf8(decoded) {
                Ok(s) => s,
                Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
            }
        } else {
            String::from_utf8_lossy(raw).into_owned()
        }
    };

    spec.model = decode_text_field(get_str_field(b'M'));
    spec.serial_number = decode_text_field(get_str_field(b'E'));
    spec.title = decode_text_field(get_str_field(b'O'));

    let neut_bytes = get_str_field(b'N');
    if !neut_bytes.is_empty() {
        spec.neut_sum =
            parse_int_bytes(neut_bytes).ok_or_else(|| uri_err("Failed to parse neutron count."))?;
    }

    let lt_rt_bytes = get_str_field(b'T');
    if lt_rt_bytes.is_empty() {
        return Err(uri_err("Real and Live times not given."));
    }
    let mut lt_rt_str = String::from_utf8_lossy(lt_rt_bytes).into_owned();
    ireplace_all(&mut lt_rt_str, "$", ",");
    let mut rt_lt = Vec::new();
    if !split_to_floats_delim(&lt_rt_str, &mut rt_lt, ", ", false, 0) {
        return Err(uri_err("Could not parse real and live times."));
    }
    if rt_lt.len() != 2 {
        return Err(uri_err(
            "Did not get exactly two times in Real/Live time field.",
        ));
    }
    spec.real_time = rt_lt[0];
    spec.live_time = rt_lt[1];

    let starttime_bytes = get_str_field(b'P');
    if !starttime_bytes.is_empty() {
        let starttime_str = String::from_utf8_lossy(starttime_bytes).into_owned();
        spec.start_time = time_from_string(
            starttime_str.clone(),
            DateParseEndianType::MiddleEndianFirst,
        );
        if is_special(spec.start_time) {
            return Err(uri_err(format!(
                "Invalid start time given ({starttime_str})"
            )));
        }
    }

    let gps_bytes = get_str_field(b'G');
    if !gps_bytes.is_empty() {
        let gps_str = String::from_utf8_lossy(gps_bytes);
        let parts = split(&gps_str, ",$");
        if parts.len() != 2 {
            return Err(uri_err(
                "GPS does not have exactly two comma separated doubles",
            ));
        }
        spec.latitude = parse_double(&parts[0]).ok_or_else(|| uri_err("Invalid latitude given"))?;
        spec.longitude =
            parse_double(&parts[1]).ok_or_else(|| uri_err("Invalid longitude given"))?;
    }

    let mut next_spec_info: &[u8] = &[];
    if (info.encode_options & encode_options::WAVELET_COMPRESSED) != 0 {
        let wavelet_data = if let Some(delim_pos) = find_subslice(counts_bytes, b":0A:") {
            next_spec_info = &counts_bytes[delim_pos + 4..];
            &counts_bytes[..delim_pos]
        } else {
            counts_bytes
        };

        if info.number_urls > 1 {
            spec.channel_data = wavelet_data.iter().map(|&b| u32::from(b)).collect();
        } else {
            let comp = deserialize_compressed(wavelet_data)?;
            let recon = decompress_spectrum(&comp)?;
            spec.channel_data = recon.into_iter().map(lossy_value_to_count).collect();
        }
    } else if (info.encode_options & encode_options::CSV_CHANNEL_DATA) != 0 {
        let csv_slice = if let Some(end_pos) = find_subslice(counts_bytes, b":0A:") {
            next_spec_info = &counts_bytes[end_pos + 4..];
            &counts_bytes[..end_pos]
        } else {
            counts_bytes
        };

        let mut csv_bytes = csv_slice.to_vec();
        for b in &mut csv_bytes {
            if *b == b'$' {
                *b = b',';
            }
        }
        let mut counts = Vec::new();
        if !split_to_long_longs_bytes(&csv_bytes, &mut counts) || counts.is_empty() {
            return Err(uri_err("Failed to parse CSV channel counts."));
        }
        if counts.len() > 131_072 {
            return Err(uri_err("Too many CSV channel counts."));
        }
        spec.channel_data = counts.into_iter().map(|v| v as u32).collect();
    } else {
        if counts_bytes.len() < 2 {
            return Err(uri_err("Missing binary channel data info."));
        }
        let (decoded_counts, nread) = decode_stream_vbyte(counts_bytes)?;
        spec.channel_data = decoded_counts;
        next_spec_info = &counts_bytes[nread..];

        if next_spec_info.len() > 4 {
            if !istarts_with_bytes(next_spec_info, b":0A:") {
                return Err(uri_err("Left-over bytes after channel data."));
            }
            if info.num_spectra == 0 {
                return Err(uri_err(
                    "Multiple spectra in URI when not specified as such",
                ));
            }
            next_spec_info = &next_spec_info[4..];
        }

        if next_spec_info.len() <= 4 {
            if next_spec_info.iter().all(|&b| b == 0) {
                next_spec_info = &[];
            } else {
                return Err(uri_err(format!(
                    "There were {} bytes left over after the spectral data, that were not zero.",
                    next_spec_info.len()
                )));
            }
        }
    }

    if (info.encode_options & encode_options::NO_ZERO_COMPRESS_COUNTS) == 0
        && (info.encode_options & encode_options::WAVELET_COMPRESSED) == 0
        && info.number_urls == 1
    {
        spec.channel_data = zero_compress_expand(&spec.channel_data)?;
    }

    let mut answer = vec![spec];

    if next_spec_info.len() > 1 {
        match spectrum_decode_first_url_data(next_spec_info, info, recursion_depth + 1) {
            Ok(the_rest) => answer.extend(the_rest),
            Err(e) => {
                let mut msg = e.to_string();
                const PREFIX: &str = "Error reading subsequent spectra from URI: ";
                if !msg.contains(PREFIX) {
                    msg = format!("{PREFIX}{msg}");
                }
                return Err(uri_err(msg));
            }
        }
    }

    Ok(answer)
}

/// Decodes the first (or only) URL in a spectrum URI sequence.
// Ported from: src/UriSpectrum.cpp:spectrum_decode_first_url
pub fn spectrum_decode_first_url(url: impl AsRef<[u8]>) -> Result<Vec<UrlSpectrum>> {
    let info = get_spectrum_url_info(url)?;
    if info.url_num != 0 {
        return Err(uri_err(
            "spectrum_decode_first_url: URL indicates this is not first URL",
        ));
    }
    spectrum_decode_first_url_data(&info.data, &info, 0)
}

fn spectrum_decode_not_first_url_data(info: &EncodedSpectraInfo) -> Result<Vec<u32>> {
    if info.url_num == 0 {
        return Err(uri_err(
            "spectrum_decode_not_first_url: URL indicates it is first URL",
        ));
    }
    if info.data.len() < 4 {
        return Err(uri_err("spectrum_decode_not_first_url: data too short"));
    }

    if (info.encode_options & encode_options::WAVELET_COMPRESSED) != 0 {
        Ok(info.data.iter().map(|&b| u32::from(b)).collect())
    } else if (info.encode_options & encode_options::CSV_CHANNEL_DATA) != 0 {
        let mut csv_bytes = info.data.clone();
        for b in &mut csv_bytes {
            if *b == b'$' {
                *b = b',';
            }
        }
        let mut cd_ll = Vec::new();
        if !split_to_long_longs_bytes(&csv_bytes, &mut cd_ll) {
            return Err(uri_err(
                "spectrum_decode_not_first_url: error splitting into integer channel counts",
            ));
        }
        if cd_ll.len() > 131_072 {
            return Err(uri_err(
                "spectrum_decode_not_first_url: too many channel counts",
            ));
        }
        Ok(cd_ll
            .into_iter()
            .map(|v| if v >= 0 { v as u32 } else { 0 })
            .collect())
    } else {
        let (answer, nread) = decode_stream_vbyte(&info.data)?;
        if nread != info.data.len() {
            return Err(uri_err(
                "spectrum_decode_not_first_url: Extra unrecognized information in not-first-url",
            ));
        }
        Ok(answer)
    }
}

/// Decodes channel data (or raw wavelet chunk bytes) from a continuation URL (`url_num > 0`).
// Ported from: src/UriSpectrum.cpp:spectrum_decode_not_first_url
pub fn spectrum_decode_not_first_url(url: impl AsRef<[u8]>) -> Result<Vec<u32>> {
    let info = get_spectrum_url_info(url)?;
    spectrum_decode_not_first_url_data(&info)
}

/// Decodes one or more URL-decoded spectrum URIs into [`UrlSpectrum`] records.
///
/// Handles single-spectrum single-part, single-spectrum multi-part, multi-spectrum single-part,
/// and both lossless and lossy wavelet-compressed URIs.
// Ported from: src/UriSpectrum.cpp:decode_spectrum_urls
pub fn decode_spectrum_urls<B: AsRef<[u8]>>(urls: &[B]) -> Result<Vec<UrlSpectrum>> {
    if urls.is_empty() {
        return Err(uri_err("decode_spectrum_urls: no input"));
    }

    let info = get_spectrum_url_info(&urls[0])?;
    if info.url_num != 0 {
        return Err(uri_err(
            "decode_spectrum_urls: URL indicates this is not first URL",
        ));
    }

    if urls.len() != usize::from(info.number_urls) {
        return Err(uri_err(format!(
            "decode_spectrum_urls: first URL indicates {} URL(s), but {} were passed in.",
            info.number_urls,
            urls.len()
        )));
    }

    let decode_part = |i: usize| -> Result<Vec<u32>> {
        let part_info = get_spectrum_url_info(&urls[i])?;
        if usize::from(part_info.url_num) != i
            || part_info.number_urls != info.number_urls
            || part_info.encode_options != info.encode_options
            || part_info.crc != info.crc
        {
            return Err(uri_err(format!(
                "decode_spectrum_urls: URL {i} is not the next part of the same multi-part URI."
            )));
        }
        spectrum_decode_not_first_url_data(&part_info)
    };

    let mut spec_infos = spectrum_decode_first_url_data(&info.data, &info, 0)?;

    if urls.len() > 1 && spec_infos.len() > 1 {
        return Err(uri_err(
            "decode_spectrum_urls: Multiple spectra were in first URL, but multiple URLs passed in.",
        ));
    }

    if spec_infos.is_empty() {
        return Err(uri_err("decode_spectrum_urls: no spectra in URL."));
    }

    if urls.len() == 1 {
        if spec_infos.len() > 1 {
            let (first_slice, rest) = spec_infos.split_at_mut(1);
            let first_spec = &first_slice[0];
            for spec in rest {
                if spec.model.is_empty() {
                    spec.model = first_spec.model.clone();
                }
                if spec.energy_cal_coeffs.is_empty()
                    && spec.channel_data.len() == first_spec.channel_data.len()
                {
                    spec.energy_cal_coeffs = first_spec.energy_cal_coeffs.clone();
                }
                if spec.dev_pairs.is_empty()
                    && spec.channel_data.len() == first_spec.channel_data.len()
                {
                    spec.dev_pairs = first_spec.dev_pairs.clone();
                }
                if valid_latitude(first_spec.latitude) && !valid_latitude(spec.latitude) {
                    spec.latitude = first_spec.latitude;
                }
                if valid_longitude(first_spec.longitude) && !valid_longitude(spec.longitude) {
                    spec.longitude = first_spec.longitude;
                }
            }
        }
    } else if (info.encode_options & encode_options::WAVELET_COMPRESSED) != 0 {
        let spec = &mut spec_infos[0];
        for i in 1..urls.len() {
            let more_bytes = decode_part(i)?;
            spec.channel_data.extend(more_bytes);
            if spec.channel_data.len() > 1024 * 1024 {
                return Err(uri_err("decode_spectrum_urls: wavelet data too large."));
            }
        }
        let blob: Vec<u8> = spec
            .channel_data
            .iter()
            .map(|&v| (v & 0xFF) as u8)
            .collect();
        let comp = deserialize_compressed(&blob)?;
        let recon = decompress_spectrum(&comp)?;
        spec.channel_data = recon.into_iter().map(lossy_value_to_count).collect();
    } else {
        let spec = &mut spec_infos[0];
        for i in 1..urls.len() {
            let more_counts = decode_part(i)?;
            spec.channel_data.extend(more_counts);
        }
        if (info.encode_options & encode_options::NO_ZERO_COMPRESS_COUNTS) == 0 {
            spec.channel_data = zero_compress_expand(&spec.channel_data)?;
        }
    }

    Ok(spec_infos)
}

/// Converts [`Measurement`] records into [`UrlSpectrum`] structs suitable for URI encoding.
// Ported from: src/UriSpectrum.cpp:to_url_spectra
pub fn to_url_spectra(
    specs: &[Arc<Measurement>],
    detector_model: &str,
) -> Result<Vec<UrlSpectrum>> {
    let mut det_model = detector_model.to_owned();
    let mut answer = Vec::with_capacity(specs.len());

    for spec in specs {
        if spec.num_gamma_channels() < 1 {
            return Err(uri_err(
                "to_url_spectra: invalid Measurement - no gamma spectrum",
            ));
        }

        let mut urlspec = UrlSpectrum {
            source_type: spec.source_type(),
            ..UrlSpectrum::default()
        };

        let cal = spec.energy_calibration();
        if cal.cal_type() != EnergyCalType::LowerChannelEdge
            && cal.cal_type() != EnergyCalType::InvalidEquationType
        {
            let coefs = match cal.cal_type() {
                EnergyCalType::FullRangeFraction => {
                    fullrangefraction_coef_to_polynomial(cal.coefficients(), cal.num_channels())
                }
                EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                    cal.coefficients().to_vec()
                }
                EnergyCalType::LowerChannelEdge | EnergyCalType::InvalidEquationType => Vec::new(),
            };
            urlspec.energy_cal_coeffs = coefs.into_iter().map(|c| c as f32).collect();
            urlspec.dev_pairs = cal
                .deviation_pairs()
                .iter()
                .map(|&(e, o)| (e as f32, o as f32))
                .collect();
        }

        ireplace_all(&mut det_model, ":", " ");
        urlspec.model = det_model.clone();

        let mut operator_notes = spec.title().to_owned();
        ireplace_all(&mut operator_notes, ":", " ");
        if operator_notes.len() > 60 {
            utf8_limit_str_size(&mut operator_notes, 60);
        }
        urlspec.title = operator_notes;
        urlspec.start_time = spec.start_time();

        if spec.has_gps_info() {
            urlspec.latitude = spec.latitude();
            urlspec.longitude = spec.longitude();
        }

        if spec.contained_neutron() {
            urlspec.neut_sum = float_to_i32(spec.neutron_counts_sum());
        }

        urlspec.live_time = spec.live_time() as f32;
        urlspec.real_time = spec.real_time() as f32;

        if let Some(counts) = spec.gamma_counts() {
            urlspec.channel_data = counts.iter().map(|&c| float_to_u32(c)).collect();
        }

        answer.push(urlspec);
    }

    Ok(answer)
}

/// Converts decoded [`UrlSpectrum`] records into a [`SpecFile`].
// Ported from: src/UriSpectrum.cpp:to_spec_file
pub fn to_spec_file(spec_infos: &[UrlSpectrum]) -> Result<SpecFile> {
    if spec_infos.is_empty() {
        return Err(uri_err("to_spec_file: no input UrlSpectrum."));
    }

    let mut specfile = SpecFile::new();
    specfile.set_instrument_model(&spec_infos[0].model);
    if !spec_infos[0].serial_number.is_empty() {
        specfile.set_instrument_id(&spec_infos[0].serial_number);
    }

    let mut first_cal: Option<Arc<EnergyCalibration>> = None;
    let mut measurements: Vec<Measurement> = Vec::with_capacity(spec_infos.len());

    for (spec_index, spec) in spec_infos.iter().enumerate() {
        let mut m = Measurement::new();
        m.set_source_type(spec.source_type);
        m.set_start_time(spec.start_time);
        m.set_position(spec.longitude, spec.latitude, TimePoint::ZERO);
        m.set_title(&spec.title);

        if spec.neut_sum >= 0 {
            m.set_neutron_counts(vec![f64::from(spec.neut_sum)], 0.0);
        }

        let counts: Vec<f64> = spec.channel_data.iter().map(|&v| f64::from(v)).collect();
        m.set_gamma_counts(
            Some(Arc::new(counts)),
            f64::from(spec.live_time),
            f64::from(spec.real_time),
        );

        if !spec.energy_cal_coeffs.is_empty() {
            let coefs_f64: Vec<f64> = spec.energy_cal_coeffs.iter().map(|&c| f64::from(c)).collect();
            let dev_f64: Vec<(f64, f64)> = spec
                .dev_pairs
                .iter()
                .map(|&(e, o)| (f64::from(e), f64::from(o)))
                .collect();
            let can_reuse = spec_index > 0
                && first_cal.as_ref().is_some_and(|fc| {
                    coefs_f64.as_slice() == fc.coefficients()
                        && dev_f64.as_slice() == fc.deviation_pairs()
                        && spec.channel_data.len() == fc.num_channels()
                });
            if can_reuse && let Some(fc) = &first_cal {
                m.set_energy_calibration(Arc::clone(fc))?;
            } else {
                let mut cal = EnergyCalibration::new();
                cal.set_polynomial(spec.channel_data.len(), &coefs_f64, &dev_f64)
                .map_err(|e| uri_err(format!("Energy cal given is invalid: {e}")))?;
                let cal_arc = Arc::new(cal);
                m.set_energy_calibration(Arc::clone(&cal_arc))?;

                // Backfill earlier measurements lacking a valid calibration with matching channels
                for prev in &mut measurements {
                    if !prev.energy_calibration().valid()
                        && prev.num_gamma_channels() == m.num_gamma_channels()
                    {
                        prev.set_energy_calibration(Arc::clone(&cal_arc))?;
                    }
                }
                first_cal = Some(cal_arc);
            }
        } else if let Some(fc) = &first_cal
            && spec.channel_data.len() == fc.num_channels()
        {
            m.set_energy_calibration(Arc::clone(fc))?;
        }

        measurements.push(m);
    }

    // Second pass: if any measurement still lacks a valid calibration, copy from another
    // measurement with the same number of channels.
    let valid_cals: Vec<(usize, Arc<EnergyCalibration>)> = measurements
        .iter()
        .filter(|m| m.energy_calibration().valid())
        .map(|m| (m.num_gamma_channels(), Arc::clone(m.energy_calibration())))
        .collect();

    for m in &mut measurements {
        if m.energy_calibration().valid() {
            continue;
        }
        let nchan = m.num_gamma_channels();
        if let Some((_, cal)) = valid_cals.iter().find(|(n, _)| *n == nchan) {
            m.set_energy_calibration(Arc::clone(cal))?;
        }
    }

    for m in measurements {
        specfile.add_measurement(m, false)?;
    }

    specfile.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
    Ok(specfile)
}

/// Encodes one or more [`UrlSpectrum`] measurements into one or more full URIs.
///
/// Returned URIs are URL-encoded; [`get_spectrum_url_info`] and [`decode_spectrum_urls`]
/// expect URL-decoded inputs.
// Ported from: src/UriSpectrum.cpp:url_encode_spectra
pub fn url_encode_spectra(
    measurements: &[UrlSpectrum],
    encode_options: u8,
    num_parts: usize,
) -> Result<Vec<String>> {
    let num_spectra = measurements.len();
    if num_spectra == 0 {
        return Err(uri_err("url_encode_spectra: no measurements passed in."));
    }
    if num_spectra > 9 {
        return Err(uri_err(
            "url_encode_spectra: to many measurements passed in.",
        ));
    }

    let allowed_bits = encode_options::NO_DEFLATE
        | encode_options::NO_BASE_X_ENCODING
        | encode_options::CSV_CHANNEL_DATA
        | encode_options::NO_ZERO_COMPRESS_COUNTS
        | encode_options::USE_URL_SAFE_BASE64
        | encode_options::AS_MAIL_TO_URI;
    if (encode_options & !allowed_bits) != 0 {
        return Err(uri_err(
            "url_encode_spectra: invalid option passed in - see EncodeOptions.",
        ));
    }

    if (encode_options & encode_options::NO_BASE_X_ENCODING) != 0
        && (encode_options & encode_options::USE_URL_SAFE_BASE64) != 0
    {
        return Err(uri_err(
            "url_encode_spectra: invalid option passed in - cant specify NoBaseXEncoding and UseUrlSafeBase64.",
        ));
    }

    let use_deflate = (encode_options & encode_options::NO_DEFLATE) == 0;
    let use_base_x_encoding = (encode_options & encode_options::NO_BASE_X_ENCODING) == 0;
    let use_url_safe_base64 = (encode_options & encode_options::USE_URL_SAFE_BASE64) != 0;
    let use_mailto = (encode_options & encode_options::AS_MAIL_TO_URI) != 0;

    let make_url_start = |url_num: usize, parts: usize| -> String {
        let mut url_start = if use_mailto {
            let title_postfix = if parts > 1 {
                format!("%20{url_num}-{parts}")
            } else {
                String::new()
            };
            format!(
                "mailto:user@example.com?subject=spectrum{title_postfix}&body=Spectrum%20URI%0D%0Araddata://G0/"
            )
        } else {
            String::from("RADDATA://G0/")
        };

        let used_options = encode_options & !encode_options::AS_MAIL_TO_URI;
        let more_sig_char = SM_HEX_DIGITS[((used_options >> 4) & 0x0F) as usize] as char;
        let less_sig_char = SM_HEX_DIGITS[(used_options & 0x0F) as usize] as char;

        if more_sig_char != '0' {
            url_start.push(more_sig_char);
        }
        url_start.push(less_sig_char);
        url_start.push_str(&(parts - 1).to_string());
        url_start.push_str(&url_num.max(num_spectra - 1).to_string());
        url_start.push('/');
        url_start
    };

    if num_spectra == 1 {
        let trial_urls = url_encode_spectrum(&measurements[0], encode_options, num_parts, 0)?;

        let crc16 = if trial_urls.len() > 1 {
            let mut total_url = Vec::new();
            for v in &trial_urls {
                total_url.extend_from_slice(&url_decode_bytes(v));
            }
            let crc = calc_crc16_arc(&total_url);
            format!("{crc}/")
        } else {
            String::new()
        };

        let mut urls = Vec::with_capacity(trial_urls.len());
        for (url_num, part) in trial_urls.iter().enumerate() {
            let mut url = make_url_start(url_num, num_parts);
            url.push_str(&crc16);
            if use_mailto {
                url.push_str(&email_encode(part));
            } else {
                url.push_str(&String::from_utf8_lossy(part));
            }
            urls.push(url);
        }
        Ok(urls)
    } else {
        let mut combined = Vec::new();
        let m0 = &measurements[0];

        for (meas_num, m) in measurements.iter().enumerate() {
            let mut skip = skip_for_encoding::ENCODING;
            if meas_num > 0 {
                skip |= skip_for_encoding::DETECTOR_MODEL;
                if m.energy_cal_coeffs == m0.energy_cal_coeffs && m.dev_pairs == m0.dev_pairs {
                    skip |= skip_for_encoding::ENERGY_CAL;
                }
                if m.latitude == m0.latitude && m.longitude == m0.longitude {
                    skip |= skip_for_encoding::GPS;
                }
                if m.title == m0.title {
                    skip |= skip_for_encoding::TITLE;
                }
            }

            let spec_url = url_encode_spectrum(m, encode_options, 1, skip)?;
            if meas_num > 0 {
                combined.extend_from_slice(b":0A:");
            }
            if let Some(first) = spec_url.first() {
                combined.extend_from_slice(first);
            }
        }

        if use_deflate {
            combined = deflate_compress(&combined)?;
        }

        if use_base_x_encoding {
            if use_url_safe_base64 {
                combined = base64url_encode(&combined, false).into_bytes();
            } else {
                combined = base45_encode(&combined).into_bytes();
            }
        }

        let mut encoded = url_encode(&combined);
        if use_mailto {
            encoded = email_encode(&encoded);
        }

        let mut url = make_url_start(0, 1);
        url.push_str(&encoded);
        Ok(vec![url])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_rel(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol * a.abs().max(b.abs())
    }

    fn assert_equalish(orig: &UrlSpectrum, decoded: &UrlSpectrum) {
        assert_eq!(orig.source_type, decoded.source_type);
        assert_eq!(
            orig.energy_cal_coeffs.len(),
            decoded.energy_cal_coeffs.len()
        );
        for (&a, &b) in orig
            .energy_cal_coeffs
            .iter()
            .zip(decoded.energy_cal_coeffs.iter())
        {
            assert!(approx_rel(f64::from(a), f64::from(b), 0.0001));
        }
        assert_eq!(orig.dev_pairs.len(), decoded.dev_pairs.len());
        for (&(a1, a2), &(b1, b2)) in orig.dev_pairs.iter().zip(decoded.dev_pairs.iter()) {
            assert!(approx_rel(f64::from(a1), f64::from(b1), 0.0001));
            assert!(approx_rel(f64::from(a2), f64::from(b2), 0.0001));
        }
        assert_eq!(orig.model, decoded.model);
        assert_eq!(orig.title, decoded.title);
        let tdiff = orig.start_time.as_micros() - decoded.start_time.as_micros();
        assert!(tdiff.abs() < 2_000_000);
        assert!(approx_rel(orig.latitude, decoded.latitude, 0.0001));
        assert!(approx_rel(orig.longitude, decoded.longitude, 0.0001));
        assert_eq!(orig.neut_sum, decoded.neut_sum);
        assert!(approx_rel(
            f64::from(orig.live_time),
            f64::from(decoded.live_time),
            0.0001
        ));
        assert!(approx_rel(
            f64::from(orig.real_time),
            f64::from(decoded.real_time),
            0.0001
        ));
        assert_eq!(orig.channel_data, decoded.channel_data);
    }

    fn sample_spec() -> UrlSpectrum {
        UrlSpectrum {
            source_type: SourceType::Foreground,
            energy_cal_coeffs: vec![0.0, 3.0],
            dev_pairs: vec![(0.0, 0.0), (2.0, 1.0)],
            model: "Identi".to_owned(),
            serial_number: String::new(),
            title: "My Title".to_owned(),
            start_time: time_from_string(
                "2015-05-16T05:50:06".to_owned(),
                DateParseEndianType::MiddleEndianFirst,
            ),
            latitude: 37.675911,
            longitude: -121.758858,
            neut_sum: 100,
            live_time: 300.0,
            real_time: 301.1,
            channel_data: vec![0, 10, 30, 80, 99, 3_421_231, 323, 0, 0, 0, 341_134, 1, 1, 1],
        }
    }

    #[test]
    fn deflate_known_vector_and_roundtrip() {
        let compressed: [u8; 54] = [
            0x78, 0x9c, 0x0b, 0x2e, 0x48, 0x4d, 0x0e, 0x2d, 0xc9, 0xcc, 0x29, 0x56, 0xc8, 0xcc,
            0x2d, 0xc8, 0x49, 0xcd, 0x4d, 0xcd, 0x2b, 0x29, 0x56, 0x28, 0x06, 0x0a, 0x96, 0x14,
            0x95, 0xe6, 0x2a, 0x84, 0x06, 0x79, 0x2a, 0x24, 0xe6, 0xa5, 0x28, 0x04, 0x06, 0x29,
            0x24, 0xe7, 0xa7, 0xa4, 0x16, 0xeb, 0x01, 0x00, 0xab, 0x78, 0x11, 0x10,
        ];
        let decompressed = deflate_decompress(&compressed);
        assert!(decompressed.is_ok());
        if let Ok(bytes) = decompressed {
            assert_eq!(bytes, b"SpecUtils implements spectrum URI and QR codes.");
        }

        let payload: Vec<u8> = (0u32..1024).map(|i| ((i * 73 + 19) % 256) as u8).collect();
        let enc = deflate_compress(&payload);
        assert!(enc.is_ok());
        if let Ok(c) = enc {
            let dec = deflate_decompress(&c);
            assert!(dec.is_ok());
            if let Ok(d) = dec {
                assert_eq!(d, payload);
            }
        }
    }

    #[test]
    fn crc16_arc_known_vectors() {
        let known: &[(&[u8], u16)] = &[
            (b"", 0),
            (b"1", 54_465),
            (b"123456", 10_724),
            (b"Example", 10_323),
            (b"\n\t\x12", 24_486),
            (b"\xCE\xBC", 53_589),
            (b"\xCF\x87\xC2\xB2", 10_334),
            (b"\x01\x02\x03\x04", 4_001),
            (b" Some other val ", 29_802),
            (b"123456789", 47_933),
            (
                b"\x88\x98\x47\x6f\x1c\xb7\x2b\xc5\xb2\x77\x77\x52\x69\xfc\xbd\x81\x1d\x25\xcb\x56\x72\x06\x7e\x7f\xf5",
                5_705,
            ),
            (b"\x00", 0),
            (b"\x03", 320),
            (b"\xab", 48_961),
            (b"\xcb", 38_721),
        ];
        for &(input, expected) in known {
            assert_eq!(calc_crc16_arc(input), expected);
        }
    }

    #[test]
    fn base45_rfc_and_edge_cases() {
        assert_eq!(base45_encode([65u8, 66]), "BB8");
        assert_eq!(base45_encode(b"Hello!!"), "%69 VD92EX0");
        assert_eq!(base45_encode(b"base-45"), "UJCLQE7W581");
        assert_eq!(base45_decode("QED8WEX0").ok(), Some(b"ietf!".to_vec()));
        assert!(base45_decode("=~QED8WEX0").is_err());
        assert!(base45_decode("A").is_err());
        assert!(base45_decode("AAAA").is_err());
        assert!(base45_decode("GGW").is_err());

        assert_eq!(base45_encode([0x80u8, 0x80]), "1BG");
        assert_eq!(base45_encode([0x80u8, 0x80, 0x80]), "1BG%2");
        assert_eq!(base45_encode([0x8Fu8, 0x80, 0x8F]), "G6I83");
        assert_eq!(base45_encode([0x8Fu8, 0x80, 0x8F, 0xF0]), "G6I%8I");
        assert_eq!(base45_encode([0x01u8, 0xFF]), "GB0");
        assert_eq!(base45_encode([0xAAu8, 0xFF]), "ZRL");

        for b in 0u8..=255 {
            let input = [b, b];
            let enc = base45_encode(input);
            assert_eq!(enc.len(), 3);
            assert_eq!(base45_decode(&enc).ok(), Some(input.to_vec()));
        }
    }

    #[test]
    fn base64url_roundtrip() {
        assert_eq!(base64url_encode("HelloWorld", true), "SGVsbG9Xb3JsZA==");
        assert_eq!(base64url_encode("HelloWorld", false), "SGVsbG9Xb3JsZA");
        assert_eq!(base64url_encode("0/?", false), "MC8_");
        assert_eq!(base64url_encode("0/?/\\}{_=+,", false), "MC8_L1x9e189Kyw");
        assert_eq!(base64url_encode("", false), "");
        assert_eq!(base64url_decode("MTIzNDU"), b"12345");

        for b in 0u8..=255 {
            let input = [b, b, b];
            let enc = base64url_encode(input, false);
            assert_eq!(enc.len(), 4);
            assert_eq!(base64url_decode(&enc), input);
        }
    }

    #[test]
    fn percent_and_email_encoding() {
        let orig = "Why dids a?!Three % did^!`?";
        let expected = "Why%20dids%20a%3F!Three%20%25%20did%5E!%60%3F";
        let enc = url_encode(orig);
        assert_eq!(enc, expected);
        assert_eq!(url_decode(&enc), orig);

        let email_orig = "What Does %@;mean<> |";
        let email_expected = "What Does %25@%3Bmean<> |";
        let email_enc = email_encode(email_orig);
        assert_eq!(email_enc, email_expected);
        assert_eq!(url_decode(&email_enc), email_orig);
    }

    #[test]
    fn stream_vbyte_known_and_errors() {
        let counts: Vec<u32> = vec![
            0, 6, 38, 108, 156, 169, 219, 247, 243, 282, 307, 313, 318, 308, 295, 286, 269,
            100_000, 17_000_000,
        ];
        let enc = encode_stream_vbyte(&counts);
        assert!(enc.is_ok());
        if let Ok(bytes) = enc {
            let dec = decode_stream_vbyte(&bytes);
            assert!(dec.is_ok());
            if let Ok((vals, nread)) = dec {
                assert_eq!(nread, bytes.len());
                assert_eq!(vals, counts);
            }
            assert!(decode_stream_vbyte(&bytes[..bytes.len() - 1]).is_err());
            let mut bad = bytes;
            bad[0] = bad[0].wrapping_add(1);
            assert!(decode_stream_vbyte(&bad).is_err());
        }

        // StreamVByte exact reference vector (test_1 from C++ test_uri_spectrum.cpp)
        let ref_counts: [u32; 30] = [
            0, 6, 38, 108, 156, 169, 219, 247, 243, 282, 307, 313, 318, 308, 295, 286, 269, 232,
            214, 222, 212, 206, 188, 196, 213, 296, 411, 428, 331, 206,
        ];
        if let Ok(enc) = encode_stream_vbyte(&ref_counts) {
            assert_eq!(enc[0], 30);
            assert_eq!(enc[1], 0);
            assert_eq!(&enc[2..9], &[0, 0, 84, 85, 1, 0, 84]);
            if let Ok((dec, nread)) = decode_stream_vbyte(&enc) {
                assert_eq!(nread, enc.len());
                assert_eq!(dec, ref_counts);
            }
        }
    }

    #[test]
    fn raw_deflate_android_spaces_and_conversions() {
        use flate2::write::DeflateEncoder;

        // Raw DEFLATE roundtrip + max_out_size decompression-bomb protection
        let plain = b"SpecUtils raw deflate test payload repeated repeated repeated repeated!";
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        assert!(enc.write_all(plain).is_ok());
        if let Ok(raw_bytes) = enc.finish() {
            assert_eq!(
                raw_deflate_decompress(&raw_bytes, 1024).ok().as_deref(),
                Some(plain.as_slice())
            );
            assert!(raw_deflate_decompress(&raw_bytes, 10).is_err());
        }

        // Android trailing-space tolerance on base45 URI
        let spec = sample_spec();
        if let Ok(urls) = url_encode_spectra(std::slice::from_ref(&spec), 0x00, 1) {
            let mut decoded_url = url_decode_bytes(&urls[0]);
            decoded_url.push(b' ');
            assert!(decode_spectrum_urls(&[decoded_url.clone()]).is_ok());
            decoded_url.push(b' ');
            assert!(decode_spectrum_urls(&[decoded_url]).is_ok());
        }

        // to_url_spectra (FRF -> polynomial + colon sanitization) & to_spec_file backfill
        let mut m0 = Measurement::new();
        m0.set_title("Note:With:Colons");
        m0.set_gamma_counts(Some(Arc::new(vec![1.0, 2.0, 3.0, 4.0])), 10.0, 11.0);
        let mut frf_cal = EnergyCalibration::new();
        assert!(
            frf_cal
                .set_full_range_fraction(4, &[0.0, 1000.0], &[])
                .is_ok()
        );
        assert!(m0.set_energy_calibration(Arc::new(frf_cal)).is_ok());

        let url_specs = to_url_spectra(&[Arc::new(m0)], "Det:Model");
        assert!(url_specs.is_ok());
        if let Ok(us) = url_specs {
            assert_eq!(us[0].model, "Det Model");
            assert_eq!(us[0].title, "Note With Colons");
            assert_eq!(us[0].energy_cal_coeffs.len(), 2);
            assert!(approx_rel(
                f64::from(us[0].energy_cal_coeffs[1]),
                250.0,
                1e-4
            ));
        }

        // Backfill energy cal when second spectrum has cal and first does not
        let mut s0 = sample_spec();
        s0.energy_cal_coeffs.clear();
        s0.dev_pairs.clear();
        let s1 = sample_spec();
        let sf = to_spec_file(&[s0, s1]);
        assert!(sf.is_ok());
        if let Ok(sf) = sf {
            assert_eq!(sf.num_measurements(), 2);
            assert!(sf.measurements()[0].energy_calibration().valid());
            assert!(sf.measurements()[1].energy_calibration().valid());
        }
    }

    #[test]
    fn encode_options_all_combinations() {
        let spec = sample_spec();
        let opts = [
            0x00,
            encode_options::NO_DEFLATE,
            encode_options::NO_BASE_X_ENCODING,
            encode_options::CSV_CHANNEL_DATA,
            encode_options::NO_ZERO_COMPRESS_COUNTS,
            encode_options::NO_ZERO_COMPRESS_COUNTS | encode_options::CSV_CHANNEL_DATA,
            encode_options::NO_DEFLATE | encode_options::NO_BASE_X_ENCODING,
            encode_options::NO_DEFLATE
                | encode_options::NO_BASE_X_ENCODING
                | encode_options::CSV_CHANNEL_DATA,
            encode_options::NO_DEFLATE
                | encode_options::NO_BASE_X_ENCODING
                | encode_options::CSV_CHANNEL_DATA
                | encode_options::NO_ZERO_COMPRESS_COUNTS,
            encode_options::USE_URL_SAFE_BASE64,
            encode_options::NO_DEFLATE | encode_options::USE_URL_SAFE_BASE64,
            encode_options::CSV_CHANNEL_DATA | encode_options::USE_URL_SAFE_BASE64,
            encode_options::NO_ZERO_COMPRESS_COUNTS
                | encode_options::CSV_CHANNEL_DATA
                | encode_options::USE_URL_SAFE_BASE64,
            encode_options::AS_MAIL_TO_URI,
            encode_options::AS_MAIL_TO_URI | encode_options::USE_URL_SAFE_BASE64,
        ];

        for &opt in &opts {
            let encoded = url_encode_spectra(std::slice::from_ref(&spec), opt, 1);
            assert!(encoded.is_ok(), "encode failed for opt {opt:#x}");
            let Ok(encoded) = encoded else { continue };
            assert_eq!(encoded.len(), 1);

            let mut uri_bytes = encoded[0].as_bytes().to_vec();
            if (opt & encode_options::AS_MAIL_TO_URI) != 0 {
                let pos = find_subslice(&uri_bytes, b"raddata://")
                    .or_else(|| find_subslice(&uri_bytes, b"RADDATA://"));
                assert!(pos.is_some());
                if let Some(p) = pos {
                    uri_bytes = url_decode_bytes(&uri_bytes[p..]);
                }
            }
            let decoded_uri = url_decode_bytes(&uri_bytes);
            let decoded = decode_spectrum_urls(&[decoded_uri]);
            assert!(decoded.is_ok(), "decode failed for opt {opt:#x}");
            if let Ok(decoded) = decoded {
                assert_eq!(decoded.len(), 1);
                assert_equalish(&spec, &decoded[0]);
            }
        }
    }

    #[test]
    fn non_ascii_and_percent_plus_strings() {
        let mut spec = UrlSpectrum {
            source_type: SourceType::Foreground,
            model: "Identiøラ\u{0123}".to_owned(),
            title: "My:Titleラ A\u{0123}".to_owned(),
            live_time: 300.0,
            real_time: 301.1,
            channel_data: vec![0, 10, 30, 80, 99, 3_421_231, 323, 0, 0, 0, 341_134, 1, 1, 1],
            ..UrlSpectrum::default()
        };
        let opts = [
            0x00,
            encode_options::NO_DEFLATE
                | encode_options::NO_BASE_X_ENCODING
                | encode_options::CSV_CHANNEL_DATA,
        ];
        for &opt in &opts {
            let enc = url_encode_spectra(std::slice::from_ref(&spec), opt, 1);
            assert!(enc.is_ok(), "failed non-ascii encode opt {opt:#x}");
            if let Ok(enc) = enc {
                let dec = decode_spectrum_urls(&[url_decode_bytes(&enc[0])]);
                assert!(dec.is_ok(), "failed non-ascii decode opt {opt:#x}");
                if let Ok(dec) = dec {
                    assert_equalish(&spec, &dec[0]);
                }
            }
        }

        spec.model = "Det+X %41".to_owned();
        spec.serial_number = "SN+1%42".to_owned();
        spec.title = "A+B 25% %20x".to_owned();
        let opts2 = [
            0x00,
            encode_options::NO_DEFLATE | encode_options::NO_BASE_X_ENCODING,
            encode_options::NO_DEFLATE
                | encode_options::NO_BASE_X_ENCODING
                | encode_options::CSV_CHANNEL_DATA,
            encode_options::NO_DEFLATE
                | encode_options::NO_BASE_X_ENCODING
                | encode_options::CSV_CHANNEL_DATA
                | encode_options::NO_ZERO_COMPRESS_COUNTS,
        ];
        for &opt in &opts2 {
            let enc = url_encode_spectra(std::slice::from_ref(&spec), opt, 1);
            assert!(enc.is_ok(), "failed percent/plus encode opt {opt:#x}");
            if let Ok(enc) = enc {
                let dec = decode_spectrum_urls(&[url_decode_bytes(&enc[0])]);
                assert!(dec.is_ok(), "failed percent/plus decode opt {opt:#x}");
                if let Ok(dec) = dec {
                    assert_eq!(dec[0].model, spec.model);
                    assert_eq!(dec[0].serial_number, spec.serial_number);
                    assert_eq!(dec[0].title, spec.title);
                }
            }
        }
    }

    #[test]
    fn multi_uri_and_two_spectrum() {
        let mut spec = sample_spec();
        spec.energy_cal_coeffs = vec![0.0, 0.125];
        spec.dev_pairs.clear();
        spec.model = "HPGe".to_owned();
        spec.title = "A wonky spectrum".to_owned();
        spec.channel_data = (0u32..4096).collect();

        let encoded = url_encode_spectra(std::slice::from_ref(&spec), 0, 9);
        assert!(encoded.is_ok());
        if let Ok(enc) = encoded {
            assert_eq!(enc.len(), 9);
            let urls: Vec<Vec<u8>> = enc.iter().map(url_decode_bytes).collect();
            let decoded = decode_spectrum_urls(&urls);
            assert!(decoded.is_ok());
            if let Ok(dec) = decoded {
                assert_eq!(dec.len(), 1);
                assert_equalish(&spec, &dec[0]);
            }
        }

        // Two spectra in one URL
        let mut fore = sample_spec();
        fore.channel_data = vec![
            0, 10, 30, 80, 99, 3_421_231, 323, 0, 0, 0, 0, 1, 0, 341_134, 1, 1, 1,
        ];
        let back = UrlSpectrum {
            live_time: 100.0,
            real_time: 100.0,
            channel_data: vec![0, 8, 4, 7, 7, 90, 255, 13, 1, 0, 1, 15, 2, 2, 2, 1, 0],
            neut_sum: 5,
            source_type: SourceType::Background,
            model: "Identi".to_owned(),
            start_time: time_from_string(
                "2015-05-16T04:45:06".to_owned(),
                DateParseEndianType::MiddleEndianFirst,
            ),
            ..UrlSpectrum::default()
        };
        let encoded = url_encode_spectra(&[fore.clone(), back.clone()], 0, 1);
        assert!(encoded.is_ok());
        if let Ok(enc) = encoded {
            assert_eq!(enc.len(), 1);
            let decoded = decode_spectrum_urls(&[url_decode_bytes(&enc[0])]);
            assert!(decoded.is_ok());
            if let Ok(dec) = decoded {
                assert_eq!(dec.len(), 2);
                let mut expected_back = back;
                expected_back.energy_cal_coeffs = fore.energy_cal_coeffs.clone();
                expected_back.dev_pairs = fore.dev_pairs.clone();
                expected_back.latitude = fore.latitude;
                expected_back.longitude = fore.longitude;
                assert_equalish(&fore, &dec[0]);
                assert_equalish(&expected_back, &dec[1]);
            }
        }
    }

    #[test]
    fn reference_uri_from_spec_and_under_declared() {
        let test_uri = concat!(
            "RADDATA://G0/0001/",
            "NCFN%3AP5QDITA9S22DU%2BAR83UPVNPEUM4DAT7%2F-LNGMY0J%245FEQQM96%2F89UQ2AGADI1CKO159TPP%2F-KAGP98A",
            "670Y120KL-G8Z*BUPOK24%20I3%2FDLQ43Q80%3A-HGZOL53684%2BNK*5UEQC7MUIN6OGJO5DIA7.UJSFW*%24K%25PA%2B",
            "WQVW6VORRUD4NA4BRRXEHVET3MN4N9-7A0E%24TCJNQS.CSF6GBDF2IW4R2NM0XLVJ93*SHDT-%2B6IYEJ%2FVEQEMY5%2BO",
            "JZ%24981LCZ6JNJX572M5W%3APCF4WALGUNZ68D9H*4KKPF2C8%3ASISE6XK3C80%25NO4BFI%24R338%20*7WIK%24PKEFL",
            ".52.%24TJC7A6WMIJ%3A%20F3LR%3A-9EKI9X40AK%20DMJUD%3AQADQ33398HTAI79JA-GJ7GTNRV6%3AAF%2F1QKSAVBK*",
            "1--1ZKSXHT4%2FL7V0GLS%247FT2J5%2F80%3AM-UP-H0BDOY5B8RAO93%2B%2FGWCCB40%2FY1MWB%25CFSRQLOAU7MC5U8",
            "CRLETG8TG%3ANRSNX.D5CW%2BBREW5%202NBU7T*D6LMM2C318%258TLTH%2B1AKDSUAR4.SCIJ3KOVTV%2FXBWPTTHH1051",
            "3FC5C%3A1SJJMO%3AONLTEN2%2F8PJWHW2ANYHR%204PJPYZCYPT2*SGM1%25-5T7WC6DY2IF4KUCRF9DC%25N-XK-IT64N%",
            "24QBO4L%3AQNIY08%259ZMLN%25O9ECUB8FAD%24%25K2W9AZ1HPNZQTIXQWYCDXGB73D%24A5WBBK8%2BW5DXQ0HKFM83T9",
            "Y.2XDQRQLZY6YVLPMTAWQ0%20BF%24G0G8YVB9SA%2FETAWQCEF%3AK2UPD7K0%25735260ZHCACFCMDF3%20DD-TORWAILL",
            "8-R%25UACOSGWA171U47%3ATEGMARNAMU4.M0.7L*45C660A6SJ58DOA82CY4VGOE%25GMXR.XH.253B1..DFU5%24XGLJK%",
            "25%25D9%2B2ILG8%24HS6C%2F*ARO07A5ILII534VBKLM0KGHNCBLSON0%2BN0V36R%3A9%2BHIR43ARHZA63QUCJHGEP%2B",
            "SSQ%250054GF26UP%20%3AJN%2FH0LO8G4J.1OM5LBM26WNG98EAJEUTEH3L51UO07WCTC4WE%24I4E%2FJEKOY%208%24FA",
            "VJ36FWWSURW8%20%2BO6%2FSF5A0-VRQ7%2FATF0QIE9O25WC8%25UE2%24AYTPI9L%3AWLLDSPCCL020LUJFTJ3T-8A%201",
            "4L28I%3ANO%2BDJMK%2FVPA5C-MQ9BDIQP%2B3E3LB5XL1ISQCPOYF2%25VXIGCN8%24CS%2528DOSTBVKASIENW19BIQ501",
            "Z1W%2FWK%207U1TL%3AAU%25GV6%201*D8LZ4ISLI2B1-B68G%2FXMQTK*26%2FAU%24GMHRPV0K5Q7X%2BD%24GMN2SM2E%",
            "256S4WF7AP5.M%24*JNP715S4LN2%3AN1%2BD0-PSKRIQBR%247%25*RLJPWW5426317BODJDS9%24Q18W7WE6%20B*DD2ON",
            "W4B3DI4GPJ4IL%2439QBE-DFGA28BP2TEVTT9TU7MI2R0%3A8-I5SV11X07L4V4NVB6FQPQ9DNO1BKUMKKQV0TIJ-MQGT8FN",
            "M%3AKTC49%2F8QSF7%3A3I%25%2446NKSY8JI4SABXDHE6PC6AQC3JLHAAP0IFD8FH1WMGCO-HUL2XE4ASAV2IN%2BBH.T18",
            "2N73ZB7UP7DPN%2F.4%20RQOYG.OUYT25V46APOQFG.4RTU61KZC7B%20T%25MK%25.2O-DOF21YG809MMS3F6HAV0H8%2BE",
            "99NU05M%3AMF1ROGTJ6-LK-Q-H8P%20OFI7O2H1HB0%3A4N43H*G636H7D9Z8D5A%24KHK%2F6YKI5Z9%2B241R47VA%25X7",
            "FHORA0B%246P%244%2B3SB2I.RPBNL0*ERPMQSU83N4WDO%20S5SP%2FJG-27ZKN*X471LT*HI%2FH%20%25CBE4YV3U8MLP",
            "KUCA-%20R9XJ%2FY7ILHTUO7ZE%2BDPD%2BJ%3AG1*LA%20BNPJ4V%3A7FFI%2BBIPZI9EM-7MSZI1G8M.I37VAG1F9C%3AQ",
            "ONZIF4O46TO9ILYU2%20G%24GJ8F8RA8SA8PFU92PZP8*X5%2F-OBNL08QK5CTS89%24UT633CGH-C%25ZPRI4LIS%2B%2FQ",
            "T*0MT9M8WVBT3ZD%25%25REN0I%2BCMCV4DOZ32BDG3HICVV22J%3AX0FJ1E9WAZCD-2LYO.P9X8PD1TNKO%2FW1"
        );

        let dec_url = url_decode_bytes(test_uri);
        let info = get_spectrum_url_info(&dec_url);
        assert!(info.is_ok());
        if let Ok(info) = info {
            assert_eq!(info.encode_options, 0);
            assert_eq!(info.num_spectra, 2);
            assert_eq!(info.url_num, 0);
            assert_eq!(info.number_urls, 1);
            assert_eq!(info.crc, 0);
        }

        let decoded = decode_spectrum_urls(&[dec_url]);
        assert!(decoded.is_ok());
        if let Ok(dec) = decoded {
            assert_eq!(dec.len(), 2);
            assert_eq!(dec[0].model, "Some Model");
            assert_eq!(dec[0].channel_data.len(), 1024);
            assert_eq!(dec[1].channel_data.len(), 1024);
            let sf = to_spec_file(&dec);
            assert!(sf.is_ok());
            if let Ok(sf) = sf {
                assert_eq!(sf.num_measurements(), 2);
                assert!(approx_rel(
                    sf.measurements()[0].gamma_count_sum(),
                    67_771.0,
                    1e-5
                ));
                assert!(approx_rel(
                    sf.measurements()[1].gamma_count_sum(),
                    35_501.0,
                    1e-5
                ));
            }
        }

        // Under-declared legacy URI (header declares 1 spectrum, payload holds 2)
        let under_uri = concat!(
            "RADDATA://G0/000/",
            "NCF10R4PBITA%2F53BAQK6QCKJ%2FHJ%25KRVXNI1UGJADK8%25%2B5ZWRG0FHC1-KB4FH%2549U*K%2564KOK.%24M5%20I*V4W",
            "83CYIL699JCD9I5LGBJ2QJ9%2B-1A0P2QG.V85IO6N2%3APG2D6K12YY6KAI%2FPEO9JH%25S8VIL%2FJO9WE%2F7P2G-.Q-X5-%",
            "2FQSJLD%3A58OH5KTHT5G%24L*%2FEY8TQAUS4FI%2F2J-KIJNBGB%2BZB7.8EAA*F5OSV6PNE4RT%3A6UW9VNRM3DRWFFPN*3W9",
            "HGZ%24962C6YOEAIXMK-41SY7UKUO5U%2B%258-NBXUV3%3A05MOR3T3CIDBQN3N1%3A9618V8TLRJE0CDJV%25BQ6CO1YS2DRUF",
            "WEWVJL3F06UA8OL8--7ADFP%25GU1K%3ANUTBRLTJMVV%24LPH5Q%3A%257RIFEORDHHKWRQ7V63IAT3TO7IIFJIR0JV205%2F5I",
            "SNRM6O2GOI3S%2B.K6JATIKW0QG2KK5WO3U%24*J%2FXRF2TNFGSCU%257W8%2FMK%20F-V5K4NV%2FPDZ9%2BRB8RJNFC%25C63",
            "%3A5%3A%2FQAH3EWH%24TCXXLJC0.JJP4LMXQ%2BWUF%24IR2W%3A-ISRCS1LL-C3%3A3HKD1QCI3E3IK80GOFU7*IKJEZL84L9N",
            "GVQQIYI2303.Q8TJ269H9WGXZG-Q00-P%25R0KTBD84LLSFI7RIRP.EA%20E75J9B5WN5N9P%254HKWPKV3%3A%20DD%20OR-K3F",
            "12668FH%255B%24VG-Z8JCA%2FLNFQ0XHRUHHZMIS84TNC6WL195Q*P1VA*SRRRR9DAAA6%20GHUO6VEJ6AJM.GDNS%2537DL43C",
            "C7J2CZ5V1L%2BFJSD0LUJ5DDCN2%2B7M6QC%2BC7B*5%25835NEFVFG47.5N%24K5G8COLG%2BVTM46D%2BMKSPG%2FI%2569D%2",
            "5QVKRTJTZGP6%25UPJ1BOP.M9FBCB%2043YE%2FNL42JOO3%3AOK%2B92ARHD%2065Q6D%24LD%20MCABM%2F5Z%2BM48JAC4QOD",
            "WMDN4E.VVKPN4I7PQMW*HK.BIDD7D0RA3FQBH%2FGB36D23PKBOYVE.L8R8SJUFBI3JU5%245Y0PE7NYHIW*MG3PDWA3PL68SV68",
            "%2B%2BIWWFDJK%258M79J7%2BU73M%20YIW05Z9BNQ8%20KOX6W.F6ODVEZOWR7RPNS9V1OQQ4H%241CG1FN*RZN9R*B%200V7H0",
            "ER6Y022IOTQ7%24VOQ534OORQ7%3A7HD74NUGKIUANHM65D6F5%242%20%2B13HP%2FPGY74SDBH7HTSTF%3AGJ7NBLV19V3WR7.",
            "R*3W838MAWCWU.%2BHJ5JVQVWQHQ3E.*N16QD%20UB0KS3VVJPO2LA2KN%2B71VS%20-TVO4J7NYJMLCRBJSDIIULU1N3J%2F3TZ",
            "RT9NX%2BQP6KTWNYQMOLIZ%3AM05JYO515J%2F2Q%2FID%3A.S%24*LL-PU7J-DT%24%3A5KOJTK57XDZPD.%2BQ%2F2NROVBZ95",
            "VNU9QHLV84R%3A3F3BG8%3A1BHOK9M-9SX%24EY2BZB5X%20D%3A-0Z%204WJVY.UD%24U3UA*NN%3AY2*%249%3AVE*3POC1Q%3",
            "A5LXU6%2BI6INX%2009D51HEIXKZXC-T8.%2F4P3A6KAOG6D44PF87.9967LUGEHHROKX%2F53%2F62IN.31L6AGGGV%24FM%254",
            "7KTQSAOZF5052%25EBIR%25%2FNEF4%24RGZ%25R%2FX7E%2BJYDOGLTFVFD%2BN%24%209.JL%25ZTBU4L%24GUWI7C0GST%25X",
            "H%20K35JD3%24KB58Z%24CZRUCE8Q7PKZ6VLKFJ82%2FAE*4PN88T01%206R%2F1%2BLRTM8DZUOV02PM1L17WM5KLNUDA%2BILY",
            "K%2B%2BGR72OR5KNJE*1-NL5%20199B8M42JC-I0%2BNVJ473KHK%24P.ADM212C1.R8*JODMJT96Q9HEJK.8GEC9OKI%20J44GK",
            "AK2FHDZKBB4R%2F18%3AY8R738X5%20ZHP%25P%2FL93EO*21%20*FG0HYOJGYB0N0OWD5H3KB7XI9RZHP04CMB9JA%3A-A9%2BU",
            "XPM.A7A%25HBVD%20YQG%2BVL-NV29QIRPXUFI9R8MFA9DQEL%3AMQ-8EX2%2FHHLS2UNLLT74934VO9X50BPMF12414VO9*L10S",
            "QL9ZS6%2F%2F8KA2ZHB6PQ45WZ%25RB0P"
        );
        let decoded2 = decode_spectrum_urls(&[url_decode_bytes(under_uri)]);
        assert!(decoded2.is_ok());
        if let Ok(dec) = decoded2 {
            assert_eq!(dec.len(), 2);
            assert_eq!(dec[0].model, "Verifinder-NaI");
            let fore_sum: u64 = dec[0].channel_data.iter().map(|&v| u64::from(v)).sum();
            let back_sum: u64 = dec[1].channel_data.iter().map(|&v| u64::from(v)).sum();
            assert_eq!(fore_sum, 21_240);
            assert_eq!(back_sum, 34_078);
        }
    }
}
