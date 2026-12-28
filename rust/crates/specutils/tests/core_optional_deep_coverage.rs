#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::sync::Arc;

use specutils::date_time::{
    DateParseEndianType, TimePoint, is_special, time_from_str, time_from_string, to_iso_string,
};
use specutils::energy_calibration::{
    EnergyCalType, EnergyCalibration, SM_MAX_CHANNELS, apply_deviation_pair, calibration_is_valid,
    correction_due_to_dev_pairs, deviation_pair_correction, energy_cal_combine_channels,
    energy_cal_from_calp_file, find_fullrangefraction_channel, find_polynomial_channel,
    fit_poly_energy_cal_from_points, fullrangefraction_coef_to_polynomial,
    mid_channel_polynomial_to_fullrange_fraction, polynomial_cal_remove_first_channels,
    polynomial_coef_to_fullrangefraction, rebin_by_lower_edge, write_calp_file,
};
use specutils::filesystem::{
    append_path, can_rw_in_directory, create_directory, file_extension, file_size, filename,
    fs_relative, get_working_path, is_absolute_path, is_directory, is_file,
    lexically_normalize_path, likely_not_spec_file, load_file_data, ls_directories_in_directory,
    ls_files_in_directory, make_canonical_path, parent_path, recursive_ls, recursive_ls_filter,
    remove_file, rename_file, temp_dir, temp_file_name,
};
use specutils::location::{CoordinateType, LocationState, RelativeLocation, StateType};
#[cfg(feature = "equality-checks")]
use specutils::location::{GeographicPoint, Orientation};
use specutils::parse_utils::{
    SafeLineReader, compress_to_counted_zeros, conventional_lat_and_long_strs_to_flt,
    conventional_lat_or_long_str_to_flt, convert_n42_instrument_type_from_2006_to_2012,
    detector_name_from_remark, distance_from_pcf_title, dose_units_usv_per_h, dx_from_remark,
    dy_from_remark, dz_from_remark, expand_counted_zeros, float_to_i32, float_to_u16, float_to_u32,
    parse_deg_min_sec_lat_lon, read_le_f32, read_le_f64, read_le_i16, read_le_i32, read_le_u16,
    read_le_u32, safe_get_line, safe_get_line_str, sample_num_from_remark, speed_from_remark,
    valid_latitude, valid_longitude,
};
use specutils::serial_to_detector_model::{
    DetectorModel, candidate_serial_nums_from_str, detective_model_from_serial,
    guess_detective_model_from_serial, set_detector_model_input_csv,
};
use specutils::spec_file::{
    DerivedVariantToKeep, DetectorAnalysis, DetectorAnalysisResult, DetectorType, Measurement,
    ParserType, SaveSpectrumAsType, SourceType, SpecFile, cleanup_flags, derived_data_properties,
    measurement_properties,
};
#[cfg(feature = "equality-checks")]
use specutils::spec_file::{MultimediaData, MultimediaEncodingType, OccupancyStatus};
use specutils::string_algo::{
    convert_from_utf8_to_utf16, parse_double, parse_float, parse_int, print_compact,
    split_to_floats_delim, split_to_long_longs,
};
use specutils::xml_dom::{XmlNode, parse_xml};

fn make_poly_cal(nch: usize, coeffs: &[f32], dev: &[(f32, f32)]) -> Arc<EnergyCalibration> {
    let mut cal = EnergyCalibration::new();
    cal.set_polynomial(nch, coeffs, dev).unwrap();
    Arc::new(cal)
}

fn make_frf_cal(nch: usize, coeffs: &[f32], dev: &[(f32, f32)]) -> Arc<EnergyCalibration> {
    let mut cal = EnergyCalibration::new();
    cal.set_full_range_fraction(nch, coeffs, dev).unwrap();
    Arc::new(cal)
}

fn make_lce_cal(nch: usize, energies: Vec<f32>) -> Arc<EnergyCalibration> {
    let mut cal = EnergyCalibration::new();
    cal.set_lower_channel_energy(nch, energies).unwrap();
    Arc::new(cal)
}

fn make_gamma_meas(
    det_name: &str,
    sample: i32,
    counts: Vec<f32>,
    lt: f32,
    rt: f32,
    cal: Option<Arc<EnergyCalibration>>,
) -> Measurement {
    let mut m = Measurement::new();
    m.set_detector_name(det_name);
    m.set_sample_number(sample);
    m.set_gamma_counts(Some(Arc::new(counts)), lt, rt);
    if let Some(c) = cal {
        m.set_energy_calibration(c).unwrap();
    }
    m
}

fn make_n42_2012_xml(
    extra_instrument: &str,
    det_desc: &str,
    extra_meas: &str,
    operator: &str,
    include_gamma: bool,
    include_derived: bool,
) -> String {
    let gamma_block = if include_gamma {
        r#"
    <Spectrum id="Spec1" radDetectorInformationReference="Det1" energyCalibrationReference="Cal1">
      <LiveTimeDuration>PT10.0S</LiveTimeDuration>
      <ChannelData>10 20 30 40 50 60 70 80</ChannelData>
    </Spectrum>"#
    } else {
        ""
    };
    let derived_block = if include_derived {
        r#"
  <DerivedData id="Derived1">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <Remark>Background Subtracted</Remark>
    <StartDateTime>2023-06-15T12:00:00Z</StartDateTime>
    <RealTimeDuration>PT10.0S</RealTimeDuration>
    <Spectrum id="SpecDer1" radDetectorInformationReference="Det1" energyCalibrationReference="Cal1">
      <LiveTimeDuration>PT10.0S</LiveTimeDuration>
      <ChannelData>5 10 15 20 25 30 35 40</ChannelData>
    </Spectrum>
  </DerivedData>"#
    } else {
        ""
    };
    let op_block = if operator.is_empty() {
        String::new()
    } else {
        format!(
            "<RadInstrumentCharacteristics><CharacteristicGroup><Characteristic><CharacteristicName>Operator Name</CharacteristicName><CharacteristicValue>{operator}</CharacteristicValue></Characteristic></CharacteristicGroup></RadInstrumentCharacteristics>"
        )
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadInstrumentInformation id="Inst1">
    <RadInstrumentManufacturerName>TestVendor</RadInstrumentManufacturerName>
    <RadInstrumentIdentifier>SN-001</RadInstrumentIdentifier>
    <RadInstrumentModelName>ModelX</RadInstrumentModelName>
    <RadInstrumentClassCode>Radionuclide Identifier</RadInstrumentClassCode>
    {extra_instrument}
    {op_block}
  </RadInstrumentInformation>
  <RadDetectorInformation id="Det1">
    <RadDetectorName>Det1</RadDetectorName>
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>NaI</RadDetectorKindCode>
    <RadDetectorDescription>{det_desc}</RadDetectorDescription>
  </RadDetectorInformation>
  <EnergyCalibration id="Cal1">
    <CoefficientValues>0.0 3.0 0.0</CoefficientValues>
  </EnergyCalibration>
  <RadMeasurement id="Meas1">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <StartDateTime>2023-06-15T12:00:00Z</StartDateTime>
    <RealTimeDuration>PT12.0S</RealTimeDuration>
    {gamma_block}
    {extra_meas}
  </RadMeasurement>
  {derived_block}
</RadInstrumentData>"#
    )
}

// ============================================================================
// 1. spec_file/equality.rs deep coverage
// ============================================================================

#[cfg(feature = "equality-checks")]
mod equality_tests {
    use super::*;

    #[test]
    fn detector_analysis_result_and_analysis_equal_enough_all_fields() {
        let mut base = DetectorAnalysisResult::new();
        base.remark = "rem1".to_owned();
        base.nuclide = "Cs137".to_owned();
        base.nuclide_type = "Industrial".to_owned();
        base.id_confidence = "High".to_owned();
        base.detector = "Det1".to_owned();
        base.activity = 100.0;
        base.distance = 2.0;
        base.dose_rate = 0.5;
        base.real_time = 60.0;

        assert!(DetectorAnalysisResult::equal_enough(&base, &base).is_ok());

        // Small distance diff within tolerance (<= 0.001) passes
        let mut close = base.clone();
        close.distance = 2.0005;
        assert!(DetectorAnalysisResult::equal_enough(&base, &close).is_ok());

        // Mutate each field individually and verify error
        type ResultMutator = Box<dyn Fn(&mut DetectorAnalysisResult)>;
        let mutations: Vec<ResultMutator> = vec![
            Box::new(|r| r.remark = "other".to_owned()),
            Box::new(|r| r.nuclide = "Co60".to_owned()),
            Box::new(|r| r.nuclide_type = "Medical".to_owned()),
            Box::new(|r| r.id_confidence = "Low".to_owned()),
            Box::new(|r| r.detector = "Det2".to_owned()),
            Box::new(|r| r.activity = 105.0),
            Box::new(|r| r.distance = 2.5),
            Box::new(|r| r.dose_rate = 0.6),
            Box::new(|r| r.real_time = 65.0),
        ];
        for mutate in &mutations {
            let mut m = base.clone();
            mutate(&mut m);
            assert!(DetectorAnalysisResult::equal_enough(&base, &m).is_err());
        }

        // Exercise compare_analysis_result tie-breakers inside DetectorAnalysis::equal_enough
        let mut r_tie1 = base.clone();
        r_tie1.detector = "DetA".to_owned();
        let mut r_tie2 = base.clone();
        r_tie2.detector = "DetB".to_owned();
        let mut r_rt = base.clone();
        r_rt.real_time = 70.0;
        let mut r_dr = base.clone();
        r_dr.dose_rate = 0.8;
        let mut r_dist = base.clone();
        r_dist.distance = 3.0;
        let mut r_conf = base.clone();
        r_conf.id_confidence = "Medium".to_owned();
        let mut r_type = base.clone();
        r_type.nuclide_type = "NORM".to_owned();
        let mut r_act = base.clone();
        r_act.activity = 200.0;
        let mut r_nuc = base.clone();
        r_nuc.nuclide = "K40".to_owned();
        let mut r_rem = base.clone();
        r_rem.remark = "rem2".to_owned();

        let mut a1 = DetectorAnalysis::new();
        a1.remarks = vec!["  alpha  beta ".to_owned(), "   ".to_owned()];
        a1.algorithm_component_versions = vec![("CompA".to_owned(), "1.0".to_owned())];
        a1.algorithm_name = "Algo1".to_owned();
        a1.algorithm_creator = "Creator1".to_owned();
        a1.algorithm_description = "Desc1".to_owned();
        a1.analysis_start_time = TimePoint::from_ymd_hms_micro(2023, 6, 15, 12, 0, 0, 0).unwrap();
        a1.analysis_computation_duration = 1.5;
        a1.algorithm_result_description = "ResDesc1".to_owned();
        a1.results = vec![
            r_tie2.clone(),
            r_tie1.clone(),
            r_rt,
            r_dr,
            r_dist,
            r_conf,
            r_type,
            r_act,
            r_nuc,
            r_rem,
        ];

        // Equivalent after remark whitespace normalization and reversed result order
        let mut a2 = a1.clone();
        a2.remarks = vec!["alpha beta".to_owned()];
        a2.results.reverse();
        assert!(DetectorAnalysis::equal_enough(&a1, &a2).is_ok());

        // Mismatch remark count & content
        let mut bad = a1.clone();
        bad.remarks.push("extra".to_owned());
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        let mut bad = a1.clone();
        bad.remarks = vec!["different".to_owned()];
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        // Mismatch algorithm_component_versions: len, name, version
        let mut bad = a1.clone();
        bad.algorithm_component_versions
            .push(("CompB".to_owned(), "2.0".to_owned()));
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        let mut bad = a1.clone();
        bad.algorithm_component_versions = vec![("CompZ".to_owned(), "1.0".to_owned())];
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        let mut bad = a1.clone();
        bad.algorithm_component_versions = vec![("CompA".to_owned(), "9.9".to_owned())];
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        // Mismatch metadata fields
        let mut bad = a1.clone();
        bad.algorithm_name = "Algo2".to_owned();
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        let mut bad = a1.clone();
        bad.algorithm_creator = "Creator2".to_owned();
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        let mut bad = a1.clone();
        bad.algorithm_description = "Desc2".to_owned();
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        let mut bad = a1.clone();
        bad.analysis_start_time = TimePoint::from_ymd_hms_micro(2024, 1, 1, 0, 0, 0, 0).unwrap();
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        let mut bad = a1.clone();
        bad.analysis_computation_duration = 5.0;
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        let mut bad = a1.clone();
        bad.algorithm_result_description = "ResDesc2".to_owned();
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        // Mismatch result count & content
        let mut bad = a1.clone();
        bad.results.pop();
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());

        let mut bad = a1.clone();
        bad.results[0].activity = 9999.0;
        assert!(DetectorAnalysis::equal_enough(&a1, &bad).is_err());
    }

    #[test]
    fn multimedia_data_equal_enough_all_fields() {
        let base = MultimediaData {
            remark: "r".to_owned(),
            descriptions: "d".to_owned(),
            data: vec![1, 2, 3],
            data_encoding: MultimediaEncodingType::BinaryBase64,
            capture_start_time: TimePoint::from_ymd_hms_micro(2023, 5, 1, 10, 0, 0, 0).unwrap(),
            file_uri: "file:///a.jpg".to_owned(),
            mime_type: "image/jpeg".to_owned(),
        };
        assert!(MultimediaData::equal_enough(&base, &base).is_ok());

        let mut m = base.clone();
        m.remark = "x".to_owned();
        assert!(MultimediaData::equal_enough(&base, &m).is_err());

        let mut m = base.clone();
        m.descriptions = "x".to_owned();
        assert!(MultimediaData::equal_enough(&base, &m).is_err());

        let mut m = base.clone();
        m.data = vec![9];
        assert!(MultimediaData::equal_enough(&base, &m).is_err());

        let mut m = base.clone();
        m.data_encoding = MultimediaEncodingType::BinaryHex;
        assert!(MultimediaData::equal_enough(&base, &m).is_err());

        let mut m = base.clone();
        m.capture_start_time = TimePoint::ZERO;
        assert!(MultimediaData::equal_enough(&base, &m).is_err());

        let mut m = base.clone();
        m.file_uri = "file:///b.jpg".to_owned();
        assert!(MultimediaData::equal_enough(&base, &m).is_err());

        let mut m = base.clone();
        m.mime_type = "image/png".to_owned();
        assert!(MultimediaData::equal_enough(&base, &m).is_err());
    }

    #[test]
    fn measurement_equal_enough_comprehensive() {
        let cal = make_poly_cal(8, &[0.0, 3.0], &[]);
        let mut m1 = make_gamma_meas(
            "Det1",
            1,
            vec![10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0],
            100.0,
            105.0,
            Some(Arc::clone(&cal)),
        );
        m1.set_occupancy_status(OccupancyStatus::Occupied);
        m1.set_source_type(SourceType::Foreground);
        m1.set_neutron_counts(vec![5.0, 6.0], 100.0);
        m1.set_remarks(vec!["remA".to_owned()]);
        m1.set_parse_warnings(vec!["warnA".to_owned()]);
        m1.set_start_time(TimePoint::from_ymd_hms_micro(2023, 6, 15, 12, 0, 0, 0).unwrap());
        m1.set_title("Title1");
        m1.set_pcf_tag(b'A');
        m1.set_position(-106.5, 35.1, TimePoint::ZERO);

        assert!(Measurement::equal_enough(&m1, &m1).is_ok());

        // Live time & real time diffs
        let mut m2 = m1.clone();
        m2.set_gamma_counts(
            Some(Arc::new(vec![
                10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0,
            ])),
            120.0,
            125.0,
        );
        m2.set_energy_calibration(Arc::clone(&cal)).unwrap();
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        // Contained neutron mismatch (both directions)
        let mut m2 = m1.clone();
        m2.set_neutron_counts(vec![], 0.0);
        assert!(Measurement::equal_enough(&m1, &m2).is_err());
        assert!(Measurement::equal_enough(&m2, &m1).is_err());

        // Neutron live time & neutron count sum & neutron len & neutron channel mismatch
        let mut m2 = m1.clone();
        m2.set_neutron_counts(vec![5.0, 6.0], 50.0);
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        let mut m2 = m1.clone();
        m2.set_neutron_counts(vec![5.0, 7.0], 100.0);
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        let mut m2 = m1.clone();
        m2.set_neutron_counts(vec![11.0], 100.0);
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        // Sample number, occupied, detector_name, source_type, pcf_tag, title
        let mut m2 = m1.clone();
        m2.set_sample_number(2);
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        let mut m2 = m1.clone();
        m2.set_occupancy_status(OccupancyStatus::NotOccupied);
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        let mut m2 = m1.clone();
        m2.set_detector_name("Det2");
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        let mut m2 = m1.clone();
        m2.set_source_type(SourceType::Background);
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        let mut m2 = m1.clone();
        m2.set_pcf_tag(b'B');
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        // Remarks & parse warnings (both LHS-only and RHS-only and different count)
        let mut m2 = m1.clone();
        m2.set_remarks(vec!["remB".to_owned(), "remC".to_owned()]);
        m2.set_parse_warnings(vec!["warnB".to_owned(), "warnC".to_owned()]);
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        // Start time > 1s diff vs <= 1s diff
        let mut m2 = m1.clone();
        m2.set_start_time(TimePoint::from_ymd_hms_micro(2023, 6, 15, 12, 0, 0, 500_000).unwrap());
        assert!(Measurement::equal_enough(&m1, &m2).is_ok());

        m2.set_start_time(TimePoint::from_ymd_hms_micro(2023, 6, 15, 12, 0, 5, 0).unwrap());
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        // Gamma counts: >= 5 channel mismatches triggers suppression message
        let mut m2 = m1.clone();
        m2.set_gamma_counts(
            Some(Arc::new(vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0])),
            100.0,
            105.0,
        );
        m2.set_energy_calibration(Arc::clone(&cal)).unwrap();
        let err = Measurement::equal_enough(&m1, &m2).unwrap_err().to_string();
        assert!(err.contains("suppressed"));

        // Location Some vs None and different coords
        let mut m2 = m1.clone();
        m2.set_position(-100.0, 30.0, TimePoint::ZERO);
        assert!(Measurement::equal_enough(&m1, &m2).is_err());

        let mut m_noloc = m1.clone();
        m_noloc.set_position(-999.9, -999.9, TimePoint::ZERO);
        assert!(Measurement::equal_enough(&m1, &m_noloc).is_err());
        assert!(Measurement::equal_enough(&m_noloc, &m1).is_err());

        // Test detector_description, quality_status, dose_rate, exposure_rate, derived_data_properties via N42 XML
        let xml_a = make_n42_2012_xml(
            "",
            "2x2 Crystal",
            r#"
            <DoseRate id="dr1" radDetectorInformationReference="Det1"><DoseRateValue>0.25</DoseRateValue></DoseRate>
            <ExposureRate id="er1" radDetectorInformationReference="Det1"><ExposureRateValue>10.0</ExposureRateValue></ExposureRate>
            <RadDetectorState radDetectorInformationReference="Det1"><Fault>Warning</Fault></RadDetectorState>
            "#,
            "",
            true,
            true,
        );
        let xml_b = make_n42_2012_xml(
            "",
            "Different Desc",
            r#"
            <DoseRate id="dr1" radDetectorInformationReference="Det1"><DoseRateValue>0.99</DoseRateValue></DoseRate>
            <ExposureRate id="er1" radDetectorInformationReference="Det1"><ExposureRateValue>25.0</ExposureRateValue></ExposureRate>
            <RadDetectorState radDetectorInformationReference="Det1"><Fault>Fatal</Fault></RadDetectorState>
            "#,
            "",
            true,
            false,
        );
        let mut sf_a = SpecFile::new();
        assert!(sf_a.load_from_n42(&mut Cursor::new(xml_a.as_bytes())));
        let mut sf_b = SpecFile::new();
        assert!(sf_b.load_from_n42(&mut Cursor::new(xml_b.as_bytes())));

        let ma = sf_a.measurement_at_index(0).unwrap();
        let mb = sf_b.measurement_at_index(0).unwrap();
        let err = Measurement::equal_enough(ma, mb).unwrap_err().to_string();
        assert!(err.contains("Detector description"));
        assert!(err.contains("dose rate"));
        assert!(err.contains("exposure rate"));

        // Derived data property mismatch (index 0 non-derived vs index 1 derived)
        if sf_a.num_measurements() >= 2 {
            let m_der = sf_a.measurement_at_index(1).unwrap();
            let err = Measurement::equal_enough(ma, m_der)
                .unwrap_err()
                .to_string();
            assert!(err.contains("Derived data flags"));
        }

        // Allowed detector_description normalization ("NaI, 2x2 Crystal" vs "2x2 Crystal")
        let xml_nai = make_n42_2012_xml(
            "",
            "NaI, 2x2 Crystal",
            r#"
            <DoseRate id="dr1" radDetectorInformationReference="Det1"><DoseRateValue>0.25</DoseRateValue></DoseRate>
            <ExposureRate id="er1" radDetectorInformationReference="Det1"><ExposureRateValue>10.0</ExposureRateValue></ExposureRate>
            <RadDetectorState radDetectorInformationReference="Det1"><Fault>Warning</Fault></RadDetectorState>
            "#,
            "",
            true,
            false,
        );
        let mut sf_nai = SpecFile::new();
        assert!(sf_nai.load_from_n42(&mut Cursor::new(xml_nai.as_bytes())));
        assert!(Measurement::equal_enough(ma, sf_nai.measurement_at_index(0).unwrap()).is_ok());
    }

    #[test]
    fn specfile_equal_enough_all_fields_and_flags() {
        let xml1 = make_n42_2012_xml(
            r#"
            <RadInstrumentVersion><RadInstrumentComponentName>FW</RadInstrumentComponentName><RadInstrumentComponentVersion>1.0</RadInstrumentComponentVersion></RadInstrumentVersion>
            <RadInstrumentVersion><RadInstrumentComponentName>InterSpec</RadInstrumentComponentName><RadInstrumentComponentVersion>9.9</RadInstrumentComponentVersion></RadInstrumentVersion>
            "#,
            "NaI",
            "",
            "Alice\t  Smith",
            true,
            false,
        );
        let mut sf1 = SpecFile::new();
        assert!(sf1.load_from_n42(&mut Cursor::new(xml1.as_bytes())));
        sf1.set_filename("file1.n42");
        sf1.set_lane_number(1);
        sf1.set_measurement_location_name("SiteA");
        sf1.set_inspection("InspA");
        sf1.set_remarks(vec![
            "N42 file created by InterSpec".to_owned(),
            "  note  one ".to_owned(),
        ]);
        sf1.set_parse_warnings(vec!["warn  one".to_owned()]);
        let mut ana = DetectorAnalysis::new();
        ana.algorithm_name = "Algo".to_owned();
        sf1.set_detectors_analysis(ana);
        sf1.add_multimedia_data(MultimediaData {
            remark: "img".to_owned(),
            ..MultimediaData::default()
        });

        let mut sf2 = sf1.clone();
        assert!(SpecFile::equal_enough(&sf1, &sf2).is_ok());

        // Mutate every SpecFile-level field
        sf2.set_filename("file2.n42");
        sf2.set_lane_number(2);
        sf2.set_measurement_location_name("SiteB");
        sf2.set_inspection("InspB");
        sf2.set_detector_type(DetectorType::DetectiveX);
        sf2.set_instrument_type("SurveyMeter");
        sf2.set_manufacturer("OtherVendor");
        sf2.set_instrument_model("OtherModel");
        sf2.set_instrument_id("SN-999");
        sf2.set_remarks(vec!["note two".to_owned()]);
        sf2.set_parse_warnings(vec!["warn two".to_owned()]);
        sf2.set_detectors_analysis(DetectorAnalysis::new()); // clears analysis -> None
        sf2.add_multimedia_data(MultimediaData {
            remark: "img2".to_owned(),
            ..MultimediaData::default()
        });
        let m0 = Arc::clone(sf2.measurement_at_index(0).unwrap());
        sf2.set_live_time(50.0, &m0).unwrap();
        let m0 = Arc::clone(sf2.measurement_at_index(0).unwrap());
        sf2.set_real_time(55.0, &m0).unwrap();
        let m0 = Arc::clone(sf2.measurement_at_index(0).unwrap());
        sf2.set_position(-106.0, 35.0, TimePoint::ZERO, &m0)
            .unwrap();
        let m0 = Arc::clone(sf2.measurement_at_index(0).unwrap());
        sf2.set_contained_neutrons(true, 15.0, &m0, 55.0).unwrap();

        let err = SpecFile::equal_enough(&sf1, &sf2).unwrap_err().to_string();
        assert!(err.contains("Filename"));
        assert!(err.contains("Lane number"));
        assert!(err.contains("Measurement location name"));
        assert!(err.contains("Inspection"));
        assert!(err.contains("detector type"));
        assert!(err.contains("Instrument type"));
        assert!(err.contains("Manufacturer"));
        assert!(err.contains("Instrument model"));
        assert!(err.contains("Instrument ID"));
        assert!(err.contains("Mean latitude"));
        assert!(err.contains("Mean longitude"));
        assert!(err.contains("Detector analysis"));
        assert!(err.contains("multimedia entries"));

        // Component versions & operator mismatch & multimedia content mismatch & detector names mismatch
        let xml_diff = make_n42_2012_xml(
            r#"
            <RadInstrumentVersion><RadInstrumentComponentName>FW</RadInstrumentComponentName><RadInstrumentComponentVersion>2.0</RadInstrumentComponentVersion></RadInstrumentVersion>
            "#,
            "NaI",
            "",
            "Bob Jones",
            true,
            false,
        );
        let mut sf3 = SpecFile::new();
        assert!(sf3.load_from_n42(&mut Cursor::new(xml_diff.as_bytes())));
        sf3.set_filename("file1.n42");
        let mut ana3 = DetectorAnalysis::new();
        ana3.algorithm_name = "OtherAlgo".to_owned();
        sf3.set_detectors_analysis(ana3);
        sf3.add_multimedia_data(MultimediaData {
            remark: "different_img".to_owned(),
            ..MultimediaData::default()
        });
        let err = SpecFile::equal_enough(&sf1, &sf3).unwrap_err().to_string();
        assert!(err.contains("component"));
        assert!(err.contains("Measurement operator"));
        assert!(err.contains("Mulimedia entry 0"));
        assert!(err.contains("Analysis algorithm name"));

        // Detector name count / name mismatch + sample number mismatch + properties flags mismatch
        let mut sf_a = SpecFile::new();
        let cal = make_poly_cal(8, &[0.0, 3.0], &[]);
        sf_a.add_measurement(
            make_gamma_meas("DetA", 1, vec![1.0; 8], 10.0, 10.0, Some(Arc::clone(&cal))),
            true,
        )
        .unwrap();
        let mut sf_b = SpecFile::new();
        sf_b.add_measurement(
            make_gamma_meas("DetB", 1, vec![1.0; 8], 10.0, 10.0, Some(Arc::clone(&cal))),
            true,
        )
        .unwrap();
        let err = SpecFile::equal_enough(&sf_a, &sf_b)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Detector names do not match"));
        assert!(err.contains("Gamma detector names dont match"));
        assert!(err.contains("Measurement availability"));

        // Add neutron detector + extra sample + non-common binning to trigger properties_flags bits
        let mut mn = Measurement::new();
        mn.set_detector_name("Neut1");
        mn.set_sample_number(2);
        mn.set_neutron_counts(vec![10.0], 10.0);
        sf_b.add_measurement(mn, false).unwrap();
        let cal16 = make_poly_cal(16, &[0.0, 2.0], &[]);
        let mut m_diff = make_gamma_meas("DetB", 3, vec![1.0; 16], 10.0, 10.0, Some(cal16));
        m_diff.set_start_time(TimePoint::from_ymd_hms_micro(2020, 1, 1, 0, 0, 0, 0).unwrap());
        sf_b.add_measurement(m_diff, false).unwrap();
        let err = SpecFile::equal_enough(&sf_a, &sf_b)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Number of detector names"));
        assert!(err.contains("Properties flags"));
    }
}

