// Ported from: SpecUtils/UriLossySpectrum.h, src/UriLossySpectrum.cpp

//! Lossy wavelet-compressed URI spectrum encoding and decoding (sym8 DWT + Anscombe + 12-bit quantization).

#![cfg(feature = "uri-spectra")]

use crate::energy_calibration::SM_MAX_CHANNELS;
use crate::uri_spectrum::{
    UrlSpectrum, base45_encode, base64url_encode, calc_crc16_arc, decode_stream_vbyte,
    deflate_compress, encode_options, encode_stream_vbyte, find_subslice, skip_for_encoding,
    url_encode, url_encode_spectrum,
};
use crate::{Result, SpecUtilsError};

const SM_HEX_DIGITS: &[u8; 16] = b"0123456789ABCDEF";

/// Default filter length for the sym8 wavelet.
pub const SYM8_FILTER_LEN: usize = 16;

// ============================================================================
//  Sym8 wavelet filter banks (exact values from PyWavelets)
// ============================================================================

#[allow(clippy::excessive_precision)]
const SYM8_DEC_LO: [f64; 16] = [
    -3.38241595100612557276e-03,
    -5.42132331791148123872e-04,
    3.16950878114929807117e-02,
    7.60748732491760542435e-03,
    -1.43294238350809705063e-01,
    -6.12733590676585240797e-02,
    4.81359651258372212013e-01,
    7.77185751700523508312e-01,
    3.64441894835331403613e-01,
    -5.19458381077090372568e-02,
    -2.72190299170560028041e-02,
    4.91371796736075061585e-02,
    3.80875201389061510474e-03,
    -1.49522583370482308601e-02,
    -3.02920514721366799724e-04,
    1.88995033275946087807e-03,
];

#[allow(clippy::excessive_precision)]
const SYM8_DEC_HI: [f64; 16] = [
    -1.88995033275946087807e-03,
    -3.02920514721366799724e-04,
    1.49522583370482308601e-02,
    3.80875201389061510474e-03,
    -4.91371796736075061585e-02,
    -2.72190299170560028041e-02,
    5.19458381077090372568e-02,
    3.64441894835331403613e-01,
    -7.77185751700523508312e-01,
    4.81359651258372212013e-01,
    6.12733590676585240797e-02,
    -1.43294238350809705063e-01,
    -7.60748732491760542435e-03,
    3.16950878114929807117e-02,
    5.42132331791148123872e-04,
    -3.38241595100612557276e-03,
];

#[allow(clippy::excessive_precision)]
const SYM8_REC_LO: [f64; 16] = [
    1.88995033275946087807e-03,
    -3.02920514721366799724e-04,
    -1.49522583370482308601e-02,
    3.80875201389061510474e-03,
    4.91371796736075061585e-02,
    -2.72190299170560028041e-02,
    -5.19458381077090372568e-02,
    3.64441894835331403613e-01,
    7.77185751700523508312e-01,
    4.81359651258372212013e-01,
    -6.12733590676585240797e-02,
    -1.43294238350809705063e-01,
    7.60748732491760542435e-03,
    3.16950878114929807117e-02,
    -5.42132331791148123872e-04,
    -3.38241595100612557276e-03,
];

#[allow(clippy::excessive_precision)]
const SYM8_REC_HI: [f64; 16] = [
    -3.38241595100612557276e-03,
    5.42132331791148123872e-04,
    3.16950878114929807117e-02,
    -7.60748732491760542435e-03,
    -1.43294238350809705063e-01,
    6.12733590676585240797e-02,
    4.81359651258372212013e-01,
    -7.77185751700523508312e-01,
    3.64441894835331403613e-01,
    5.19458381077090372568e-02,
    -2.72190299170560028041e-02,
    -4.91371796736075061585e-02,
    3.80875201389061510474e-03,
    1.49522583370482308601e-02,
    -3.02920514721366799724e-04,
    -1.88995033275946087807e-03,
];

const FORMAT_MAGIC_MASK: u8 = 0xF0;
const FORMAT_MAGIC_VALUE: u8 = 0xA0;
const FORMAT_VERSION_12BIT: u8 = 2;

/// Result of multi-level wavelet decomposition (`[cA_n, cD_n, cD_{n-1}, ..., cD_1]`).
// Ported from: SpecUtils/UriLossySpectrum.h:WaveletDecomp
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WaveletDecomp {
    pub coeffs: Vec<f64>,
    pub level_lengths: Vec<usize>,
    pub original_length: usize,
    pub num_levels: i32,
}

/// Sparse 12-bit quantized wavelet representation of a spectrum.
// Ported from: SpecUtils/UriLossySpectrum.h:CompressedSpectrum
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompressedSpectrum {
    pub original_num_channels: u16,
    pub decomp_level: u8,
    /// `0` = sym8.
    pub wavelet_id: u8,
    pub indices: Vec<u32>,
    /// 12-bit quantized values (`0..=4095`).
    pub values: Vec<u16>,
    pub coeff_min: f32,
    pub coeff_max: f32,
    pub level_lengths: Vec<u16>,
}

/// Result of lossy wavelet-compressed URI encoding.
// Ported from: SpecUtils/UriLossySpectrum.h:LossyEncodeResult
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LossyEncodeResult {
    pub urls: Vec<String>,
    pub rmse: f64,
    pub num_coefficients: i32,
}

fn lossy_err(msg: impl Into<String>) -> SpecUtilsError {
    SpecUtilsError::UriSpectrum(msg.into())
}

/// Maximum decomposition level for given signal and filter lengths (matches `pywt.dwt_max_level`).
// Ported from: src/UriLossySpectrum.cpp:dwt_max_level
pub fn dwt_max_level(signal_length: usize, filter_length: usize) -> i32 {
    if signal_length < 1 || filter_length < 2 {
        return 0;
    }
    ((signal_length as f64) / ((filter_length - 1) as f64))
        .log2()
        .floor() as i32
}

fn symmetric_extend(signal: &[f64], pad: usize) -> Result<Vec<f64>> {
    let n = signal.len();
    if n == 0 {
        return Err(lossy_err("symmetric_extend: empty signal"));
    }

    let mut extended = vec![0.0_f64; n + 2 * pad];
    extended[pad..pad + n].copy_from_slice(signal);

    for i in 0..pad {
        let mut idx = i % (2 * n);
        if idx >= n {
            idx = 2 * n - 1 - idx;
        }
        extended[pad - 1 - i] = signal[idx];
    }

    for i in 0..pad {
        let mut idx = i % (2 * n);
        if idx >= n {
            idx = 2 * n - 1 - idx;
        }
        extended[pad + n + i] = signal[n - 1 - idx];
    }

    Ok(extended)
}

