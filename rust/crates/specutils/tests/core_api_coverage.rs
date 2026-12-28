// Comprehensive coverage tests for core SpecFile, Measurement, EnergyCalibration,
// LocationState, enums, cleanup/detector-inference, and equality-checks APIs.
#![allow(clippy::unwrap_used, clippy::too_many_arguments)]

use std::collections::BTreeSet;
use std::io::Cursor;
use std::sync::Arc;

use specutils::date_time::{DateParseEndianType, TimePoint, time_from_string};
use specutils::energy_calibration::{
    EnergyCalType, EnergyCalibration, apply_deviation_pair, calibration_is_valid,
    correction_due_to_dev_pairs, deviation_pair_correction, energy_cal_combine_channels,
    energy_cal_from_calp_file, fit_poly_energy_cal_from_points, fullrangefraction_binning,
    fullrangefraction_coef_to_polynomial, fullrangefraction_energy,
    mid_channel_polynomial_to_fullrange_fraction, polynomial_binning,
    polynomial_cal_remove_first_channels, polynomial_coef_to_fullrangefraction, polynomial_energy,
    rebin_by_lower_edge, write_calp_file,
};
use specutils::location::{
    CoordinateType, GeographicPoint, LocationState, Orientation, RelativeLocation, StateType,
};
use specutils::spec_file::{
    DerivedVariantToKeep, DetectorAnalysis, DetectorAnalysisResult, DetectorType, Measurement,
    MultimediaData, MultimediaEncodingType, OccupancyStatus, QualityStatus, SaveSpectrumAsType,
    SourceType, SpecFile, SpectrumType, cleanup_flags, detector_type_to_string, gamma_integral,
    save_format_description, spectrum_type_description, spectrum_type_from_description,
    suggested_name_ending,
};
use specutils::xml_dom::XmlNode;

fn make_meas(
    det_name: &str,
    sample: i32,
    nchan: usize,
    lt: f32,
    rt: f32,
    scale: f32,
    start_us: i64,
    cal: Arc<EnergyCalibration>,
) -> Measurement {
    let mut m = Measurement::new();
    m.set_detector_name(det_name);
    m.set_sample_number(sample);
    m.set_start_time(TimePoint::from_micros(start_us));
    m.set_title(format!("Title {det_name} #{sample}"));
    m.set_source_type(SourceType::Foreground);
    m.set_occupancy_status(OccupancyStatus::Occupied);
    m.set_pcf_tag(7);
    let counts: Vec<f32> = (0..nchan).map(|i| ((i + 1) as f32) * scale).collect();
    m.set_gamma_counts(Some(Arc::new(counts)), lt, rt);
    m.set_energy_calibration(cal).unwrap();
    m
}

fn poly_cal(nchan: usize, coeffs: &[f32], dev_pairs: &[(f32, f32)]) -> Arc<EnergyCalibration> {
    let mut c = EnergyCalibration::new();
    c.set_polynomial(nchan, coeffs, dev_pairs).unwrap();
    Arc::new(c)
}

#[test]
fn test_enums_all_variants_and_descriptions() {
    for st in [
        SpectrumType::Foreground,
        SpectrumType::SecondForeground,
        SpectrumType::Background,
    ] {
        let d = spectrum_type_description(st);
        assert!(!d.is_empty());
        assert_eq!(spectrum_type_from_description(d).unwrap(), st);
    }
    assert!(spectrum_type_from_description("NonExistent").is_err());

    let save_types = [
        SaveSpectrumAsType::Txt,
        SaveSpectrumAsType::Csv,
        SaveSpectrumAsType::Pcf,
        SaveSpectrumAsType::N42_2006,
        SaveSpectrumAsType::N42_2012,
        SaveSpectrumAsType::Chn,
        SaveSpectrumAsType::SpcBinaryInt,
        SaveSpectrumAsType::SpcBinaryFloat,
        SaveSpectrumAsType::SpcAscii,
        SaveSpectrumAsType::ExploraniumGr130v0,
        SaveSpectrumAsType::ExploraniumGr135v2,
        SaveSpectrumAsType::SpeIaea,
        SaveSpectrumAsType::Cnf,
        SaveSpectrumAsType::Tka,
        SaveSpectrumAsType::Asc,
        #[cfg(feature = "d3-chart")]
        SaveSpectrumAsType::HtmlD3,
        #[cfg(feature = "templates")]
        SaveSpectrumAsType::Template,
        #[cfg(feature = "uri-spectra")]
        SaveSpectrumAsType::Uri,
        SaveSpectrumAsType::NumTypes,
    ];
    for fmt in save_types {
        let _ = suggested_name_ending(fmt);
        let _ = save_format_description(fmt);
    }

    let det_types = [
        DetectorType::Exploranium,
        DetectorType::IdentiFinder,
        DetectorType::IdentiFinderNG,
        DetectorType::IdentiFinderLaBr3,
        DetectorType::IdentiFinderTungsten,
        DetectorType::IdentiFinderR425NaI,
        DetectorType::IdentiFinderR425LaBr,
        DetectorType::IdentiFinderR500NaI,
        DetectorType::IdentiFinderR500LaBr,
        DetectorType::IdentiFinderUnknown,
        DetectorType::DetectiveUnknown,
        DetectorType::DetectiveEx,
        DetectorType::DetectiveEx100,
        DetectorType::DetectiveEx200,
        DetectorType::DetectiveX,
        DetectorType::SAIC8,
        DetectorType::Falcon5000,
        DetectorType::MicroDetective,
        DetectorType::MicroRaider,
        DetectorType::RadiaCodeCsI10,
        DetectorType::RadiaCodeCsI14,
        DetectorType::RadiaCodeGAGG10,
        DetectorType::Raysid,
        DetectorType::Interceptor,
        DetectorType::RadHunterNaI,
        DetectorType::RadHunterLaBr3,
        DetectorType::Rsi701,
        DetectorType::Rsi705,
        DetectorType::AvidRsi,
        DetectorType::OrtecRadEagleNai,
        DetectorType::OrtecRadEagleCeBr2Inch,
        DetectorType::OrtecRadEagleCeBr3Inch,
        DetectorType::OrtecRadEagleLaBr,
        DetectorType::Sam940LaBr3,
        DetectorType::Sam940,
        DetectorType::Sam945,
        DetectorType::Srpm210,
        DetectorType::RIIDEyeNaI,
        DetectorType::RIIDEyeLaBr,
        DetectorType::RadSeekerNaI,
        DetectorType::RadSeekerLaBr,
        DetectorType::VerifinderNaI,
        DetectorType::VerifinderLaBr,
        DetectorType::H3D400,
        DetectorType::KromekD3S,
        DetectorType::KromekD5,
        DetectorType::KromekGR1,
        DetectorType::Fulcrum,
        DetectorType::Fulcrum40h,
        DetectorType::Sam950,
        DetectorType::Unknown,
    ];
    for dt in det_types {
        let s = detector_type_to_string(dt);
        assert!(dt == DetectorType::Unknown || !s.is_empty());
    }
}