// ============================================================================
// 2. spec_file/cleanup.rs deep coverage
// ============================================================================

#[test]
fn cleanup_missing_cal_borrowed_across_different_channel_counts() {
    // 1. Polynomial borrowed from 64ch -> 32ch
    let mut sf = SpecFile::new();
    let poly64 = make_poly_cal(64, &[10.0, 3.0], &[(500.0, 1.5)]);
    sf.add_measurement(
        make_gamma_meas("DetA", 1, vec![1.0; 64], 10.0, 10.0, Some(poly64)),
        false,
    )
    .unwrap();
    sf.add_measurement(
        make_gamma_meas("DetA", 2, vec![1.0; 32], 10.0, 10.0, None),
        false,
    )
    .unwrap();
    // Same-channel-count missing cal also triggers borrow
    sf.add_measurement(
        make_gamma_meas("DetA", 3, vec![1.0; 64], 10.0, 10.0, None),
        false,
    )
    .unwrap();
    sf.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
        .unwrap();
    let m2 = sf.measurement(2, "DetA").unwrap();
    assert_eq!(m2.energy_calibration_model(), EnergyCalType::Polynomial);
    assert_eq!(m2.energy_calibration().num_channels(), 32);
    assert!(!m2.parse_warnings().is_empty());

    // 2. UnspecifiedUsingDefaultPolynomial borrowed from 64ch -> 32ch
    let mut sf = SpecFile::new();
    let mut def_cal = EnergyCalibration::new();
    def_cal
        .set_default_polynomial(64, &[0.0, 40.0], &[])
        .unwrap();
    sf.add_measurement(
        make_gamma_meas(
            "DetB",
            1,
            vec![1.0; 64],
            10.0,
            10.0,
            Some(Arc::new(def_cal)),
        ),
        false,
    )
    .unwrap();
    sf.add_measurement(
        make_gamma_meas("DetB", 2, vec![1.0; 32], 10.0, 10.0, None),
        false,
    )
    .unwrap();
    sf.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
        .unwrap();
    let m2 = sf.measurement(2, "DetB").unwrap();
    assert_eq!(
        m2.energy_calibration_model(),
        EnergyCalType::UnspecifiedUsingDefaultPolynomial
    );
    assert_eq!(m2.energy_calibration().num_channels(), 32);

    // 3. FullRangeFraction borrowed from 64ch -> 32ch
    let mut sf = SpecFile::new();
    let frf64 = make_frf_cal(64, &[0.0, 3000.0], &[]);
    sf.add_measurement(
        make_gamma_meas("DetC", 1, vec![1.0; 64], 10.0, 10.0, Some(frf64)),
        false,
    )
    .unwrap();
    sf.add_measurement(
        make_gamma_meas("DetC", 2, vec![1.0; 32], 10.0, 10.0, None),
        false,
    )
    .unwrap();
    sf.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
        .unwrap();
    let m2 = sf.measurement(2, "DetC").unwrap();
    assert_eq!(
        m2.energy_calibration_model(),
        EnergyCalType::FullRangeFraction
    );
    assert_eq!(m2.energy_calibration().num_channels(), 32);

    // 4. LowerChannelEdge borrowed: 64ch -> 32ch succeeds; 16ch -> 32ch fails & falls back to default
    let mut sf = SpecFile::new();
    let energies64: Vec<f32> = (0..=64).map(|i| i as f32 * 10.0).collect();
    let lce64 = make_lce_cal(64, energies64);
    sf.add_measurement(
        make_gamma_meas("DetD", 1, vec![1.0; 64], 10.0, 10.0, Some(lce64)),
        false,
    )
    .unwrap();
    sf.add_measurement(
        make_gamma_meas("DetD", 2, vec![1.0; 32], 10.0, 10.0, None),
        false,
    )
    .unwrap();
    sf.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
        .unwrap();
    assert_eq!(
        sf.measurement(2, "DetD")
            .unwrap()
            .energy_calibration_model(),
        EnergyCalType::LowerChannelEdge
    );

    let mut sf_short = SpecFile::new();
    let energies16: Vec<f32> = (0..=16).map(|i| i as f32 * 10.0).collect();
    let lce16 = make_lce_cal(16, energies16);
    sf_short
        .add_measurement(
            make_gamma_meas("DetE", 1, vec![1.0; 16], 10.0, 10.0, Some(lce16)),
            false,
        )
        .unwrap();
    sf_short
        .add_measurement(
            make_gamma_meas("DetE", 2, vec![1.0; 32], 10.0, 10.0, None),
            false,
        )
        .unwrap();
    sf_short
        .cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
        .unwrap();
    assert_eq!(
        sf_short
            .measurement(2, "DetE")
            .unwrap()
            .energy_calibration_model(),
        EnergyCalType::UnspecifiedUsingDefaultPolynomial
    );
}

#[test]
fn cleanup_sample_numbering_passthrough_rebin_gps_and_analysis() {
    // Error when conflicting ordering flags given
    let mut sf = SpecFile::new();
    assert!(
        sf.cleanup_after_load(
            cleanup_flags::DONT_CHANGE_OR_REORDER_SAMPLES | cleanup_flags::REORDER_SAMPLES_BY_TIME
        )
        .is_err()
    );

    // set_sample_numbers_by_time_stamp with force_unique = true and various SourceTypes
    let mut sf = SpecFile::new();
    let t1 = TimePoint::from_ymd_hms_micro(2023, 6, 15, 12, 0, 0, 0).unwrap();
    let t2 = TimePoint::from_ymd_hms_micro(2023, 6, 15, 12, 1, 0, 0).unwrap();
    for (i, (st, tp)) in [
        (SourceType::IntrinsicActivity, t2),
        (SourceType::Calibration, t1),
        (SourceType::Background, t1),
        (SourceType::Foreground, t1),
        (SourceType::Foreground, t1), // duplicate time + same det -> delta > 0
        (SourceType::Unknown, TimePoint::ZERO),
    ]
    .into_iter()
    .enumerate()
    {
        let mut m = make_gamma_meas("Det1", (i + 1) as i32, vec![1.0; 8], 10.0, 10.0, None);
        m.set_source_type(st);
        m.set_start_time(tp);
        sf.add_measurement(m, false).unwrap();
    }
    sf.set_sample_numbers_by_time_stamp(true, true);
    assert!(sf.has_unique_sample_and_detector_numbers());

    // force_unique = false with sort_meas_types_separately = true and false
    sf.set_sample_numbers_by_time_stamp(true, false);
    assert!(sf.has_unique_sample_and_detector_numbers());
    sf.set_sample_numbers_by_time_stamp(false, false);
    assert!(sf.has_unique_sample_and_detector_numbers());

    // ensure_unique_sample_numbers: gap before sample 2 (e.g. -5 and 2) -> adjusts -5 to 1
    let mut sf_gap = SpecFile::new();
    sf_gap
        .add_measurement(
            make_gamma_meas("D1", -5, vec![1.0; 8], 5.0, 5.0, None),
            false,
        )
        .unwrap();
    sf_gap
        .add_measurement(
            make_gamma_meas("D1", 2, vec![1.0; 8], 5.0, 5.0, None),
            false,
        )
        .unwrap();
    sf_gap.ensure_unique_sample_numbers();
    assert_eq!(sf_gap.measurement_at_index(0).unwrap().sample_number(), 1);
    assert_eq!(sf_gap.measurement_at_index(1).unwrap().sample_number(), 2);

    // ensure_unique_sample_numbers: single sample != 1 -> becomes 1
    let mut sf_one = SpecFile::new();
    sf_one
        .add_measurement(
            make_gamma_meas("D1", 42, vec![1.0; 8], 5.0, 5.0, None),
            false,
        )
        .unwrap();
    sf_one.ensure_unique_sample_numbers();
    assert_eq!(sf_one.measurement_at_index(0).unwrap().sample_number(), 1);

    // Passthrough via >20 adjacent samples (with rt >= 15s, RadiaCode < 125s vs standard)
    let mut sf_pt = SpecFile::new();
    let cal1 = make_poly_cal(16, &[0.0, 3.0], &[]);
    let cal2 = make_poly_cal(16, &[5.0, 3.1], &[]);
    let base_us = TimePoint::from_ymd_hms_micro(2023, 6, 15, 10, 0, 0, 0)
        .unwrap()
        .0;
    for i in 0..24 {
        let cal = if i % 2 == 0 {
            Arc::clone(&cal1)
        } else {
            Arc::clone(&cal2)
        };
        let mut m = make_gamma_meas("Det1", i + 1, vec![10.0; 16], 1.0, 1.0, Some(cal));
        m.set_start_time(TimePoint(base_us + (i as i64) * 1_000_000));
        sf_pt.add_measurement(m, false).unwrap();
    }
    sf_pt.set_uuid("{replace-me}");
    sf_pt
        .cleanup_after_load(cleanup_flags::REBIN_TO_COMMON_BINNING)
        .unwrap();
    assert!(sf_pt.passthrough());
    assert_ne!(
        sf_pt.properties_flags() & measurement_properties::REBINNED_TO_COMMON_BINNING,
        0
    );
    assert!(!sf_pt.uuid().starts_with('{'));

    // Passthrough via >20 adjacent samples when pt_num_items <= 0.75 * ngamma_meas
    let mut sf_adj = SpecFile::new();
    let cal_adj = make_poly_cal(16, &[0.0, 3.0], &[]);
    for i in 0..22 {
        let mut m = make_gamma_meas(
            "Det1",
            i + 1,
            vec![10.0; 16],
            2.0,
            2.0,
            Some(Arc::clone(&cal_adj)),
        );
        m.set_start_time(TimePoint(base_us + (i as i64) * 2_000_000));
        sf_adj.add_measurement(m, false).unwrap();
    }
    for i in 22..32 {
        let mut m = make_gamma_meas(
            "Det1",
            i + 1,
            vec![10.0; 16],
            60.0,
            60.0,
            Some(Arc::clone(&cal_adj)),
        );
        m.set_start_time(TimePoint(base_us + (i as i64) * 60_000_000));
        sf_adj.add_measurement(m, false).unwrap();
    }
    sf_adj
        .cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
        .unwrap();
    assert!(sf_adj.passthrough());

    // Zero GPS (0.0, 0.0) gets cleared in cleanup_after_load; valid GPS averaged
    let mut sf_gps = SpecFile::new();
    let mut m_zero = make_gamma_meas("D1", 1, vec![1.0; 8], 5.0, 5.0, None);
    m_zero.set_position(0.0, 0.0, TimePoint::ZERO);
    sf_gps.add_measurement(m_zero, false).unwrap();
    sf_gps
        .cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
        .unwrap();
    assert!(!sf_gps.has_gps_info());
    assert!(!sf_gps.measurement_at_index(0).unwrap().has_gps_info());

    // DetectorAnalysis splitting & deduplication during cleanup_after_load
    let mut ana = DetectorAnalysis::new();
    ana.algorithm_component_versions = vec![
        ("Core".to_owned(), "1.0".to_owned()),
        ("Core".to_owned(), "1.0".to_owned()),
    ];
    let mut combined = DetectorAnalysisResult::new();
    combined.nuclide = "Cs137".to_owned();
    combined.dose_rate = 0.5;
    combined.activity = 100.0;
    combined.detector = "D1".to_owned();
    let mut dose_only = DetectorAnalysisResult::new();
    dose_only.dose_rate = 1.2;
    dose_only.activity = 50.0;
    dose_only.id_confidence = "High".to_owned();
    dose_only.real_time = 10.0;
    dose_only.detector = "D1".to_owned();
    ana.results = vec![combined.clone(), combined, dose_only];
    sf_gps.set_detectors_analysis(ana);
    sf_gps
        .cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
        .unwrap();
    let cleaned_ana = sf_gps.detectors_analysis().unwrap();
    assert_eq!(cleaned_ana.algorithm_component_versions.len(), 1);
    assert_eq!(cleaned_ana.results.len(), 3); // Cs137(no dose), dose(0.5), dose(1.2)
}