/// Single-level forward DWT with whole-point symmetric boundary extension (sym8).
// Ported from: src/UriLossySpectrum.cpp:dwt1d
pub fn dwt1d(signal: &[f64]) -> Result<(Vec<f64>, Vec<f64>)> {
    let n = signal.len();
    if n < SYM8_FILTER_LEN {
        return Err(lossy_err("dwt1d: signal too short for sym8 filter"));
    }

    let out_len = (n + SYM8_FILTER_LEN - 1) / 2;
    let pad = SYM8_FILTER_LEN - 2;
    let required_size = 2 * (out_len - 1) + SYM8_FILTER_LEN;
    let mut ext = symmetric_extend(signal, pad)?;

    while ext.len() < required_size {
        let dist = ext.len() - pad - n;
        let mut idx = dist % (2 * n);
        if idx >= n {
            idx = 2 * n - 1 - idx;
        }
        ext.push(signal[n - 1 - idx]);
    }

    let mut approx = Vec::with_capacity(out_len);
    let mut detail = Vec::with_capacity(out_len);

    for i in 0..out_len {
        let mut lo = 0.0_f64;
        let mut hi = 0.0_f64;
        let base = 2 * i + SYM8_FILTER_LEN - 1;
        for k in 0..SYM8_FILTER_LEN {
            let sample = ext[base - k];
            lo += SYM8_DEC_LO[k] * sample;
            hi += SYM8_DEC_HI[k] * sample;
        }
        approx.push(lo);
        detail.push(hi);
    }

    Ok((approx, detail))
}

/// Single-level inverse DWT (sym8).
// Ported from: src/UriLossySpectrum.cpp:idwt1d
pub fn idwt1d(approx: &[f64], detail: &[f64], original_length: usize) -> Result<Vec<f64>> {
    let coeff_len = approx.len();
    if detail.len() != coeff_len {
        return Err(lossy_err("idwt1d: approx and detail must have same length"));
    }

    let up_len = 2 * coeff_len;
    let result_len = up_len + SYM8_FILTER_LEN - 1;
    let mut result = vec![0.0_f64; result_len];

    for i in 0..coeff_len {
        let pos = 2 * i;
        let a = approx[i];
        let d = detail[i];
        for k in 0..SYM8_FILTER_LEN {
            result[pos + k] += a * SYM8_REC_LO[k] + d * SYM8_REC_HI[k];
        }
    }

    let skip = SYM8_FILTER_LEN - 2;
    if skip.saturating_add(original_length) > result_len {
        return Err(lossy_err(format!(
            "idwt1d: original_length {original_length} is inconsistent with coefficient length {coeff_len} (would read past reconstruction buffer)"
        )));
    }

    Ok(result[skip..skip + original_length].to_vec())
}

/// Multi-level wavelet decomposition matching `pywt.wavedec` with sym8.
///
/// Pass `max_level < 0` to auto-compute using [`dwt_max_level`].
// Ported from: src/UriLossySpectrum.cpp:wavedec
pub fn wavedec(signal: &[f64], max_level: i32) -> Result<WaveletDecomp> {
    let levels = if max_level < 0 {
        dwt_max_level(signal.len(), SYM8_FILTER_LEN)
    } else {
        max_level
    };

    if levels < 1 {
        return Err(lossy_err("wavedec: signal too short for any decomposition"));
    }

    let mut details: Vec<Vec<f64>> = Vec::with_capacity(levels as usize);
    let mut current = signal.to_vec();

    for _ in 0..levels {
        let (approx, detail) = dwt1d(&current)?;
        details.push(detail);
        current = approx;
    }

    let mut level_lengths = Vec::with_capacity((levels as usize) + 1);
    level_lengths.push(current.len());
    let mut coeffs = current;

    for detail in details.into_iter().rev() {
        level_lengths.push(detail.len());
        coeffs.extend_from_slice(&detail);
    }

    Ok(WaveletDecomp {
        coeffs,
        level_lengths,
        original_length: signal.len(),
        num_levels: levels,
    })
}

/// Multi-level wavelet reconstruction matching `pywt.waverec`.
// Ported from: src/UriLossySpectrum.cpp:waverec
pub fn waverec(decomp: &WaveletDecomp) -> Result<Vec<f64>> {
    if decomp.num_levels < 1 {
        return Err(lossy_err("waverec: no decomposition levels"));
    }

    let n_levels = decomp.num_levels as usize;
    if decomp.level_lengths.len() < n_levels + 1 {
        return Err(lossy_err(format!(
            "waverec: level_lengths has {} entries but need at least {} for {n_levels} decomposition levels",
            decomp.level_lengths.len(),
            n_levels + 1
        )));
    }

    let mut subbands: Vec<&[f64]> = Vec::with_capacity(decomp.level_lengths.len());
    let mut offset = 0usize;
    for &len in &decomp.level_lengths {
        if offset.saturating_add(len) > decomp.coeffs.len() {
            return Err(lossy_err(
                "waverec: subband lengths exceed flattened coeffs length",
            ));
        }
        subbands.push(&decomp.coeffs[offset..offset + len]);
        offset += len;
    }

    let mut input_lengths = Vec::with_capacity(n_levels);
    let mut len = decomp.original_length;
    for _ in 0..n_levels {
        input_lengths.push(len);
        len = (len + 15) / 2;
    }

    let mut current = subbands[0].to_vec();
    for j in 0..n_levels {
        let detail = subbands[j + 1];
        let target_len = input_lengths[n_levels - 1 - j];
        current = idwt1d(&current, detail, target_len)?;
    }

    current.resize(decomp.original_length, 0.0);
    Ok(current)
}

fn anscombe(x: f64) -> f64 {
    2.0 * (x + 0.375).sqrt()
}