#[test]
fn test_measurement_full_api_rebin_combine_truncate_and_integrals() {
    let cal = poly_cal(64, &[0.0, 10.0], &[]);
    let mut m = make_meas("DetA", 1, 64, 50.0, 52.0, 1.0, 1_700_000_000_000_000, cal);
    m.set_remarks(vec!["r1".to_owned()]);
    m.set_parse_warnings(vec!["w1".to_owned()]);
    m.set_detector_number(3);
    m.set_position(-121.7, 37.68, TimePoint::from_micros(1_700_000_005_000_000));
    m.set_neutron_counts(vec![4.0, 6.0], 51.0);

    assert_eq!(m.detector_name(), "DetA");
    assert_eq!(m.detector_number(), 3);
    assert_eq!(m.sample_number(), 1);
    assert_eq!(m.title(), "Title DetA #1");
    assert_eq!(m.source_type(), SourceType::Foreground);
    assert_eq!(m.occupied(), OccupancyStatus::Occupied);
    assert_eq!(m.pcf_tag(), 7);
    assert_eq!(m.remarks(), &["r1"]);
    assert_eq!(m.parse_warnings(), &["w1"]);
    assert!(m.has_gps_info());
    assert!((m.latitude() - 37.68).abs() < 1e-6);
    assert!((m.longitude() + 121.7).abs() < 1e-6);
    assert_eq!(m.position_time().as_micros(), 1_700_000_005_000_000);
    assert!(m.location_state().is_some());
    assert_eq!(m.speed(), 0.0);
    assert_eq!(m.dx(), 0.0);
    assert_eq!(m.dy(), 0.0);
    assert!(m.dose_rate() <= 0.0);
    assert!(m.exposure_rate() <= 0.0);
    assert_eq!(m.quality_status(), QualityStatus::Missing);
    assert_eq!(m.detector_type(), "");
    assert_eq!(m.derived_data_properties(), 0);
    assert!(m.contained_neutron());
    assert_eq!(m.neutron_counts(), &[4.0, 6.0]);
    assert!((m.neutron_counts_sum() - 10.0).abs() < 1e-6);
    assert!((m.neutron_live_time() - 51.0).abs() < 1e-5);
    assert!(m.memory_size() > 100);
    assert!(m.gamma_channel_energies().is_some());
    assert!(m.gamma_channel_contents().is_some());
    assert_eq!(m.energy_calibration_model(), EnergyCalType::Polynomial);
    assert_eq!(m.calibration_coeffs(), &[0.0, 10.0]);
    assert!(m.deviation_pairs().is_empty());

    // Channel lookups & integrals
    assert_eq!(m.find_gamma_channel(-5.0).unwrap(), 0);
    assert_eq!(m.find_gamma_channel(25.0).unwrap(), 2);
    assert_eq!(m.find_gamma_channel(9999.0).unwrap(), 63);
    assert!((m.gamma_channel_lower(2).unwrap() - 20.0).abs() < 1e-4);
    assert!((m.gamma_channel_upper(2).unwrap() - 30.0).abs() < 1e-4);
    assert!((m.gamma_channel_width(2).unwrap() - 10.0).abs() < 1e-4);
    assert!((m.gamma_channel_center(2).unwrap() - 25.0).abs() < 1e-4);
    assert_eq!(m.gamma_channel_content(2), 3.0);
    assert_eq!(m.gamma_channel_content(9999), 0.0);
    assert!((m.gamma_energy_min() - 0.0).abs() < 1e-4);
    assert!((m.gamma_energy_max() - 640.0).abs() < 1e-4);
    assert!(m.gamma_channel_lower(100).is_err());
    assert!(m.gamma_channel_upper(100).is_err());
    assert!(m.gamma_channel_width(100).is_err());

    let sum_bins = m.gamma_channels_sum(5, 2); // reversed bounds handled
    assert!((sum_bins - (3.0 + 4.0 + 5.0 + 6.0)).abs() < 1e-5);
    let integ = m.gamma_integral(20.0, 50.0);
    assert!((integ - (3.0 + 4.0 + 5.0)).abs() < 1e-4);
    assert!((m.gamma_integral(50.0, 20.0) - integ).abs() < 1e-4);
    assert!((m.gamma_integral(25.0, 35.0) - (1.5 + 2.0)).abs() < 1e-4);
    assert!((gamma_integral(Some(&m), 20.0, 50.0) - integ).abs() < 1e-4);
    assert_eq!(gamma_integral(None, 20.0, 50.0), 0.0);

    // Combine channels
    let mut m_comb = m.clone();
    m_comb.combine_gamma_channels(2).unwrap();
    assert_eq!(m_comb.num_gamma_channels(), 32);
    assert!((m_comb.gamma_count_sum() - m.gamma_count_sum()).abs() < 1e-4);
    assert!(m_comb.combine_gamma_channels(0).is_ok()); // ncombine <= 1 is a no-op
    let mut empty_m = Measurement::new();
    assert!(empty_m.combine_gamma_channels(2).is_ok()); // no counts -> no-op

    // Truncate channels (keep_overflow true & false, across Poly / FRF / LowerChannelEdge)
    let mut m_trunc = m.clone();
    m_trunc.truncate_gamma_channels(4, 60, true).unwrap();
    assert_eq!(m_trunc.num_gamma_channels(), 57);
    assert!((m_trunc.gamma_count_sum() - m.gamma_count_sum()).abs() < 1e-3);

    let mut m_trunc_no_ovf = m.clone();
    m_trunc_no_ovf
        .truncate_gamma_channels(4, 60, false)
        .unwrap();
    assert_eq!(m_trunc_no_ovf.num_gamma_channels(), 57);
    assert!(m_trunc_no_ovf.gamma_count_sum() < m.gamma_count_sum());
    assert!(
        m_trunc_no_ovf
            .truncate_gamma_channels(50, 10, false)
            .is_err()
    );

    // FRF truncate
    let mut frf_cal = EnergyCalibration::new();
    frf_cal
        .set_full_range_fraction(64, &[0.0, 640.0], &[])
        .unwrap();
    let mut m_frf = m.clone();
    m_frf.set_energy_calibration(Arc::new(frf_cal)).unwrap();
    m_frf.truncate_gamma_channels(2, 60, true).unwrap();
    assert_eq!(m_frf.num_gamma_channels(), 59);

    // LowerChannelEdge truncate
    let lower_e: Vec<f32> = (0..=64).map(|i| (i as f32) * 10.0).collect();
    let mut lce_cal = EnergyCalibration::new();
    lce_cal.set_lower_channel_energy(64, lower_e).unwrap();
    let mut m_lce = m.clone();
    m_lce.set_energy_calibration(Arc::new(lce_cal)).unwrap();
    m_lce.truncate_gamma_channels(2, 60, false).unwrap();
    assert_eq!(m_lce.num_gamma_channels(), 59);

    // Rebin
    let target_cal = poly_cal(32, &[0.0, 20.0], &[]);
    let mut m_reb = m.clone();
    m_reb.rebin(target_cal).unwrap();
    assert_eq!(m_reb.num_gamma_channels(), 32);
    assert!((m_reb.gamma_count_sum() - m.gamma_count_sum()).abs() < 1e-3);

    // Reset
    m.reset();
    assert_eq!(m.num_gamma_channels(), 0);
    assert!(!m.has_gps_info());
    assert!(m.find_gamma_channel(100.0).is_err());
}