#[test]
fn cleanup_mark_summed_detectors_as_derived_and_merging_neutrons() {
    // 1. mark_summed_detectors_as_derived: <3 detectors returns false
    let mut sf = SpecFile::new();
    let cal = make_poly_cal(32, &[0.0, 3.0], &[]);
    let counts_a: Vec<f32> = (0..32).map(|i| (i + 1) as f32 * 10.0).collect();
    let counts_b: Vec<f32> = (0..32).map(|i| (i + 2) as f32 * 5.0).collect();
    let counts_sum: Vec<f32> = counts_a
        .iter()
        .zip(counts_b.iter())
        .map(|(a, b)| a + b)
        .collect();
    let counts_zero = vec![0.0_f32; 32];
    let counts_small: Vec<f32> = vec![1.0_f32; 32]; // sum = 32 < 100

    sf.add_measurement(
        make_gamma_meas("DetA", 1, counts_a, 10.0, 10.0, Some(Arc::clone(&cal))),
        true,
    )
    .unwrap();
    assert!(
        !sf.mark_summed_detectors_as_derived(cleanup_flags::STANDARD_CLEANUP, &BTreeMap::new())
            .unwrap()
    );

    sf.add_measurement(
        make_gamma_meas("DetB", 1, counts_b, 10.0, 10.0, Some(Arc::clone(&cal))),
        false,
    )
    .unwrap();
    sf.add_measurement(
        make_gamma_meas(
            "DetZero",
            1,
            counts_zero,
            10.0,
            10.0,
            Some(Arc::clone(&cal)),
        ),
        false,
    )
    .unwrap();
    sf.add_measurement(
        make_gamma_meas(
            "DetSmall",
            1,
            counts_small,
            10.0,
            10.0,
            Some(Arc::clone(&cal)),
        ),
        false,
    )
    .unwrap();
    sf.add_measurement(
        make_gamma_meas("DetSum", 1, counts_sum, 10.0, 10.0, Some(Arc::clone(&cal))),
        true,
    )
    .unwrap();

    // With mismatched num_physical_dets -> won't mark
    let mut bad_phys = BTreeMap::new();
    bad_phys.insert("DetA".to_owned(), 1.0);
    bad_phys.insert("DetB".to_owned(), 1.0);
    bad_phys.insert("DetSum".to_owned(), 5.0);
    assert!(
        !sf.mark_summed_detectors_as_derived(cleanup_flags::STANDARD_CLEANUP, &bad_phys)
            .unwrap()
    );

    // With matching num_physical_dets -> marks DetSum as derived
    bad_phys.insert("DetSum".to_owned(), 2.0);
    assert!(
        sf.mark_summed_detectors_as_derived(cleanup_flags::STANDARD_CLEANUP, &bad_phys)
            .unwrap()
    );
    let sum_m = sf.measurement(1, "DetSum").unwrap();
    assert_ne!(
        sum_m.derived_data_properties() & derived_data_properties::SUM_OF_OTHER_DETECTORS,
        0
    );
    assert!(
        sum_m
            .remarks()
            .iter()
            .any(|r| r.contains("Sum of DetA + DetB"))
    );

    // 2. merge_neutron_meas_into_gamma_meas: 2 neutron dets -> 1 gamma det (multiple)
    let mut sf_m = SpecFile::new();
    sf_m.add_measurement(
        make_gamma_meas("Gamma1", 1, vec![5.0; 16], 10.0, 10.0, None),
        false,
    )
    .unwrap();
    for nd in ["Neut1", "Neut2"] {
        let mut mn = Measurement::new();
        mn.set_detector_name(nd);
        mn.set_sample_number(1);
        mn.set_gamma_counts(None, 10.0, 10.0);
        mn.set_neutron_counts(vec![7.0], 10.0);
        sf_m.add_measurement(mn, false).unwrap();
    }
    sf_m.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
        .unwrap();
    assert_eq!(sf_m.detector_names(), &["Gamma1"]);
    assert!((sf_m.neutron_counts_sum() - 14.0).abs() < 1e-6);

    // 3. merge_neutron_meas_into_gamma_meas: Levenshtein & suffix heuristics (Neutron->Gamma, Neutron->"", Ntr->"", N->"") + unmatched sample
    for (gname, nname) in [
        ("Det1Gamma", "Det1Neutron"),
        ("Det2", "Det2Neutron"),
        ("Det3", "Det3Ntr"),
        ("Det4", "Det4N"),
    ] {
        let mut sf_h = SpecFile::new();
        // Need 2 gamma dets & 1 neutron det so it enters the Levenshtein branch (ngammadet != nneutdet and not multiple)
        sf_h.add_measurement(
            make_gamma_meas(gname, 1, vec![5.0; 16], 10.0, 10.0, None),
            false,
        )
        .unwrap();
        sf_h.add_measurement(
            make_gamma_meas("ZZZZOtherDet", 1, vec![5.0; 16], 10.0, 10.0, None),
            false,
        )
        .unwrap();
        let mut mn = Measurement::new();
        mn.set_detector_name(nname);
        mn.set_sample_number(1);
        mn.set_gamma_counts(None, 10.0, 10.0);
        mn.set_neutron_counts(vec![3.0], 10.0);
        sf_h.add_measurement(mn, false).unwrap();
        // Also an unmatched neutron sample (sample 2)
        let mut mn2 = Measurement::new();
        mn2.set_detector_name(nname);
        mn2.set_sample_number(2);
        mn2.set_gamma_counts(None, 10.0, 10.0);
        mn2.set_neutron_counts(vec![4.0], 10.0);
        sf_h.add_measurement(mn2, false).unwrap();
        sf_h.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
            .unwrap();
        assert!(sf_h.measurement(1, gname).unwrap().contained_neutron());
        assert!(sf_h.measurement(2, gname).unwrap().contained_neutron());
    }

    // 4. Time mismatch prevents merging
    let mut sf_tm = SpecFile::new();
    sf_tm
        .add_measurement(
            make_gamma_meas("DetA", 1, vec![5.0; 16], 100.0, 100.0, None),
            false,
        )
        .unwrap();
    let mut mn = Measurement::new();
    mn.set_detector_name("DetAN");
    mn.set_sample_number(1);
    mn.set_gamma_counts(None, 10.0, 10.0);
    mn.set_neutron_counts(vec![5.0], 10.0);
    sf_tm.add_measurement(mn, false).unwrap();
    sf_tm
        .cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
        .unwrap();
    assert_eq!(sf_tm.detector_names().len(), 2);
}

#[test]
fn cleanup_detector_type_inference_all_branches() {
    type DetTypeCase<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a [&'a str],
        DetectorType,
    );
    let cases: &[DetTypeCase<'_>] = &[
        ("", "SAM 940", "", "", &[], DetectorType::Sam940),
        ("", "SAM 940 LaBr", "", "", &[], DetectorType::Sam940LaBr3),
        ("", "SAM Eagle+", "", "", &[], DetectorType::Sam940),
        ("", "SAM 945", "", "", &[], DetectorType::Sam945),
        ("Princeton", "SAM 945", "", "", &[], DetectorType::Sam945),
        ("", "SAM 950", "", "", &[], DetectorType::Sam950),
        ("", "SAM Eagle", "", "", &[], DetectorType::Sam940),
        ("", "SAM Eagle LaBr", "", "", &[], DetectorType::Sam940LaBr3),
        ("", "RS-701", "", "", &[], DetectorType::Rsi701),
        ("", "RS-705", "", "", &[], DetectorType::Rsi705),
        ("", "RS???", "", "", &[], DetectorType::AvidRsi),
        ("", "radHUNTER", "", "", &[], DetectorType::RadHunterNaI),
        (
            "",
            "radHUNTER UL-LGH",
            "",
            "",
            &[],
            DetectorType::RadHunterLaBr3,
        ),
        (
            "innoRIID",
            "RE 3SG",
            "",
            "",
            &[],
            DetectorType::OrtecRadEagleNai,
        ),
        (
            "",
            "RadEagle 2CG",
            "",
            "",
            &[],
            DetectorType::OrtecRadEagleCeBr2Inch,
        ),
        (
            "",
            "RadEagle 3CG",
            "",
            "",
            &[],
            DetectorType::OrtecRadEagleCeBr3Inch,
        ),
        ("", "RE-2LG", "", "", &[], DetectorType::OrtecRadEagleLaBr),
        ("ORTEC", "OSASP", "", "", &[], DetectorType::DetectiveEx200),
        (
            "",
            "Detective 200",
            "",
            "",
            &[],
            DetectorType::DetectiveEx200,
        ),
        (
            "ORTEC",
            "Detective 100",
            "",
            "",
            &[],
            DetectorType::DetectiveEx100,
        ),
        (
            "ORTEC",
            "Detective-EX",
            "",
            "",
            &[],
            DetectorType::DetectiveEx,
        ),
        (
            "ORTEC",
            "uDetective",
            "",
            "",
            &[],
            DetectorType::MicroDetective,
        ),
        ("", "Det-X", "", "", &[], DetectorType::DetectiveX),
        (
            "ORTEC",
            "Detective",
            "",
            "",
            &[],
            DetectorType::DetectiveUnknown,
        ),
        ("Kromek", "D3S", "", "", &[], DetectorType::KromekD3S),
        ("Kromek", "D5", "", "", &[], DetectorType::KromekD5),
        ("Kromek", "GR1", "", "", &[], DetectorType::KromekGR1),
        ("", "Raysid", "", "", &[], DetectorType::Raysid),
        ("SAIC", "", "PVT Portal", "", &[], DetectorType::SAIC8),
        (
            "",
            "identiFINDER R500 ULCS",
            "",
            "",
            &[],
            DetectorType::IdentiFinderR500NaI,
        ),
        (
            "",
            "identiFINDER R500 LG",
            "",
            "",
            &[],
            DetectorType::IdentiFinderR500LaBr,
        ),
        (
            "",
            "identiFINDER R425 LG",
            "",
            "",
            &[],
            DetectorType::IdentiFinderR425LaBr,
        ),
        (
            "",
            "identiFINDER R425",
            "",
            "",
            &[],
            DetectorType::IdentiFinderR425NaI,
        ),
        (
            "",
            "identiFINDER NG",
            "",
            "",
            &[],
            DetectorType::IdentiFinderNG,
        ),
        (
            "",
            "identiFINDER LG",
            "",
            "",
            &[],
            DetectorType::IdentiFinderLaBr3,
        ),
        (
            "",
            "identiFINDER T1",
            "",
            "",
            &[],
            DetectorType::IdentiFinderTungsten,
        ),
        (
            "",
            "identiFINDER",
            "",
            "",
            &["Crystal 35x51"],
            DetectorType::IdentiFinderNG,
        ),
        (
            "",
            "identiFINDER",
            "",
            "",
            &["Crystal 30x30"],
            DetectorType::IdentiFinderLaBr3,
        ),
        (
            "",
            "identiFINDER",
            "",
            "",
            &[],
            DetectorType::IdentiFinderUnknown,
        ),
        ("FLIR", "Unknown", "", "", &[], DetectorType::Interceptor),
        ("", "RIIDEye LaBr", "", "", &[], DetectorType::RIIDEyeLaBr),
        ("", "RIIDEye NaI", "", "", &[], DetectorType::RIIDEyeNaI),
        (
            "ICx Radiation",
            "MicroRaider",
            "",
            "",
            &[],
            DetectorType::MicroRaider,
        ),
        ("", "SRPM 210", "", "", &[], DetectorType::Srpm210),
        ("", "RadSeeker CS", "", "", &[], DetectorType::RadSeekerNaI),
        ("", "RadSeeker DL", "", "", &[], DetectorType::RadSeekerLaBr),
        (
            "Symetrica",
            "SL2",
            "",
            "",
            &[],
            DetectorType::VerifinderLaBr,
        ),
        (
            "Symetrica",
            "VeriFinder",
            "",
            "SG_123",
            &[],
            DetectorType::VerifinderNaI,
        ),
        ("H3D", "S400", "", "", &[], DetectorType::H3D400),
        ("", "Fulcrum", "", "", &[], DetectorType::Fulcrum),
        ("", "Fulcrum 40h", "", "", &[], DetectorType::Fulcrum40h),
        (
            "",
            "RadiaCode-103G",
            "",
            "",
            &[],
            DetectorType::RadiaCodeGAGG10,
        ),
        (
            "",
            "RadiaCode-110",
            "",
            "",
            &[],
            DetectorType::RadiaCodeCsI14,
        ),
        (
            "",
            "RadiaCode-101",
            "",
            "",
            &[],
            DetectorType::RadiaCodeCsI10,
        ),
    ];

    for &(mfr, model, itype, id, remarks, expected) in cases {
        let mut sf = SpecFile::new();
        sf.set_manufacturer(mfr);
        sf.set_instrument_model(model);
        sf.set_instrument_type(itype);
        sf.set_instrument_id(id);
        sf.set_remarks(remarks.iter().map(|s| (*s).to_owned()).collect());
        sf.set_detector_type_from_other_info();
        assert_eq!(
            sf.detector_type(),
            expected,
            "mfr={mfr:?} model={model:?} itype={itype:?} id={id:?}"
        );
    }

    // RadEagle via component_versions and measurement detector_description
    for (comp_ver, expected) in [
        ("3SG", DetectorType::OrtecRadEagleNai),
        ("3CG", DetectorType::OrtecRadEagleCeBr2Inch),
        ("2LG", DetectorType::OrtecRadEagleLaBr),
    ] {
        let xml = make_n42_2012_xml(
            &format!(
                "<RadInstrumentVersion><RadInstrumentComponentName>Model</RadInstrumentComponentName><RadInstrumentComponentVersion>{comp_ver}</RadInstrumentComponentVersion></RadInstrumentVersion>"
            ),
            "Unknown",
            "",
            "",
            true,
            false,
        );
        let mut sf = SpecFile::new();
        assert!(sf.load_from_n42(&mut Cursor::new(xml.as_bytes())));
        sf.set_detector_type(DetectorType::Unknown);
        sf.set_instrument_model("RadEagle");
        sf.set_detector_type_from_other_info();
        assert_eq!(sf.detector_type(), expected);
    }

    for (desc, expected) in [
        ("NaI 3x3", DetectorType::OrtecRadEagleNai),
        ("CeBr3", DetectorType::OrtecRadEagleCeBr2Inch),
        ("LaBr3", DetectorType::OrtecRadEagleLaBr),
    ] {
        let xml = make_n42_2012_xml("", desc, "", "", true, false);
        let mut sf = SpecFile::new();
        assert!(sf.load_from_n42(&mut Cursor::new(xml.as_bytes())));
        sf.set_detector_type(DetectorType::Unknown);
        sf.set_instrument_model("RadEagle");
        sf.set_detector_type_from_other_info();
        assert_eq!(sf.detector_type(), expected);
    }

    // VeriFinder via measurement detector_description "Kind: LaBr" and "Kind: NaI"
    for (desc, expected) in [
        ("Det Kind: LaBr3", DetectorType::VerifinderLaBr),
        ("Det Kind: NaI", DetectorType::VerifinderNaI),
    ] {
        let xml = make_n42_2012_xml("", desc, "", "", true, false);
        let mut sf = SpecFile::new();
        assert!(sf.load_from_n42(&mut Cursor::new(xml.as_bytes())));
        sf.set_detector_type(DetectorType::Unknown);
        sf.set_manufacturer("Symetrica");
        sf.set_instrument_model("SN20");
        sf.set_detector_type_from_other_info();
        assert_eq!(sf.detector_type(), expected);
    }
}

#[test]
fn cleanup_sum_measurements_and_calp_application() {
    // sum_measurements edge & error cases
    let mut sf = SpecFile::new();
    let cal16 = make_poly_cal(16, &[0.0, 2.0], &[]);
    let cal32_small = make_poly_cal(32, &[0.0, 1.0], &[]);
    let cal32_wide = make_poly_cal(32, &[0.0, 3.0], &[]);

    let mut m1 = make_gamma_meas("D1", 1, vec![10.0; 16], 10.0, 11.0, Some(cal16));
    m1.set_position(-106.0, 35.0, TimePoint::ZERO);
    m1.set_neutron_counts(vec![2.0], 11.0);
    m1.set_pcf_tag(b'X');
    m1.set_source_type(SourceType::Foreground);

    let mut m2 = make_gamma_meas("D2", 1, vec![20.0; 32], 15.0, 16.0, Some(cal32_small));
    m2.set_position(-107.0, 36.0, TimePoint::ZERO);
    m2.set_neutron_counts(vec![3.0, 4.0], 16.0);
    m2.set_source_type(SourceType::Foreground);

    let mut m3 = make_gamma_meas("D2", 2, vec![5.0; 32], 5.0, 6.0, Some(cal32_wide));
    m3.set_source_type(SourceType::Foreground);

    sf.add_measurement(m1, false).unwrap();
    sf.add_measurement(m2, false).unwrap();
    sf.add_measurement(m3, true).unwrap();

    // Empty inputs
    assert!(
        sf.suggested_sum_energy_calibration(&BTreeSet::new(), &["D1".to_owned()])
            .unwrap()
            .is_none()
    );
    assert!(
        sf.sum_measurements(&BTreeSet::new(), &["D1".to_owned()], None)
            .unwrap()
            .is_none()
    );

    // Invalid sample / det
    assert!(
        sf.suggested_sum_energy_calibration(&BTreeSet::from([99]), &["D1".to_owned()])
            .is_err()
    );
    assert!(
        sf.suggested_sum_energy_calibration(&BTreeSet::from([1]), &["BadDet".to_owned()])
            .is_err()
    );
    assert!(
        sf.sum_measurements(&BTreeSet::from([99]), &["D1".to_owned()], None)
            .is_err()
    );
    assert!(
        sf.sum_measurements(&BTreeSet::from([1]), &["BadDet".to_owned()], None)
            .is_err()
    );
    assert!(
        sf.sum_measurements(
            &BTreeSet::from([1]),
            &["D1".to_owned()],
            Some(Arc::new(EnergyCalibration::new()))
        )
        .is_err()
    );

    // Picks cal with max channels, then widest energy range
    let suggested = sf
        .suggested_sum_energy_calibration(
            &BTreeSet::from([1, 2]),
            &["D1".to_owned(), "D2".to_owned()],
        )
        .unwrap()
        .unwrap();
    assert_eq!(suggested.num_channels(), 32);
    assert!((suggested.coefficients()[1] - 3.0).abs() < 1e-4);

    // Sum non-common-binning across all samples/dets
    let summed = sf
        .sum_measurements(
            &BTreeSet::from([1, 2]),
            &["D1".to_owned(), "D2".to_owned()],
            None,
        )
        .unwrap()
        .unwrap();
    assert_eq!(summed.num_gamma_channels(), 32);
    assert!(summed.has_gps_info());
    assert!((summed.latitude() - 35.5).abs() < 1e-4);
    assert!((summed.neutron_counts_sum() - 9.0).abs() < 1e-4);
    assert_eq!(summed.source_type(), SourceType::Foreground);

    // Sum common-binning into a DIFFERENT target calibration (rebin branch in HAS_COMMON_BINNING)
    let mut sf_common = SpecFile::new();
    let c16 = make_poly_cal(16, &[0.0, 2.0], &[]);
    sf_common
        .add_measurement(
            make_gamma_meas("D1", 1, vec![10.0; 16], 10.0, 10.0, Some(Arc::clone(&c16))),
            false,
        )
        .unwrap();
    sf_common
        .add_measurement(
            make_gamma_meas("D1", 2, vec![5.0; 16], 10.0, 10.0, Some(Arc::clone(&c16))),
            true,
        )
        .unwrap();
    let target_cal = make_poly_cal(16, &[0.0, 4.0], &[]);
    let summed_rebin = sf_common
        .sum_measurements(
            &BTreeSet::from([1, 2]),
            &["D1".to_owned()],
            Some(target_cal),
        )
        .unwrap()
        .unwrap();
    assert!((summed_rebin.gamma_counts().unwrap().iter().sum::<f32>() - 240.0).abs() < 1e-2);

    // set_energy_calibration_from_calp_file: no gamma spectra -> Err
    let mut empty_sf = SpecFile::new();
    let mut cur =
        Cursor::new(b"#PeakEasy CALp File Ver: 4.00\nOffset: 0\nGain: 1\n#END\n".as_slice());
    assert!(
        empty_sf
            .set_energy_calibration_from_calp_file(&mut cur)
            .is_err()
    );

    // Invalid CALp -> Err and rewinds cursor
    let mut bad_cur = Cursor::new(b"not a calp file".as_slice());
    assert!(
        sf.set_energy_calibration_from_calp_file(&mut bad_cur)
            .is_err()
    );
    assert_eq!(bad_cur.position(), 0);

    // Multi-channel-count Poly CALp applied to both 16ch and 32ch
    let poly_calp =
        b"#PeakEasy CALp File Ver: 4.00\nOffset (keV): 1.0\nGain (keV/Chan): 2.5\n#END\n";
    let mut cur = Cursor::new(poly_calp.as_slice());
    sf.set_energy_calibration_from_calp_file(&mut cur).unwrap();
    assert_eq!(
        sf.measurement(1, "D1")
            .unwrap()
            .energy_calibration()
            .num_channels(),
        16
    );
    assert_eq!(
        sf.measurement(1, "D2")
            .unwrap()
            .energy_calibration()
            .num_channels(),
        32
    );
    assert!((sf.measurement(1, "D2").unwrap().calibration_coeffs()[1] - 2.5).abs() < 1e-5);

    // Multi-channel-count FRF CALp applied to both 16ch and 32ch
    let frf_calp = b"#PeakEasy CALp File Ver: 4.00\nFRF Offset: 0.0\nFRF Gain: 3000.0\n#END\n";
    let mut cur = Cursor::new(frf_calp.as_slice());
    sf.set_energy_calibration_from_calp_file(&mut cur).unwrap();
    assert_eq!(
        sf.measurement(1, "D2").unwrap().energy_calibration_model(),
        EnergyCalType::FullRangeFraction
    );

    // Multi-channel-count LowerChannelEdge CALp (Exact Energies >= 33 entries)
    let mut lce_calp = String::from("#PeakEasy CALp File Ver: 4.00\nExact Energies: 33\n");
    for i in 0..33 {
        lce_calp.push_str(&format!("{:.3}\n", i as f32 * 5.0));
    }
    lce_calp.push_str("#END\n");
    let mut cur = Cursor::new(lce_calp.as_bytes());
    sf.set_energy_calibration_from_calp_file(&mut cur).unwrap();
    assert_eq!(
        sf.measurement(1, "D1").unwrap().energy_calibration_model(),
        EnergyCalType::LowerChannelEdge
    );
    assert_eq!(
        sf.measurement(1, "D2").unwrap().energy_calibration_model(),
        EnergyCalType::LowerChannelEdge
    );

    // Named detector CALp missing second detector -> Err
    let named_one =
        b"#PeakEasy CALp File Ver: 4.00\nOffset: 0.0\nGain: 2.0\nDetector Name: D1\n#END\n";
    let mut cur = Cursor::new(named_one.as_slice());
    assert!(sf.set_energy_calibration_from_calp_file(&mut cur).is_err());

    // Named detector CALp covering both detectors with different cals clears HAS_COMMON_BINNING
    let mut sf2 = SpecFile::new();
    let c16 = make_poly_cal(16, &[0.0, 2.0], &[]);
    sf2.add_measurement(
        make_gamma_meas("D1", 1, vec![1.0; 16], 10.0, 10.0, Some(Arc::clone(&c16))),
        false,
    )
    .unwrap();
    sf2.add_measurement(
        make_gamma_meas("D2", 1, vec![1.0; 16], 10.0, 10.0, Some(Arc::clone(&c16))),
        true,
    )
    .unwrap();
    assert_ne!(
        sf2.properties_flags() & measurement_properties::HAS_COMMON_BINNING,
        0
    );
    let named_both = b"#PeakEasy CALp File Ver: 4.00\nOffset: 0.0\nGain: 2.0\nDetector Name: D1\n#END\n#PeakEasy CALp File Ver: 4.00\nOffset: 10.0\nGain: 3.0\nDetector Name: D2\n#END\n";
    let mut cur = Cursor::new(named_both.as_slice());
    sf2.set_energy_calibration_from_calp_file(&mut cur).unwrap();
    assert_eq!(
        sf2.properties_flags() & measurement_properties::HAS_COMMON_BINNING,
        0
    );
}

