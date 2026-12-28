// Ported from: src/SpecFile_cnf.cpp

//! Canberra Genie 2000 binary `.CNF` spectrum file parser and writer.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use crate::camio::{Camio, CnfGenieExtras, EfficiencyModel};
use crate::date_time::{TimePoint, is_special};
use crate::energy_calibration::{
    EnergyCalType, EnergyCalibration, fullrangefraction_coef_to_polynomial,
};
use crate::spec_file::SpecFile;
use crate::spec_file::analysis::{DetectorAnalysis, DetectorAnalysisResult};
#[cfg(feature = "uri-spectra")]
use crate::spec_file::enums::SourceType;
use crate::spec_file::enums::cleanup_flags;
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{cp1252_to_utf8, print_compact, trim_copy};
use crate::{Result, SpecUtilsError};

#[inline]
fn cnf_text_to_utf8(text: &str) -> String {
    cp1252_to_utf8(text.as_bytes())
}

impl SpecFile {
    /// Loads a Canberra binary `.cnf` file from disk.
    // Ported from: src/SpecFile_cnf.cpp:SpecFile::load_cnf_file
    pub fn load_cnf_file(&mut self, filename: &str) -> bool {
        self.reset();

        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);
        let loaded = self.load_from_cnf(&mut reader);
        if loaded {
            self.filename = filename.to_owned();
        }
        loaded
    }

    /// Populates a single [`Measurement`] (and file-level metadata/analysis) from an already-read
    /// [`Camio`] reader.
    // Ported from: src/SpecFile_cnf.cpp:SpecFile::load_cnf_using_reader
    pub fn load_cnf_using_reader(&mut self, reader: &mut Camio) -> Result<()> {
        let mut meas = Measurement::new();

        // Sample title / ID
        if let Ok(raw_title) = reader.get_sample_title() {
            let sample_id = trim_copy(&cnf_text_to_utf8(&raw_title));
            meas.title.clone_from(&sample_id);
            if !sample_id.is_empty() {
                meas.remarks.push(format!("Sample ID: {sample_id}"));
            }
        }

        // Acquisition, real, and live times (all in the same datablock)
        if let Ok(start_time) = reader.get_acquisition_time() {
            meas.start_time = start_time;
            if let Ok(rt) = reader.get_real_time() {
                meas.real_time = f64::from(rt);
                if let Ok(lt) = reader.get_live_time() {
                    meas.live_time = f64::from(lt);
                }
            }
        }

        meas.sample_number = 1;

        // Energy calibration and spectrum (both required)
        let cal_coefs: Vec<f64> = reader
            .get_energy_calibration()?
            .iter()
            .map(|&v| f64::from(v))
            .collect();
        let spec = reader.get_spectrum()?.to_vec();
        let num_channels = spec.len();

        let mut newcal = EnergyCalibration::new();
        if newcal.set_polynomial(num_channels, &cal_coefs, &[]).is_ok() {
            meas.energy_calibration = Arc::new(newcal);
        } else {
            let mut last_non_zero = 0usize;
            let mut all_zeros = true;
            let mut valid_floats = true;
            for (i, &v) in cal_coefs.iter().enumerate() {
                all_zeros = all_zeros && (v == 0.0);
                valid_floats = valid_floats && (v > -10_000.0) && (v < 1.0e9);
                if v != 0.0 {
                    last_non_zero = i;
                }
            }

            if !all_zeros && !valid_floats {
                return Err(SpecUtilsError::SpecFile(
                    "Calibration parameters were invalid".to_owned(),
                ));
            }

            if valid_floats {
                let mut cal = String::new();
                let count = (last_non_zero + 1).min(cal_coefs.len());
                for (i, &v) in cal_coefs.iter().take(count).enumerate() {
                    if i > 0 {
                        cal.push_str(", ");
                    }
                    cal.push_str(&print_compact(v, 5));
                }
                self.parse_warnings.push(format!(
                    "Energy calibration given in the file is unreasonable: {cal}"
                ));
            }
        }

        // Detector info
        let mut det_name = String::new();
        if let Ok(det_info) = reader.get_detector_info() {
            if !det_info.mca_type.is_empty() {
                self.remarks.push(format!(
                    "MCA Type: {}",
                    trim_copy(&cnf_text_to_utf8(&det_info.mca_type))
                ));
            }
            if !det_info.det_type.is_empty() {
                self.remarks.push(format!(
                    "Detector Type: {}",
                    cnf_text_to_utf8(&det_info.det_type)
                ));
            }
            if !det_info.serial_no.is_empty() {
                self.instrument_id = trim_copy(&cnf_text_to_utf8(&det_info.serial_no));
            }
            det_name = trim_copy(&cnf_text_to_utf8(&det_info.name));
            if !det_name.is_empty() {
                meas.detector_name.clone_from(&det_name);
            }
        }

        // K-edge densitometry info (HKED safeguards)
        let kedge_info = reader.get_kedge_info();
        if kedge_info.has_info {
            if kedge_info.temperature != 0.0 {
                self.remarks.push(format!(
                    "K-edge Sample Temperature: {} deg C",
                    print_compact(f64::from(kedge_info.temperature), 4)
                ));
            }
            if kedge_info.path_length != 0.0 {
                self.remarks.push(format!(
                    "K-edge Path Length: {} cm",
                    print_compact(f64::from(kedge_info.path_length), 4)
                ));
            }
            if kedge_info.u235_enrichment != 0.0 {
                self.remarks.push(format!(
                    "K-edge Declared U-235 Enrichment: {} %",
                    print_compact(f64::from(kedge_info.u235_enrichment), 4)
                ));
            }
            if kedge_info.pu_atomic_weight != 0.0 {
                self.remarks.push(format!(
                    "K-edge Declared Pu Atomic Weight: {} g/mol",
                    print_compact(f64::from(kedge_info.pu_atomic_weight), 5)
                ));
            }
        }

        // Additional SAMP block strings
        if let Some(s) = reader.get_sample_strings() {
            let sample_id = cnf_text_to_utf8(&s.sample_id);
            let sample_type = cnf_text_to_utf8(&s.sample_type);
            let sample_units = cnf_text_to_utf8(&s.sample_units);
            let sample_geometry = cnf_text_to_utf8(&s.sample_geometry);
            let user_name = cnf_text_to_utf8(&s.user_name);
            let sample_desc = cnf_text_to_utf8(&s.sample_desc);

            if !sample_id.is_empty() {
                meas.remarks.push(format!("Sample Type: {sample_id}"));
            }
            if !sample_type.is_empty() {
                meas.remarks
                    .push(format!("Sample Preparation: {sample_type}"));
            }
            if !sample_units.is_empty() {
                meas.remarks.push(format!("Sample Units: {sample_units}"));
            }
            if !sample_geometry.is_empty() {
                meas.remarks
                    .push(format!("Sample Geometry: {sample_geometry}"));
            }
            if !user_name.is_empty() {
                self.measurement_operator = user_name;
            }
            if !sample_desc.is_empty() {
                meas.remarks
                    .push(format!("Sample Description: {sample_desc}"));
            }
        }

        // Convert u32 channel counts to f64
        let mut channel_data = Vec::with_capacity(num_channels);
        for &cnt in &spec {
            let val = f64::from(cnt);
            meas.gamma_count_sum += val;
            channel_data.push(val);
        }
        meas.gamma_counts = Some(Arc::new(channel_data));

        // Nuclide analysis results (convert from uCi to Bq; skip non-detects <= 1e-6 Bq)
        if let Ok(cam_results) = reader.get_nuclides()
            && !cam_results.is_empty()
        {
            let mut new_det_ana = DetectorAnalysis::new();
            for nuc in cam_results {
                let activity = nuc.activity * 37_000.0;
                if activity > 1e-6 {
                    let mut result = DetectorAnalysisResult::new();
                    result.activity = activity;
                    result.nuclide = trim_copy(&cnf_text_to_utf8(&nuc.name));
                    result.real_time = meas.real_time;
                    result.detector.clone_from(&det_name);
                    new_det_ana.results.push(result);
                }
            }
            self.detectors_analysis = Some(Arc::new(new_det_ana));
        }

        // GPS data
        if let Some(gps) = reader.get_gps_data() {
            meas.set_position(gps.longitude, gps.latitude, gps.position_time);
            if gps.speed > 0.0
                && let Some(existing_loc) = meas.location_state()
            {
                let mut loc = (**existing_loc).clone();
                loc.speed = gps.speed;
                meas.location = Some(Arc::new(loc));
            }
        }

        self.measurements.push(Arc::new(meas));
        Ok(())
    }

    /// Loads a Canberra binary CNF spectrum from a seekable stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original stream position.
    // Ported from: src/SpecFile_cnf.cpp:SpecFile::load_from_cnf
    pub fn load_from_cnf<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: Result<()> = (|| {
            let eof_pos = input.seek(SeekFrom::End(0))?;
            input.seek(SeekFrom::Start(orig_pos))?;

            if eof_pos < orig_pos {
                return Err(SpecUtilsError::SpecFile(
                    "Invalid stream position when reading CNF".to_owned(),
                ));
            }

            let size = usize::try_from(eof_pos - orig_pos).map_err(|_| {
                SpecUtilsError::SpecFile("File too large to be a CNF file".to_owned())
            })?;
            if size > 64 * 1024 * 1024 {
                return Err(SpecUtilsError::SpecFile(
                    "File too large to be a CNF file".to_owned(),
                ));
            }

            let mut file_bits = vec![0u8; size];
            input.read_exact(&mut file_bits)?;

            let mut cam = Camio::new();
            cam.read_file(&file_bits)?;
            self.load_cnf_using_reader(&mut cam)?;

            #[cfg(feature = "uri-spectra")]
            self.load_cnf_embedded_files(&mut cam);

            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)?;
            Ok(())
        })();

        if result.is_err() {
            let _ = input.seek(SeekFrom::Start(orig_pos));
            self.reset();
            return false;
        }

        true
    }

    /// Walks any chain of ZIP-compressed embedded background CNF files (`CAMBlock::EMBEDDED_FILE`)
    /// and appends each as a `SourceType::Background` measurement.
    ///
    /// On error mid-chain, keeps all previously decoded measurements and appends a parse warning.
    // Ported from: src/SpecFile_cnf.cpp:SpecFile::load_cnf_embedded_files
    #[cfg(feature = "uri-spectra")]
    pub fn load_cnf_embedded_files(&mut self, reader: &mut Camio) {
        use flate2::Crc;
        use flate2::read::DeflateDecoder;

        const MAX_EMBEDDED_FILES: usize = 64;
        const MAX_EMBEDDED_SIZE: usize = 64 * 1024 * 1024;
        const MAX_TOTAL_EMBEDDED_SIZE: usize = 256 * 1024 * 1024;

        let mut total_embedded_size: usize = 0;
        let mut embedded_reader: Option<Camio> = None;
        let mut num_read: usize = 0;
        let mut last_member_name = String::new();

        let res: Result<()> = (|| {
            loop {
                last_member_name.clear();
                let current = embedded_reader.as_ref().unwrap_or(reader);
                let Some(file) = current.get_embedded_file()? else {
                    break;
                };
                last_member_name.clone_from(&file.member_name);

                if num_read >= MAX_EMBEDDED_FILES {
                    return Err(SpecUtilsError::SpecFile(format!(
                        "more than {MAX_EMBEDDED_FILES} nested files"
                    )));
                }

                let expected_size = file.uncompressed_size as usize;
                if expected_size > MAX_EMBEDDED_SIZE {
                    return Err(SpecUtilsError::SpecFile(format!(
                        "it is too large ({} bytes)",
                        file.uncompressed_size
                    )));
                }

                total_embedded_size = total_embedded_size.saturating_add(expected_size);
                if total_embedded_size > MAX_TOTAL_EMBEDDED_SIZE {
                    return Err(SpecUtilsError::SpecFile(
                        "total size of embedded files is too large".to_owned(),
                    ));
                }

                let file_bits = if file.compression_method == 8 {
                    let decoder = DeflateDecoder::new(file.compressed_data.as_slice());
                    let mut out = Vec::with_capacity(expected_size.min(1024 * 1024));
                    decoder
                        .take((MAX_EMBEDDED_SIZE + 1) as u64)
                        .read_to_end(&mut out)?;
                    if out.len() > MAX_EMBEDDED_SIZE {
                        return Err(SpecUtilsError::SpecFile(
                            "decompressed embedded file exceeds size limit".to_owned(),
                        ));
                    }
                    out
                } else {
                    file.compressed_data
                };

                if file_bits.len() != expected_size {
                    return Err(SpecUtilsError::SpecFile(
                        "decompressed size didnt match expected".to_owned(),
                    ));
                }

                let mut crc = Crc::new();
                crc.update(&file_bits);
                if crc.sum() != file.crc {
                    return Err(SpecUtilsError::SpecFile("CRC check failed".to_owned()));
                }

                let mut next_reader = Camio::new();
                next_reader.read_file(&file_bits)?;

                let mut embedded = SpecFile::new();
                embedded.load_cnf_using_reader(&mut next_reader)?;
                if embedded.measurements.len() != 1 {
                    return Err(SpecUtilsError::SpecFile("no spectrum found".to_owned()));
                }

                let mut meas = (*embedded.measurements[0]).clone();
                meas.parse_warnings.extend(embedded.parse_warnings);
                meas.source_type = SourceType::Background;
                meas.sample_number = (self.measurements.len() + 1) as i32;

                let path = if file.original_path.is_empty() {
                    &file.member_name
                } else {
                    &file.original_path
                };
                meas.remarks.push(format!(
                    "Embedded background file: {}",
                    cnf_text_to_utf8(path)
                ));

                self.measurements.push(Arc::new(meas));
                embedded_reader = Some(next_reader);
                num_read += 1;
            }
            Ok(())
        })();

        if let Err(e) = res {
            let suffix = if last_member_name.is_empty() {
                String::new()
            } else {
                format!(" '{}'", cnf_text_to_utf8(&last_member_name))
            };
            self.parse_warnings.push(format!(
                "Failed to read embedded background file{suffix}: {e}"
            ));
        }
    }

    /// Writes the selected samples and detector numbers as a Canberra binary CNF file.
    // Ported from: src/SpecFile_cnf.cpp:SpecFile::write_cnf
    pub fn write_cnf<W: Write>(
        &self,
        output: &mut W,
        sample_nums: &BTreeSet<i32>,
        det_nums: &BTreeSet<i32>,
    ) -> bool {
        self.write_cnf_with_extras(output, sample_nums, det_nums, None)
    }

    /// Writes the selected samples and detector numbers as a Canberra binary CNF file,
    /// optionally including Genie-specific metadata (nuclide library, shape/efficiency
    /// calibrations, fitted peaks, or spectrum omission for `.nlb` library files).
    // Ported from: src/SpecFile_cnf.cpp:SpecFile::write_cnf(..., genie_extras)
    pub fn write_cnf_with_extras<W: Write>(
        &self,
        output: &mut W,
        sample_nums: &BTreeSet<i32>,
        det_nums: &BTreeSet<i32>,
        genie_extras: Option<&CnfGenieExtras>,
    ) -> bool {
        for &sample in sample_nums {
            if !self.sample_numbers.contains(&sample) {
                return false;
            }
        }
        let sample_nums_used = if sample_nums.is_empty() {
            &self.sample_numbers
        } else {
            sample_nums
        };

        let mut det_names = Vec::new();
        if det_nums.is_empty() {
            det_names.clone_from(&self.detector_names);
        } else {
            for &num in det_nums {
                let Some(pos) = self.detector_numbers.iter().position(|&d| d == num) else {
                    return false;
                };
                det_names.push(self.detector_names[pos].clone());
            }
        }

        let write_result: Result<()> = (|| {
            let Some(summed) = self.sum_measurements(sample_nums_used, &det_names, None)? else {
                return Err(SpecUtilsError::SpecFile(
                    "No measurement to sum for CNF".to_owned(),
                ));
            };
            let Some(gamma_counts) = summed.gamma_counts() else {
                return Err(SpecUtilsError::SpecFile(
                    "No gamma counts for CNF".to_owned(),
                ));
            };
            if gamma_counts.is_empty() {
                return Err(SpecUtilsError::SpecFile(
                    "Empty gamma counts for CNF".to_owned(),
                ));
            }

            let mut cam_obj = Camio::new();

            let energy_cal_coeffs = match summed.energy_calibration_model() {
                EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                    summed.calibration_coeffs().to_vec()
                }
                EnergyCalType::FullRangeFraction => fullrangefraction_coef_to_polynomial(
                    summed.calibration_coeffs(),
                    gamma_counts.len(),
                ),
                EnergyCalType::LowerChannelEdge | EnergyCalType::InvalidEquationType => Vec::new(),
            };

            let start_time = if is_special(summed.start_time()) {
                TimePoint::ZERO
            } else {
                summed.start_time()
            };

            let title = summed.title();
            if !title.is_empty() {
                let mut title_bytes = title.as_bytes().to_vec();
                title_bytes.resize(0x20, 0);
                cam_obj.add_sample_title_bytes(&title_bytes)?;
            }

            cam_obj.add_detector_type(summed.detector_type())?;
            if let Some(extras) = genie_extras {
                if let Some((fwhm_off, fwhm_slope)) = extras.shape_cal {
                    cam_obj.add_shape_calibration(fwhm_off, fwhm_slope)?;
                }
                if let Some((tail_off, tail_slope)) = extras.low_tail_cal {
                    cam_obj.add_low_tail_calibration(tail_off, tail_slope)?;
                }
            }

            let omit_spectrum = genie_extras.is_some_and(|e| e.omit_spectrum);
            let omit_energy_cal =
                omit_spectrum && genie_extras.is_some_and(|e| e.omit_energy_calibration);

            if omit_energy_cal {
                cam_obj.add_energy_calibration(&[])?;
            } else {
                let cal_f32: Vec<f32> = energy_cal_coeffs.iter().map(|&c| c as f32).collect();
                cam_obj.add_energy_calibration(&cal_f32)?;
            }

            if let Some(extras) = genie_extras {
                for ll in &extras.library_lines {
                    cam_obj.add_line_and_nuclide(
                        ll.energy,
                        ll.yield_pct,
                        &ll.nuclide_name,
                        ll.half_life_seconds,
                        "S",
                        ll.no_weight_mean,
                        ll.energy_uncert,
                        ll.yield_uncert,
                        ll.half_life_uncert_seconds,
                        ll.is_key_line,
                    )?;
                }

                if extras.eff_model != EfficiencyModel::NotReadin {
                    cam_obj.add_efficiency_model(extras.eff_model);
                }

                if !extras.eff_points.is_empty() {
                    cam_obj.add_efficiency_points(&extras.eff_points);
                }

                if !extras.eff_fit_coeffs.is_empty() {
                    cam_obj.add_efficiency_fit(
                        &extras.eff_fit_coeffs,
                        extras.eff_fit_reference_energy,
                        extras.eff_fit_chi_square,
                        &extras.eff_detector_name,
                    )?;
                }

                if !extras.peaks.is_empty() {
                    cam_obj.add_peaks(&extras.peaks);
                }
            }

            if !is_special(start_time) {
                cam_obj.add_acquisition_time(start_time)?;
            }
            cam_obj.add_live_time(summed.live_time() as f32)?;
            cam_obj.add_real_time(summed.real_time() as f32)?;

            if summed.has_gps_info() {
                if !is_special(summed.position_time()) {
                    cam_obj.add_gps_data_with_time(
                        summed.latitude(),
                        summed.longitude(),
                        summed.speed() as f32,
                        summed.position_time(),
                    )?;
                } else {
                    cam_obj.add_gps_data(
                        summed.latitude(),
                        summed.longitude(),
                        summed.speed() as f32,
                    )?;
                }
            }

            if !omit_spectrum {
                let counts_f32: Vec<f32> = gamma_counts.iter().map(|&c| c as f32).collect();
                cam_obj.add_spectrum_f32(&counts_f32)?;
            }

            let cnf_file = cam_obj.create_cam_file()?;
            output.write_all(cnf_file)?;
            Ok(())
        })();

        write_result.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::{Cursor, Seek, SeekFrom};
    use std::sync::Arc;

    use crate::camio::{
        CamBlock, Camio, CnfGenieExtras, EfficiencyModel, EfficiencyPoint, LibraryLine, Peak,
    };
    use crate::date_time::TimePoint;
    use crate::energy_calibration::{EnergyCalType, EnergyCalibration};
    use crate::spec_file::SpecFile;
    use crate::spec_file::measurement::Measurement;
    use crate::{Result, SpecUtilsError};

    #[test]
    fn cnf_specfile_roundtrip_and_rewind() -> Result<()> {
        let mut sf = SpecFile::new();
        let mut meas = Measurement::new();
        let counts: Vec<f64> = (0..1024).map(|i| (i % 100) as f64).collect();
        meas.set_gamma_counts(Some(Arc::new(counts.clone())), 120.5, 125.25);

        let mut cal = EnergyCalibration::new();
        cal.set_polynomial(1024, &[-2.5, 2.95, 0.0001], &[])?;
        meas.set_energy_calibration(Arc::new(cal))?;

        let Some(tp) = TimePoint::from_ymd_hms_micro(2022, 8, 19, 10, 20, 30, 500_000) else {
            return Err(SpecUtilsError::SpecFile("bad test date".to_owned()));
        };
        meas.set_start_time(tp);
        meas.set_title("Test CNF Spectrum");
        meas.set_position(-121.70, 37.68, tp);
        sf.add_measurement(meas, true)?;

        let mut buf = Vec::new();
        assert!(sf.write_cnf(&mut buf, &BTreeSet::new(), &BTreeSet::new()));

        let mut loaded = SpecFile::new();
        let mut cur = Cursor::new(buf.as_slice());
        assert!(loaded.load_from_cnf(&mut cur));
        assert_eq!(loaded.num_measurements(), 1);
        let m = loaded.measurement_at_index(0)?;
        assert_eq!(m.title(), "Test CNF Spectrum");
        assert_eq!(m.num_gamma_channels(), 1024);
        assert!((m.live_time() - 120.5).abs() < 1e-3);
        assert!((m.real_time() - 125.25).abs() < 1e-3);
        assert_eq!(m.start_time(), tp);
        assert_eq!(m.energy_calibration_model(), EnergyCalType::Polynomial);
        assert!((m.calibration_coeffs()[0] - (-2.5)).abs() < 1e-3);
        assert!((m.calibration_coeffs()[1] - 2.95).abs() < 1e-3);
        assert!(m.has_gps_info());
        assert!((m.latitude() - 37.68).abs() < 1e-6);
        assert!((m.longitude() - (-121.70)).abs() < 1e-6);
        assert_eq!(m.position_time(), tp);

        // Failure resets self and rewinds stream to original position
        let junk = vec![0xAAu8; 3000];
        let mut bad_cur = Cursor::new(junk.as_slice());
        bad_cur.seek(SeekFrom::Start(42))?;
        assert!(!loaded.load_from_cnf(&mut bad_cur));
        assert_eq!(bad_cur.stream_position()?, 42);
        assert_eq!(loaded.num_measurements(), 0);

        Ok(())
    }

    #[test]
    fn cnf_windows_1252_text_decoded_as_utf8() -> Result<()> {
        let title_after_reading = |title_bytes: &[u8]| -> Result<String> {
            let mut writer = Camio::new();
            writer.add_energy_calibration(&[0.0, 3.0])?;
            writer.add_sample_title_bytes(title_bytes)?;
            writer.add_spectrum_u32(&vec![1u32; 1024])?;
            let data = writer.create_cam_file()?.to_vec();

            let mut spec = SpecFile::new();
            let mut cur = Cursor::new(data.as_slice());
            assert!(spec.load_from_cnf(&mut cur));
            assert_eq!(spec.num_measurements(), 1);
            Ok(spec.measurement_at_index(0)?.title().to_owned())
        };

        // Windows-1252 "Fondo bote vacío" (0xED = 'í')
        assert_eq!(
            title_after_reading(b"Fondo bote vac\xEDo")?,
            "Fondo bote vac\u{00ED}o"
        );
        // Already UTF-8 is preserved
        assert_eq!(
            title_after_reading("Fondo bote vac\u{00ED}o".as_bytes())?,
            "Fondo bote vac\u{00ED}o"
        );
        assert_eq!(title_after_reading(b"Background")?, "Background");
        Ok(())
    }

    #[test]
    fn cnf_write_with_extras_and_nlb_omit_spectrum() -> Result<()> {
        let mut sf = SpecFile::new();
        let mut meas = Measurement::new();
        meas.set_gamma_counts(Some(Arc::new(vec![5.0_f64; 512])), 60.0, 62.0);
        let mut cal = EnergyCalibration::new();
        cal.set_polynomial(512, &[0.0, 3.0], &[])?;
        meas.set_energy_calibration(Arc::new(cal))?;
        meas.set_title("ExtrasTest");
        sf.add_measurement(meas, true)?;

        let extras = CnfGenieExtras {
            library_lines: vec![LibraryLine {
                nuclide_name: "Cs-137".to_owned(),
                half_life_seconds: 30.07 * 31_557_600.0,
                energy: 661.657,
                yield_pct: 85.1,
                ..LibraryLine::default()
            }],
            shape_cal: Some((0.9, 0.04)),
            low_tail_cal: Some((3.0, 0.002)),
            eff_model: EfficiencyModel::Dual,
            eff_points: vec![EfficiencyPoint {
                index: 0,
                energy: 661.7,
                efficiency: 0.01,
                efficiency_uncertainty: 0.0005,
            }],
            eff_fit_coeffs: vec![-2.0, -0.6],
            eff_fit_reference_energy: 1260.0,
            eff_fit_chi_square: 1.0,
            eff_detector_name: "GeDet".to_owned(),
            peaks: vec![Peak::new(
                661.7,
                220.5,
                0.1,
                1.9,
                Peak::NO_LOW_TAIL,
                1000.0,
                35.0,
                200.0,
                30.0,
                16.6,
                3.5,
                210,
                230,
            )],
            omit_spectrum: false,
            omit_energy_calibration: false,
        };

        let mut buf = Vec::new();
        assert!(sf.write_cnf_with_extras(
            &mut buf,
            &BTreeSet::new(),
            &BTreeSet::new(),
            Some(&extras),
        ));

        let mut reader = Camio::new();
        reader.read_file(&buf)?;
        assert_eq!(reader.get_peaks()?.len(), 1);
        assert_eq!(reader.get_lines()?.len(), 1);
        assert_eq!(reader.get_efficiency_points()?.len(), 1);
        assert_eq!(reader.get_efficiency_model(), EfficiencyModel::Dual);

        // Library-only (.nlb) mode: omit_spectrum + omit_energy_calibration
        let mut nlb_extras = extras;
        nlb_extras.omit_spectrum = true;
        nlb_extras.omit_energy_calibration = true;
        let mut nlb_buf = Vec::new();
        assert!(sf.write_cnf_with_extras(
            &mut nlb_buf,
            &BTreeSet::new(),
            &BTreeSet::new(),
            Some(&nlb_extras),
        ));
        let mut nlb_reader = Camio::new();
        nlb_reader.read_file(&nlb_buf)?;
        assert!(nlb_reader.get_spectrum().is_err());
        assert_eq!(nlb_reader.get_lines()?.len(), 1);

        // Directory slot > 28 loaded via SpecFile::load_from_cnf
        let spec_id = CamBlock::Spec.as_u32();
        let mut moved = buf.clone();
        let mut spec_slot = 40usize;
        for i in 0..28 {
            let off = 0x70 + i * 0x30;
            let id =
                u32::from_le_bytes([moved[off], moved[off + 1], moved[off + 2], moved[off + 3]]);
            if id == spec_id {
                spec_slot = i;
                break;
            }
        }
        assert!(spec_slot < 28);
        let entry = buf[0x70 + spec_slot * 0x30..0x70 + (spec_slot + 1) * 0x30].to_vec();
        moved[0x70 + 35 * 0x30..0x70 + 36 * 0x30].copy_from_slice(&entry);
        moved[0x70 + spec_slot * 0x30..0x70 + (spec_slot + 1) * 0x30].fill(0);

        let mut loaded_moved = SpecFile::new();
        let mut cur = Cursor::new(moved.as_slice());
        assert!(loaded_moved.load_from_cnf(&mut cur));
        assert_eq!(
            loaded_moved.measurement_at_index(0)?.num_gamma_channels(),
            512
        );

        Ok(())
    }

    #[cfg(feature = "uri-spectra")]
    fn make_cnf_with_embedded(
        counts: &[u32],
        title: &str,
        embedded_cnf: &[u8],
        corrupt_crc: bool,
    ) -> Result<Vec<u8>> {
        use flate2::write::DeflateEncoder;
        use flate2::{Compression, Crc};
        use std::io::Write;

        let mut writer = Camio::new();
        writer.add_energy_calibration(&[0.0, 3.0])?;
        writer.add_sample_title(title)?;
        writer.add_real_time(100.0)?;
        writer.add_live_time(99.0)?;
        writer.add_spectrum_u32(counts)?;
        let mut data = writer.create_cam_file()?.to_vec();

        if embedded_cnf.is_empty() {
            return Ok(data);
        }

        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(embedded_cnf)?;
        let raw = enc.finish()?;

        let mut crc_h = Crc::new();
        crc_h.update(embedded_cnf);
        let mut crc = crc_h.sum();
        if corrupt_crc {
            crc ^= 0x1;
        }

        let member_name = b"bkg.CNF";
        let mut zip = Vec::new();
        zip.extend_from_slice(&0x0403_4B50_u32.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&8u16.to_le_bytes()); // DEFLATE
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(embedded_cnf.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(member_name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(member_name);
        zip.extend_from_slice(&raw);

        let header_size = 0x110u32;
        let path = b"C:\\GENIE2K\\CAMFILES\\bkg.CNF";
        let mut block = Vec::new();
        block.extend_from_slice(&header_size.to_le_bytes());
        block.extend_from_slice(&(header_size + zip.len() as u32).to_le_bytes());
        block.extend_from_slice(&CamBlock::EMBEDDED_FILE.as_u32().to_le_bytes());
        block.extend_from_slice(path);
        block.resize(header_size as usize, 0);
        block.extend_from_slice(&zip);

        let block_pos = (512 * data.len().div_ceil(512)) as u32;
        data.resize(block_pos as usize, 0);
        data.extend_from_slice(&block);

        for i in 0..28 {
            let entry = 0x70 + i * 0x30;
            let id = u32::from_le_bytes([
                data[entry],
                data[entry + 1],
                data[entry + 2],
                data[entry + 3],
            ]);
            if id != 0 {
                continue;
            }
            data[entry..entry + 4].copy_from_slice(&CamBlock::EMBEDDED_FILE.as_u32().to_le_bytes());
            data[entry + 0x0A..entry + 0x0E].copy_from_slice(&block_pos.to_le_bytes());
            return Ok(data);
        }

        Err(SpecUtilsError::SpecFile(
            "No free CAM header slot".to_owned(),
        ))
    }

    #[cfg(feature = "uri-spectra")]
    #[test]
    fn cnf_embedded_background_files() -> Result<()> {
        use crate::spec_file::enums::SourceType;

        let oldest_counts = vec![1u32; 256];
        let middle_counts = vec![2u32; 300];
        let outer_counts = vec![3u32; 1024];

        let oldest = make_cnf_with_embedded(&oldest_counts, "Oldest", &[], false)?;
        let middle = make_cnf_with_embedded(&middle_counts, "Middle", &oldest, false)?;

        // Chain of embedded files is read
        let outer = make_cnf_with_embedded(&outer_counts, "Outer", &middle, false)?;
        let mut spec = SpecFile::new();
        let mut cur = Cursor::new(outer.as_slice());
        assert!(spec.load_from_cnf(&mut cur));
        assert_eq!(spec.num_measurements(), 3);
        assert!(spec.parse_warnings().is_empty());

        assert_eq!(spec.measurement_at_index(0)?.title(), "Outer");
        assert_ne!(
            spec.measurement_at_index(0)?.source_type(),
            SourceType::Background
        );
        assert_eq!(spec.measurement_at_index(0)?.num_gamma_channels(), 1024);

        assert_eq!(spec.measurement_at_index(1)?.title(), "Middle");
        assert_eq!(
            spec.measurement_at_index(1)?.source_type(),
            SourceType::Background
        );
        assert_eq!(spec.measurement_at_index(1)?.num_gamma_channels(), 300);
        assert!((spec.measurement_at_index(1)?.gamma_count_sum() - 600.0).abs() < 1e-6);

        assert_eq!(spec.measurement_at_index(2)?.title(), "Oldest");
        assert_eq!(
            spec.measurement_at_index(2)?.source_type(),
            SourceType::Background
        );
        assert_eq!(spec.measurement_at_index(2)?.num_gamma_channels(), 256);

        let expected_samples: BTreeSet<i32> = [1, 2, 3].into_iter().collect();
        assert_eq!(spec.sample_numbers(), &expected_samples);

        // Corrupt embedded file keeps the files already read
        let bad_middle = make_cnf_with_embedded(&middle_counts, "Middle", &oldest, true)?;
        let outer_bad = make_cnf_with_embedded(&outer_counts, "Outer", &bad_middle, false)?;
        let mut spec_bad = SpecFile::new();
        let mut cur_bad = Cursor::new(outer_bad.as_slice());
        assert!(spec_bad.load_from_cnf(&mut cur_bad));
        assert_eq!(spec_bad.num_measurements(), 2);
        assert_eq!(spec_bad.measurement_at_index(1)?.title(), "Middle");
        assert_eq!(spec_bad.parse_warnings().len(), 1);
        assert!(spec_bad.parse_warnings()[0].contains("CRC"));

        // Deep nesting is capped at 64 embedded files (+ 1 outer = 65)
        let mut chain = oldest;
        let level_counts = vec![1u32; 64];
        for _ in 0..100 {
            chain = make_cnf_with_embedded(&level_counts, "Level", &chain, false)?;
        }
        let mut spec_deep = SpecFile::new();
        let mut cur_deep = Cursor::new(chain.as_slice());
        assert!(spec_deep.load_from_cnf(&mut cur_deep));
        assert_eq!(spec_deep.num_measurements(), 65);
        assert_eq!(spec_deep.parse_warnings().len(), 1);
        assert!(spec_deep.parse_warnings()[0].contains("nested"));

        Ok(())
    }
}