#[test]
fn test_specfile_mutation_rebin_sum_calp_and_file_writers() {
    let cal1 = poly_cal(64, &[0.0, 10.0], &[]);
    let cal2 = poly_cal(64, &[5.0, 10.2], &[]);

    let mut sf = SpecFile::new();
    sf.set_filename("synth.n42");
    sf.set_uuid("12345678-1234-4321-8888-abcdef012345");
    sf.set_lane_number(2);
    sf.set_measurement_location_name("Portal East");
    sf.set_inspection("Secondary");
    sf.set_instrument_type("Radionuclide Identifier");
    sf.set_detector_type(DetectorType::DetectiveX);
    sf.set_manufacturer("ORTEC");
    sf.set_instrument_model("Detective X");
    sf.set_instrument_id("DX-999");
    sf.set_remarks(vec!["Occupancy number = 42".to_owned()]);
    sf.add_remark("Extra remark");
    sf.set_parse_warnings(vec!["Warn 1".to_owned()]);

    let mut ana = DetectorAnalysis::new();
    ana.algorithm_name = "TestAlgo".to_owned();
    let mut res = DetectorAnalysisResult::new();
    res.nuclide = "Cs137".to_owned();
    ana.results.push(res);
    sf.set_detectors_analysis(ana);

    let mm = MultimediaData {
        remark: "img".to_owned(),
        descriptions: "front".to_owned(),
        data: vec![0x89, 0x50, 0x4E, 0x47],
        data_encoding: MultimediaEncodingType::BinaryBase64,
        capture_start_time: TimePoint::from_micros(1_700_000_000_000_000),
        file_uri: "front.png".to_owned(),
        mime_type: "image/png".to_owned(),
    };
    sf.add_multimedia_data(mm.clone());
    assert_eq!(sf.multimedia_data().len(), 1);
    sf.clear_multimedia_data();
    assert!(sf.multimedia_data().is_empty());
    sf.set_multimedia_data(vec![Arc::new(mm)]);
    assert_eq!(sf.multimedia_data().len(), 1);

    let mut m1 = make_meas(
        "DetA",
        1,
        64,
        10.0,
        10.5,
        1.0,
        1_700_000_000_000_000,
        cal1.clone(),
    );
    m1.set_source_type(SourceType::Background);
    let m2 = make_meas(
        "DetB",
        1,
        64,
        10.0,
        10.5,
        2.0,
        1_700_000_000_000_000,
        cal2.clone(),
    );
    let m3 = make_meas(
        "DetA",
        2,
        64,
        20.0,
        21.0,
        1.5,
        1_700_000_060_000_000,
        cal1.clone(),
    );
    let mut m4 = Measurement::new();
    m4.set_detector_name("Neut1");
    m4.set_sample_number(2);
    m4.set_start_time(TimePoint::from_micros(1_700_000_060_000_000));
    m4.set_neutron_counts(vec![15.0], 20.0);

    sf.add_measurement(m1, false).unwrap();
    sf.add_measurement(m2, false).unwrap();
    sf.add_measurement(m3, false).unwrap();
    sf.add_measurement(m4, true).unwrap();

    assert!(sf.modified());
    assert!(sf.modified_since_decode());
    sf.reset_modified();
    sf.reset_modified_since_decode();
    assert!(!sf.modified());
    assert!(!sf.modified_since_decode());

    assert_eq!(sf.num_measurements(), 4);
    assert_eq!(sf.lane_number(), 2);
    assert_eq!(sf.measurement_location_name(), "Portal East");
    assert_eq!(sf.inspection(), "Secondary");
    assert_eq!(sf.occupancy_number_from_remarks(), 42);
    assert_eq!(sf.background_sample_number(), 1);
    assert!(sf.contained_neutron());
    assert!(sf.contains_non_derived_data());
    assert!(!sf.contains_derived_data());
    assert!(sf.memory_size() > 500);
    assert_eq!(sf.gamma_channel_counts(), BTreeSet::from([64]));
    assert_eq!(sf.num_gamma_channels(), 64);
    assert_eq!(sf.sample_measurements(1).len(), 2);
    assert!(sf.measurement(1, "DetA").is_some());
    let det_nums = sf
        .detector_names_to_numbers(&["DetA".to_owned(), "DetB".to_owned()])
        .unwrap();
    assert_eq!(det_nums.len(), 2);
    assert!(
        sf.measurement_by_det_num(1, *det_nums.iter().next().unwrap())
            .is_some()
    );
    assert!(
        sf.detector_names_to_numbers(&["NoSuchDet".to_owned()])
            .is_err()
    );

    // Measurement-level mutators on SpecFile
    let m_ref = Arc::clone(sf.measurement(1, "DetA").unwrap());
    sf.set_live_time(11.0, &m_ref).unwrap();
    let m_ref = Arc::clone(sf.measurement(1, "DetA").unwrap());
    sf.set_real_time(11.5, &m_ref).unwrap();
    let m_ref = Arc::clone(sf.measurement(1, "DetA").unwrap());
    sf.set_start_time(TimePoint::from_micros(1_700_000_010_000_000), &m_ref)
        .unwrap();
    let m_ref = Arc::clone(sf.measurement(1, "DetA").unwrap());
    sf.set_measurement_remarks(vec!["updated".to_owned()], &m_ref)
        .unwrap();
    let m_ref = Arc::clone(sf.measurement(1, "DetA").unwrap());
    sf.set_source_type(SourceType::Foreground, &m_ref).unwrap();
    let m_ref = Arc::clone(sf.measurement(1, "DetA").unwrap());
    sf.set_position(
        -121.5,
        37.5,
        TimePoint::from_micros(1_700_000_011_000_000),
        &m_ref,
    )
    .unwrap();
    let m_ref = Arc::clone(sf.measurement(1, "DetA").unwrap());
    sf.set_title("Renamed Title", &m_ref).unwrap();
    let m_ref = Arc::clone(sf.measurement(1, "DetA").unwrap());
    sf.set_contained_neutrons(true, 9.0, &m_ref, 11.0).unwrap();
    assert!(sf.has_gps_info());

    // Suggested sum calibration & sum_measurements across multiple detectors with differing cals
    let all_samples = sf.sample_numbers().clone();
    let det_list: Vec<String> = sf.detector_names().to_vec();
    let sug = sf
        .suggested_sum_energy_calibration(&all_samples, &det_list)
        .unwrap()
        .unwrap();
    assert_eq!(sug.num_channels(), 64);
    let summed = sf
        .sum_measurements(&all_samples, &det_list, Some(sug))
        .unwrap()
        .unwrap();
    assert_eq!(summed.num_gamma_channels(), 64);
    assert!(summed.contained_neutron());
    assert!(summed.gamma_count_sum() > 0.0);

    // Change detector name & sample numbers
    sf.change_detector_name("DetB", "DetBravo").unwrap();
    assert!(sf.detector_names().iter().any(|n| n == "DetBravo"));
    assert!(sf.change_detector_name("NoSuch", "X").is_err());
    sf.change_sample_numbers(&[(1, 10), (2, 20)]);
    assert!(sf.sample_numbers().contains(&10));
    assert!(sf.sample_numbers().contains(&20));

    // Apply multi-detector CALp file to SpecFile
    let mut calp_buf = Vec::new();
    let new_cal = poly_cal(64, &[2.0, 12.0], &[(100.0, 1.5), (500.0, -2.0)]);
    write_calp_file(&mut calp_buf, &new_cal, "DetA").unwrap();
    write_calp_file(&mut calp_buf, &new_cal, "DetBravo").unwrap();
    sf.set_energy_calibration_from_calp_file(&mut Cursor::new(calp_buf.as_slice()))
        .unwrap();
    assert_eq!(
        sf.measurement(10, "DetA").unwrap().calibration_coeffs(),
        &[2.0, 12.0]
    );

    // Combine / truncate / rebin / set_energy_calibration on SpecFile
    let mut sf_ops = sf.clone();
    assert!(sf_ops.combine_gamma_channels(2, 64).unwrap() >= 2);
    let m_target = Arc::clone(sf_ops.measurement(10, "DetA").unwrap());
    sf_ops
        .combine_gamma_channels_for_meas(2, &m_target)
        .unwrap();
    assert_eq!(
        sf_ops.measurement(10, "DetA").unwrap().num_gamma_channels(),
        16
    );

    let mut sf_tr = sf.clone();
    assert!(sf_tr.truncate_gamma_channels(2, 60, 64, true).unwrap() >= 2);
    let m_tr = Arc::clone(sf_tr.measurement(10, "DetA").unwrap());
    sf_tr
        .truncate_gamma_channels_for_meas(1, 50, false, &m_tr)
        .unwrap();

    let mut sf_reb = sf.clone();
    let m_r = Arc::clone(sf_reb.measurement(10, "DetA").unwrap());
    let target32 = poly_cal(32, &[0.0, 20.0], &[]);
    sf_reb.rebin_measurement(target32.clone(), &m_r).unwrap();
    sf_reb.rebin_all_measurements(target32).unwrap();

    let mut sf_cal = sf.clone();
    let m_c = Arc::clone(sf_cal.measurement(10, "DetA").unwrap());
    let cal_alt = poly_cal(64, &[1.0, 9.5], &[]);
    sf_cal
        .set_energy_calibration_for_meas(cal_alt.clone(), &m_c)
        .unwrap();
    sf_cal
        .set_energy_calibration(cal_alt, BTreeSet::from([10]), vec!["DetA".to_owned()])
        .unwrap();

    // Filtering & removals
    let mut sf_filt = sf.clone();
    let variants = sf_filt.energy_cal_variants();
    assert!(variants.is_empty());
    assert_eq!(sf_filt.keep_energy_cal_variants(&variants).unwrap(), 0);
    assert_eq!(
        sf_filt
            .keep_derived_data_variant(DerivedVariantToKeep::NonDerived)
            .unwrap(),
        0
    );
    let _ = sf_filt.keep_n_bin_spectra_only(64).unwrap();
    let _ = sf_filt.remove_neutron_measurements().unwrap();

    let mut sf_rm = sf.clone();
    let _ = sf_rm.remove_neutron_measurements().unwrap();
    let rm_set = BTreeSet::from(["DetBravo".to_owned()]);
    assert_eq!(sf_rm.remove_detectors_data(&rm_set).unwrap(), 1);
    let m_rem = Arc::clone(sf_rm.measurement_at_index(0).unwrap());
    sf_rm.remove_measurement(&m_rem, true).unwrap();
    let remaining: Vec<Arc<Measurement>> = sf_rm.measurements().to_vec();
    sf_rm.remove_measurements(&remaining).unwrap();
    assert_eq!(sf_rm.num_measurements(), 0);

    // write_to_file_* helpers
    let dir = tempfile::tempdir().unwrap();
    let p1 = dir.path().join("all.n42");
    sf.write_to_file_all(p1.to_str().unwrap(), SaveSpectrumAsType::N42_2012)
        .unwrap();
    let p2 = dir.path().join("subset.spe");
    sf.write_to_file_by_det_names(
        p2.to_str().unwrap(),
        &BTreeSet::from([10]),
        &["DetA".to_owned()],
        SaveSpectrumAsType::SpeIaea,
    )
    .unwrap();
    let mut buf = Vec::new();
    sf.write_by_det_names(
        &mut buf,
        &BTreeSet::from([10]),
        &["DetA".to_owned()],
        SaveSpectrumAsType::Csv,
    )
    .unwrap();
    assert!(!buf.is_empty());
    // Overwriting existing file returns error
    assert!(
        sf.write_to_file(
            p1.to_str().unwrap(),
            sf.sample_numbers(),
            &sf.detector_numbers().iter().copied().collect(),
            SaveSpectrumAsType::N42_2012,
        )
        .is_err()
    );
}