// ============================================================================
// 3. energy_calibration.rs deep coverage
// ============================================================================

#[test]
fn energy_calibration_validation_ordering_combine_rebin_calp_and_fit() {
    // set_polynomial error paths
    let mut cal = EnergyCalibration::new();
    assert!(cal.set_polynomial(0, &[0.0, 1.0], &[]).is_err());
    assert!(
        cal.set_polynomial(SM_MAX_CHANNELS + 1, &[0.0, 1.0], &[])
            .is_err()
    );
    assert!(cal.set_polynomial(16, &[1.0], &[]).is_err());
    assert!(cal.set_polynomial(16, &[0.0, f32::NAN], &[]).is_err());
    assert!(cal.set_polynomial(16, &[-600.0, 1.0], &[]).is_err());
    assert!(cal.set_polynomial(16, &[6000.0, 1.0], &[]).is_err());
    assert!(cal.set_polynomial(16, &[0.0, 500.0], &[]).is_err());
    assert!(cal.set_polynomial(16, &[0.0, -1.0], &[]).is_err());
    assert!(cal.set_polynomial(16, &[0.0, -1.0, -0.1], &[]).is_err());

    // set_full_range_fraction error paths
    assert!(cal.set_full_range_fraction(0, &[0.0, 1000.0], &[]).is_err());
    assert!(
        cal.set_full_range_fraction(SM_MAX_CHANNELS + 1, &[0.0, 1000.0], &[])
            .is_err()
    );
    assert!(cal.set_full_range_fraction(16, &[10.0], &[]).is_err());
    assert!(
        cal.set_full_range_fraction(16, &[0.0, f32::INFINITY], &[])
            .is_err()
    );

    // set_lower_channel_energy error & edge paths
    assert!(cal.set_lower_channel_energy(1, vec![0.0]).is_err());
    assert!(cal.set_lower_channel_energy(0, vec![0.0, 1.0]).is_err());
    assert!(
        cal.set_lower_channel_energy(SM_MAX_CHANNELS + 1, vec![0.0, 1.0])
            .is_err()
    );
    assert!(
        cal.set_lower_channel_energy(5, vec![0.0, 1.0, 2.0])
            .is_err()
    );
    // Too many leading equal energies (>9)
    let mut ten_zeros = vec![0.0_f32; 10];
    ten_zeros.extend([10.0, 20.0]);
    assert!(cal.set_lower_channel_energy(11, ten_zeros).is_err());
    // Non-monotonic
    assert!(
        cal.set_lower_channel_energy(3, vec![0.0, 10.0, 5.0, 20.0])
            .is_err()
    );
    // Valid with 3 leading equal energies (nudged) + extrapolation (len == nch)
    cal.set_lower_channel_energy(5, vec![0.0, 0.0, 0.0, 10.0, 20.0])
        .unwrap();
    assert_eq!(cal.num_channels(), 5);
    assert!(cal.channel_energies().unwrap()[0] < cal.channel_energies().unwrap()[1]);
    // Truncates extra energies when len > nch + 1
    cal.set_lower_channel_energy(3, vec![0.0, 10.0, 20.0, 30.0, 40.0, 50.0])
        .unwrap();
    assert_eq!(cal.channel_energies().unwrap().len(), 4);

    // InvalidEquationType channel_for_energy / energy_for_channel / lower / upper
    let inv = EnergyCalibration::new();
    assert!(inv.channel_for_energy(100.0).is_err());
    assert!(inv.energy_for_channel(1.0).is_err());
    assert!(inv.lower_energy().is_err());
    assert!(inv.upper_energy().is_err());

    // LowerChannelEdge channel_for_energy / energy_for_channel errors & exact/fractional
    assert!(cal.channel_for_energy(-5.0).is_err());
    assert!(cal.channel_for_energy(100.0).is_err());
    assert!((cal.channel_for_energy(15.0).unwrap() - 1.5).abs() < 1e-4);
    assert!(cal.energy_for_channel(-1.0).is_err());
    assert!(cal.energy_for_channel(f64::NAN).is_err());
    assert!(cal.energy_for_channel(10.0).is_err());
    assert!((cal.energy_for_channel(2.0).unwrap() - 20.0).abs() < 1e-5);
    assert!((cal.energy_for_channel(1.5).unwrap() - 15.0).abs() < 1e-5);

    // cpp_less_than & PartialEq & PartialOrd across types, coeffs, dev pairs
    let p1 = make_poly_cal(16, &[0.0, 2.0], &[(10.0, 0.5)]);
    let p2 = make_poly_cal(16, &[0.0, 2.0], &[(10.0, 1.5)]);
    let p3 = make_poly_cal(16, &[0.0, 2.0], &[(12.0, 0.5)]);
    let p4 = make_poly_cal(16, &[0.0, 2.0], &[]);
    let p5 = make_poly_cal(16, &[0.0, 3.0], &[]);
    let p6 = make_poly_cal(16, &[0.0, 2.0, 0.01], &[]);
    let f1 = make_frf_cal(16, &[0.0, 32.0], &[]);
    let l1 = make_lce_cal(16, (0..=16).map(|i| i as f32 * 2.0).collect());
    let l2 = make_lce_cal(16, (0..=16).map(|i| i as f32 * 2.5).collect());

    assert!(!EnergyCalibration::cpp_less_than(&inv, &inv));
    assert!(EnergyCalibration::cpp_less_than(&inv, &p1));
    assert!(EnergyCalibration::cpp_less_than(&p1, &f1));
    assert!(EnergyCalibration::cpp_less_than(&p4, &p6));
    assert!(EnergyCalibration::cpp_less_than(&p4, &p5));
    assert!(EnergyCalibration::cpp_less_than(&p4, &p1));
    assert!(EnergyCalibration::cpp_less_than(&p1, &p3));
    assert!(EnergyCalibration::cpp_less_than(&p1, &p2));
    assert_eq!(p1.partial_cmp(&p1), Some(std::cmp::Ordering::Equal));
    assert_eq!(p1.partial_cmp(&p2), Some(std::cmp::Ordering::Less));
    assert_eq!(p2.partial_cmp(&p1), Some(std::cmp::Ordering::Greater));
    assert_ne!(l1, l2);
    assert_ne!(p1, f1);

    // equal_enough (when feature enabled)
    #[cfg(feature = "equality-checks")]
    {
        assert!(EnergyCalibration::equal_enough(&inv, &inv).is_ok());
        assert!(EnergyCalibration::equal_enough(&p4, &f1).is_ok());
        assert!(EnergyCalibration::equal_enough(&p4, &l1).is_err());
        assert!(EnergyCalibration::equal_enough(&p4, &p1).is_err()); // dev pair count
        assert!(EnergyCalibration::equal_enough(&p1, &p3).is_err()); // dev pair energy
        assert!(EnergyCalibration::equal_enough(&p1, &p2).is_err()); // dev pair offset
        assert!(EnergyCalibration::equal_enough(&p4, &p6).is_err()); // coeff count
        assert!(EnergyCalibration::equal_enough(&p4, &p5).is_err()); // coeff value
        assert!(EnergyCalibration::equal_enough(&l1, &l2).is_err()); // channel energy
        let p32 = make_poly_cal(32, &[0.0, 2.0], &[]);
        assert!(EnergyCalibration::equal_enough(&p4, &p32).is_err()); // num channels
    }

    // energy_cal_combine_channels: invalid, 0, 1, Poly, FRF even, FRF odd, LowerChannelEdge
    assert!(!energy_cal_combine_channels(&inv, 2).unwrap().valid());
    assert!(energy_cal_combine_channels(&p4, 0).is_err());
    assert_eq!(energy_cal_combine_channels(&p4, 1).unwrap(), *p4);
    let f_even = energy_cal_combine_channels(&f1, 2).unwrap();
    assert_eq!(f_even.num_channels(), 8);
    let f_odd = energy_cal_combine_channels(&f1, 3).unwrap();
    assert_eq!(f_odd.num_channels(), 6);
    let l_odd = energy_cal_combine_channels(&l1, 3).unwrap();
    assert_eq!(l_odd.num_channels(), 6);

    // Deviation pair helpers & inversion
    assert_eq!(deviation_pair_correction(100.0, &[]).unwrap(), 0.0);
    assert_eq!(correction_due_to_dev_pairs(100.0, &[]).unwrap(), 0.0);
    let dps = vec![(0.0, 0.0), (500.0, 5.0), (1500.0, -3.0), (3000.0, 0.0)];
    let _ = deviation_pair_correction(750.0, &dps).unwrap();
    let _ = correction_due_to_dev_pairs(750.0, &dps).unwrap();
    // Non-monotonic due to extreme deviation pair
    assert!(
        apply_deviation_pair(
            &[0.0, 1.0, 2.0, 3.0],
            &[(0.0, 0.0), (1.0, -5.0), (2.0, 0.0)]
        )
        .is_err()
    );

    // Coeff conversions & calibration_is_valid & remove_first_channels
    assert_eq!(
        polynomial_coef_to_fullrangefraction(&[1.0, 2.0, 0.01, 0.0001], 100).len(),
        4
    );
    assert!(fullrangefraction_coef_to_polynomial(&[], 100).is_empty());
    assert!(fullrangefraction_coef_to_polynomial(&[0.0, 100.0], 0).is_empty());
    assert_eq!(
        fullrangefraction_coef_to_polynomial(&[1.0, 100.0, 10.0, 1.0], 100).len(),
        4
    );
    assert_eq!(
        mid_channel_polynomial_to_fullrange_fraction(&[0.0, 1.0, 0.01, 0.001], 100).len(),
        4
    );
    assert!(!calibration_is_valid(
        EnergyCalType::Polynomial,
        &[0.0, f32::NAN],
        &[],
        16
    ));
    assert!(calibration_is_valid(
        EnergyCalType::FullRangeFraction,
        &[0.0, 3000.0],
        &[],
        16
    ));
    assert!(!calibration_is_valid(
        EnergyCalType::FullRangeFraction,
        &[0.0, -3000.0],
        &[],
        16
    ));
    assert!(calibration_is_valid(
        EnergyCalType::LowerChannelEdge,
        &[0.0, 10.0, 20.0, 30.0],
        &[],
        3
    ));
    assert!(!calibration_is_valid(
        EnergyCalType::LowerChannelEdge,
        &[0.0, 20.0, 10.0, 30.0],
        &[],
        3
    ));
    assert!(!calibration_is_valid(
        EnergyCalType::InvalidEquationType,
        &[0.0, 1.0],
        &[],
        16
    ));
    for len in 1..=6 {
        let coeffs: Vec<f32> = (0..len).map(|i| (i + 1) as f32 * 0.1).collect();
        let shifted = polynomial_cal_remove_first_channels(5, &coeffs);
        assert_eq!(shifted.len(), len);
    }

    // find_fullrangefraction_channel & find_polynomial_channel edge cases (4th order, out-of-range, errors)
    assert!(find_fullrangefraction_channel(100.0, &[0.0, 3000.0], 1, &[], 0.001).is_err());
    assert!(find_fullrangefraction_channel(100.0, &[0.0], 100, &[], 0.001).is_err());
    assert!(
        find_fullrangefraction_channel(100.0, &[0.0, 3000.0, 10.0, 1.0], 100, &[], 0.0).is_err()
    );
    assert!(
        find_fullrangefraction_channel(-50.0, &[0.0, 3000.0, 10.0, 1.0], 100, &[], 0.001).is_ok()
    );
    assert!(
        find_fullrangefraction_channel(4000.0, &[0.0, 3000.0, 10.0, 1.0], 100, &[], 0.001).is_ok()
    );
    assert!(
        find_fullrangefraction_channel(1500.0, &[0.0, 3000.0, 10.0, 1.0], 100, &[], 0.001).is_ok()
    );
    assert!(find_fullrangefraction_channel(1500.0, &[0.0, 3000.0, 10.0], 100, &[], 0.001).is_ok());
    assert!(find_fullrangefraction_channel(1500.0, &[0.0, 3000.0], 100, &dps, 0.001).is_ok());

    assert!(find_polynomial_channel(100.0, &[0.0], 100, &[], 0.001).is_err());
    assert!(find_polynomial_channel(100.0, &[0.0, 3.0, 0.001, 1e-6], 100, &[], 0.0).is_err());
    assert!(find_polynomial_channel(500.0, &[0.0, 3.0, 0.001, 1e-6], 100, &[], 0.001).is_ok());
    assert!(find_polynomial_channel(-10.0, &[0.0, 3.0, 0.001, 1e-6], 100, &[], 0.001).is_ok());
    assert!(find_polynomial_channel(100.0, &[0.0, 3.0, 0.001], 100, &dps, 0.001).is_ok());

    // rebin_by_lower_edge edge & error cases
    assert!(
        rebin_by_lower_edge(&[0.0, 1.0, 2.0], &[1.0, 1.0, 1.0], &[0.0, 1.0, 2.0, 3.0]).is_err()
    );
    assert!(rebin_by_lower_edge(&[0.0, 1.0, 2.0, 3.0], &[1.0; 4], &[0.0, 1.0, 2.0]).is_err());
    assert!(
        rebin_by_lower_edge(
            &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0],
            &[1.0; 4],
            &[0.0, 1.0, 2.0, 3.0]
        )
        .is_err()
    );
    assert!(
        rebin_by_lower_edge(&[0.0, 1.0, 2.0, 3.0, 4.0], &[1.0; 4], &[0.0, 1.0, 2.0, 3.0]).is_err()
    );
    // No upper edge (len == counts.len()) spanning & skipping bins
    let rebinned = rebin_by_lower_edge(
        &[0.0, 10.0, 20.0, 30.0, 40.0],
        &[10.0, 20.0, 30.0, 40.0, 50.0],
        &[0.0, 2.0, 5.0, 25.0, 35.0, 60.0],
    )
    .unwrap();
    assert!((rebinned.iter().sum::<f32>() - 150.0).abs() < 1e-3);

    // write_calp_file & energy_cal_from_calp_file edge & error cases
    let mut out = Vec::new();
    assert!(!write_calp_file(&mut out, &inv, "D").unwrap());
    assert!(write_calp_file(&mut out, &p1, "Bad\nName").is_err());
    // 6-coeff poly with trailing 0
    let p6z = make_poly_cal(16, &[0.0, 2.0, 0.01, 0.0001, 1e-6, 1e-8], &[(50.0, 1.0)]);
    out.clear();
    assert!(write_calp_file(&mut out, &p6z, "DetPoly").unwrap());
    let (parsed, name) = energy_cal_from_calp_file(&mut Cursor::new(&out), 16).unwrap();
    assert_eq!(name, "DetPoly");
    assert_eq!(parsed.cal_type(), EnergyCalType::Polynomial);

    // FRF write & parse
    out.clear();
    assert!(write_calp_file(&mut out, &f1, "DetFRF").unwrap());
    let (parsed, name) = energy_cal_from_calp_file(&mut Cursor::new(&out), 16).unwrap();
    assert_eq!(name, "DetFRF");
    assert_eq!(parsed.cal_type(), EnergyCalType::FullRangeFraction);

    // Exact Energies write & parse
    out.clear();
    assert!(write_calp_file(&mut out, &l1, "DetLCE").unwrap());
    let (parsed, name) = energy_cal_from_calp_file(&mut Cursor::new(&out), 16).unwrap();
    assert_eq!(name, "DetLCE");
    assert_eq!(parsed.cal_type(), EnergyCalType::LowerChannelEdge);

    // CALp parse error cases
    for bad in [
        "",
        "Not a calp",
        "#PeakEasy CALp File Ver: 4.00\nOffset: 0\n#PeakEasy CALp File Ver: 4.00\n",
        "#PeakEasy CALp File Ver: 4.00\nOffset 1.0\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nOffset: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nGain: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\n2nd Order: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\n3rd Order: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\n4th Order: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\n5th Order: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nFRF Offset: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nFRF Gain: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nFRF 2nd Order: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nFRF 3rd Order: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nFRF 4th Order: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nDeviation Pairs: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nDeviation Pairs: 2\n100 1\n",
        "#PeakEasy CALp File Ver: 4.00\nDeviation Pairs: 1\n100\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nExact Energies: abc\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nExact Energies: 2\n0\n1\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nExact Energies: 70000\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\nExact Energies: 4\n0\n1\n",
        "#PeakEasy CALp File Ver: 4.00\nExact Energies: 4\n0\n1\nbad\n3\n#END\n",
        "#PeakEasy CALp File Ver: 4.00\n#END\n",
    ] {
        assert!(
            energy_cal_from_calp_file(&mut Cursor::new(bad.as_bytes()), 4).is_err(),
            "expected error for CALp: {bad:?}"
        );
    }
    assert!(energy_cal_from_calp_file(&mut Cursor::new(b""), 1).is_err());

    // fit_poly_energy_cal_from_points edge & error cases
    assert!(fit_poly_energy_cal_from_points(&[], 1).is_err());
    assert!(fit_poly_energy_cal_from_points(&[(1.0, 2.0)], 0).is_err());
    assert!(fit_poly_energy_cal_from_points(&[(1.0, 2.0)], 2).is_err());
    assert!(fit_poly_energy_cal_from_points(&[(f32::NAN, 2.0)], 1).is_err());
    assert!(fit_poly_energy_cal_from_points(&[(1.0, f32::INFINITY)], 1).is_err());
    assert!(fit_poly_energy_cal_from_points(&[(0.0, 10.0), (0.0, 20.0)], 1).is_err());
    let g1 = fit_poly_energy_cal_from_points(&[(10.0, 30.0), (20.0, 60.0)], 1).unwrap();
    assert!((g1[1] - 3.0).abs() < 1e-4);
    // Singular matrix (identical x values for order 2)
    assert!(fit_poly_energy_cal_from_points(&[(5.0, 10.0), (5.0, 20.0)], 2).is_err());
    // Pivoting & quadratic fit
    let q = fit_poly_energy_cal_from_points(&[(0.0, 10.0), (10.0, 41.0), (20.0, 74.0)], 3).unwrap();
    assert!((q[0] - 10.0).abs() < 1e-2);
}

// ============================================================================
// 4. spec_file/mod.rs deep coverage
// ============================================================================

