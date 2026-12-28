// Ported from: src/SpecFile_mca.cpp

//! Amptek `.mca` (`<<PMCA SPECTRUM>>`) ASCII spectrum file parser.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::date_time::{DateParseEndianType, time_from_string};
use crate::energy_calibration::EnergyCalibration;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::cleanup_flags;
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{parse_float_bytes, split, split_to_floats_bytes, starts_with};

/// Maximum Amptek MCA file size (2.5 MiB), well above expected 16k-channel spectra.
const MAX_AMPTEK_FILE_SIZE: u64 = 2_621_440;
const AMPTEK_MAGIC: &[u8; 17] = b"<<PMCA SPECTRUM>>";

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn find_bytes_from(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let slice = haystack.get(from..)?;
    find_bytes(slice, needle).map(|rel| from + rel)
}

/// Extracts the text on the line immediately following `heading` up to the first `\r` or `\n`.
/// Returns an empty slice if `heading` or a terminating `\r`/`\n` is not found.
fn get_amptek_mca_line_info<'a>(data: &'a [u8], heading: &[u8]) -> &'a [u8] {
    let Some(pos) = find_bytes(data, heading) else {
        return &[];
    };
    let Some(rel_end) = data[pos..].iter().position(|&b| b == b'\r' || b == b'\n') else {
        return &[];
    };
    let start = pos + heading.len();
    let end = pos + rel_end;
    data.get(start..end).unwrap_or(&[])
}

impl SpecFile {
    /// Loads an Amptek `.mca` spectrum file from disk.
    // Ported from: src/SpecFile_mca.cpp:SpecFile::load_amptek_file
    pub fn load_amptek_file(&mut self, filename: &str) -> bool {
        self.reset();

        let Ok(mut input) = File::open(filename) else {
            return false;
        };

        let success = self.load_from_amptek_mca(&mut input);
        if success {
            self.filename = filename.to_owned();
        }
        success
    }

