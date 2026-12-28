// Ported from: src/SpecFile_uri.cpp

//! URI / QR-code spectrum format loader and writer for [`SpecFile`].

#![cfg(feature = "uri-spectra")]

use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use crate::spec_file::SpecFile;
use crate::spec_file::enums::{DetectorType, detector_type_to_string};
use crate::string_algo::{istarts_with, trim_bytes};
use crate::uri_spectrum::{
    decode_spectrum_urls, encode_options, find_subslice, to_spec_file, to_url_spectra,
    url_decode_bytes, url_encode_spectra,
};
use crate::{Result, SpecUtilsError};

const MAX_URI_FILE_SIZE: u64 = 1024 * 1024;
const MIN_URI_FILE_SIZE: u64 = 20;

/// Case-insensitive ASCII byte-slice replacement (matching C++ `ireplace_all` for fixed-length
/// ASCII tokens where `replacement` has the same length as `pattern`).
fn ireplace_same_len_ascii(buf: &mut [u8], pattern: &[u8], replacement: &[u8]) {
    if pattern.is_empty() || pattern.len() != replacement.len() || buf.len() < pattern.len() {
        return;
    }
    let mut i = 0usize;
    while i + pattern.len() <= buf.len() {
        if buf[i..i + pattern.len()].eq_ignore_ascii_case(pattern) {
            buf[i..i + pattern.len()].copy_from_slice(replacement);
            i += pattern.len();
        } else {
            i += 1;
        }
    }
}

impl SpecFile {
    /// Loads a spectrum from either a file containing URI(s) or a literal `"RADDATA://G0/..."` URI string.
    // Ported from: src/SpecFile_uri.cpp:SpecFile::load_uri_file
    pub fn load_uri_file(&mut self, filename: &str) -> bool {
        self.reset();

        if let Ok(file) = File::open(filename) {
            let mut reader = BufReader::new(file);
            let loaded = self.load_from_uri(&mut reader);
            if loaded {
                self.filename = filename.to_owned();
            }
            return loaded;
        }

        if istarts_with(filename, "RADDATA://G0/") {
            let mut cursor = Cursor::new(filename.as_bytes());
            return self.load_from_uri(&mut cursor);
        }

        false
    }

    /// Parses one or more spectrum URIs from a seekable byte stream.
    // Ported from: src/SpecFile_uri.cpp:SpecFile::load_from_uri
    pub fn load_from_uri<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        let Ok(start_pos) = input.stream_position() else {
            return false;
        };
        let Ok(end_pos) = input.seek(SeekFrom::End(0)) else {
            return false;
        };
        if input.seek(SeekFrom::Start(start_pos)).is_err() {
            return false;
        }

        let file_size = end_pos.saturating_sub(start_pos);
        if !(MIN_URI_FILE_SIZE..=MAX_URI_FILE_SIZE).contains(&file_size) {
            return false;
        }

        let attempt = (|| -> Result<SpecFile> {
            let mut rawdata = vec![0u8; file_size as usize];
            input.read_exact(&mut rawdata).map_err(|_| {
                SpecUtilsError::SpecFile("Failed to read first file contents.".to_owned())
            })?;

            // Normalize "RADDATA://G0/" and "mailto:" prefixes to lowercase
            ireplace_same_len_ascii(&mut rawdata, b"RADDATA://G0/", b"raddata://G0/");
            ireplace_same_len_ascii(&mut rawdata, b"mailto:", b"mailto:");

            // Strip any mailto: front-matter before each raddata://G0/ URI
            while let Some(mailto_pos) = find_subslice(&rawdata, b"mailto:") {
                if let Some(rel_raddata) = find_subslice(&rawdata[mailto_pos..], b"raddata://G0/") {
                    let raddata_pos = mailto_pos + rel_raddata;
                    rawdata.drain(mailto_pos..raddata_pos);
                } else {
                    rawdata.truncate(mailto_pos);
                }
            }

            // Strip any front-matter before the first raddata://G0/
            if let Some(initial_pos) = find_subslice(&rawdata, b"raddata://G0/")
                && initial_pos > 0
            {
                rawdata.drain(..initial_pos);
            }

            // Split into individual URIs at each "raddata://G0/"
            let mut uris: Vec<Vec<u8>> = Vec::new();
            let mut current_pos = 0usize;
            while current_pos < rawdata.len() {
                let next_pos = if current_pos + 1 < rawdata.len() {
                    find_subslice(&rawdata[current_pos + 1..], b"raddata://G0/")
                        .map(|rel| current_pos + 1 + rel)
                } else {
                    None
                };
                let end = next_pos.unwrap_or(rawdata.len());
                let trimmed = trim_bytes(&rawdata[current_pos..end]);
                if !trimmed.is_empty() {
                    uris.push(trimmed.to_vec());
                }
                match next_pos {
                    Some(np) => current_pos = np,
                    None => break,
                }
            }

            if uris.is_empty() {
                return Err(SpecUtilsError::SpecFile(
                    "No URIs found in input.".to_owned(),
                ));
            }

            // Try decoding directly, then after 1x url_decode, then after 2x url_decode (e.g. mailto)
            let url_spectra = match decode_spectrum_urls(&uris) {
                Ok(specs) => specs,
                Err(e1) => {
                    for uri in &mut uris {
                        *uri = url_decode_bytes(&*uri);
                    }
                    match decode_spectrum_urls(&uris) {
                        Ok(specs) => specs,
                        Err(e2) => {
                            for uri in &mut uris {
                                *uri = url_decode_bytes(&*uri);
                            }
                            decode_spectrum_urls(&uris).map_err(|e3| {
                                SpecUtilsError::SpecFile(format!(
                                    "Failed to decode URL to spectra: '{e1}', or '{e2}' (after trying url-decode), or '{e3}' (after trying url-decode another time)."
                                ))
                            })?
                        }
                    }
                }
            };

            if url_spectra.is_empty() {
                return Err(SpecUtilsError::SpecFile(
                    "Failed to decode URL spectra.".to_owned(),
                ));
            }

            to_spec_file(&url_spectra)
        })();