#[test]
fn specfile_mod_mutations_errors_auto_load_and_write() {
    let mut sf = SpecFile::default();
    assert_eq!(sf.measurement_operator(), "");
    assert!(sf.measurement_at_index(0).is_err());
    sf.set_detectors_analysis(DetectorAnalysis::new()); // no-op when None

    let cal = make_poly_cal(16, &[0.0, 2.0], &[]);
    let mut m1 = make_gamma_meas("DetA", 1, vec![5.0; 16], 10.0, 10.0, Some(Arc::clone(&cal)));
    m1.set_position(-106.0, 35.0, TimePoint::ZERO);
    let mut m2 = make_gamma_meas("DetB", 1, vec![8.0; 16], 10.0, 10.0, Some(Arc::clone(&cal)));
    m2.set_position(-106.0, 35.0, TimePoint::ZERO);
    sf.add_measurement(m1, false).unwrap();
    sf.add_measurement(m2, true).unwrap();
    assert!(sf.memory_size() > 0);

    // Foreign measurement errors across all setters
    let foreign = Arc::new(make_gamma_meas("Other", 9, vec![1.0; 16], 1.0, 1.0, None));
    assert!(sf.set_live_time(5.0, &foreign).is_err());
    assert!(sf.set_real_time(5.0, &foreign).is_err());
    assert!(sf.set_start_time(TimePoint::ZERO, &foreign).is_err());
    assert!(sf.set_measurement_remarks(vec![], &foreign).is_err());
    assert!(
        sf.set_source_type(SourceType::Background, &foreign)
            .is_err()
    );
    assert!(
        sf.set_position(0.0, 0.0, TimePoint::ZERO, &foreign)
            .is_err()
    );
    assert!(sf.set_title("x", &foreign).is_err());
    assert!(sf.set_contained_neutrons(true, 1.0, &foreign, 1.0).is_err());
    assert!(sf.remove_measurement(&foreign, false).is_err());
    assert!(sf.combine_gamma_channels_for_meas(2, &foreign).is_err());
    assert!(
        sf.truncate_gamma_channels_for_meas(0, 8, false, &foreign)
            .is_err()
    );
    assert!(sf.rebin_measurement(Arc::clone(&cal), &foreign).is_err());
    assert!(
        sf.set_energy_calibration_for_meas(Arc::clone(&cal), &foreign)
            .is_err()
    );

    // Valid setter calls & no-op same-Arc rebin/set_cal
    let m0 = Arc::clone(sf.measurement_at_index(0).unwrap());
    sf.set_start_time(
        TimePoint::from_ymd_hms_micro(2023, 1, 1, 0, 0, 0, 0).unwrap(),
        &m0,
    )
    .unwrap();
    let m0 = Arc::clone(sf.measurement_at_index(0).unwrap());
    sf.set_measurement_remarks(vec!["r1".to_owned()], &m0)
        .unwrap();
    let m0 = Arc::clone(sf.measurement_at_index(0).unwrap());
    sf.set_source_type(SourceType::Background, &m0).unwrap();
    assert_eq!(sf.background_sample_number(), 1);
    let m0 = Arc::clone(sf.measurement_at_index(0).unwrap());
    sf.set_title("NewTitle", &m0).unwrap();
    let m0 = Arc::clone(sf.measurement_at_index(0).unwrap());
    sf.set_contained_neutrons(true, 5.0, &m0, 10.0).unwrap();
    let m0 = Arc::clone(sf.measurement_at_index(0).unwrap());
    sf.set_contained_neutrons(false, 0.0, &m0, 0.0).unwrap();

    // rebin_measurement & set_energy_calibration_for_meas error & common-binning clearing
    let tiny_cal = make_poly_cal(2, &[0.0, 1.0], &[]);
    let m0 = Arc::clone(sf.measurement_at_index(0).unwrap());
    assert!(sf.rebin_measurement(Arc::clone(&tiny_cal), &m0).is_err());
    assert!(sf.rebin_all_measurements(tiny_cal).is_err());
    let cur_cal = Arc::clone(m0.energy_calibration());
    sf.rebin_measurement(Arc::clone(&cur_cal), &m0).unwrap();
    sf.set_energy_calibration_for_meas(cur_cal, &m0).unwrap();
    let new_cal16 = make_poly_cal(16, &[5.0, 2.5], &[]);
    sf.rebin_measurement(Arc::clone(&new_cal16), &m0).unwrap();
    assert_eq!(
        sf.properties_flags() & measurement_properties::HAS_COMMON_BINNING,
        0
    );
    let m1_arc = Arc::clone(sf.measurement_at_index(1).unwrap());
    sf.set_energy_calibration_for_meas(new_cal16, &m1_arc)
        .unwrap();

    // set_energy_calibration incompatible channel count error
    let cal32 = make_poly_cal(32, &[0.0, 2.0], &[]);
    assert!(
        sf.set_energy_calibration(cal32, BTreeSet::new(), vec![])
            .is_err()
    );
    // Partial subset clears HAS_COMMON_BINNING
    let cal16_b = make_poly_cal(16, &[1.0, 2.0], &[]);
    assert_eq!(
        sf.set_energy_calibration(cal16_b, BTreeSet::from([1]), vec!["DetA".to_owned()])
            .unwrap(),
        1
    );

    // remove_measurements error cases
    assert!(sf.remove_measurements(&[]).is_ok());
    assert!(
        sf.remove_measurements(&[
            Arc::clone(&foreign),
            Arc::clone(&foreign),
            Arc::clone(&foreign)
        ])
        .is_err()
    );
    let mut bad_same_sample = Measurement::new();
    bad_same_sample.set_sample_number(1);
    assert!(
        sf.remove_measurements(&[Arc::new(bad_same_sample)])
            .is_err()
    );

    // remove_measurement without cleanup removes orphaned detector
    let m_detb = Arc::clone(sf.measurement(1, "DetB").unwrap());
    sf.remove_measurement(&m_detb, false).unwrap();
    assert_eq!(sf.detector_names(), &["DetA"]);

    // change_detector_name edge & error cases
    sf.change_detector_name("DetA", "DetA").unwrap();
    assert!(sf.change_detector_name("NoSuchDet", "DetX").is_err());
    sf.add_measurement(
        make_gamma_meas("DetC", 1, vec![1.0; 16], 10.0, 10.0, Some(Arc::clone(&cal))),
        true,
    )
    .unwrap();
    assert!(sf.change_detector_name("DetA", "DetC").is_err());
    sf.change_detector_name("DetA", "DetRenamed").unwrap();
    assert!(sf.detector_names().contains(&"DetRenamed".to_owned()));

    // change_sample_numbers empty & out-of-order
    sf.change_sample_numbers(&[]);
    sf.change_sample_numbers(&[(1, 5)]);
    assert!(sf.sample_numbers().contains(&5));

    // combine_gamma_channels invalid input
    assert!(sf.combine_gamma_channels(0, 16).is_err());
    assert!(sf.combine_gamma_channels(3, 16).is_err());
    let m0 = Arc::clone(sf.measurement_at_index(0).unwrap());
    sf.combine_gamma_channels_for_meas(2, &m0).unwrap();
    let m0 = Arc::clone(sf.measurement_at_index(0).unwrap());
    sf.truncate_gamma_channels_for_meas(1, 6, false, &m0)
        .unwrap();

    // energy_cal_variants & keep_energy_cal_variants & keep_derived_data_variant & remove_detectors_data
    let mut sf_v = SpecFile::new();
    sf_v.add_measurement(
        make_gamma_meas("Det1_intercal_A", 1, vec![10.0; 16], 10.0, 10.0, None),
        false,
    )
    .unwrap();
    sf_v.add_measurement(
        make_gamma_meas("Det1_intercal_B", 1, vec![10.0; 16], 10.0, 10.0, None),
        true,
    )
    .unwrap();
    assert_eq!(sf_v.energy_cal_variants().len(), 2);
    assert!(
        sf_v.keep_energy_cal_variants(&BTreeSet::from(["Missing".to_owned()]))
            .is_err()
    );
    assert_eq!(
        sf_v.keep_energy_cal_variants(&BTreeSet::from(["A".to_owned()]))
            .unwrap(),
        1
    );
    assert_eq!(
        sf_v.keep_derived_data_variant(DerivedVariantToKeep::NonDerived)
            .unwrap(),
        0
    );
    assert_eq!(sf_v.remove_detectors_data(&BTreeSet::new()).unwrap(), 0);
    assert!(
        sf_v.remove_detectors_data(&BTreeSet::from(["NoDet".to_owned()]))
            .is_err()
    );
    assert_eq!(
        sf_v.remove_detectors_data(&BTreeSet::from(["Det1".to_owned()]))
            .unwrap(),
        1
    );

    // load_file Auto extension dispatch & fallback on garbage file
    let tmp = tempfile::tempdir().unwrap();
    let garbage = tmp.path().join("garbage.unknown");
    std::fs::write(&garbage, b"definitely not a valid spectrum file 12345").unwrap();
    let gpath = garbage.to_str().unwrap();
    for hint in [
        "a.pcf", "a.dat", "a.spc", "a.n42", "a.xml", "a.chn", "a.spe", "a.spex", "a.tka", "a.asc",
        "a.spm", "a.txt", "a.csv", "a.cnf", "a.mps", "a.gam", "a.mca", "a.lis", "a.phd", "a.lzs",
        "a.rco", "a.json", "a.gxml", "a.mpa", "a.uri", "",
    ] {
        let mut s = SpecFile::new();
        assert!(!s.load_file(gpath, ParserType::Auto, hint));
    }

    // write & write_to_file error cases
    let mut sf_w = SpecFile::new();
    sf_w.add_measurement(
        make_gamma_meas("Det1", 1, vec![10.0; 16], 10.0, 10.0, Some(cal)),
        true,
    )
    .unwrap();
    let mut buf = Vec::new();
    assert!(
        sf_w.write(
            &mut buf,
            &BTreeSet::new(),
            &BTreeSet::from([0]),
            SaveSpectrumAsType::Txt
        )
        .is_err()
    );
    assert!(
        sf_w.write(
            &mut buf,
            &BTreeSet::from([1]),
            &BTreeSet::new(),
            SaveSpectrumAsType::Txt
        )
        .is_err()
    );
    assert!(
        sf_w.write(
            &mut buf,
            &BTreeSet::from([99]),
            &BTreeSet::from([0]),
            SaveSpectrumAsType::Txt
        )
        .is_err()
    );
    assert!(
        sf_w.write(
            &mut buf,
            &BTreeSet::from([1]),
            &BTreeSet::from([99]),
            SaveSpectrumAsType::Txt
        )
        .is_err()
    );
    assert!(
        sf_w.write(
            &mut buf,
            &BTreeSet::from([1]),
            &BTreeSet::from([0]),
            SaveSpectrumAsType::NumTypes
        )
        .is_err()
    );
    #[cfg(feature = "templates")]
    assert!(
        sf_w.write(
            &mut buf,
            &BTreeSet::from([1]),
            &BTreeSet::from([0]),
            SaveSpectrumAsType::Template
        )
        .is_err()
    );

    // write_to_file refuses existing file & directory, succeeds on new file
    assert!(
        sf_w.write_to_file_all(gpath, SaveSpectrumAsType::Txt)
            .is_err()
    );
    assert!(
        sf_w.write_to_file_all(tmp.path().to_str().unwrap(), SaveSpectrumAsType::Txt)
            .is_err()
    );
    let new_out = tmp.path().join("out.txt");
    sf_w.write_to_file_by_det_names(
        new_out.to_str().unwrap(),
        &BTreeSet::from([1]),
        &["Det1".to_owned()],
        SaveSpectrumAsType::Txt,
    )
    .unwrap();
    assert!(new_out.exists());
    sf_w.write_by_det_names(
        &mut buf,
        &BTreeSet::from([1]),
        &["Det1".to_owned()],
        SaveSpectrumAsType::Csv,
    )
    .unwrap();
    assert!(!buf.is_empty());
}

// ============================================================================
// 5. uri_spectrum.rs & uri_lossy_spectrum.rs deep coverage
// ============================================================================

#[cfg(feature = "uri-spectra")]
mod uri_tests {
    use super::*;
    use specutils::uri_lossy_spectrum::{
        WaveletDecomp, compress_spectrum, compute_decomposition, decompress_spectrum,
        deserialize_compressed, dwt_max_level, dwt1d, idwt1d, select_and_quantize,
        serialize_compressed, url_encode_spectra_lossy, wavedec, waverec,
    };
    use specutils::uri_spectrum::{
        UrlSpectrum, base45_decode, base45_encode, base64url_decode, base64url_encode,
        calc_crc16_arc, decode_spectrum_urls, decode_stream_vbyte, deflate_compress,
        deflate_decompress, email_encode, encode_options, encode_stream_vbyte,
        get_spectrum_url_info, raw_deflate_decompress, spectrum_decode_first_url,
        spectrum_decode_not_first_url, to_spec_file, to_url_spectra, url_decode, url_decode_bytes,
        url_encode_spectra, url_encode_spectrum,
    };

    fn make_url_spec() -> UrlSpectrum {
        UrlSpectrum {
            source_type: SourceType::Foreground,
            energy_cal_coeffs: vec![0.0, 3.0],
            dev_pairs: vec![(0.0, 0.0), (500.0, 2.5)],
            model: "Model:X VeryLongDetectorModelNameExceeding30Chars".to_owned(),
            serial_number: "SN:12345678901234567890123456789012345".to_owned(),
            title: "Note:A VeryLongTitleExceedingSixtyCharacters1234567890123456789012345"
                .to_owned(),
            start_time: TimePoint::from_ymd_hms_micro(2023, 6, 15, 12, 30, 0, 0).unwrap(),
            latitude: 35.0844,
            longitude: -106.6504,
            neut_sum: 42,
            live_time: 100.0,
            real_time: 105.0,
            channel_data: (0..64)
                .map(|i| if i % 5 == 0 { 0 } else { i * 10 })
                .collect(),
        }
    }

    #[test]
    fn uri_codecs_vbyte_deflate_and_errors() {
        // Base45 edge & error cases
        assert!(base45_decode("a").is_err());
        assert!(base45_decode("AAAA").is_err());
        assert!(base45_decode("!!").is_err());
        assert!(base45_decode(":::").is_err()); // > 65535
        assert!(base45_decode("::").is_err()); // > 255
        let enc = base45_encode(b"Hello");
        assert_eq!(base45_decode(enc.to_ascii_lowercase()).unwrap(), b"Hello");

        // Base64url with padding & ignored chars
        let b64 = base64url_encode(b"Hi!", true);
        assert_eq!(base64url_decode(format!("{b64} \n")), b"Hi!");
        let b64_1 = base64url_encode(b"A", true);
        assert!(b64_1.ends_with("=="));
        assert_eq!(base64url_decode(&b64_1), b"A");

        // Deflate & raw_deflate errors
        assert!(deflate_decompress(&[]).is_err());
        assert!(deflate_decompress(&[0x00, 0x01, 0x02]).is_err());
        let comp = deflate_compress(&vec![b'A'; 4096]).unwrap();
        assert!(deflate_decompress(&comp[..comp.len() - 4]).is_err());
        assert!(raw_deflate_decompress(&[], 100).is_err());
        // Strip 2-byte zlib header to get raw deflate, exceed max_out_size
        assert!(raw_deflate_decompress(&comp[2..], 16).is_err());
        assert_eq!(
            raw_deflate_decompress(&comp[2..], 8192).unwrap().len(),
            4096
        );

        // StreamVByte all 4 byte widths & error cases
        let vals = vec![
            0u32,
            255,
            256,
            65_535,
            65_536,
            16_777_215,
            16_777_216,
            u32::MAX,
        ];
        let enc = encode_stream_vbyte(&vals).unwrap();
        let (dec, nread) = decode_stream_vbyte(&enc).unwrap();
        assert_eq!(dec, vals);
        assert_eq!(nread, enc.len());
        assert!(encode_stream_vbyte(&vec![0u32; 65_536]).is_err());
        assert!(decode_stream_vbyte(&[0]).is_err());
        assert!(decode_stream_vbyte(&[10, 0, 0]).is_err());
        assert!(decode_stream_vbyte(&[4, 0, 0xFF, 1, 2]).is_err());

        // URL/email encode/decode
        assert_eq!(url_decode("a+b%20%ZZ%2"), "a b %ZZ%2");
        assert!(email_encode("a?b=c&d#e").contains("%3F"));
        assert_ne!(calc_crc16_arc(b"123456789"), 0);
    }