fn inverse_anscombe(y: f64) -> f64 {
    if y <= 0.0 {
        return 0.0;
    }
    if y < 1.0 {
        let val = (y / 2.0) * (y / 2.0) - 0.375;
        return val.max(0.0);
    }

    let y2 = y * y;
    let y3 = y2 * y;
    let sqrt_3_2 = 1.5_f64.sqrt();

    let val = 0.25 * y2 + 0.25 * sqrt_3_2 / y - 11.0 / (8.0 * y2) + 5.0 * sqrt_3_2 / (8.0 * y3)
        - 1.0 / 8.0;
    val.max(0.0)
}

/// Computes the Anscombe-transformed wavelet decomposition of channel counts.
// Ported from: src/UriLossySpectrum.cpp:compute_decomposition
pub fn compute_decomposition(channel_data: &[u32]) -> Result<WaveletDecomp> {
    let n = channel_data.len();
    if n < 32 {
        return Err(lossy_err(
            "compute_decomposition: need at least 32 channels",
        ));
    }
    if n > 65_535 {
        return Err(lossy_err(
            "compute_decomposition: too many channels (max 65535)",
        ));
    }

    let transformed: Vec<f64> = channel_data
        .iter()
        .map(|&c| anscombe(f64::from(c)))
        .collect();
    wavedec(&transformed, -1)
}

/// Selects the top `max_coefficients` wavelet coefficients by magnitude and quantizes to 12 bits.
// Ported from: src/UriLossySpectrum.cpp:select_and_quantize
pub fn select_and_quantize(
    decomp: &WaveletDecomp,
    original_num_channels: usize,
    max_coefficients: i32,
) -> Result<CompressedSpectrum> {
    if max_coefficients < 1 {
        return Err(lossy_err(
            "select_and_quantize: max_coefficients must be > 0",
        ));
    }

    let total_coeffs = decomp.coeffs.len();
    let num_keep = (max_coefficients as usize).min(total_coeffs);
    if num_keep == 0 {
        return Err(lossy_err("select_and_quantize: empty decomposition"));
    }

    let mut sorted_indices: Vec<usize> = (0..total_coeffs).collect();
    sorted_indices.sort_by(|&a, &b| {
        decomp.coeffs[b]
            .abs()
            .total_cmp(&decomp.coeffs[a].abs())
            .then_with(|| a.cmp(&b))
    });

    let mut keep_indices = sorted_indices[..num_keep].to_vec();
    keep_indices.sort_unstable();

    let mut c_min = decomp.coeffs[keep_indices[0]];
    let mut c_max = c_min;
    for &idx in &keep_indices {
        let v = decomp.coeffs[idx];
        if v < c_min {
            c_min = v;
        }
        if v > c_max {
            c_max = v;
        }
    }

    let range = c_max - c_min;
    const MAX_QUANT: i32 = 4095;
    let scale = if range > 1e-30 {
        f64::from(MAX_QUANT) / range
    } else {
        0.0
    };

    let mut indices = Vec::with_capacity(num_keep);
    let mut values = Vec::with_capacity(num_keep);
    for &idx in &keep_indices {
        indices.push(idx as u32);
        let v = decomp.coeffs[idx];
        let q = ((v - c_min) * scale).round() as i32;
        values.push(q.clamp(0, MAX_QUANT) as u16);
    }

    Ok(CompressedSpectrum {
        original_num_channels: original_num_channels as u16,
        decomp_level: decomp.num_levels as u8,
        wavelet_id: 0,
        indices,
        values,
        coeff_min: c_min as f32,
        coeff_max: c_max as f32,
        level_lengths: decomp.level_lengths.iter().map(|&l| l as u16).collect(),
    })
}

/// Compresses spectrum channel data using Anscombe + sym8 wavelet transform + 12-bit quantization.
// Ported from: src/UriLossySpectrum.cpp:compress_spectrum
pub fn compress_spectrum(
    channel_data: &[u32],
    max_coefficients: i32,
) -> Result<CompressedSpectrum> {
    let n = channel_data.len();
    if n < 32 {
        return Err(lossy_err("compress_spectrum: need at least 32 channels"));
    }
    if n > 65_535 {
        return Err(lossy_err(
            "compress_spectrum: too many channels (max 65535)",
        ));
    }
    if max_coefficients < 1 {
        return Err(lossy_err("compress_spectrum: max_coefficients must be > 0"));
    }

    let decomp = compute_decomposition(channel_data)?;
    select_and_quantize(&decomp, n, max_coefficients)
}

/// Decompresses a [`CompressedSpectrum`] back to floating-point channel counts.
// Ported from: src/UriLossySpectrum.cpp:decompress_spectrum
pub fn decompress_spectrum(comp: &CompressedSpectrum) -> Result<Vec<f32>> {
    if comp.indices.len() != comp.values.len() {
        return Err(lossy_err(
            "decompress_spectrum: indices and values length mismatch",
        ));
    }

    let level_lengths: Vec<usize> = comp.level_lengths.iter().map(|&l| usize::from(l)).collect();
    let total: usize = level_lengths.iter().copied().sum();

    if total > SM_MAX_CHANNELS {
        return Err(lossy_err(
            "decompress_spectrum: total wavelet coefficients exceeds max channels",
        ));
    }

    let mut coeffs = vec![0.0_f64; total];
    let c_min = f64::from(comp.coeff_min);
    let c_max = f64::from(comp.coeff_max);
    let range = c_max - c_min;
    const MAX_QUANT: f64 = 4095.0;

    for (&idx_u32, &q_u16) in comp.indices.iter().zip(comp.values.iter()) {
        let idx = idx_u32 as usize;
        if idx >= total {
            return Err(lossy_err(format!(
                "decompress_spectrum: coefficient index {idx} out of bounds (total coefficients: {total})"
            )));
        }
        let q = f64::from(q_u16);
        coeffs[idx] = if range > 1e-30 {
            q / MAX_QUANT * range + c_min
        } else {
            c_min
        };
    }

    let decomp = WaveletDecomp {
        coeffs,
        level_lengths,
        original_length: usize::from(comp.original_num_channels),
        num_levels: i32::from(comp.decomp_level),
    };

    let reconstructed = waverec(&decomp)?;
    let nchan = usize::from(comp.original_num_channels);
    let mut result = Vec::with_capacity(nchan);
    for &y in reconstructed.iter().take(nchan) {
        let mut val = inverse_anscombe(y);
        if val.is_nan() {
            val = 0.0;
        }
        val = val.min(4_294_967_295.0);
        result.push(val as f32);
    }

    Ok(result)
}