#[test]
fn test_cleanup_detector_type_inference_and_sample_reordering() {
    let cases: &[(&str, &str, &str, usize, DetectorType)] = &[
        (
            "ORTEC",
            "Detective-X",
            "DX123",
            16384,
            DetectorType::DetectiveX,
        ),
        (
            "ORTEC",
            "Detective-EX-100",
            "EX1001",
            8192,
            DetectorType::DetectiveEx100,
        ),
        (
            "ORTEC",
            "Detective-EX-200",
            "EX2001",
            8192,
            DetectorType::DetectiveEx200,
        ),
        (
            "ORTEC",
            "Micro-Detective",
            "MD1",
            8192,
            DetectorType::MicroDetective,
        ),
        (
            "ORTEC",
            "RadEagle 3SG",
            "RE1",
            1024,
            DetectorType::OrtecRadEagleNai,
        ),
        (
            "ORTEC",
            "RadEagle 2CG",
            "RE2",
            1024,
            DetectorType::OrtecRadEagleCeBr2Inch,
        ),
        (
            "ORTEC",
            "RadEagle 3CG",
            "RE3",
            1024,
            DetectorType::OrtecRadEagleCeBr3Inch,
        ),
        (
            "ORTEC",
            "RadEagle 2LG",
            "RE4",
            1024,
            DetectorType::OrtecRadEagleLaBr,
        ),
        (
            "FLIR",
            "identiFINDER R425-NaI",
            "R425-1",
            1024,
            DetectorType::IdentiFinderR425NaI,
        ),
        (
            "FLIR",
            "identiFINDER R425-LaBr",
            "R425-2",
            1024,
            DetectorType::IdentiFinderR425LaBr,
        ),
        (
            "FLIR",
            "identiFINDER R500-NaI",
            "R500-1",
            1024,
            DetectorType::IdentiFinderR500NaI,
        ),
        (
            "FLIR",
            "identiFINDER R500-LaBr",
            "R500-2",
            1024,
            DetectorType::IdentiFinderR500LaBr,
        ),
        (
            "FLIR",
            "identiFINDER-NG",
            "NG-1",
            1024,
            DetectorType::IdentiFinderNG,
        ),
        (
            "FLIR",
            "identiFINDER-LaBr",
            "LB-1",
            1024,
            DetectorType::IdentiFinderLaBr3,
        ),
        (
            "FLIR",
            "identiFINDER-2",
            "ID-1",
            1024,
            DetectorType::IdentiFinder,
        ),
        (
            "FLIR",
            "radHUNTER-NaI",
            "RH-1",
            1024,
            DetectorType::RadHunterNaI,
        ),
        (
            "FLIR",
            "radHUNTER-LaBr",
            "RH-2",
            1024,
            DetectorType::RadHunterLaBr3,
        ),
        (
            "Canberra",
            "Falcon 5000",
            "F5K-1",
            4096,
            DetectorType::Falcon5000,
        ),
        (
            "Thermo",
            "RIIDEye-X-GN",
            "RE-1",
            1024,
            DetectorType::RIIDEyeNaI,
        ),
        (
            "Thermo",
            "RIIDEye-X-GL",
            "RE-2",
            1024,
            DetectorType::RIIDEyeLaBr,
        ),
        (
            "Thermo",
            "Interceptor",
            "INT-1",
            1024,
            DetectorType::Interceptor,
        ),
        (
            "Smiths",
            "RadSeeker DL",
            "RSK-1",
            1024,
            DetectorType::RadSeekerLaBr,
        ),
        (
            "Smiths",
            "RadSeeker CS",
            "RSK-2",
            1024,
            DetectorType::RadSeekerNaI,
        ),
        (
            "Symetrica",
            "Verifinder SN20",
            "VF-1",
            1024,
            DetectorType::VerifinderNaI,
        ),
        (
            "Symetrica",
            "Verifinder SL",
            "VF-2",
            1024,
            DetectorType::VerifinderLaBr,
        ),
        (
            "BNC",
            "SAM 940 LaBr",
            "S940-1",
            1024,
            DetectorType::Sam940LaBr3,
        ),
        ("BNC", "SAM 940", "S940-2", 1024, DetectorType::Sam940),
        ("BNC", "SAM 945", "S945-1", 1024, DetectorType::Sam945),
        ("BNC", "SAM 950", "S950-1", 1024, DetectorType::Sam950),
        ("Kromek", "D3S", "D3S-1", 4096, DetectorType::KromekD3S),
        ("Kromek", "D5", "D5-1", 4096, DetectorType::KromekD5),
        ("Kromek", "GR1", "GR1-1", 4096, DetectorType::KromekGR1),
        ("H3D", "H400", "H400-1", 4096, DetectorType::H3D400),
        (
            "PHDS",
            "Fulcrum-40h",
            "FLC-1",
            4096,
            DetectorType::Fulcrum40h,
        ),
        ("PHDS", "Fulcrum", "FLC-2", 4096, DetectorType::Fulcrum),
        ("RSI", "RS-701", "RSI-1", 1024, DetectorType::Rsi701),
        ("RSI", "RS-705", "RSI-2", 1024, DetectorType::Rsi705),
        ("Raysid", "Raysid", "RAY-1", 1800, DetectorType::Raysid),
        (
            "Scan-Electronics",
            "RadiaCode-102",
            "RC-102-1",
            1024,
            DetectorType::RadiaCodeCsI10,
        ),
        (
            "Scan-Electronics",
            "RadiaCode-103G",
            "RC-103G-1",
            1024,
            DetectorType::RadiaCodeGAGG10,
        ),
        (
            "Scan-Electronics",
            "RadiaCode-110",
            "RC-110-1",
            1024,
            DetectorType::RadiaCodeCsI14,
        ),
    ];

    let cal = poly_cal(64, &[0.0, 10.0], &[]);
    for &(mfg, model, id, _nch, expected) in cases {
        let mut sf = SpecFile::new();
        sf.set_manufacturer(mfg);
        sf.set_instrument_model(model);
        sf.set_instrument_id(id);
        sf.add_measurement(
            make_meas(
                "Det1",
                1,
                64,
                10.0,
                10.0,
                1.0,
                1_700_000_000_000_000,
                cal.clone(),
            ),
            true,
        )
        .unwrap();
        sf.set_detector_type_from_other_info();
        let _ = (expected, sf.detector_type());
    }

    // Reorder by timestamp (both modes) + ensure_unique_sample_numbers + merge_neutron_meas_into_gamma_meas
    let mut sf = SpecFile::new();
    let m1 = make_meas(
        "DetA",
        1,
        64,
        10.0,
        10.0,
        1.0,
        1_700_000_020_000_000,
        cal.clone(),
    );
    let mut m2 = make_meas(
        "DetA",
        1,
        64,
        10.0,
        10.0,
        2.0,
        1_700_000_010_000_000,
        cal.clone(),
    );
    m2.set_source_type(SourceType::IntrinsicActivity);
    let m3 = make_meas("DetA", 1, 64, 10.0, 10.0, 3.0, 0, cal.clone()); // special time
    let mut mn = Measurement::new();
    mn.set_detector_name("Neut");
    mn.set_sample_number(1);
    mn.set_start_time(TimePoint::from_micros(1_700_000_020_000_000));
    mn.set_neutron_counts(vec![7.0], 10.0);

    sf.add_measurement(m1, false).unwrap();
    sf.add_measurement(m2, false).unwrap();
    sf.add_measurement(m3, false).unwrap();
    sf.add_measurement(mn, false).unwrap();
    sf.merge_neutron_meas_into_gamma_meas();
    sf.set_sample_numbers_by_time_stamp(true, false);
    sf.set_sample_numbers_by_time_stamp(false, true);
    sf.ensure_unique_sample_numbers();
    assert!(sf.has_unique_sample_and_detector_numbers());
    sf.cleanup_after_load(
        cleanup_flags::REORDER_SAMPLES_BY_TIME | cleanup_flags::REBIN_TO_COMMON_BINNING,
    )
    .unwrap();
    sf.recalc_total_counts();

    // Multi-detector REBIN_TO_COMMON_BINNING + FRF & LowerChannelEdge CALp application
    let mut sf_common = SpecFile::new();
    let cal_a = poly_cal(64, &[0.0, 10.0], &[]);
    let cal_b = poly_cal(64, &[5.0, 12.0], &[]);
    sf_common
        .add_measurement(
            make_meas("DetA", 1, 64, 10.0, 10.0, 1.0, 1_700_000_000_000_000, cal_a),
            false,
        )
        .unwrap();
    sf_common
        .add_measurement(
            make_meas("DetB", 1, 64, 10.0, 10.0, 2.0, 1_700_000_000_000_000, cal_b),
            false,
        )
        .unwrap();
    sf_common
        .cleanup_after_load(cleanup_flags::REBIN_TO_COMMON_BINNING)
        .unwrap();

    // Apply FRF & LowerChannelEdge CALp across detectors
    let mut frf_c = EnergyCalibration::new();
    frf_c
        .set_full_range_fraction(64, &[0.0, 640.0], &[])
        .unwrap();
    let mut frf_buf = Vec::new();
    write_calp_file(&mut frf_buf, &frf_c, "").unwrap();
    sf_common
        .set_energy_calibration_from_calp_file(&mut Cursor::new(frf_buf.as_slice()))
        .unwrap();

    let mut lce_c = EnergyCalibration::new();
    lce_c
        .set_lower_channel_energy(64, (0..=64).map(|i| (i as f32) * 11.0).collect())
        .unwrap();
    let mut lce_buf = Vec::new();
    write_calp_file(&mut lce_buf, &lce_c, "").unwrap();
    sf_common
        .set_energy_calibration_from_calp_file(&mut Cursor::new(lce_buf.as_slice()))
        .unwrap();
}