    #[test]
    fn uri_encode_decode_all_options_and_error_paths() {
        let mut s = make_url_spec();

        // url_encode_spectrum validation errors
        assert!(url_encode_spectrum(&s, 0, 0, 0).is_err());
        assert!(url_encode_spectrum(&s, 0, 10, 0).is_err());
        assert!(
            url_encode_spectrum(
                &s,
                encode_options::NO_BASE_X_ENCODING | encode_options::USE_URL_SAFE_BASE64,
                1,
                0
            )
            .is_err()
        );
        let empty_s = UrlSpectrum::default();
        assert!(url_encode_spectrum(&empty_s, 0, 1, 0).is_err());
        let short_s = UrlSpectrum {
            channel_data: vec![1, 2],
            ..UrlSpectrum::default()
        };
        assert!(url_encode_spectrum(&short_s, 0, 3, 0).is_err());

        // All source types + CSV + NO_DEFLATE + NO_BASE_X_ENCODING + mailto + base64url + multi-part
        for st in [
            SourceType::IntrinsicActivity,
            SourceType::Calibration,
            SourceType::Background,
            SourceType::Foreground,
            SourceType::Unknown,
        ] {
            s.source_type = st;
            let opts = encode_options::NO_DEFLATE
                | encode_options::NO_BASE_X_ENCODING
                | encode_options::CSV_CHANNEL_DATA;
            let urls = url_encode_spectra(std::slice::from_ref(&s), opts, 1).unwrap();
            let decoded_url = url_decode_bytes(&urls[0]);
            let res = decode_spectrum_urls(&[decoded_url]).unwrap();
            assert_eq!(res[0].source_type, st);
            assert_eq!(res[0].channel_data, s.channel_data);
        }

        // Mailto single-part & multi-part & multi-spectrum
        let mailto1 =
            url_encode_spectra(std::slice::from_ref(&s), encode_options::AS_MAIL_TO_URI, 1)
                .unwrap();
        assert!(mailto1[0].starts_with("mailto:"));
        let mailto2 =
            url_encode_spectra(std::slice::from_ref(&s), encode_options::AS_MAIL_TO_URI, 2)
                .unwrap();
        assert_eq!(mailto2.len(), 2);

        // Multi-part CSV & binary & base64url
        for opts in [
            0u8,
            encode_options::USE_URL_SAFE_BASE64,
            encode_options::CSV_CHANNEL_DATA | encode_options::NO_ZERO_COMPRESS_COUNTS,
        ] {
            let urls = url_encode_spectra(std::slice::from_ref(&s), opts, 2).unwrap();
            let dec_urls: Vec<Vec<u8>> = urls.iter().map(url_decode_bytes).collect();
            let res = decode_spectrum_urls(&dec_urls).unwrap();
            assert_eq!(res[0].channel_data, s.channel_data);

            // spectrum_decode_first_url / not_first_url error checks
            assert!(spectrum_decode_first_url(&dec_urls[1]).is_err());
            assert!(spectrum_decode_not_first_url(&dec_urls[0]).is_err());
            let part1 = spectrum_decode_not_first_url(&dec_urls[1]).unwrap();
            assert!(!part1.is_empty());

            // Mismatched part count & swapped parts errors
            assert!(decode_spectrum_urls(&[dec_urls[0].clone()]).is_err());
            assert!(decode_spectrum_urls(&[dec_urls[0].clone(), dec_urls[0].clone()]).is_err());
        }

        // Multi-spectrum single URI inheriting model/cal/dev_pairs/GPS
        let mut s2 = s.clone();
        s2.source_type = SourceType::Background;
        let multi = url_encode_spectra(
            &[s.clone(), s2.clone()],
            encode_options::USE_URL_SAFE_BASE64,
            1,
        )
        .unwrap();
        let multi_dec = decode_spectrum_urls(&[url_decode_bytes(&multi[0])]).unwrap();
        assert_eq!(multi_dec.len(), 2);
        assert_eq!(multi_dec[1].model, multi_dec[0].model);
        assert_eq!(
            multi_dec[1].energy_cal_coeffs,
            multi_dec[0].energy_cal_coeffs
        );

        // url_encode_spectra validation errors
        assert!(url_encode_spectra(&[], 0, 1).is_err());
        assert!(url_encode_spectra(&vec![s.clone(); 10], 0, 1).is_err());
        assert!(url_encode_spectra(std::slice::from_ref(&s), 0x80, 1).is_err());
        assert!(
            url_encode_spectra(
                std::slice::from_ref(&s),
                encode_options::NO_BASE_X_ENCODING | encode_options::USE_URL_SAFE_BASE64,
                1
            )
            .is_err()
        );

        // Alternate prefixes & Android trailing space in Base45
        let urls = url_encode_spectra(std::slice::from_ref(&s), 0, 1).unwrap();
        let raw = url_decode(&urls[0]);
        let with_space = format!("{raw}  ");
        assert!(get_spectrum_url_info(&with_space).is_ok());
        let interspec_prefix = raw.replacen("RADDATA://G0/", "INTERSPEC://G0/", 1);
        assert!(get_spectrum_url_info(&interspec_prefix).is_ok());
        let short_prefix = raw.replacen("RADDATA://G0/", "RADDATA:G0/", 1);
        assert!(get_spectrum_url_info(&short_prefix).is_ok());

        // get_spectrum_url_info error paths
        for bad_uri in [
            "HTTP://example.com",
            "RADDATA://G0/00",
            "RADDATA://G0/1000X",
            "RADDATA://G0/8000/abc",
            "RADDATA://G0/011/1234/abc",   // url_num >= number_urls
            "RADDATA://G0/010/abc",        // missing CRC slash
            "RADDATA://G0/010/123456/abc", // CRC > 5 chars
            "RADDATA://G0/010/abcd/abc",   // non-int CRC
            "RADDATA://G0/010/99999/abc",  // CRC > u16::MAX
            "RADDATA://G0/1000/!!!",       // empty base64url
        ] {
            assert!(
                get_spectrum_url_info(bad_uri).is_err(),
                "expected err for {bad_uri}"
            );
        }

        // spectrum_decode_first_url malformed payload errors (NO_DEFLATE | NO_BASE_X_ENCODING | CSV)
        // options = 0x07 -> hex "7", 1 url -> "0", 1 spec -> "0" => "RADDATA://G0/700/"
        for payload in [
            "T:10,10",                      // missing " S:"
            "T:10,10 :0A: S:1,2,3",         // :0A: in pre-info
            " I:Z T:10,10 S:1,2,3",         // bad source type
            " C:abc T:10,10 S:1,2,3",       // bad C:
            " C:1.0 T:10,10 S:1,2,3",       // <2 C: coeffs
            " D:abc T:10,10 S:1,2,3",       // bad D:
            " D:100,1,200 T:10,10 S:1,2,3", // odd D:
            " N:abc T:10,10 S:1,2,3",       // bad N:
            " M:Det S:1,2,3",               // missing T:
            " T:abc S:1,2,3",               // bad T:
            " T:10 S:1,2,3",                // 1 value in T:
            " T:10,10 P:notadate S:1,2,3",  // bad P:
            " T:10,10 G:35.0 S:1,2,3",      // G: != 2
            " T:10,10 G:abc,10.0 S:1,2,3",  // bad lat
            " T:10,10 G:10.0,abc S:1,2,3",  // bad lon
            " T:10,10 S:notnumbers",        // bad CSV counts
            " T:10,10 S:0,0,5",             // 0 zeros in zero-compress
        ] {
            let uri = format!("RADDATA://G0/700/{payload}");
            assert!(
                spectrum_decode_first_url(&uri).is_err(),
                "expected err for payload: {payload}"
            );
        }
        // Binary mode errors (NO_DEFLATE | NO_BASE_X_ENCODING = 0x03)
        assert!(spectrum_decode_first_url("RADDATA://G0/300/ T:10,10 S:X").is_err());
        assert!(decode_spectrum_urls::<&[u8]>(&[]).is_err());

        // to_url_spectra & to_spec_file (FRF, LowerChannelEdge, empty error, backfill cal)
        let mut m_empty = Measurement::new();
        m_empty.set_gamma_counts(None, 10.0, 10.0);
        assert!(to_url_spectra(&[Arc::new(m_empty)], "Det").is_err());

        let frf = make_frf_cal(16, &[0.0, 3000.0], &[]);
        let mut m_frf = make_gamma_meas("D1", 1, vec![5.0; 16], 10.0, 11.0, Some(frf));
        m_frf.set_position(-106.5, 35.1, TimePoint::ZERO);
        m_frf.set_neutron_counts(vec![7.0], 11.0);
        m_frf.set_title("A".repeat(80));
        let lce = make_lce_cal(16, (0..=16).map(|i| i as f32 * 10.0).collect());
        let m_lce = make_gamma_meas("D1", 2, vec![3.0; 16], 10.0, 11.0, Some(lce));

        let url_specs = to_url_spectra(&[Arc::new(m_frf), Arc::new(m_lce)], "Model:1").unwrap();
        assert_eq!(url_specs.len(), 2);
        assert!(!url_specs[0].energy_cal_coeffs.is_empty());
        assert!(url_specs[1].energy_cal_coeffs.is_empty());

        // to_spec_file: empty error, invalid cal error, and backfill (first uncalibrated, second calibrated)
        assert!(to_spec_file(&[]).is_err());
        let mut bad_cal = url_specs[0].clone();
        bad_cal.energy_cal_coeffs = vec![0.0, -5.0];
        assert!(to_spec_file(&[bad_cal]).is_err());

        let backfill_sf = to_spec_file(&[url_specs[1].clone(), url_specs[0].clone()]).unwrap();
        assert_eq!(backfill_sf.num_measurements(), 2);
        assert!(
            backfill_sf
                .measurement_at_index(0)
                .unwrap()
                .energy_calibration()
                .valid()
        );
    }

    #[test]
    fn uri_lossy_wavelet_and_serialization_edge_and_error_paths() {
        assert_eq!(dwt_max_level(0, 16), 0);
        assert_eq!(dwt_max_level(64, 1), 0);
        assert!(dwt1d(&[1.0; 8]).is_err());
        assert!(idwt1d(&[1.0; 4], &[1.0; 5], 8).is_err());
        assert!(idwt1d(&[1.0; 4], &[1.0; 4], 1000).is_err());
        assert!(wavedec(&[1.0; 8], 1).is_err());

        let bad_decomp = WaveletDecomp {
            coeffs: vec![1.0; 4],
            level_lengths: vec![2, 2],
            original_length: 4,
            num_levels: 0,
        };
        assert!(waverec(&bad_decomp).is_err());
        let bad_decomp2 = WaveletDecomp {
            coeffs: vec![1.0; 4],
            level_lengths: vec![2],
            original_length: 4,
            num_levels: 2,
        };
        assert!(waverec(&bad_decomp2).is_err());
        let bad_decomp3 = WaveletDecomp {
            coeffs: vec![1.0; 2],
            level_lengths: vec![4, 4],
            original_length: 4,
            num_levels: 1,
        };
        assert!(waverec(&bad_decomp3).is_err());

        assert!(compute_decomposition(&vec![1u32; 65_536]).is_err());
        let valid_sig: Vec<u32> = (0..64).map(|i| (i * 3) as u32).collect();
        let decomp = compute_decomposition(&valid_sig).unwrap();
        assert!(select_and_quantize(&decomp, 64, 0).is_err());
        let empty_decomp = WaveletDecomp {
            coeffs: vec![],
            level_lengths: vec![],
            original_length: 0,
            num_levels: 0,
        };
        assert!(select_and_quantize(&empty_decomp, 64, 10).is_err());

        assert!(compress_spectrum(&[1u32; 16], 10).is_err());
        assert!(compress_spectrum(&vec![1u32; 65_536], 10).is_err());
        assert!(compress_spectrum(&valid_sig, 0).is_err());

        let mut comp = compress_spectrum(&valid_sig, 20).unwrap();
        let bytes = serialize_compressed(&comp).unwrap();
        let rt = deserialize_compressed(&bytes).unwrap();
        assert_eq!(rt.original_num_channels, 64);

        // decompress_spectrum errors
        let mut bad_c = comp.clone();
        bad_c.values.pop();
        assert!(decompress_spectrum(&bad_c).is_err());
        assert!(serialize_compressed(&bad_c).is_err());

        let mut bad_c = comp.clone();
        bad_c.indices[0] = 99999;
        assert!(decompress_spectrum(&bad_c).is_err());

        let mut bad_c = comp.clone();
        bad_c.level_lengths = vec![50_000, 50_000, 50_000];
        assert!(decompress_spectrum(&bad_c).is_err());

        // Constant coeff_min == coeff_max branch
        comp.coeff_max = comp.coeff_min;
        let _ = decompress_spectrum(&comp).unwrap();

        // deserialize_compressed errors
        assert!(deserialize_compressed(&[0u8; 5]).is_err());
        let mut bad_magic = bytes.clone();
        bad_magic[0] = 0x10;
        assert!(deserialize_compressed(&bad_magic).is_err());
        let mut bad_ver = bytes.clone();
        bad_ver[0] = (bytes[0] & 0xF0) | 0x01;
        assert!(deserialize_compressed(&bad_ver).is_err());
        let mut bad_nl = bytes.clone();
        bad_nl[4] = 0; // num_levels < decomp_level + 1
        assert!(deserialize_compressed(&bad_nl).is_err());
        // Truncated at various points
        for cut in [12, bytes.len() - 1] {
            if cut < bytes.len() {
                assert!(deserialize_compressed(&bytes[..cut]).is_err());
            }
        }

        // url_encode_spectra_lossy errors & options
        let mut us = make_url_spec();
        assert!(url_encode_spectra_lossy(&[], 0, 1, 500).is_err());
        assert!(url_encode_spectra_lossy(&vec![us.clone(); 10], 0, 1, 500).is_err());
        assert!(url_encode_spectra_lossy(std::slice::from_ref(&us), 0, 0, 500).is_err());
        assert!(url_encode_spectra_lossy(&[us.clone(), us.clone()], 0, 2, 500).is_err());
        assert!(url_encode_spectra_lossy(std::slice::from_ref(&us), 0, 1, 20).is_err());
        assert!(url_encode_spectra_lossy(std::slice::from_ref(&us), 0, 1, 55).is_err());
        let empty_u = UrlSpectrum::default();
        assert!(url_encode_spectra_lossy(std::slice::from_ref(&empty_u), 0, 1, 500).is_err());
        assert!(url_encode_spectra_lossy(&[us.clone(), empty_u], 0, 1, 500).is_err());

        // Single-part with base64url + NO_DEFLATE
        let r1 = url_encode_spectra_lossy(
            std::slice::from_ref(&us),
            encode_options::USE_URL_SAFE_BASE64 | encode_options::NO_DEFLATE,
            1,
            1000,
        )
        .unwrap();
        let d1 = decode_spectrum_urls(&[url_decode_bytes(&r1.urls[0])]).unwrap();
        assert_eq!(d1[0].channel_data.len(), 64);

        // Multi-part lossy with base64url
        let r2 = url_encode_spectra_lossy(
            std::slice::from_ref(&us),
            encode_options::USE_URL_SAFE_BASE64,
            2,
            800,
        )
        .unwrap();
        assert_eq!(r2.urls.len(), 2);
        let dec2: Vec<Vec<u8>> = r2.urls.iter().map(url_decode_bytes).collect();
        let d2 = decode_spectrum_urls(&dec2).unwrap();
        assert_eq!(d2[0].channel_data.len(), 64);

        // Multi-spectrum lossy with base64url
        us.source_type = SourceType::Foreground;
        let mut us2 = us.clone();
        us2.source_type = SourceType::Background;
        let r3 = url_encode_spectra_lossy(&[us, us2], encode_options::USE_URL_SAFE_BASE64, 1, 2000)
            .unwrap();
        let d3 = decode_spectrum_urls(&[url_decode_bytes(&r3.urls[0])]).unwrap();
        assert_eq!(d3.len(), 2);
    }
}

// ============================================================================
// 6. d3_export.rs deep coverage
// ============================================================================

#[cfg(feature = "d3-chart")]
mod d3_tests {
    use super::*;
    use specutils::d3_export::{
        D3_SCRIPT_RUNTIME_DIR, D3SpectrumChartOptions, D3SpectrumOptions, d3_js_filename,
        escape_json_text_bytes, spectrum_chart_d3_css_filename, spectrum_chart_d3_js_filename,
        spectrum_chart_setup_code, spectrum_chart_setup_js, write_and_set_data_for_chart,
        write_and_set_data_for_chart_with_templates, write_d3_html_from_dir,
        write_d3_html_with_templates_from_dir, write_html_display_options_for_chart,
        write_html_page_header_from_dir, write_js_for_chart, write_set_options_for_chart,
        write_spectrum_data_js, write_template_data_js,
    };
    use specutils::spec_file::SpectrumType;

    #[test]
    fn d3_export_all_options_cal_types_and_unicode() {
        assert_eq!(d3_js_filename(), "d3.v3.min.js");
        assert_eq!(spectrum_chart_d3_js_filename(), "SpectrumChartD3.js");
        assert_eq!(spectrum_chart_d3_css_filename(), "SpectrumChartD3.css");
        assert_eq!(spectrum_chart_setup_js(), spectrum_chart_setup_code());

        #[cfg(feature = "d3-static")]
        {
            assert!(!specutils::d3_export::d3_js().is_empty());
            assert!(!specutils::d3_export::spectrum_chart_d3_js().is_empty());
            assert!(!specutils::d3_export::spectrum_chart_d3_css().is_empty());
        }

        // UTF-8 sanitization: 2-byte, 3-byte (E0, E1..EC, ED, EE..EF), 4-byte (F0, F1..F3, F4) valid & invalid
        let utf8_samples: &[u8] = &[
            0xC3, 0xA9, // 'é' (2-byte valid)
            0xC0, 0xAF, // overlong 2-byte invalid
            0xE0, 0xA0, 0x80, // 3-byte E0 valid
            0xED, 0x9F, 0xBF, // 3-byte ED valid
            0xED, 0xA0, 0x80, // UTF-16 surrogate invalid
            0xF0, 0x9F, 0x98, 0x80, // 4-byte F0 emoji valid
            0xF4, 0x8F, 0xBF, 0xBF, // 4-byte F4 valid
            0xF4, 0x90, 0x80, 0x80, // 4-byte out of range invalid
        ];
        let escaped = escape_json_text_bytes(utf8_samples);
        assert!(escaped.contains('\u{FFFD}'));
        assert!(escaped.contains('é'));

        // Measurements with FRF (with & without low-E c4 term), LowerChannelEdge, Poly with NaN/negative times
        let frf_low_e = make_frf_cal(8, &[0.0, 3000.0, 0.0, 0.0, 5.0], &[]);
        let mut m_frf = make_gamma_meas(
            "D1",
            1,
            vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0],
            -5.0,
            f32::NAN,
            Some(frf_low_e),
        );
        m_frf.set_neutron_counts(vec![-1.0], f32::NAN);

        let frf_plain = make_frf_cal(8, &[0.0, 3000.0], &[]);
        let m_bg = make_gamma_meas("D2", 1, vec![0.5; 8], 100.0, 105.0, Some(frf_plain));

        let lce = make_lce_cal(8, (0..=8).map(|i| i as f32 * 100.0).collect());
        let mut m_sec = make_gamma_meas("D3", 1, vec![2.0; 8], 50.0, 52.0, Some(lce));
        m_sec.set_title("Secondary Spec");

        let mut opts_fg = D3SpectrumOptions::new();
        opts_fg.line_color = String::new();
        opts_fg.peak_color = String::new();
        opts_fg.peaks_json = "[{\"mean\":661.7}]".to_owned();
        opts_fg.display_scale_factor = -2.0; // clamps to 1.0
        opts_fg.spectrum_type = SpectrumType::Foreground;

        let mut opts_bg = D3SpectrumOptions::new();
        opts_bg.spectrum_type = SpectrumType::Background;
        opts_bg.title = "BG Override".to_owned();

        let mut opts_sec = D3SpectrumOptions::new();
        opts_sec.spectrum_type = SpectrumType::SecondForeground;

        let mut buf = Vec::new();
        assert!(write_spectrum_data_js(&mut buf, &m_frf, &opts_fg, 0, -1));
        let js_fg = String::from_utf8(buf.clone()).unwrap();
        assert!(js_fg.contains("\"x\":"));
        assert!(js_fg.contains("\"peakColor\":null"));
        assert!(js_fg.contains("\"yScaleFactor\":1"));

        buf.clear();
        assert!(write_template_data_js(&mut buf, &m_frf, &opts_fg, 0));
        assert!(String::from_utf8(buf.clone()).unwrap().contains("#888888"));
        buf.clear();
        assert!(write_template_data_js(&mut buf, &m_sec, &opts_sec, 1));
        assert!(
            String::from_utf8(buf.clone())
                .unwrap()
                .contains("Secondary Spec")
        );

        buf.clear();
        assert!(write_js_for_chart(&mut buf, "div1", "T", "X", "Y"));
        assert!(write_and_set_data_for_chart(
            &mut buf,
            "div1",
            &[
                (&m_frf, opts_fg.clone()),
                (&m_bg, opts_bg.clone()),
                (&m_sec, opts_sec.clone())
            ]
        ));
        assert!(write_and_set_data_for_chart_with_templates(
            &mut buf,
            "div1",
            &[(&m_frf, opts_fg.clone()), (&m_bg, opts_bg.clone())],
            &[(&m_sec, opts_sec.clone()), (&m_bg, opts_bg.clone())]
        ));

        // Exercise ALL D3SpectrumChartOptions flags (linear Y, all markers/labels/grids/compact/ref lines)
        let mut chart_opts = D3SpectrumChartOptions::new();
        chart_opts.title = "Custom <Title>".to_owned();
        chart_opts.data_title = "Data & Title".to_owned();
        chart_opts.use_log_y_axis = false;
        chart_opts.show_vertical_grid_lines = true;
        chart_opts.show_horizontal_grid_lines = true;
        chart_opts.legend_enabled = true;
        chart_opts.compact_x_axis = true;
        chart_opts.legend_shows_titles = true;
        chart_opts.compact_legend = true;
        chart_opts.show_peak_user_labels = true;
        chart_opts.show_peak_energy_labels = true;
        chart_opts.show_peak_nuclide_labels = true;
        chart_opts.show_peak_nuclide_energy_labels = true;
        chart_opts.show_escape_peak_marker = true;
        chart_opts.show_compton_peak_marker = true;
        chart_opts.show_compton_edge_marker = true;
        chart_opts.show_sum_peak_marker = true;
        chart_opts.background_subtract = true;
        chart_opts.allow_drag_roi_extent = false;
        chart_opts.x_min = 100.0;
        chart_opts.x_max = 100.0 + 1e-17; // triggers setXRange check
        chart_opts.reference_lines_json.insert(
            "Cs137".to_owned(),
            "{\"parent\":\"Cs137\",\"note\":\"<tag>\"}".to_owned(),
        );
        chart_opts
            .reference_lines_json
            .insert("Co60".to_owned(), "{\"parent\":\"Co60\"}".to_owned());

        buf.clear();
        assert!(write_set_options_for_chart(&mut buf, "chart1", &chart_opts));
        let set_opts_js = String::from_utf8(buf.clone()).unwrap();
        assert!(set_opts_js.contains("setLinearY()"));
        assert!(set_opts_js.contains("setGridX(true)"));
        assert!(set_opts_js.contains("setGridY(true)"));
        assert!(set_opts_js.contains("setCompactXAxis(true)"));
        assert!(set_opts_js.contains("setLegendShowsTitles(true)"));
        assert!(set_opts_js.contains("setCompactLegend(true)"));
        assert!(set_opts_js.contains("setShowUserLabels(true)"));
        assert!(set_opts_js.contains("setShowPeakLabels(true)"));
        assert!(set_opts_js.contains("setShowNuclideNames(true)"));
        assert!(set_opts_js.contains("setShowNuclideEnergies(true)"));
        assert!(set_opts_js.contains("setBackgroundSubtract(true)"));
        assert!(set_opts_js.contains("setEscapePeaks(true)"));
        assert!(set_opts_js.contains("setComptonPeaks(true)"));
        assert!(set_opts_js.contains("setComptonEdge(true)"));
        assert!(set_opts_js.contains("setSumPeaks(true)"));
        assert!(set_opts_js.contains("\\u003Ctag>"));

        buf.clear();
        assert!(write_html_display_options_for_chart(
            &mut buf,
            "chart1",
            &chart_opts
        ));
        let disp_html = String::from_utf8(buf.clone()).unwrap();
        assert!(disp_html.contains("<option value=\"lin\" selected>Linear</option>"));
        assert!(disp_html.contains("referenceGammaSelectchart1"));

        // Runtime dir header & full HTML export (valid & nonexistent dir)
        buf.clear();
        assert!(!write_html_page_header_from_dir(
            &mut buf,
            "T",
            "/nonexistent_dir_xyz"
        ));
        assert!(write_html_page_header_from_dir(
            &mut buf,
            "T",
            D3_SCRIPT_RUNTIME_DIR
        ));
        buf.clear();
        assert!(write_d3_html_from_dir(
            &mut buf,
            &[(&m_bg, opts_bg.clone())],
            &chart_opts,
            D3_SCRIPT_RUNTIME_DIR
        ));
        buf.clear();
        assert!(write_d3_html_with_templates_from_dir(
            &mut buf,
            &[(&m_bg, opts_bg.clone())],
            &[(&m_sec, opts_sec.clone())],
            &chart_opts,
            D3_SCRIPT_RUNTIME_DIR
        ));