    /// Loads an Amptek `.mca` spectrum from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_mca.cpp:SpecFile::load_from_amptek_mca
    pub fn load_from_amptek_mca<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        if self.load_from_amptek_mca_inner(input, orig_pos).is_ok() {
            true
        } else {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            false
        }
    }

    fn load_from_amptek_mca_inner<R: Read + Seek>(
        &mut self,
        input: &mut R,
        orig_pos: u64,
    ) -> std::result::Result<(), ()> {
        let mut firstline = [0u8; 17];
        input.read_exact(&mut firstline).map_err(|_| ())?;

        if &firstline != AMPTEK_MAGIC {
            return Err(());
        }

        let eof_pos = input.seek(SeekFrom::End(0)).map_err(|_| ())?;
        input.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;

        if eof_pos < orig_pos {
            return Err(());
        }
        let filesize_u64 = eof_pos - orig_pos;
        if filesize_u64 > MAX_AMPTEK_FILE_SIZE {
            return Err(());
        }
        let filesize = usize::try_from(filesize_u64).map_err(|_| ())?;

        let mut filedata = vec![0u8; filesize];
        input.read_exact(&mut filedata).map_err(|_| ())?;

        let mut meas = Measurement::new();

        let tag_info = get_amptek_mca_line_info(&filedata, b"TAG - ");
        if !tag_info.is_empty() {
            self.remarks
                .push(format!("Tag: {}", String::from_utf8_lossy(tag_info)));
        }

        let desc_info = get_amptek_mca_line_info(&filedata, b"DESCRIPTION - ");
        if !desc_info.is_empty() {
            self.remarks.push(format!(
                "Description: {}",
                String::from_utf8_lossy(desc_info)
            ));
        }

        let mut energy_gain = 0.0_f32;
        let gain_info = get_amptek_mca_line_info(&filedata, b"GAIN - ");
        if !gain_info.is_empty() {
            energy_gain = parse_float_bytes(gain_info).unwrap_or(0.0);
        }

        let lt_info = get_amptek_mca_line_info(&filedata, b"LIVE_TIME - ");
        if !lt_info.is_empty() {
            meas.live_time = parse_float_bytes(lt_info).unwrap_or(0.0);
        }

        let rt_info = get_amptek_mca_line_info(&filedata, b"REAL_TIME - ");
        if !rt_info.is_empty() {
            meas.real_time = parse_float_bytes(rt_info).unwrap_or(0.0);
        }

        let st_info = get_amptek_mca_line_info(&filedata, b"START_TIME - ");
        if !st_info.is_empty() {
            meas.start_time = time_from_string(
                String::from_utf8_lossy(st_info).into_owned(),
                DateParseEndianType::MiddleEndianFirst,
            );
        }

        let sn_info = get_amptek_mca_line_info(&filedata, b"SERIAL_NUMBER - ");
        if !sn_info.is_empty() {
            self.instrument_id = String::from_utf8_lossy(sn_info).into_owned();
        }

        let mut datastart = find_bytes(&filedata, b"<<DATA>>").ok_or(())? + 8;
        while datastart < filedata.len() && !filedata[datastart].is_ascii_digit() {
            datastart += 1;
        }

        let dataend = find_bytes_from(&filedata, b"<<END>>", datastart).ok_or(())?;
        let datalen = dataend.checked_sub(datastart + 1).ok_or(())?;

        let mut counts = Vec::new();
        let success =
            split_to_floats_bytes(&filedata[datastart..datastart + datalen], &mut counts, 0);
        if !success || counts.len() < 2 {
            return Err(());
        }

        if energy_gain > 0.0 && f64::from(energy_gain) < 100.0 {
            let mut newcal = EnergyCalibration::new();
            if newcal
                .set_polynomial(counts.len(), &[0.0_f32, energy_gain], &[])
                .is_ok()
            {
                meas.energy_calibration = Arc::new(newcal);
            }
        }

        meas.gamma_count_sum = counts.iter().map(|&f| f64::from(f)).sum();
        meas.gamma_counts = Some(Arc::new(counts));

        if let Some(dp5start) = find_bytes(&filedata, b"<<DP5 CONFIGURATION>>")
            && let Some(dp5end) = find_bytes_from(&filedata, b"<<DP5 CONFIGURATION END>>", dp5start)
        {
            let data = String::from_utf8_lossy(&filedata[dp5start..dp5end]);
            let lines = split(&data, "\r\n");
            for line in lines.into_iter().skip(1) {
                meas.remarks.push(line);
            }
        }

        if let Some(dppstart) = find_bytes(&filedata, b"<<DPP STATUS>>")
            && let Some(dppend) = find_bytes_from(&filedata, b"<<DPP STATUS END>>", dppstart)
        {
            let data = String::from_utf8_lossy(&filedata[dppstart..dppend]);
            let lines = split(&data, "\r\n");
            for line in lines.into_iter().skip(1) {
                if starts_with(&line, "Serial Number: ") && self.instrument_id.len() < 3 {
                    self.instrument_id = line[15..].to_owned();
                } else if starts_with(&line, "Device Type: ") {
                    self.instrument_model = line[13..].to_owned();
                } else {
                    self.remarks.push(line);
                }
            }
        }

        self.measurements.push(Arc::new(meas));
        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
            .map_err(|_| ())?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date_time::is_special;
    use std::io::Cursor;

    #[test]
    fn mca_parse_full_file() {
        let content = concat!(
            "<<PMCA SPECTRUM>>\r\n",
            "TAG - LiveData\r\n",
            "DESCRIPTION - Test Amptek Run\r\n",
            "GAIN - 0.5\r\n",
            "LIVE_TIME - 100.25\r\n",
            "REAL_TIME - 102.50\r\n",
            "START_TIME - 03/15/2021 14:22:33\r\n",
            "SERIAL_NUMBER - 12\r\n",
            "<<DATA>>\r\n",
            "0\r\n",
            "5\r\n",
            "10\r\n",
            "15\r\n",
            "<<END>>\r\n",
            "<<DP5 CONFIGURATION>>\r\n",
            "CLCK=20;\r\n",
            "TPEA=1.6;\r\n",
            "<<DP5 CONFIGURATION END>>\r\n",
            "<<DPP STATUS>>\r\n",
            "Device Type: DP5\r\n",
            "Serial Number: 98765\r\n",
            "Board Temp: 32C\r\n",
            "<<DPP STATUS END>>\r\n",
        );

        let mut sf = SpecFile::new();
        let mut cursor = Cursor::new(content.as_bytes());
        assert!(sf.load_from_amptek_mca(&mut cursor));
        assert_eq!(sf.num_measurements(), 1);
        assert_eq!(sf.instrument_id(), "98765");
        assert_eq!(sf.instrument_model(), "DP5");
        assert!(sf.remarks().iter().any(|r| r == "Tag: LiveData"));
        assert!(
            sf.remarks()
                .iter()
                .any(|r| r == "Description: Test Amptek Run")
        );
        assert!(sf.remarks().iter().any(|r| r == "Board Temp: 32C"));

        let Ok(m) = sf.measurement_at_index(0) else {
            return;
        };
        assert!((m.live_time() - 100.25).abs() < 1e-4);
        assert!((m.real_time() - 102.50).abs() < 1e-4);
        assert!(!is_special(m.start_time()));
        assert_eq!(m.num_gamma_channels(), 4);
        assert!((m.gamma_count_sum() - 30.0).abs() < 1e-6);
        assert!(m.energy_calibration().valid());
        assert_eq!(m.calibration_coeffs(), &[0.0_f32, 0.5_f32]);
        assert!(m.remarks().iter().any(|r| r == "CLCK=20;"));
        assert!(m.remarks().iter().any(|r| r == "TPEA=1.6;"));
    }

    #[test]
    fn mca_large_gain_ignored_and_failure_rewinds() {
        // GAIN >= 100 is ADC channel count, not keV/ch gain.
        let content = "<<PMCA SPECTRUM>>\nGAIN - 2048\nSERIAL_NUMBER - ABCDE\n<<DATA>>\n1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n16\n<<END>>\n<<DPP STATUS>>\nSerial Number: 99999\n<<DPP STATUS END>>\n";
        let mut sf = SpecFile::new();
        assert!(sf.load_from_amptek_mca(&mut Cursor::new(content.as_bytes())));
        assert_eq!(sf.instrument_id(), "ABCDE");
        if let Ok(m) = sf.measurement_at_index(0) {
            // Default calibration applied by cleanup_after_load, not {0, 2048}.
            assert_ne!(m.calibration_coeffs(), &[0.0_f32, 2048.0_f32]);
        }

        // Failure resets self and rewinds stream to original offset.
        let bad = b"xxx<<PMCA SPECTRUM>>\n<<DATA>>\nnot_a_num\n<<END>>\n";
        let mut cursor = Cursor::new(&bad[..]);
        assert!(cursor.seek(SeekFrom::Start(3)).is_ok());
        sf.set_manufacturer("Previous");
        assert!(!sf.load_from_amptek_mca(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(sf.num_measurements(), 0);
        assert_eq!(cursor.position(), 3);
    }
}