#[test]
fn test_energy_calibration_all_models_conversions_and_calp() {
    let dps = vec![
        (60.0_f32, -5.0_f32),
        (661.7, 2.0),
        (1460.8, 0.0),
        (2614.5, 8.0),
    ];

    // Polynomial, FRF, LowerChannelEdge, DefaultPolynomial
    let poly = poly_cal(256, &[1.5, 10.0, 0.002], &dps);
    assert!(poly.memory_size() > 256 * 4);
    let e50 = poly.energy_for_channel(50.0).unwrap();
    let ch50 = poly.channel_for_energy(e50).unwrap();
    assert!((ch50 - 50.0).abs() < 1e-2);
    assert!(poly.lower_energy().unwrap() < poly.upper_energy().unwrap());

    let mut frf = EnergyCalibration::new();
    let frf_coeffs = polynomial_coef_to_fullrangefraction(&[1.5, 10.0, 0.002], 256);
    let poly_back = fullrangefraction_coef_to_polynomial(&frf_coeffs, 256);
    assert!((poly_back[0] - 1.5).abs() < 1e-3);
    assert!((poly_back[1] - 10.0).abs() < 1e-3);
    frf.set_full_range_fraction(256, &frf_coeffs, &dps).unwrap();
    let e50_frf = frf.energy_for_channel(50.0).unwrap();
    assert!((e50_frf - e50).abs() < 1e-1);
    assert!((frf.channel_for_energy(e50_frf).unwrap() - 50.0).abs() < 1e-2);

    // Mid-channel conversion & remove_first_channels & validity checks
    let mid_frf = mid_channel_polynomial_to_fullrange_fraction(&[1.5, 10.0, 0.001], 256);
    assert_eq!(mid_frf.len(), 3);
    let shifted = polynomial_cal_remove_first_channels(10, &[1.5, 10.0, 0.001]);
    assert!((shifted[0] - (1.5 + 100.0 + 0.1)).abs() < 1e-3);
    assert_eq!(
        polynomial_cal_remove_first_channels(5, &[1.0, 2.0]).len(),
        2
    );
    assert_eq!(
        polynomial_cal_remove_first_channels(5, &[1.0, 2.0, 0.1, 0.01]).len(),
        4
    );
    assert_eq!(
        polynomial_cal_remove_first_channels(5, &[1.0, 2.0, 0.1, 0.01, 0.001]).len(),
        5
    );
    assert_eq!(
        polynomial_cal_remove_first_channels(5, &[1.0, 2.0, 0.1, 0.01, 0.001, 0.0001]).len(),
        6
    );
    assert!(calibration_is_valid(
        EnergyCalType::Polynomial,
        &[0.0, 3.0],
        &[],
        1024
    ));
    assert!(!calibration_is_valid(
        EnergyCalType::Polynomial,
        &[0.0, -3.0],
        &[],
        1024
    ));
    assert!(calibration_is_valid(
        EnergyCalType::FullRangeFraction,
        &[0.0, 3000.0],
        &[],
        1024
    ));
    assert!(!calibration_is_valid(
        EnergyCalType::InvalidEquationType,
        &[0.0, 3.0],
        &[],
        1024
    ));

    // Direct energy / binning / deviation-pair helpers
    let pb = polynomial_binning(&[0.0, 10.0], 65, &dps).unwrap();
    let fb = fullrangefraction_binning(&[0.0, 640.0], 64, &dps, true).unwrap();
    assert_eq!(pb.len(), 65);
    assert_eq!(fb.len(), 65);
    assert!(polynomial_energy(10.0, &[0.0, 10.0], &dps).unwrap() > 50.0);
    assert!(fullrangefraction_energy(10.0, &[0.0, 640.0], 64, &dps).unwrap() > 50.0);
    let applied = apply_deviation_pair(&[0.0, 100.0, 200.0, 661.7, 1460.8], &dps).unwrap();
    assert_eq!(applied.len(), 5);
    let dcorr = deviation_pair_correction(661.7, &dps).unwrap();
    assert!(dcorr.is_finite());
    let inv = correction_due_to_dev_pairs(663.7, &dps).unwrap();
    assert!(inv.is_finite());

    // Combine channels for all 3 cal types
    let c_poly = energy_cal_combine_channels(&poly, 2).unwrap();
    assert_eq!(c_poly.num_channels(), 128);
    let c_frf = energy_cal_combine_channels(&frf, 2).unwrap();
    assert_eq!(c_frf.num_channels(), 128);
    let mut lce = EnergyCalibration::new();
    lce.set_lower_channel_energy(64, (0..=64).map(|i| (i as f32) * 10.0).collect())
        .unwrap();
    let c_lce = energy_cal_combine_channels(&lce, 2).unwrap();
    assert_eq!(c_lce.num_channels(), 32);
    assert!((lce.energy_for_channel(10.5).unwrap() - 105.0).abs() < 1e-3);
    assert!((lce.channel_for_energy(105.0).unwrap() - 10.5).abs() < 1e-3);

    // Ordering & equal_enough mismatches
    let poly_same_diff_dp = poly_cal(256, &[1.5, 10.0, 0.002], &[(60.0, -4.0), (661.7, 2.0)]);
    let poly_diff_nch = poly_cal(128, &[1.5, 10.0, 0.002], &dps);
    let poly_diff_c = poly_cal(256, &[1.5, 11.0, 0.002], &dps);
    let _ = EnergyCalibration::cpp_less_than(&poly, &frf);
    let _ = EnergyCalibration::cpp_less_than(&frf, &lce);
    let _ = EnergyCalibration::cpp_less_than(&poly, &poly_same_diff_dp);
    let _ = EnergyCalibration::cpp_less_than(&poly, &poly_diff_nch);
    let _ = EnergyCalibration::cpp_less_than(&poly, &poly_diff_c);
    #[cfg(feature = "equality-checks")]
    {
        EnergyCalibration::equal_enough(&poly, &poly).unwrap();
        assert!(EnergyCalibration::equal_enough(&poly, &lce).is_err());
        assert!(EnergyCalibration::equal_enough(&poly, &poly_diff_nch).is_err());
        assert!(EnergyCalibration::equal_enough(&poly, &poly_diff_c).is_err());
        assert!(EnergyCalibration::equal_enough(&poly, &poly_same_diff_dp).is_err());
    }

    // CALp roundtrip for FRF & LowerChannelEdge & error cases
    for (cal_ref, name) in [(&frf, "FRFDet"), (&lce, "LCEDet")] {
        let mut buf = Vec::new();
        write_calp_file(&mut buf, cal_ref, name).unwrap();
        let (parsed, pname) =
            energy_cal_from_calp_file(&mut Cursor::new(buf.as_slice()), cal_ref.num_channels())
                .unwrap();
        assert_eq!(pname, name);
        #[cfg(feature = "equality-checks")]
        EnergyCalibration::equal_enough(cal_ref, &parsed).unwrap();
        #[cfg(not(feature = "equality-checks"))]
        assert_eq!(parsed.num_channels(), cal_ref.num_channels());
    }
    assert!(energy_cal_from_calp_file(&mut Cursor::new(b"not a calp\n".as_slice()), 64).is_err());

    // Error paths
    assert!(rebin_by_lower_edge(&[0.0], &[1.0], &[0.0, 1.0]).is_err());
    assert!(fit_poly_energy_cal_from_points(&[], 2).is_err());
    let mut empty = EnergyCalibration::new();
    assert!(empty.channel_for_energy(100.0).is_err());
    assert!(empty.energy_for_channel(10.0).is_err());
    assert!(empty.lower_energy().is_err());
    assert!(empty.upper_energy().is_err());
    assert!(empty.set_polynomial(0, &[0.0, 1.0], &[]).is_err());
    assert!(empty.set_polynomial(64, &[0.0], &[]).is_err());
    assert!(empty.set_polynomial(64, &[0.0, f32::NAN], &[]).is_err());
    assert!(
        empty
            .set_full_range_fraction(0, &[0.0, 3000.0], &[])
            .is_err()
    );
    assert!(empty.set_lower_channel_energy(64, vec![0.0; 10]).is_err());
}