        // SpecFile::write_d3_html_from_dir (empty SpecFile -> false; valid -> true)
        let mut sf = SpecFile::new();
        buf.clear();
        assert!(!sf.write_d3_html_from_dir(
            &mut buf,
            &chart_opts,
            &BTreeSet::new(),
            &[],
            D3_SCRIPT_RUNTIME_DIR
        ));
        sf.add_measurement(m_bg, true).unwrap();
        assert!(sf.write_d3_html_from_dir(
            &mut buf,
            &chart_opts,
            &BTreeSet::new(),
            &[],
            D3_SCRIPT_RUNTIME_DIR
        ));

        #[cfg(feature = "d3-static")]
        {
            buf.clear();
            assert!(specutils::d3_export::write_html_page_header(
                &mut buf, "Static"
            ));
            buf.clear();
            assert!(sf.write_d3_html(&mut buf, &chart_opts, &BTreeSet::new(), &[]));
            assert!(String::from_utf8(buf).unwrap().contains("<!DOCTYPE html>"));
        }
    }
}

// ============================================================================
// 7. spec_file/template.rs deep coverage
// ============================================================================

#[cfg(feature = "templates")]
mod template_tests {
    use super::*;

    fn make_template_spec() -> SpecFile {
        let mut sf = SpecFile::new();
        sf.set_manufacturer("Sandia");
        let cal = make_poly_cal(8, &[0.0, 3.0], &[]);
        for i in 1..=4 {
            let mut m = make_gamma_meas(
                "Det1",
                i,
                vec![0.0, 0.0, 10.0, 20.0, 30.0, 40.0, 0.0, 5.0],
                60.0,
                65.0,
                Some(Arc::clone(&cal)),
            );
            m.set_source_type(if i <= 2 {
                SourceType::Foreground
            } else {
                SourceType::Background
            });
            sf.add_measurement(m, false).unwrap();
        }
        sf.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
            .unwrap();
        sf
    }

    #[test]
    fn template_printf_callbacks_inja_shims_and_errors() {
        let sf = make_template_spec();
        let render = |tmpl: &str, strip: bool| -> Option<String> {
            let mut buf = Vec::new();
            if sf.write_template_str(&mut buf, tmpl, strip) {
                Some(String::from_utf8(buf).unwrap())
            } else {
                None
            }
        };

        // Printf formatting edge cases: flags (-,+,space,0,#), e/E/g/G/f/F/d/i, %%, second %, unknown %x, trailing %, NaN/Inf
        assert_eq!(
            render("{{ format('%% %-8.2f %+08.2e', 12.5) }}", false).unwrap(),
            "% 12.50    %+08.2e"
        );
        assert_eq!(render("{{ format('%#.0f', 5.0) }}", false).unwrap(), "5.");
        assert_eq!(
            render("{{ format('% .3E', 1234.5) }}", false).unwrap(),
            " 1.234E+03"
        );
        assert_eq!(
            render("{{ format('%#g', 12.0) }}", false).unwrap(),
            "12.0000"
        );
        assert_eq!(
            render("{{ format('%G', 0.0000123) }}", false).unwrap(),
            "1.23E-05"
        );
        assert_eq!(
            render("{{ format('%#.0e', 100.0) }}", false).unwrap(),
            "1.e+02"
        );
        assert_eq!(render("{{ format('%+05d', 7) }}", false).unwrap(), "+0007");
        assert_eq!(render("{{ format('% .0d', 0) }}", false).unwrap(), " ");
        assert_eq!(
            render("{{ format('%-5.3i', -4) }}", false).unwrap(),
            "-004 "
        );
        assert_eq!(render("{{ format('%lld', 42) }}", false).unwrap(), "42");
        assert_eq!(render("{{ format('%x', 42) }}", false).unwrap(), "%x");
        assert_eq!(render("{{ format('%10', 42) }}", false).unwrap(), "%10");
        assert_eq!(
            render("{{ format('%F', divide(1, 0)) }}", false).unwrap(),
            "INF"
        );
        assert!(
            render("{{ format('%f', divide(0, 0)) }}", false)
                .unwrap()
                .ends_with("nan")
        );
        assert!(
            render("{{ format('%F', divide(0, 0)) }}", false)
                .unwrap()
                .ends_with("NAN")
        );

        // Time, math, queue, array, reslice, window, template_error
        assert_eq!(
            render("{{ format_time('%Y-%m-%d', 0) }}", false).unwrap(),
            "1970-01-01"
        );
        assert!(render("{{ format_time('%Q', 0) }}", false).is_none());
        assert!(render("{{ format_time('%Y', 'notnum') }}", false).is_none());
        assert_eq!(
            render("{{ pt_min_sec(125.5, 1) }}", false).unwrap(),
            "PT2M5.5S"
        );
        assert_eq!(
            render("{{ hr_min_sec(3661.5, 1) }}", false).unwrap(),
            "01:01:01.5"
        );
        assert_eq!(render("{{ modulus(10, -1) }}", false).unwrap(), "0");
        assert!(render("{{ modulus(10, 0) }}", false).is_none());
        assert!(render("{{ rand(5, 4) }}", false).is_none());
        assert!(render("{{ rand(1, 5) }}", false).is_some());
        assert_eq!(
            render(
                "{{ increment(4) }}/{{ decrement(4) }}/{{ truncate(3.9) }}",
                false
            )
            .unwrap(),
            "5/3/3"
        );
        assert_eq!(render("{{ add(1,2) }}/{{ subtract(5,2) }}/{{ multiply(2,3) }}/{{ sqrt(9) }}/{{ pow(2,3) }}", false).unwrap(), "3.0/3.0/6.0/3.0/8.0");
        assert_eq!(
            render("{{ template_error('boom') }}", false).unwrap(),
            "boom"
        );

        // sum_arrays & compress_countedzeros & sum_counts_in_window
        assert!(render("{{ sum_arrays([1, 2], [3]) }}", false).is_none());
        assert!(render("{{ sum_arrays(123, [1]) }}", false).is_none());
        assert!(render("{{ sum_arrays([1, 2], [3, 4]) }}", false).is_some());
        assert!(render("{{ compress_countedzeros([0, 0, 5]) }}", false).is_some());
        // Fractional LLD/ULD in sum_counts_in_window
        assert!(
            render(
                "{{ sum_counts_in_window([10, 20, 30, 40], 1.5, 3.5) }}",
                false
            )
            .is_some()
        );

        // filter & reslice_data (both orders, n_samples == 0, error paths)
        assert!(render("{{ filter(123, 'a', 'b') }}", false).is_none());
        assert!(
            render(
                "{{ length(filter(measurements, 'source_type', 'Foreground')) }}",
                false
            )
            .unwrap()
                == "2"
        );
        assert!(
            render(
                "{{ length(reslice_data(measurements, 2, 'Foreground', true)) }}",
                false
            )
            .unwrap()
                == "2"
        );
        assert!(
            render(
                "{{ length(reslice_data(measurements, 2, 'Foreground', false)) }}",
                false
            )
            .unwrap()
                == "2"
        );
        assert!(
            render(
                "{{ length(reslice_data(measurements, 0, 'Foreground', true)) }}",
                false
            )
            .is_some()
        );
        assert!(
            render(
                "{{ length(reslice_data(measurements, 0, 'Foreground', false)) }}",
                false
            )
            .is_some()
        );
        assert!(
            render(
                "{{ reslice_data(measurements, -1, 'Foreground', true) }}",
                false
            )
            .is_none()
        );
        assert!(
            render(
                "{{ reslice_data(measurements, 2, 'Foreground', 'notbool') }}",
                false
            )
            .is_none()
        );
        assert!(render("{{ reslice_data(123, 2, 'Foreground', true) }}", false).is_none());

        // Queue functions & errors
        assert_eq!(
            render("{{ sum_queue(push_queue(init_queue(3), 5.0)) }}", false).unwrap(),
            "5.0"
        );
        assert!(render("{{ push_queue([], 1.0) }}", false).is_none());
        assert!(render("{{ push_queue(123, 1.0) }}", false).is_none());
        assert!(render("{{ sum_queue(123) }}", false).is_none());

        // Inja shims & dot-index normalization (including comments, strings, floats, chained)
        let inja_tmpl = "{# comment with .0 #}\
            {{ measurements.0.detector_name }}|\
            {{ at(measurements, 0).detector_name }}|\
            {{ exists('measurements.0.detector_name') }}|\
            {{ exists('') }}|\
            {{ exists('no_such_var') }}|\
            {{ exists('measurements.99.x') }}|\
            {{ existsIn(measurements.0, 'detector_name') }}|\
            {{ default(none, 'fb') }}|\
            {{ default('ok', 'fb') }}|\
            {{ upper('ab') }}|\
            {{ lower('AB') }}|\
            {{ capitalize('hello') }}|\
            {{ replace('a-b', '-', '_') }}|\
            {{ join(['x', 'y'], ',') }}|\
            {{ round(3.14159, 2) }}|\
            {{ first([1, 2]) }}/{{ last([1, 2]) }}|\
            {{ min([3, 1]) }}/{{ max([3, 1]) }}|\
            {{ sort([3, 1, 2]) }}|\
            {{ int('7') }}/{{ float('2.5') }}|\
            {{ divisibleBy(6, 3) }}/{{ even(4) }}/{{ odd(3) }}|\
            {{ isArray([1]) }}/{{ isBoolean(true) }}/{{ isFloat(1.5) }}/{{ isInteger(2) }}/{{ isNumber(2) }}/{{ isObject(measurements.0) }}/{{ isString('a') }}";
        let rendered = render(inja_tmpl, true).unwrap();
        assert!(rendered.starts_with(
            "Det1|Det1|true|false|false|false|true|fb|ok|AB|ab|Hello|a_b|x,y|3.14|1/2|1/3|"
        ));
        assert!(render("{{ at(measurements, 99) }}", false).is_none());
        assert!(render("{{ divisibleBy(6, 0) }}", false).is_none());
        assert!(render("{{ unclosed", false).is_none());

        // write_template from disk (missing & valid)
        let mut out = Vec::new();
        assert!(!sf.write_template(&mut out, "/nonexistent_template_file.tmpl", false));
        let tmp = tempfile::tempdir().unwrap();
        let tp = tmp.path().join("t.tmpl");
        std::fs::write(&tp, "{{ manufacturer }}:{{ measurements.0.detector_name }}").unwrap();
        assert!(sf.write_template(&mut out, tp.to_str().unwrap(), true));
        assert_eq!(String::from_utf8(out).unwrap(), "Sandia:Det1");
    }
}

// ============================================================================
// 8. location.rs, xml_dom.rs, parse_utils.rs, filesystem.rs, serial_to_detector_model.rs,
//    string_algo.rs, date_time.rs deep coverage
// ============================================================================

#[test]
fn location_math_xml_and_equality() {
    // Undefined
    let u = RelativeLocation::default();
    assert!(u.dx().is_nan());
    assert!(u.dy().is_nan());
    assert!(u.dz().is_nan());
    assert_eq!(u.azimuth(), 0.0);
    assert_eq!(u.inclination(), 0.0);
    assert_eq!(u.distance(), 0.0);

    // Polar with NaN distance & NaN angles
    let p_nan = RelativeLocation {
        coord_type: CoordinateType::Polar,
        coordinates: [f32::NAN, f32::NAN, f32::NAN],
        ..RelativeLocation::default()
    };
    assert!(p_nan.dx().is_nan());
    assert!(p_nan.dy().is_nan());
    assert!(p_nan.dz().is_nan());
    let p_partial = RelativeLocation {
        coord_type: CoordinateType::Polar,
        coordinates: [f32::NAN, f32::NAN, 10.0],
        ..RelativeLocation::default()
    };
    assert!((p_partial.dz() - 10.0).abs() < 1e-4);

    // Cartesian azimuth all quadrants + NaN + origin
    for (coords, exp_az) in [
        ([10.0, 0.0, 10.0], 45.0_f32),     // x>0
        ([10.0, 0.0, -10.0], 135.0_f32),   // x<0, y>=0
        ([-10.0, 0.0, -10.0], -135.0_f32), // x<0, y<0
        ([10.0, 0.0, 0.0], 90.0_f32),      // x==0, y>0
        ([-10.0, 0.0, 0.0], -90.0_f32),    // x==0, y<0
        ([0.0, 0.0, 0.0], 0.0_f32),        // x==0, y==0
    ] {
        let rl = RelativeLocation {
            coord_type: CoordinateType::Cartesian,
            coordinates: coords,
            ..RelativeLocation::default()
        };
        assert!((rl.azimuth() - exp_az).abs() < 1e-3);
        let _ = rl.inclination();
        let _ = rl.distance();
    }
    let c_nan = RelativeLocation {
        coord_type: CoordinateType::Cartesian,
        coordinates: [f32::NAN, f32::NAN, f32::NAN],
        ..RelativeLocation::default()
    };
    assert!(c_nan.azimuth().is_nan());
    assert!(c_nan.inclination().is_nan());
    assert!(c_nan.distance().is_nan());

    // LocationState::from_n42_2012 & add_to_n42_2012
    assert!(LocationState::from_n42_2012(&XmlNode::new("RadItemState")).is_err());
    let empty_sv = parse_xml(b"<RadItemState><StateVector/></RadItemState>").unwrap();
    assert!(LocationState::from_n42_2012(&empty_sv).is_err());

    let full_xml = parse_xml(
        br#"<RadDetectorState>
          <StateVector>
            <SpeedValue>3.5</SpeedValue>
            <Orientation><AzimuthValue>10</AzimuthValue><InclinationValue>20</InclinationValue><RollValue>30</RollValue></Orientation>
            <GeographicPoint valueDateTime="2023-06-15T12:00:00Z">
              <Latitude>35.0</Latitude><Longitude>-106.0</Longitude>
              <Elevation>1600.0</Elevation><ElevationOffset>2.0</ElevationOffset>
              <GeoPointAccuracyValue>1.0</GeoPointAccuracyValue>
              <ElevationAccuracyValue>0.5</ElevationAccuracyValue>
              <ElevationOffsetAccuracyValue>0.1</ElevationOffsetAccuracyValue>
            </GeographicPoint>
            <RelativeLocation>
              <RelativeLocationAzimuthValue>45</RelativeLocationAzimuthValue>
              <RelativeLocationInclinationValue>10</RelativeLocationInclinationValue>
              <DistanceValue>500</DistanceValue>
              <Origin>
                <OriginDescription>Portal Center</OriginDescription>
                <GeographicPoint><LatitudeValue>35.1</LatitudeValue><LongitudeValue>-106.1</LongitudeValue></GeographicPoint>
              </Origin>
            </RelativeLocation>
          </StateVector>
        </RadDetectorState>"#,
    )
    .unwrap();
    let ls = LocationState::from_n42_2012(&full_xml).unwrap();
    assert_eq!(ls.state_type, StateType::Detector);
    assert!(ls.memory_size() > 0);
    let mut parent = XmlNode::new("RadDetectorState");
    ls.add_to_n42_2012(&mut parent);
    let rt = LocationState::from_n42_2012(&parent).unwrap();
    assert_eq!(rt.state_type, StateType::Detector);

    // Other state types
    let item_xml = parse_xml(
        b"<RadItemState><StateVector><SpeedValue>1.0</SpeedValue></StateVector></RadItemState>",
    )
    .unwrap();
    assert_eq!(
        LocationState::from_n42_2012(&item_xml).unwrap().state_type,
        StateType::Item
    );
    let unk_xml = parse_xml(
        b"<OtherState><StateVector><SpeedValue>1.0</SpeedValue></StateVector></OtherState>",
    )
    .unwrap();
    assert_eq!(
        LocationState::from_n42_2012(&unk_xml).unwrap().state_type,
        StateType::Undefined
    );

    #[cfg(feature = "equality-checks")]
    {
        assert!(LocationState::equal_enough(&ls, &rt).is_ok());
        // GeographicPoint NaN vs set & position_time mismatch
        let gp1 = GeographicPoint {
            latitude: 35.0,
            longitude: -106.0,
            ..GeographicPoint::default()
        };
        let mut gp2 = gp1.clone();
        gp2.elevation = 100.0;
        gp2.position_time = TimePoint::from_ymd_hms_micro(2023, 1, 1, 0, 0, 0, 0).unwrap();
        assert!(GeographicPoint::equal_enough(&gp1, &gp2).is_err());
        assert!(GeographicPoint::equal_enough(&gp2, &gp1).is_err());

        // RelativeLocation Undefined mismatch, Polar vs Cartesian, origin diffs
        let r_cart = RelativeLocation {
            coord_type: CoordinateType::Cartesian,
            coordinates: [0.0, 0.0, 100.0],
            origin_description: "A".to_owned(),
            origin_geo_point: Some(Arc::new(gp1.clone())),
        };
        let r_pol = RelativeLocation {
            coord_type: CoordinateType::Polar,
            coordinates: [0.0, 0.0, 100.0],
            origin_description: "A".to_owned(),
            origin_geo_point: Some(Arc::new(gp1.clone())),
        };
        assert!(RelativeLocation::equal_enough(&r_cart, &r_pol).is_ok());
        assert!(RelativeLocation::equal_enough(&r_cart, &u).is_err());
        let mut r_diff = r_cart.clone();
        r_diff.origin_description = "B".to_owned();
        r_diff.origin_geo_point = None;
        assert!(RelativeLocation::equal_enough(&r_cart, &r_diff).is_err());
        assert!(RelativeLocation::equal_enough(&r_diff, &r_cart).is_err());
        let mut r_diff2 = r_cart.clone();
        r_diff2.origin_geo_point = Some(Arc::new(gp2));
        assert!(RelativeLocation::equal_enough(&r_cart, &r_diff2).is_err());

        // Orientation & LocationState diffs
        let o1 = Orientation {
            azimuth: 1.0,
            inclination: 2.0,
            roll: 3.0,
        };
        let o2 = Orientation {
            azimuth: 9.0,
            inclination: 2.0,
            roll: 3.0,
        };
        assert!(Orientation::equal_enough(&o1, &o2).is_err());

        let mut ls2 = ls.clone();
        ls2.state_type = StateType::Item;
        ls2.speed = 99.0;
        ls2.geo_location = None;
        ls2.relative_location = None;
        ls2.orientation = None;
        assert!(LocationState::equal_enough(&ls, &ls2).is_err());

        let mut ls3 = ls.clone();
        ls3.orientation = Some(Arc::new(o2));
        assert!(LocationState::equal_enough(&ls, &ls3).is_err());
    }
}