/// Serializes a [`CompressedSpectrum`] to the compact version-2 binary format for the URI `S:` field.
// Ported from: src/UriLossySpectrum.cpp:serialize_compressed
pub fn serialize_compressed(comp: &CompressedSpectrum) -> Result<Vec<u8>> {
    let num_coeffs = comp.indices.len();
    if comp.values.len() != num_coeffs {
        return Err(lossy_err(
            "serialize_compressed: indices and values length mismatch",
        ));
    }
    let num_levels = comp.level_lengths.len();
    if num_levels > usize::from(u8::MAX) {
        return Err(lossy_err("serialize_compressed: too many level_lengths"));
    }
    if num_coeffs > 65_535 {
        return Err(lossy_err(format!(
            "serialize_compressed: too many coefficients ({num_coeffs}, max 65535)"
        )));
    }

    let mut buf = Vec::with_capacity(32 + 2 * num_levels + 3 * num_coeffs);
    buf.push(FORMAT_MAGIC_VALUE | FORMAT_VERSION_12BIT);
    buf.push((comp.wavelet_id << 4) | (comp.decomp_level & 0x0F));
    buf.extend_from_slice(&comp.original_num_channels.to_le_bytes());
    buf.push(num_levels as u8);
    for &ll in &comp.level_lengths {
        buf.extend_from_slice(&ll.to_le_bytes());
    }
    buf.extend_from_slice(&comp.coeff_min.to_le_bytes());
    buf.extend_from_slice(&comp.coeff_max.to_le_bytes());
    buf.extend_from_slice(&(num_coeffs as u16).to_le_bytes());

    let mut deltas = Vec::with_capacity(num_coeffs);
    for i in 0..num_coeffs {
        let delta = if i == 0 {
            comp.indices[0]
        } else {
            comp.indices[i].wrapping_sub(comp.indices[i - 1])
        };
        deltas.push(delta);
    }

    let vbyte = encode_stream_vbyte(&deltas)?;
    if vbyte.len() > 65_535 {
        return Err(lossy_err(format!(
            "serialize_compressed: streamvbyte encoding too large ({} bytes, max 65535)",
            vbyte.len()
        )));
    }
    buf.extend_from_slice(&(vbyte.len() as u16).to_le_bytes());
    buf.extend_from_slice(&vbyte);

    let mut i = 0usize;
    while i < num_coeffs {
        let a = comp.values[i] & 0x0FFF;
        let b = if i + 1 < num_coeffs {
            comp.values[i + 1] & 0x0FFF
        } else {
            0
        };
        buf.push((a & 0xFF) as u8);
        buf.push((((b & 0x0F) << 4) | ((a >> 8) & 0x0F)) as u8);
        buf.push(((b >> 4) & 0xFF) as u8);
        i += 2;
    }

    Ok(buf)
}

/// Deserializes version-2 binary data back to a [`CompressedSpectrum`].
// Ported from: src/UriLossySpectrum.cpp:deserialize_compressed
pub fn deserialize_compressed(data: &[u8]) -> Result<CompressedSpectrum> {
    let len = data.len();
    if len < 12 {
        return Err(lossy_err("deserialize_compressed: data too short"));
    }

    let mut pos = 0usize;
    let magic = data[pos];
    pos += 1;
    if (magic & FORMAT_MAGIC_MASK) != FORMAT_MAGIC_VALUE {
        return Err(lossy_err("deserialize_compressed: bad magic byte"));
    }

    let version = magic & 0x0F;
    if version != FORMAT_VERSION_12BIT {
        return Err(lossy_err(format!(
            "deserialize_compressed: unsupported format version {version} (expected {FORMAT_VERSION_12BIT})"
        )));
    }

    let wl_level = data[pos];
    pos += 1;
    let wavelet_id = (wl_level >> 4) & 0x0F;
    let decomp_level = wl_level & 0x0F;

    if pos + 2 > len {
        return Err(lossy_err("deserialize: unexpected end"));
    }
    let original_num_channels = u16::from_le_bytes([data[pos], data[pos + 1]]);
    pos += 2;

    if pos >= len {
        return Err(lossy_err("deserialize: unexpected end"));
    }
    let num_levels = data[pos];
    pos += 1;
    if num_levels < decomp_level + 1 {
        return Err(lossy_err(format!(
            "deserialize_compressed: num_levels ({num_levels}) inconsistent with decomp_level ({decomp_level}); need at least decomp_level + 1 entries"
        )));
    }

    let mut level_lengths = Vec::with_capacity(usize::from(num_levels));
    for _ in 0..num_levels {
        if pos + 2 > len {
            return Err(lossy_err("deserialize: unexpected end"));
        }
        level_lengths.push(u16::from_le_bytes([data[pos], data[pos + 1]]));
        pos += 2;
    }

    if pos + 8 > len {
        return Err(lossy_err("deserialize: unexpected end"));
    }
    let coeff_min = f32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
    pos += 4;
    let coeff_max = f32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
    pos += 4;

    if !coeff_min.is_finite() || !coeff_max.is_finite() || coeff_min > coeff_max {
        return Err(lossy_err(
            "deserialize_compressed: invalid coefficient range",
        ));
    }

    if pos + 4 > len {
        return Err(lossy_err("deserialize: unexpected end"));
    }
    let num_coeffs = usize::from(u16::from_le_bytes([data[pos], data[pos + 1]]));
    pos += 2;
    let vbyte_len = usize::from(u16::from_le_bytes([data[pos], data[pos + 1]]));
    pos += 2;

    if pos + vbyte_len > len {
        return Err(lossy_err("deserialize: streamvbyte data extends past end"));
    }
    let vbyte_slice = &data[pos..pos + vbyte_len];
    pos += vbyte_len;

    let (deltas, _) = decode_stream_vbyte(vbyte_slice)?;
    if deltas.len() < num_coeffs {
        return Err(lossy_err(format!(
            "deserialize: streamvbyte decoded {} deltas, expected {num_coeffs}",
            deltas.len()
        )));
    }

    let mut indices = Vec::with_capacity(num_coeffs);
    let mut running: u32 = 0;
    for &d in deltas.iter().take(num_coeffs) {
        running = running.wrapping_add(d);
        indices.push(running);
    }

    let mut values = Vec::with_capacity(num_coeffs);
    let mut i = 0usize;
    while i < num_coeffs {
        if pos + 3 > len {
            return Err(lossy_err("deserialize: 12-bit value data extends past end"));
        }
        let b0 = u16::from(data[pos]);
        let b1 = u16::from(data[pos + 1]);
        let b2 = u16::from(data[pos + 2]);
        pos += 3;

        values.push(b0 | ((b1 & 0x0F) << 8));
        if i + 1 < num_coeffs {
            values.push(((b1 >> 4) & 0x0F) | (b2 << 4));
        }
        i += 2;
    }

    Ok(CompressedSpectrum {
        original_num_channels,
        decomp_level,
        wavelet_id,
        indices,
        values,
        coeff_min,
        coeff_max,
        level_lengths,
    })
}