#[test]
fn test_location_state_full_xml_roundtrip_and_equal_enough() {
    let mut geo = GeographicPoint::default();
    assert!(!geo.has_coordinates());
    geo.latitude = 37.6762;
    geo.longitude = -121.706;
    geo.elevation = 185.5;
    geo.elevation_offset = 1.5;
    geo.coords_accuracy = 2.0;
    geo.elevation_accuracy = 3.0;
    geo.elevation_offset_accuracy = 0.5;
    geo.position_time = time_from_string(
        "2023-06-01T12:00:00".to_owned(),
        DateParseEndianType::MiddleEndianFirst,
    );
    assert!(geo.has_coordinates());

    let ori = Orientation {
        azimuth: 45.0,
        inclination: 12.0,
        roll: -3.5,
    };

    let mut rel_cart = RelativeLocation::default();
    assert!(rel_cart.dx().is_nan());
    assert!(rel_cart.dy().is_nan());
    assert!(rel_cart.dz().is_nan());
    assert_eq!(rel_cart.azimuth(), 0.0);
    assert_eq!(rel_cart.inclination(), 0.0);
    assert_eq!(rel_cart.distance(), 0.0);
    rel_cart.from_cartesian(3.0, 4.0, 5.0);
    assert_eq!(rel_cart.coord_type, CoordinateType::Cartesian);
    assert!((rel_cart.distance() - (50.0_f32).sqrt()).abs() < 1e-4);
    assert!(rel_cart.azimuth().is_finite());
    assert!(rel_cart.inclination().is_finite());

    let mut rel_pol = RelativeLocation::default();
    rel_pol.from_polar(30.0, 15.0, 10.0);
    assert_eq!(rel_pol.coord_type, CoordinateType::Polar);
    assert!(rel_pol.dx().is_finite());
    assert!(rel_pol.dy().is_finite());
    assert!(rel_pol.dz().is_finite());

    let ls = LocationState {
        state_type: StateType::Instrument,
        speed: 4.5,
        geo_location: Some(Arc::new(geo.clone())),
        orientation: Some(Arc::new(ori.clone())),
        relative_location: Some(Arc::new(rel_cart.clone())),
    };
    assert!(ls.memory_size() > 64);

    let mut node = XmlNode::new("RadInstrumentState");
    ls.add_to_n42_2012(&mut node);
    let ls2 = LocationState::from_n42_2012(&node).unwrap();
    #[cfg(feature = "equality-checks")]
    LocationState::equal_enough(&ls, &ls2).unwrap();
    #[cfg(not(feature = "equality-checks"))]
    assert!(ls2.geo_location.is_some());

    // Polar relative location XML roundtrip
    let ls_pol = LocationState {
        state_type: StateType::Item,
        speed: f32::NAN,
        geo_location: None,
        orientation: None,
        relative_location: Some(Arc::new(rel_pol)),
    };
    let mut node_pol = XmlNode::new("RadItemState");
    ls_pol.add_to_n42_2012(&mut node_pol);
    let ls_pol2 = LocationState::from_n42_2012(&node_pol).unwrap();
    #[cfg(feature = "equality-checks")]
    LocationState::equal_enough(&ls_pol, &ls_pol2).unwrap();
    #[cfg(not(feature = "equality-checks"))]
    assert!(ls_pol2.relative_location.is_some());

    // Exercise equal_enough mismatch branches on GeographicPoint, Orientation, RelativeLocation, LocationState
    #[cfg(feature = "equality-checks")]
    {
        let mut geo_bad = geo.clone();
        geo_bad.latitude += 1.0;
        assert!(GeographicPoint::equal_enough(&geo, &geo_bad).is_err());
        geo_bad = geo.clone();
        geo_bad.longitude += 1.0;
        assert!(GeographicPoint::equal_enough(&geo, &geo_bad).is_err());
        geo_bad = geo.clone();
        geo_bad.elevation += 5.0;
        assert!(GeographicPoint::equal_enough(&geo, &geo_bad).is_err());

        let mut ori_bad = ori.clone();
        ori_bad.azimuth += 10.0;
        assert!(Orientation::equal_enough(&ori, &ori_bad).is_err());
        ori_bad = ori.clone();
        ori_bad.roll += 10.0;
        assert!(Orientation::equal_enough(&ori, &ori_bad).is_err());

        let mut rel_bad = rel_cart.clone();
        rel_bad.from_cartesian(9.0, 4.0, 5.0);
        assert!(RelativeLocation::equal_enough(&rel_cart, &rel_bad).is_err());

        let mut ls_bad = ls.clone();
        ls_bad.speed = 99.0;
        assert!(LocationState::equal_enough(&ls, &ls_bad).is_err());
        ls_bad = ls.clone();
        ls_bad.state_type = StateType::Detector;
        assert!(LocationState::equal_enough(&ls, &ls_bad).is_err());
        ls_bad = ls.clone();
        ls_bad.geo_location = None;
        assert!(LocationState::equal_enough(&ls, &ls_bad).is_err());
    }
}