#[test]
fn xml_dom_helpers_serialization_and_parser_edge_cases() {
    let raw = b"\xEF\xBB\xBF<n42:Root attr=\"a&amp;&lt;b&gt;&quot;c&apos;\"><n42:Child k=\"v\"><![CDATA[raw & text]]></n42:Child><Empty x=\"1\"/><Mixed>&#65;&#x42;&unknown;&amp;&lt;&gt;&quot;&apos;</Mixed></n42:Root>";
    let root = parse_xml(raw).unwrap();
    assert!(root.name_eq("n42:Root"));
    assert!(root.name_ieq("N42:ROOT"));
    assert_eq!(root.local_name(), "Root");
    assert_eq!(root.namespace_prefix(), "n42:");
    assert_eq!(root.first_attr("attr"), Some("a&<b>\"c'"));
    assert_eq!(root.first_iattr("ATTR"), Some("a&<b>\"c'"));

    let empty = root.first_node("Empty").unwrap();
    assert_eq!(empty.local_name(), "Empty");
    assert_eq!(empty.namespace_prefix(), "");

    let child = root.first_node_nso("Child", "n42:", true).unwrap();
    assert!(child.value_eq("raw & text"));
    assert!(child.value_ieq("RAW & TEXT"));
    assert!(root.first_node_nso("CHILD", "N42:", false).is_some());
    assert!(root.first_node_nso("Child", "x", true).is_none());
    assert_eq!(root.children_named("Empty").count(), 1);
    assert_eq!(root.children_inamed("EMPTY").count(), 1);
    assert_eq!(root.children_named_nso("Empty", "n42:", true).count(), 1);
    assert_eq!(root.children_named_nso("Child", "n42:", true).count(), 1);
    assert_eq!(root.children_named_nso("CHILD", "N42:", false).count(), 1);

    let mixed = root.first_node("Mixed").unwrap();
    assert_eq!(mixed.value, "AB&unknown;&<>\"'");

    let mut compact = String::new();
    root.write_xml(&mut compact, None);
    assert!(compact.contains("<Empty x=\"1\"/>"));
    let mut pretty = String::new();
    root.write_xml(&mut pretty, Some(2));
    assert!(pretty.contains("\n  <Empty"));

    // Empty self-closing root, comments/PI, bare '&' in attr, invalid UTF-8 in tag/attr/text
    let empty_root =
        parse_xml(b"<?xml version=\"1.0\"?><!-- comment --><Root a=\"x&y\"/>").unwrap();
    assert_eq!(empty_root.name, "Root");
    assert_eq!(empty_root.first_attr("a"), Some("x&y"));
    let bad_utf8_xml = parse_xml(b"<R\xFF k=\"v\xFF\">txt\xFF</R\xFF>").unwrap();
    assert!(bad_utf8_xml.value.contains('\u{FFFD}'));

    // Exercise zero-copy N42 arena parser edge cases: BOM, CDATA (initial + appended + invalid UTF-8), entities + whitespace
    let mut n42_arena_bytes = Vec::from(&b"\xEF\xBB\xBF"[..]);
    n42_arena_bytes.extend_from_slice(
        br#"<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
          <Remark>  &amp; lead  </Remark>
          <Remark><![CDATA[cdata1]]> mid <![CDATA[cdata2]]></Remark>
          <Remark><![CDATA["#,
    );
    n42_arena_bytes.push(0xFF);
    n42_arena_bytes.extend_from_slice(
        br#"]]></Remark>
          <RadDetectorInformation id="Det1"><RadDetectorName>Det1</RadDetectorName><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
          <RadMeasurement id="M1">
            <MeasurementClassCode>Foreground</MeasurementClassCode>
            <StartDateTime>2023-06-15T12:00:00Z</StartDateTime>
            <RealTimeDuration>PT10S</RealTimeDuration>
            <Spectrum id="S1" radDetectorInformationReference="Det1"><LiveTimeDuration>PT10S</LiveTimeDuration><ChannelData>1 2 3 4 5 6 7 8</ChannelData></Spectrum>
          </RadMeasurement>
        </RadInstrumentData>"#,
    );
    let mut sf_arena = SpecFile::new();
    assert!(sf_arena.load_from_n42(&mut Cursor::new(n42_arena_bytes.as_slice())));
    assert!(sf_arena.remarks().iter().any(|r| r.contains("cdata1")));
    let mut sf_empty_n42 = SpecFile::new();
    assert!(!sf_empty_n42.load_from_n42(&mut Cursor::new(b"<RadInstrumentData/>".as_slice())));

    // Truncated XML unwinds stack; empty XML errors; invalid UTF-8 handled lossily
    let trunc = parse_xml(b"<Root><Child>hi").unwrap();
    assert_eq!(trunc.name, "Root");
    assert_eq!(trunc.first_node("Child").unwrap().value, "hi");
    assert!(parse_xml(b"   ").is_err());
    let lossy = parse_xml(b"<Root><C><![CDATA[\xFF]]></C></Root>").unwrap();
    assert!(lossy.first_node("C").unwrap().value.contains('\u{FFFD}'));
}

#[test]
fn serial_to_detector_model_all_branches() {
    for (m, s) in [
        (DetectorModel::NotInitialized, "NotInitialized"),
        (DetectorModel::UnknownSerialNumber, "UnknownSerialNumber"),
        (DetectorModel::Unknown, "Unknown"),
        (DetectorModel::DetectiveEx, "DetectiveEx"),
        (DetectorModel::MicroDetective, "MicroDetective"),
        (DetectorModel::DetectiveEx100, "DetectiveEx100"),
        (DetectorModel::Detective200, "Detective200"),
        (DetectorModel::DetectiveX, "DetectiveX"),
    ] {
        assert_eq!(m.as_str(), s);
    }

    assert_eq!(
        candidate_serial_nums_from_str("0012 99 100 999999999999999999999 1234"),
        vec![1234]
    );

    // Guess heuristics
    assert_eq!(
        guess_detective_model_from_serial("MicroDet"),
        DetectorModel::MicroDetective
    );
    assert_eq!(
        guess_detective_model_from_serial("uDX-1"),
        DetectorModel::MicroDetective
    );
    assert_eq!(
        guess_detective_model_from_serial("\u{00B5}Det"),
        DetectorModel::MicroDetective
    );
    assert_eq!(
        guess_detective_model_from_serial("DetectiveX"),
        DetectorModel::DetectiveX
    );
    assert_eq!(
        guess_detective_model_from_serial("EX100-5"),
        DetectorModel::DetectiveEx100
    );
    assert_eq!(
        guess_detective_model_from_serial("DX200"),
        DetectorModel::Detective200
    );
    assert_eq!(
        guess_detective_model_from_serial("SN-1500"),
        DetectorModel::DetectiveEx
    );
    assert_eq!(
        guess_detective_model_from_serial("SN-4500"),
        DetectorModel::DetectiveEx100
    );
    assert_eq!(
        guess_detective_model_from_serial("SN-9999"),
        DetectorModel::UnknownSerialNumber
    );

    // CSV loading: empty, nonexistent, <2 entries, valid with all models + comments + UTF-8 serial
    set_detector_model_input_csv("");
    assert_eq!(
        detective_model_from_serial("1234"),
        DetectorModel::NotInitialized
    );

    let tmp = tempfile::tempdir().unwrap();
    let short_csv = tmp.path().join("short.csv");
    std::fs::write(&short_csv, "1234,DetectiveX\n").unwrap();
    set_detector_model_input_csv(short_csv.to_str().unwrap());
    assert_eq!(
        detective_model_from_serial("1234"),
        DetectorModel::NotInitialized
    );

    let csv_path = tmp.path().join("models.csv");
    std::fs::write(
        &csv_path,
        "# comment\n\
         SerialToDetectorModelVersion,0\n\
         badline\n\
         nonnum,DetectiveX\n\
         \u{00E9},Unknown\n\
         1001,Unknown\n\
         1002,DetectiveEx\n\
         1003,MicroDetective\n\
         1004,DetectiveEx100\n\
         1005,Detective200\n\
         1006,DetectiveX\n\
         1007,BadModel\n",
    )
    .unwrap();
    set_detector_model_input_csv(csv_path.to_str().unwrap());
    set_detector_model_input_csv(csv_path.to_str().unwrap()); // same-path no-op
    assert_eq!(
        detective_model_from_serial("SN-1001"),
        DetectorModel::Unknown
    );
    assert_eq!(
        detective_model_from_serial("SN-1006"),
        DetectorModel::DetectiveX
    );
    assert_eq!(
        detective_model_from_serial("SN-9999"),
        DetectorModel::UnknownSerialNumber
    );
}

#[test]
fn filesystem_parse_utils_string_algo_and_datetime_edge_cases() {
    // filesystem.rs
    let td = temp_dir();
    assert!(is_directory(&td));
    assert!(!get_working_path().is_empty());
    assert!(is_absolute_path("/tmp"));
    assert!(!is_absolute_path("rel/path"));
    assert_eq!(append_path("", "a"), "a");
    assert_eq!(append_path("a", ""), "a");
    assert_eq!(append_path("a/", "/b"), "a/b");
    assert_eq!(append_path("a/", "b"), "a/b");
    assert_eq!(filename(""), "");
    assert_eq!(filename("/a/b/"), "");
    assert_eq!(filename("."), "");
    assert_eq!(filename(".."), "");
    assert_eq!(filename("/a/b.txt"), "b.txt");
    assert_eq!(parent_path("/a/b/.."), "/");
    assert_eq!(parent_path("file.txt"), "");
    assert_eq!(parent_path(".."), "");
    assert_eq!(file_extension("/a/b.n42"), ".n42");
    assert_eq!(file_extension("/a/b"), "");
    assert_eq!(lexically_normalize_path("a/../b/./c/"), "b/c/");
    assert_eq!(lexically_normalize_path("../a/b"), "../a/b");
    assert_eq!(lexically_normalize_path("/../a/b"), "/a/b");
    assert_eq!(fs_relative("/a/b/c", "/a/d/e"), "../../d/e");
    assert_eq!(fs_relative("rel1", "rel2"), "../rel2");
    let tfn1 = temp_file_name("", "/tmp");
    let tfn2 = temp_file_name("pref_%%%%%%%%", "/tmp");
    assert!(tfn1.starts_with("/tmp/"));
    assert!(tfn2.starts_with("/tmp/pref_"));

    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().to_str().unwrap();
    let sub = append_path(base, "sub");
    assert_eq!(create_directory(&sub), 1);
    assert_eq!(create_directory(&sub), -1);
    assert_eq!(create_directory("/nonexistent_parent_xyz/child"), 0);
    assert!(can_rw_in_directory(&sub));
    assert!(!can_rw_in_directory("/nonexistent_dir_xyz"));

    let f1 = append_path(&sub, "spec.n42");
    let f2 = append_path(&sub, "spec2.n42");
    std::fs::write(&f1, vec![b'x'; 150]).unwrap();
    assert!(is_file(&f1));
    assert_eq!(file_size(&f1), 150);
    assert_eq!(file_size(&sub), 0);
    assert!(!likely_not_spec_file(&f1));
    assert!(likely_not_spec_file("a.jpg"));
    assert!(likely_not_spec_file("fooNeutron.n42"));
    assert!(likely_not_spec_file(".hidden.n42"));
    assert!(likely_not_spec_file("/dir/"));

    assert_eq!(load_file_data(&f1).unwrap().len(), 150);
    assert!(load_file_data("/nonexistent_file_xyz").is_err());

    let mut rel_canon = "sub/spec.n42".to_owned();
    assert!(make_canonical_path(&mut rel_canon, base));
    let mut bad_canon = "does_not_exist.xyz".to_owned();
    assert!(!make_canonical_path(&mut bad_canon, ""));

    #[cfg(unix)]
    {
        let loop_link = append_path(&sub, "parent_loop");
        let _ = std::os::unix::fs::symlink(base, &loop_link);
        let all_files = recursive_ls(base, "");
        assert!(!all_files.is_empty());
        let n42_files = recursive_ls(base, ".n42");
        assert_eq!(n42_files.len(), 1);
        let filtered = recursive_ls_filter(base, |p| p.ends_with(".n42"));
        assert_eq!(filtered.len(), 1);
        let direct_files = ls_files_in_directory(&sub, ".n42");
        assert_eq!(direct_files.len(), 1);
        let direct_all = ls_files_in_directory(&sub, "");
        assert_eq!(direct_all.len(), 1);
        let dirs = ls_directories_in_directory(base);
        assert_eq!(dirs.len(), 1);
    }

    assert!(!rename_file("/nonexistent", &f2));
    assert!(!rename_file(&f1, &sub));
    assert!(rename_file(&f1, &f2));
    assert!(remove_file(&f2));

    // parse_utils.rs: SafeLineReader & safe_get_line with max_length & \r\n / \r / \n / invalid UTF-8
    let mut slr = SafeLineReader::new(Cursor::new(b"abcd\r\nef\rgh\nij\xFF".as_slice()));
    let mut s = String::new();
    assert!(slr.next_line_str(&mut s, 4).unwrap());
    assert_eq!(s, "abcd");
    assert!(slr.next_line_str(&mut s, 2).unwrap());
    assert_eq!(s, "ef");
    assert!(slr.next_line_str(&mut s, 2).unwrap());
    assert_eq!(s, "gh");
    assert!(slr.next_line_str(&mut s, 10).unwrap());
    assert!(s.starts_with("ij"));
    assert!(!slr.next_line_str(&mut s, 10).unwrap());

    let mut cur = Cursor::new(b"1234\r\n56\r78\n".as_slice());
    let mut b = Vec::new();
    assert!(safe_get_line(&mut cur, &mut b, 4).unwrap());
    assert_eq!(b, b"1234");
    assert!(safe_get_line_str(&mut cur, &mut s, 2).unwrap());
    assert_eq!(s, "56");
    assert!(safe_get_line_str(&mut cur, &mut s, 2).unwrap());
    assert_eq!(s, "78");
    assert!(!safe_get_line(&mut cur, &mut b, 10).unwrap());

    // expand_counted_zeros errors & compress_to_counted_zeros
    assert!(expand_counted_zeros(&[0.0, f32::NAN]).is_err());
    assert!(expand_counted_zeros(&[0.0, 0.2]).is_err());
    assert!(expand_counted_zeros(&[0.0, 70000.0]).is_err());
    assert!(expand_counted_zeros(&[0.0, 65000.0, 0.0, 65000.0, 0.0, 5000.0]).is_err());
    assert_eq!(
        expand_counted_zeros(&[0.0, 0.0, 5.0]).unwrap(),
        vec![0.0; 6]
    );
    assert_eq!(
        expand_counted_zeros(&[5.0, 0.0, 0.0]).unwrap(),
        vec![5.0, 0.0, 0.0]
    );
    assert_eq!(
        compress_to_counted_zeros(&[0.0, 0.0, 5.0]),
        vec![0.0, 2.0, 5.0]
    );

    // Lat/lon DMS parsing
    assert!((conventional_lat_or_long_str_to_flt("25 30 0 N") - 25.5).abs() < 1e-6);
    assert_eq!(conventional_lat_or_long_str_to_flt("bad"), -999.9);
    assert_eq!(conventional_lat_or_long_str_to_flt("10 20 30 X"), -999.9);
    assert!(conventional_lat_and_long_strs_to_flt("10 0 0 N", "20 0 0 S").is_none());
    assert!(conventional_lat_and_long_strs_to_flt("100 0 0 N", "20 0 0 E").is_none());
    let (lat, lon) = parse_deg_min_sec_lat_lon(
        "80 degs 30 mins 0 secs W / 25 degrees 30 minutes 0 second South",
    )
    .unwrap();
    assert!((lat + 25.5).abs() < 1e-4);
    assert!((lon + 80.5).abs() < 1e-4);

    // Remarks & dose units & float_to_* & read_le_*
    assert_eq!(sample_num_from_remark("Survey = 7"), 7);
    assert_eq!(sample_num_from_remark("sample = "), -1);
    assert_eq!(sample_num_from_remark("none"), -1);
    assert!((speed_from_remark("Speed = 10 mph").unwrap() - 4.4704).abs() < 1e-3);
    assert!((speed_from_remark("V=200 cm/s").unwrap() - 2.0).abs() < 1e-3);
    assert_eq!(speed_from_remark("speed = 5 furlongs").unwrap(), 0.0);
    assert_eq!(speed_from_remark("speed = ").unwrap(), 0.0);
    assert!(speed_from_remark("v=").is_err());
    assert!(speed_from_remark("speed = abc").is_err());
    assert!(speed_from_remark("speed = 5").is_err());
    assert!(speed_from_remark("nothing").is_err());

    assert_eq!(detector_name_from_remark("Detectr = Aa1 rest"), "Aa1");
    assert_eq!(detector_name_from_remark("prefix Ba2 suffix"), "Ba2");
    assert_eq!(detector_name_from_remark("none"), "");

    assert_eq!(dx_from_remark("dx=1.5").unwrap(), 1.5);
    assert!(dy_from_remark("dy=").is_err());
    assert!(dz_from_remark("dz=abc").is_err());
    assert!(dz_from_remark("none").is_err());
    assert_eq!(distance_from_pcf_title("Cs137 @ 2.5 m"), "2.500000 m");
    assert_eq!(distance_from_pcf_title("no at"), "");
    assert_eq!(distance_from_pcf_title("@   "), "");
    assert_eq!(distance_from_pcf_title("@ abc"), "");

    assert!(dose_units_usv_per_h(b"").is_err());
    assert_eq!(dose_units_usv_per_h(b"uSv/h").unwrap(), 1.0);
    assert_eq!(dose_units_usv_per_h(b"microSievert/h").unwrap(), 1.0);
    assert_eq!(dose_units_usv_per_h(b"nSv/h").unwrap(), 0.001);
    assert_eq!(dose_units_usv_per_h(b"uRem/h").unwrap(), 0.01);
    assert_eq!(dose_units_usv_per_h(b"mRem/h").unwrap(), 10.0);
    assert!(dose_units_usv_per_h(b"bananas").is_err());

    assert_eq!(
        convert_n42_instrument_type_from_2006_to_2012("PortalMonitor"),
        "Portal Monitor"
    );
    assert_eq!(
        convert_n42_instrument_type_from_2006_to_2012("SpecPortal"),
        "Spectroscopic Portal Monitor"
    );
    assert_eq!(
        convert_n42_instrument_type_from_2006_to_2012("RadionuclideIdentifier"),
        "Radionuclide Identifier"
    );
    assert_eq!(
        convert_n42_instrument_type_from_2006_to_2012("Spectrometer"),
        "Spectroscopic Personal Radiation Detector"
    );
    assert_eq!(
        convert_n42_instrument_type_from_2006_to_2012("SurveyMeter"),
        "Backpack or Personal Radiation Scanner"
    );
    assert_eq!(
        convert_n42_instrument_type_from_2006_to_2012("Other"),
        "Other"
    );

    assert_eq!(float_to_u32(f32::NAN), 0);
    assert_eq!(float_to_u32(-1.0), 0);
    assert_eq!(float_to_u32(1e20), u32::MAX);
    assert_eq!(float_to_i32(f32::INFINITY), 0);
    assert_eq!(float_to_i32(-1e20), i32::MIN);
    assert_eq!(float_to_i32(1e20), i32::MAX);
    assert_eq!(float_to_u16(f32::NAN), 0);
    assert_eq!(float_to_u16(-5.0), 0);
    assert_eq!(float_to_u16(1e10), u16::MAX);
    assert_eq!(float_to_u16(42.4), 42);

    assert!(valid_latitude(45.0) && !valid_latitude(95.0));
    assert!(valid_longitude(-120.0) && !valid_longitude(200.0));

    let mut rbuf = Vec::new();
    rbuf.extend_from_slice(&1u16.to_le_bytes());
    rbuf.extend_from_slice(&(-2i16).to_le_bytes());
    rbuf.extend_from_slice(&3u32.to_le_bytes());
    rbuf.extend_from_slice(&(-4i32).to_le_bytes());
    rbuf.extend_from_slice(&5.5f32.to_le_bytes());
    rbuf.extend_from_slice(&6.5f64.to_le_bytes());
    let mut rcur = Cursor::new(rbuf);
    assert_eq!(read_le_u16(&mut rcur).unwrap(), 1);
    assert_eq!(read_le_i16(&mut rcur).unwrap(), -2);
    assert_eq!(read_le_u32(&mut rcur).unwrap(), 3);
    assert_eq!(read_le_i32(&mut rcur).unwrap(), -4);
    assert_eq!(read_le_f32(&mut rcur).unwrap(), 5.5);
    assert_eq!(read_le_f64(&mut rcur).unwrap(), 6.5);

    // string_algo & date_time edge cases
    assert_eq!(convert_from_utf8_to_utf16("AB"), vec![65u16, 66u16]);
    let mut lls = Vec::new();
    assert!(split_to_long_longs("", &mut lls));
    assert!(split_to_long_longs("  -9223372036854775808, 42", &mut lls));
    assert_eq!(lls, vec![i64::MIN, 42]);
    assert!(!split_to_long_longs("abc", &mut lls));

    let mut flts = Vec::new();
    assert!(split_to_floats_delim(
        "1.0-2.0-3.0-4.0",
        &mut flts,
        "-",
        false,
        2
    ));
    assert_eq!(flts.len(), 2);
    assert!(!split_to_floats_delim("1.0-bad", &mut flts, "-", false, 0));

    assert!(parse_float("").is_none());
    assert!(parse_float("+").is_none());
    assert!(parse_float(".").is_none());
    assert!(parse_double("").is_none());
    assert!(parse_double(".").is_none());
    assert!(parse_int("").is_none());
    assert!(parse_int("9999999999999999999999999").is_none());
    assert!(parse_float("123456789012345678901234567890.12345678901234567890e+2").is_some());
    assert_eq!(print_compact(-0.0, 0), "-0");
    assert_eq!(print_compact(0.0, 0), "0");
    assert_eq!(print_compact(9.999, 2), "10");

    assert!(is_special(TimePoint::ZERO));
    let tp = time_from_str(
        "2023-06-15T12:34:56",
        DateParseEndianType::MiddleEndianFirst,
    );
    assert!(!is_special(tp));
    assert!(to_iso_string(tp).starts_with("20230615T123456"));
    let tp_tz1 = time_from_str(
        "2023-06-15T12:34:56-07:00",
        DateParseEndianType::MiddleEndianFirst,
    );
    assert!(!is_special(tp_tz1));
    let tp_tz2 = time_from_str(
        "2023-06-15T12:34:56.123456789+02:00 UTC",
        DateParseEndianType::MiddleEndianFirst,
    );
    assert!(!is_special(tp_tz2));
    let tp_ns = time_from_str(
        "2023-06-15T12:34:56.123456789",
        DateParseEndianType::MiddleEndianFirst,
    );
    assert!(!is_special(tp_ns));
    assert!(is_special(time_from_string(
        "not a date".to_owned(),
        DateParseEndianType::MiddleEndianFirst
    )));
}