        match attempt {
            Ok(specfile) => {
                *self = specfile;
                true
            }
            Err(_) => {
                self.reset();
                let _ = input.seek(SeekFrom::Start(start_pos));
                false
            }
        }
    }

    /// Writes this [`SpecFile`] as one or more spectrum URIs to `output`.
    ///
    /// If `num_uris == 1` or there is only one measurement, all measurements (up to 9) are
    /// written into a single URI. If `num_uris > 1` and there are multiple measurements, they
    /// are summed into a single spectrum and split across `num_uris` URIs separated by `"\n\r"`.
    // Ported from: src/SpecFile_uri.cpp:SpecFile::write_uri
    pub fn write_uri<W: Write>(
        &self,
        output: &mut W,
        num_uris: usize,
        encode_options: u8,
    ) -> Result<bool> {
        if num_uris > 9 {
            return Err(SpecUtilsError::SpecFile(format!(
                "SpecFile::write_uri: invalid number ({num_uris}) of URIs specified."
            )));
        }

        if self.measurements.is_empty() {
            return Ok(false);
        }

        let detector_model = match self.detector_type {
            DetectorType::Unknown => self.instrument_model.clone(),
            dt => detector_type_to_string(dt).to_owned(),
        };

        let specs: Vec<Arc<crate::spec_file::Measurement>> =
            if num_uris == 1 || self.measurements.len() == 1 {
                if self.measurements.len() > 9 {
                    return Ok(false);
                }
                self.measurements.clone()
            } else {
                match self.sum_measurements(&self.sample_numbers, &self.detector_names, None) {
                    Ok(Some(sum)) => vec![Arc::new(sum)],
                    Ok(None) | Err(_) => return Ok(false),
                }
            };

        let mut spectra = to_url_spectra(&specs, &detector_model)?;
        for s in &mut spectra {
            s.serial_number = self.instrument_id.clone();
        }

        let uris = url_encode_spectra(&spectra, encode_options, num_uris)?;
        for (i, uri) in uris.iter().enumerate() {
            if i > 0 && output.write_all(b"\n\r").is_err() {
                return Ok(false);
            }
            if output.write_all(uri.as_bytes()).is_err() {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Default URI writer used by [`SpecFile::write`] for [`SaveSpectrumAsType::Uri`].
    pub(crate) fn write_uri_default<W: Write>(&self, ostr: &mut W) -> bool {
        self.write_uri(ostr, 1, encode_options::USE_URL_SAFE_BASE64)
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date_time::{DateParseEndianType, time_from_string};
    use crate::energy_calibration::EnergyCalibration;
    use crate::spec_file::Measurement;
    use crate::spec_file::enums::{SourceType, cleanup_flags};

    fn make_test_spec_file() -> SpecFile {
        let mut sf = SpecFile::new();
        sf.set_instrument_model("TestModel");
        sf.set_instrument_id("SN12345");

        let mut m = Measurement::new();
        m.set_source_type(SourceType::Foreground);
        m.set_title("URI Roundtrip");
        m.set_start_time(time_from_string(
            "2020-01-01T01:00:00".to_owned(),
            DateParseEndianType::MiddleEndianFirst,
        ));
        m.set_position(-121.758858, 37.675911, crate::date_time::TimePoint::ZERO);
        m.set_neutron_counts(vec![42.0], 0.0);
        let counts: Vec<f32> = (0..128).map(|i| ((i * 7) % 100) as f32).collect();
        m.set_gamma_counts(Some(Arc::new(counts)), 119.5, 120.0);
        let mut cal = EnergyCalibration::new();
        assert!(cal.set_polynomial(128, &[0.0, 3.0], &[]).is_ok());
        assert!(m.set_energy_calibration(Arc::new(cal)).is_ok());

        assert!(sf.add_measurement(m, false).is_ok());
        assert!(
            sf.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .is_ok()
        );
        sf
    }

    #[test]
    fn spec_file_uri_roundtrip_single_multi_and_mailto() {
        let sf = make_test_spec_file();

        // Single URI with default base64url
        let mut buf = Vec::new();
        assert!(sf.write_uri_default(&mut buf));
        let mut loaded = SpecFile::new();
        assert!(loaded.load_from_uri(&mut Cursor::new(&buf)));
        assert_eq!(loaded.num_measurements(), 1);
        assert_eq!(loaded.instrument_model(), "TestModel");
        assert_eq!(loaded.instrument_id(), "SN12345");
        assert_eq!(loaded.measurements()[0].title(), "URI Roundtrip");
        assert!(
            (loaded.measurements()[0].gamma_count_sum() - sf.measurements()[0].gamma_count_sum())
                .abs()
                < 1e-3
        );

        // Literal URI string via load_uri_file
        if let Ok(uri_str) = String::from_utf8(buf) {
            let mut from_str = SpecFile::new();
            assert!(from_str.load_uri_file(&uri_str));
            assert_eq!(from_str.num_measurements(), 1);
        }

        // Multi-part URI (3 parts)
        let mut mp_buf = Vec::new();
        let mp_ok = sf.write_uri(&mut mp_buf, 3, 0x00);
        assert!(mp_ok.is_ok());
        assert_eq!(mp_ok.ok(), Some(true));
        let mut loaded_mp = SpecFile::new();
        assert!(loaded_mp.load_from_uri(&mut Cursor::new(&mp_buf)));
        assert_eq!(loaded_mp.num_measurements(), 1);
        assert!(
            (loaded_mp.measurements()[0].gamma_count_sum()
                - sf.measurements()[0].gamma_count_sum())
            .abs()
                < 1e-3
        );

        // Mailto URI
        let mut mailto_buf = Vec::new();
        let mailto_ok = sf.write_uri(&mut mailto_buf, 1, encode_options::AS_MAIL_TO_URI);
        assert_eq!(mailto_ok.ok(), Some(true));
        let mut loaded_mailto = SpecFile::new();
        assert!(loaded_mailto.load_from_uri(&mut Cursor::new(&mailto_buf)));
        assert_eq!(loaded_mailto.num_measurements(), 1);

        // Invalid num_uris > 9 errors
        let mut dummy = Vec::new();
        assert!(sf.write_uri(&mut dummy, 10, 0).is_err());

        // Multi-measurement SpecFile written to multi-part URI (sums measurements)
        let mut multi_sf = make_test_spec_file();
        let mut m2 = Measurement::new();
        m2.set_source_type(SourceType::Background);
        m2.set_sample_number(2);
        let counts2: Vec<f32> = (0..128).map(|i| ((i * 3) % 50) as f32).collect();
        m2.set_gamma_counts(Some(Arc::new(counts2)), 50.0, 50.5);
        let mut cal2 = EnergyCalibration::new();
        assert!(cal2.set_polynomial(128, &[0.0, 3.0], &[]).is_ok());
        assert!(m2.set_energy_calibration(Arc::new(cal2)).is_ok());
        assert!(multi_sf.add_measurement(m2, false).is_ok());
        assert!(
            multi_sf
                .cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .is_ok()
        );

        let mut summed_buf = Vec::new();
        assert_eq!(
            multi_sf.write_uri(&mut summed_buf, 2, 0x00).ok(),
            Some(true)
        );
        let mut loaded_sum = SpecFile::new();
        assert!(loaded_sum.load_from_uri(&mut Cursor::new(&summed_buf)));
        assert_eq!(loaded_sum.num_measurements(), 1);
        assert!(
            (loaded_sum.measurements()[0].gamma_count_sum() - multi_sf.gamma_count_sum()).abs()
                < 1e-2
        );

        // Failure rewinds and resets
        let bad = b"not a valid spectrum uri at all, longer than 20 bytes";
        let mut cursor = Cursor::new(&bad[..]);
        assert!(cursor.seek(SeekFrom::Start(4)).is_ok());
        let mut fail_sf = make_test_spec_file();
        assert!(!fail_sf.load_from_uri(&mut cursor));
        assert_eq!(fail_sf.num_measurements(), 0);
        assert_eq!(cursor.position(), 4);
    }
}