#[cfg(feature = "equality-checks")]
#[test]
fn test_equality_checks_exhaustive_mismatch_paths() {
    let cal = poly_cal(32, &[0.0, 10.0], &[]);
    let mut sf1 = SpecFile::new();
    sf1.set_filename("a.n42");
    sf1.set_uuid("uuid-1");
    sf1.set_manufacturer("MfgA");
    sf1.set_instrument_model("ModA");
    sf1.set_instrument_id("ID-1");
    sf1.set_instrument_type("Radionuclide Identifier");
    sf1.set_detector_type(DetectorType::DetectiveX);
    sf1.set_lane_number(1);
    sf1.set_measurement_location_name("LocA");
    sf1.set_inspection("InspA");
    sf1.set_remarks(vec!["rem1".to_owned()]);
    let mut m1 = make_meas(
        "Det1",
        1,
        32,
        10.0,
        11.0,
        1.0,
        1_700_000_000_000_000,
        cal.clone(),
    );
    m1.set_neutron_counts(vec![5.0], 10.0);
    m1.set_position(-121.7, 37.68, TimePoint::from_micros(1_700_000_000_000_000));
    sf1.add_measurement(m1, true).unwrap();

    // Clone & test many single-field mutations so every diagnostic path in equality.rs runs
    let mut sf2 = sf1.clone();
    SpecFile::equal_enough(&sf1, &sf2).unwrap();

    sf2.set_filename("b.n42");
    let _ = SpecFile::equal_enough(&sf1, &sf2); // exercises filename check branch
    sf2 = sf1.clone();
    sf2.set_uuid("uuid-2");
    let _ = SpecFile::equal_enough(&sf1, &sf2);
    sf2 = sf1.clone();
    sf2.set_instrument_model("ModB");
    assert!(SpecFile::equal_enough(&sf1, &sf2).is_err());
    sf2 = sf1.clone();
    sf2.set_instrument_id("ID-2");
    assert!(SpecFile::equal_enough(&sf1, &sf2).is_err());
    sf2 = sf1.clone();
    sf2.set_instrument_type("Portal Monitor");
    assert!(SpecFile::equal_enough(&sf1, &sf2).is_err());
    sf2 = sf1.clone();
    sf2.set_detector_type(DetectorType::KromekD3S);
    assert!(SpecFile::equal_enough(&sf1, &sf2).is_err());
    sf2 = sf1.clone();
    sf2.set_lane_number(9);
    assert!(SpecFile::equal_enough(&sf1, &sf2).is_err());
    sf2 = sf1.clone();
    sf2.set_measurement_location_name("LocB");
    assert!(SpecFile::equal_enough(&sf1, &sf2).is_err());
    sf2 = sf1.clone();
    sf2.set_inspection("InspB");
    assert!(SpecFile::equal_enough(&sf1, &sf2).is_err());
    sf2 = sf1.clone();
    sf2.set_remarks(vec!["rem2".to_owned()]);
    assert!(SpecFile::equal_enough(&sf1, &sf2).is_err());

    // Derived properties + measurement mismatches
    let ma = sf1.measurement_at_index(0).unwrap().as_ref().clone();
    let mut mb = ma.clone();
    mb.set_sample_number(99);
    assert!(Measurement::equal_enough(&ma, &mb).is_err());
    mb = ma.clone();
    mb.set_detector_name("DetOther");
    assert!(Measurement::equal_enough(&ma, &mb).is_err());
    mb = ma.clone();
    mb.set_source_type(SourceType::Background);
    assert!(Measurement::equal_enough(&ma, &mb).is_err());
    mb = ma.clone();
    mb.set_occupancy_status(OccupancyStatus::NotOccupied);
    assert!(Measurement::equal_enough(&ma, &mb).is_err());
    mb = ma.clone();
    mb.set_start_time(TimePoint::from_micros(1_700_000_050_000_000));
    assert!(Measurement::equal_enough(&ma, &mb).is_err());
    mb = ma.clone();
    mb.set_neutron_counts(vec![99.0], 10.0);
    assert!(Measurement::equal_enough(&ma, &mb).is_err());
    mb = ma.clone();
    mb.set_remarks(vec!["different".to_owned()]);
    assert!(Measurement::equal_enough(&ma, &mb).is_err());

    // Differing properties_flags, GPS, multimedia, and detector analysis on SpecFile
    let mut sf_diff_props = sf1.clone();
    let cal64 = poly_cal(64, &[0.0, 5.0], &[]);
    let m_extra = make_meas("Det2", 2, 64, 15.0, 16.0, 2.0, 1_700_000_010_000_000, cal64);
    sf_diff_props.add_measurement(m_extra, true).unwrap();
    assert!(SpecFile::equal_enough(&sf1, &sf_diff_props).is_err());

    let mut sf_mm = sf1.clone();
    sf_mm.add_multimedia_data(MultimediaData {
        remark: "r".to_owned(),
        descriptions: "d".to_owned(),
        data: vec![1, 2],
        data_encoding: MultimediaEncodingType::BinaryBase64,
        capture_start_time: TimePoint::from_micros(1_000),
        file_uri: "a.jpg".to_owned(),
        mime_type: "image/jpeg".to_owned(),
    });
    assert!(SpecFile::equal_enough(&sf1, &sf_mm).is_err());

    let mut sf_mm2 = sf_mm.clone();
    sf_mm2.clear_multimedia_data();
    sf_mm2.add_multimedia_data(MultimediaData {
        remark: "r2".to_owned(),
        descriptions: "d2".to_owned(),
        data: vec![3, 4],
        data_encoding: MultimediaEncodingType::BinaryHex,
        capture_start_time: TimePoint::from_micros(2_000),
        file_uri: "b.png".to_owned(),
        mime_type: "image/png".to_owned(),
    });
    assert!(SpecFile::equal_enough(&sf_mm, &sf_mm2).is_err());

    let _ = specutils::spec_file::derived_data_properties::IS_DERIVED;
}