fn extract_meta_prefix(meta_text: &[u8]) -> Vec<u8> {
    if let Some(s_pos) = find_subslice(meta_text, b" S:") {
        meta_text[..s_pos + 3].to_vec()
    } else {
        let mut out = meta_text.to_vec();
        out.extend_from_slice(b" S:");
        out
    }
}

fn compute_rmse(orig: &[u32], comp: &CompressedSpectrum) -> Result<f64> {
    let reconstructed = decompress_spectrum(comp)?;
    let n_channels = orig.len();
    let count = n_channels.min(reconstructed.len());
    let mut sum_sq = 0.0_f64;
    for i in 0..count {
        let diff = f64::from(orig[i]) - f64::from(reconstructed[i]);
        sum_sq += diff * diff;
    }
    Ok(if n_channels > 0 {
        (sum_sq / (n_channels as f64)).sqrt()
    } else {
        0.0
    })
}

/// Encodes spectra to lossy wavelet-compressed URIs using binary search over wavelet
/// coefficient count to fit within `max_chars_per_url`.
// Ported from: src/UriLossySpectrum.cpp:url_encode_spectra_lossy
pub fn url_encode_spectra_lossy(
    measurements: &[UrlSpectrum],
    encode_options: u8,
    num_parts: usize,
    max_chars_per_url: usize,
) -> Result<LossyEncodeResult> {
    let num_spectra = measurements.len();
    if num_spectra == 0 {
        return Err(lossy_err(
            "url_encode_spectra_lossy: no measurements passed in.",
        ));
    }
    if num_spectra > 9 {
        return Err(lossy_err(
            "url_encode_spectra_lossy: too many measurements (max 9).",
        ));
    }
    if num_parts == 0 || num_parts > 9 {
        return Err(lossy_err(
            "url_encode_spectra_lossy: invalid num_parts (must be 1..9).",
        ));
    }
    if num_spectra > 1 && num_parts != 1 {
        return Err(lossy_err(
            "url_encode_spectra_lossy: multi-spectrum requires num_parts == 1.",
        ));
    }
    if max_chars_per_url < 50 {
        return Err(lossy_err(
            "url_encode_spectra_lossy: max_chars_per_url too small.",
        ));
    }

    let encode_options = encode_options | encode_options::WAVELET_COMPRESSED;
    let use_deflate = (encode_options & encode_options::NO_DEFLATE) == 0;
    let use_url_safe_base64 = (encode_options & encode_options::USE_URL_SAFE_BASE64) != 0;

    let more_sig_char = SM_HEX_DIGITS[((encode_options >> 4) & 0x0F) as usize] as char;
    let less_sig_char = SM_HEX_DIGITS[(encode_options & 0x0F) as usize] as char;

    let make_url_start = |url_num: usize, total_parts: usize| -> String {
        let mut url_start = String::from("RADDATA://G0/");
        if more_sig_char != '0' {
            url_start.push(more_sig_char);
        }
        url_start.push(less_sig_char);
        url_start.push_str(&(total_parts - 1).to_string());
        let last = if num_spectra > 1 {
            num_spectra - 1
        } else {
            url_num
        };
        url_start.push_str(&last.to_string());
        url_start.push('/');
        url_start
    };

    if num_spectra == 1 {
        let meas = &measurements[0];
        if meas.channel_data.is_empty() {
            return Err(lossy_err("url_encode_spectra_lossy: no channel data."));
        }

        let meta_parts = url_encode_spectrum(meas, encode_options, 1, skip_for_encoding::ENCODING)?;
        let meta_prefix = extract_meta_prefix(&meta_parts[0]);

        let n_channels = meas.channel_data.len();
        let decomp = compute_decomposition(&meas.channel_data)?;
        let prefix_len = make_url_start(0, num_parts).len();

        if num_parts == 1 {
            let max_data_chars = max_chars_per_url.saturating_sub(prefix_len);

            let try_encode = |num_coeffs: i32| -> Result<(String, CompressedSpectrum)> {
                let comp = select_and_quantize(&decomp, n_channels, num_coeffs)?;
                let blob = serialize_compressed(&comp)?;

                let mut data = Vec::with_capacity(meta_prefix.len() + blob.len());
                data.extend_from_slice(&meta_prefix);
                data.extend_from_slice(&blob);

                if use_deflate {
                    data = deflate_compress(&data)?;
                }

                let encoded = if use_url_safe_base64 {
                    base64url_encode(&data, false)
                } else {
                    base45_encode(&data)
                };
                Ok((encoded, comp))
            };

            let mut lo = 20_i32;
            let mut hi = ((n_channels * 50 / 100).min(5000)) as i32;
            if hi < lo {
                hi = lo;
            }

            let (mut best_encoded, mut best_comp) = try_encode(lo)?;
            if url_encode(&best_encoded).len() > max_data_chars {
                return Err(lossy_err(
                    "url_encode_spectra_lossy: cannot fit even minimum coefficients into URL",
                ));
            }
            let mut best_num = lo;

            while hi - lo > 1 {
                let mid = (lo + hi) / 2;
                let (enc, comp) = try_encode(mid)?;
                if url_encode(&enc).len() <= max_data_chars {
                    lo = mid;
                    best_encoded = enc;
                    best_comp = comp;
                    best_num = mid;
                } else {
                    hi = mid;
                }
            }

            if hi != lo {
                let (enc, comp) = try_encode(hi)?;
                if url_encode(&enc).len() <= max_data_chars {
                    best_encoded = enc;
                    best_comp = comp;
                    best_num = hi;
                }
            }

            let rmse = compute_rmse(&meas.channel_data, &best_comp)?;
            let url = format!("{}{}", make_url_start(0, 1), url_encode(&best_encoded));

            Ok(LossyEncodeResult {
                urls: vec![url],
                rmse,
                num_coefficients: best_num,
            })
        } else {
            let try_encode_multipart =
                |num_coeffs: i32| -> Result<(Vec<String>, CompressedSpectrum)> {
                    let comp = select_and_quantize(&decomp, n_channels, num_coeffs)?;
                    let blob = serialize_compressed(&comp)?;
                    let bytes_per_part = blob.len() / num_parts;

                    let mut part_payloads = Vec::with_capacity(num_parts);
                    for part in 0..num_parts {
                        let start = bytes_per_part * part;
                        let end_pos = if part + 1 == num_parts {
                            blob.len()
                        } else {
                            start + bytes_per_part
                        };

                        let mut data = if part == 0 {
                            let mut d = Vec::with_capacity(meta_prefix.len() + (end_pos - start));
                            d.extend_from_slice(&meta_prefix);
                            d.extend_from_slice(&blob[start..end_pos]);
                            d
                        } else {
                            blob[start..end_pos].to_vec()
                        };

                        if use_deflate {
                            data = deflate_compress(&data)?;
                        }

                        let encoded = if use_url_safe_base64 {
                            base64url_encode(&data, false)
                        } else {
                            base45_encode(&data)
                        };
                        part_payloads.push(encoded);
                    }
                    Ok((part_payloads, comp))
                };

            let total_url_size = |payloads: &[String], crc: &str| -> usize {
                payloads
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        make_url_start(i, num_parts).len() + crc.len() + url_encode(p).len()
                    })
                    .sum()
            };

            let fits_per_part = |payloads: &[String], crc: &str| -> bool {
                payloads.iter().enumerate().all(|(i, p)| {
                    make_url_start(i, num_parts).len() + crc.len() + url_encode(p).len()
                        <= max_chars_per_url
                })
            };

            let mut lo = 20_i32;
            let mut hi = ((n_channels * 30 / 100).min(10_000)) as i32;
            if hi < lo {
                hi = lo;
            }

            let est_crc = "65535/";
            let (mut best_payloads, mut best_comp) = try_encode_multipart(lo)?;
            if total_url_size(&best_payloads, est_crc) > num_parts * max_chars_per_url {
                return Err(lossy_err(
                    "url_encode_spectra_lossy: cannot fit even minimum coefficients",
                ));
            }
            let mut best_num = lo;

            while hi - lo > 1 {
                let mid = (lo + hi) / 2;
                let (payloads, comp) = try_encode_multipart(mid)?;
                let total = total_url_size(&payloads, est_crc);
                if total <= num_parts * max_chars_per_url && fits_per_part(&payloads, est_crc) {
                    lo = mid;
                    best_payloads = payloads;
                    best_comp = comp;
                    best_num = mid;
                } else {
                    hi = mid;
                }
            }

            if hi != lo {
                let (payloads, comp) = try_encode_multipart(hi)?;
                if fits_per_part(&payloads, est_crc) {
                    best_payloads = payloads;
                    best_comp = comp;
                    best_num = hi;
                }
            }

            let mut combined_for_crc = String::new();
            for p in &best_payloads {
                combined_for_crc.push_str(p);
            }
            let crc = calc_crc16_arc(&combined_for_crc);
            let crc_str = format!("{crc}/");

            let urls: Vec<String> = best_payloads
                .iter()
                .enumerate()
                .map(|(part, p)| {
                    format!(
                        "{}{}{}",
                        make_url_start(part, num_parts),
                        crc_str,
                        url_encode(p)
                    )
                })
                .collect();

            let rmse = compute_rmse(&meas.channel_data, &best_comp)?;
            Ok(LossyEncodeResult {
                urls,
                rmse,
                num_coefficients: best_num,
            })
        }
    } else {
        // Multi-spectrum in a single URI
        let prefix_len = make_url_start(0, 1).len();
        let max_data_chars = max_chars_per_url.saturating_sub(prefix_len);

        let mut decomps = Vec::with_capacity(num_spectra);
        for (s, m) in measurements.iter().enumerate() {
            if m.channel_data.is_empty() {
                return Err(lossy_err(format!(
                    "url_encode_spectra_lossy: spectrum {s} has no channel data."
                )));
            }
            decomps.push(compute_decomposition(&m.channel_data)?);
        }

        let mut meta_prefixes = Vec::with_capacity(num_spectra);
        let m0 = &measurements[0];
        for (s, m) in measurements.iter().enumerate() {
            let mut skip = skip_for_encoding::ENCODING;
            if s > 0 {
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
            let meta_parts = url_encode_spectrum(m, encode_options, 1, skip)?;
            meta_prefixes.push(extract_meta_prefix(&meta_parts[0]));
        }

        let try_encode_multi = |num_coeffs: i32| -> Result<(String, Vec<CompressedSpectrum>)> {
            let mut combined = Vec::new();
            let mut comps = Vec::with_capacity(num_spectra);

            for s in 0..num_spectra {
                let n_ch = measurements[s].channel_data.len();
                let comp = select_and_quantize(&decomps[s], n_ch, num_coeffs)?;
                let blob = serialize_compressed(&comp)?;

                if s > 0 {
                    combined.extend_from_slice(b":0A:");
                }
                combined.extend_from_slice(&meta_prefixes[s]);
                combined.extend_from_slice(&blob);
                comps.push(comp);
            }

            if use_deflate {
                combined = deflate_compress(&combined)?;
            }

            let encoded = if use_url_safe_base64 {
                base64url_encode(&combined, false)
            } else {
                base45_encode(&combined)
            };

            Ok((encoded, comps))
        };

        let mut lo = 20_i32;
        let mut hi = 0_i32;
        for m in measurements {
            let h = ((m.channel_data.len() * 15 / 100).min(5000)) as i32;
            if h > hi {
                hi = h;
            }
        }
        if hi < lo {
            hi = lo;
        }

        let (mut best_encoded, mut best_comps) = try_encode_multi(lo)?;
        if url_encode(&best_encoded).len() > max_data_chars {
            return Err(lossy_err(
                "url_encode_spectra_lossy: cannot fit even minimum coefficients",
            ));
        }
        let mut best_num = lo;

        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            let (enc, comps) = try_encode_multi(mid)?;
            if url_encode(&enc).len() <= max_data_chars {
                lo = mid;
                best_encoded = enc;
                best_comps = comps;
                best_num = mid;
            } else {
                hi = mid;
            }
        }

        if hi != lo {
            let (enc, comps) = try_encode_multi(hi)?;
            if url_encode(&enc).len() <= max_data_chars {
                best_encoded = enc;
                best_comps = comps;
                best_num = hi;
            }
        }

        let mut total_sum_sq = 0.0_f64;
        let mut total_channels = 0usize;
        for s in 0..num_spectra {
            let reconstructed = decompress_spectrum(&best_comps[s])?;
            let n_ch = measurements[s].channel_data.len();
            let count = n_ch.min(reconstructed.len());
            for (&orig, &rec) in measurements[s]
                .channel_data
                .iter()
                .zip(reconstructed.iter())
                .take(count)
            {
                let diff = f64::from(orig) - f64::from(rec);
                total_sum_sq += diff * diff;
            }
            total_channels += n_ch;
        }
        let rmse = if total_channels > 0 {
            (total_sum_sq / (total_channels as f64)).sqrt()
        } else {
            0.0
        };

        let url = format!("{}{}", make_url_start(0, 1), url_encode(&best_encoded));
        Ok(LossyEncodeResult {
            urls: vec![url],
            rmse,
            num_coefficients: best_num,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec_file::SourceType;
    use crate::uri_spectrum::{decode_spectrum_urls, url_decode_bytes, url_encode_spectra};

    fn make_synthetic_spectrum(
        nchan: usize,
        peak_ch: f64,
        peak_amp: f64,
        peak_sigma: f64,
    ) -> UrlSpectrum {
        let mut channel_data = Vec::with_capacity(nchan);
        for i in 0..nchan {
            let x = i as f64;
            let bg = 50.0 * (-x / (nchan as f64 / 8.0)).exp();
            let pk = peak_amp * (-0.5 * ((x - peak_ch) / peak_sigma).powi(2)).exp();
            channel_data.push((bg + pk).round() as u32);
        }
        UrlSpectrum {
            source_type: SourceType::Foreground,
            energy_cal_coeffs: vec![0.0, 0.5],
            model: "TestDet".to_owned(),
            title: "Test Spectrum".to_owned(),
            live_time: 300.0,
            real_time: 301.0,
            neut_sum: 5,
            channel_data,
            ..UrlSpectrum::default()
        }
    }

    #[test]
    fn lossy_dwt_verify_pywt_reference() {
        #[allow(clippy::excessive_precision)]
        let sig64: [f64; 64] = [
            0.3745401188473625,
            0.9507143064099162,
            0.7319939418114051,
            0.5986584841970366,
            0.15601864044243652,
            0.15599452033620265,
            0.05808361216819946,
            0.8661761457749352,
            0.6011150117432088,
            0.7080725777960455,
            0.020584494295802447,
            0.9699098521619943,
            0.8324426408004217,
            0.21233911067827616,
            0.18182496720710062,
            0.18340450985343382,
            0.3042422429595377,
            0.5247564316322378,
            0.43194501864211576,
            0.2912291401980419,
            0.6118528947223795,
            0.13949386065204183,
            0.29214464853521815,
            0.3663618432936917,
            0.45606998421703593,
            0.7851759613930136,
            0.19967378215835974,
            0.5142344384136116,
            0.5924145688620425,
            0.046450412719997725,
            0.6075448519014384,
            0.17052412368729153,
            0.06505159298527952,
            0.9488855372533332,
            0.9656320330745594,
            0.8083973481164611,
            0.3046137691733707,
            0.09767211400638387,
            0.6842330265121569,
            0.4401524937396013,
            0.12203823484477883,
            0.4951769101112702,
            0.034388521115218396,
            0.9093204020787821,
            0.2587799816000169,
            0.662522284353982,
            0.31171107608941095,
            0.5200680211778108,
            0.5467102793432796,
            0.18485445552552704,
            0.9695846277645586,
            0.7751328233611146,
            0.9394989415641891,
            0.8948273504276488,
            0.5978999788110851,
            0.9218742350231168,
            0.0884925020519195,
            0.1959828624191452,
            0.045227288910538066,
            0.32533033076326434,
            0.388677289689482,
            0.2713490317738959,
            0.8287375091519293,
            0.3567533266935893,
        ];

        let decomp = wavedec(&sig64, -1);
        assert!(decomp.is_ok());
        let Ok(decomp) = decomp else { return };
        assert_eq!(decomp.num_levels, 2);
        assert_eq!(decomp.level_lengths, vec![27, 27, 39]);
        assert_eq!(decomp.coeffs.len(), 93);
        assert!((decomp.coeffs[0] - 0.727_482_125_090_936_9).abs() < 1e-12);

        let recon = waverec(&decomp);
        assert!(recon.is_ok());
        let Ok(recon) = recon else { return };
        assert_eq!(recon.len(), 64);
        let max_err = sig64
            .iter()
            .zip(recon.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f64, f64::max);
        assert!(max_err < 1e-10);
    }

    #[test]
    fn lossy_serialize_single_multipart_multispec_and_edges() {
        // Serialize / deserialize roundtrip
        let nai = make_synthetic_spectrum(1024, 220.0, 3000.0, 10.0);
        let comp = compress_spectrum(&nai.channel_data, 153);
        assert!(comp.is_ok());
        if let Ok(comp) = comp {
            assert_eq!(comp.indices.len(), 153);
            assert_eq!(comp.original_num_channels, 1024);
            let blob = serialize_compressed(&comp);
            assert!(blob.is_ok());
            if let Ok(blob) = blob {
                let comp2 = deserialize_compressed(&blob);
                assert!(comp2.is_ok());
                if let Ok(comp2) = comp2 {
                    assert_eq!(comp2, comp);
                    let recon = decompress_spectrum(&comp2);
                    assert!(recon.is_ok());
                    if let Ok(recon) = recon {
                        assert_eq!(recon.len(), 1024);
                        assert!(recon.iter().all(|v| v.is_finite()));
                    }
                }
            }
        }

        // Single HPGe spectrum -> single QR
        let hpge = make_synthetic_spectrum(16_384, 1320.0, 5000.0, 3.0);
        let res = url_encode_spectra_lossy(std::slice::from_ref(&hpge), 0x00, 1, 4296);
        assert!(res.is_ok());
        if let Ok(res) = res {
            assert_eq!(res.urls.len(), 1);
            assert!(res.urls[0].len() <= 4296);
            assert!(res.num_coefficients > 100);
            let dec = decode_spectrum_urls(&[url_decode_bytes(&res.urls[0])]);
            assert!(dec.is_ok());
            if let Ok(dec) = dec {
                assert_eq!(dec.len(), 1);
                assert_eq!(dec[0].channel_data.len(), 16_384);
                assert_eq!(dec[0].model, hpge.model);
            }
        }

        // Multi-part HPGe -> 3 parts
        let res_mp = url_encode_spectra_lossy(std::slice::from_ref(&hpge), 0x00, 3, 3000);
        assert!(res_mp.is_ok());
        if let Ok(res_mp) = res_mp {
            assert_eq!(res_mp.urls.len(), 3);
            for u in &res_mp.urls {
                assert!(u.len() <= 3000);
            }
            let dec_urls: Vec<Vec<u8>> = res_mp.urls.iter().map(url_decode_bytes).collect();
            let dec = decode_spectrum_urls(&dec_urls);
            assert!(dec.is_ok());
            if let Ok(dec) = dec {
                assert_eq!(dec.len(), 1);
                assert_eq!(dec[0].channel_data.len(), 16_384);
            }
        }

        // Multi-spectrum (foreground + background) in single URL
        let mut back = make_synthetic_spectrum(16_384, 220.0, 500.0, 10.0);
        back.source_type = SourceType::Background;
        let res_ms = url_encode_spectra_lossy(&[hpge.clone(), back], 0x00, 1, 4296);
        assert!(res_ms.is_ok());
        if let Ok(res_ms) = res_ms {
            assert_eq!(res_ms.urls.len(), 1);
            assert!(res_ms.urls[0].len() <= 4296);
            let dec = decode_spectrum_urls(&[url_decode_bytes(&res_ms.urls[0])]);
            assert!(dec.is_ok());
            if let Ok(dec) = dec {
                assert_eq!(dec.len(), 2);
                assert_eq!(dec[0].source_type, SourceType::Foreground);
                assert_eq!(dec[1].source_type, SourceType::Background);
            }
        }

        // Options: UseUrlSafeBase64, NoDeflate, both
        for &(opt, budget) in &[
            (encode_options::USE_URL_SAFE_BASE64, 4296usize),
            (encode_options::NO_DEFLATE, 8000usize),
            (
                encode_options::NO_DEFLATE | encode_options::USE_URL_SAFE_BASE64,
                8000usize,
            ),
        ] {
            let r = url_encode_spectra_lossy(std::slice::from_ref(&hpge), opt, 1, budget);
            assert!(r.is_ok());
            if let Ok(r) = r {
                assert!(r.urls[0].len() <= budget);
                let dec = decode_spectrum_urls(&[url_decode_bytes(&r.urls[0])]);
                assert!(dec.is_ok());
            }
        }

        // Decode transparency: lossless vs lossy
        let small = make_synthetic_spectrum(128, 40.0, 200.0, 4.0);
        let ll = url_encode_spectra(std::slice::from_ref(&small), 0x00, 1);
        let ly = url_encode_spectra_lossy(std::slice::from_ref(&small), 0x00, 1, 4296);
        assert!(ll.is_ok() && ly.is_ok());
        if let (Ok(ll), Ok(ly)) = (ll, ly) {
            let dec_ll = decode_spectrum_urls(&[url_decode_bytes(&ll[0])]);
            let dec_ly = decode_spectrum_urls(&[url_decode_bytes(&ly.urls[0])]);
            assert!(dec_ll.is_ok() && dec_ly.is_ok());
            if let (Ok(dec_ll), Ok(dec_ly)) = (dec_ll, dec_ly) {
                assert_eq!(dec_ll[0].channel_data, small.channel_data);
                assert_eq!(dec_ly[0].channel_data.len(), 128);
            }
        }

        // All-zeros spectrum
        let zeros = UrlSpectrum {
            source_type: SourceType::Foreground,
            energy_cal_coeffs: vec![0.0, 3.0],
            model: "Zero".to_owned(),
            live_time: 1.0,
            real_time: 1.0,
            channel_data: vec![0; 1024],
            ..UrlSpectrum::default()
        };
        let rz = url_encode_spectra_lossy(std::slice::from_ref(&zeros), 0x00, 1, 4296);
        assert!(rz.is_ok());
        if let Ok(rz) = rz {
            assert!(rz.rmse < 0.001);
            if let Ok(dec) = decode_spectrum_urls(&[url_decode_bytes(&rz.urls[0])]) {
                assert!(dec[0].channel_data.iter().all(|&v| v == 0));
            }
        }

        // Too small (< 32 channels) must error
        let too_small = UrlSpectrum {
            source_type: SourceType::Foreground,
            energy_cal_coeffs: vec![0.0, 100.0],
            model: "TooSmall".to_owned(),
            live_time: 1.0,
            real_time: 1.0,
            channel_data: vec![10; 16],
            ..UrlSpectrum::default()
        };
        assert!(url_encode_spectra_lossy(&[too_small], 0x00, 1, 4296).is_err());

        // Malformed serialized blobs must return Err (no panics)
        assert!(deserialize_compressed(&[]).is_err());
        assert!(deserialize_compressed(&[0x00; 20]).is_err()); // bad magic
        assert!(deserialize_compressed(&[0xA1; 20]).is_err()); // unsupported version 1
        // Inverted range (coeff_min > coeff_max)
        if let Ok(comp) = compress_spectrum(&nai.channel_data, 32)
            && let Ok(mut blob) = serialize_compressed(&comp)
        {
            assert!(deserialize_compressed(&blob[..blob.len() - 1]).is_err());
            let mut bad_comp = comp.clone();
            bad_comp.coeff_min = 100.0;
            bad_comp.coeff_max = 10.0;
            if let Ok(inv_blob) = serialize_compressed(&bad_comp) {
                assert!(deserialize_compressed(&inv_blob).is_err());
            }
            blob[0] = 0xB2;
            assert!(deserialize_compressed(&blob).is_err());
        }
    }
}
