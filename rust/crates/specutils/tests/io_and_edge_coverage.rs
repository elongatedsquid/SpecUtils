// Targeted edge-case, error-path, CALp, XML DOM, and failing-I/O stream coverage tests.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use specutils::date_time::TimePoint;
use specutils::energy_calibration::{
    EnergyCalibration, energy_cal_from_calp_file, write_calp_file,
};
use specutils::location::{GeographicPoint, LocationState, StateType};
use specutils::spec_file::{
    DerivedVariantToKeep, Measurement, ParserType, SaveSpectrumAsType, SourceType, SpecFile,
    derived_data_properties,
};
use specutils::xml_dom::{XmlNode, escape_xml_attr, escape_xml_text, parse_xml, unescape_xml};

/// A mock reader/writer/seeker that always fails with an I/O error to cover defensive error paths.
struct FailingIo;

impl Read for FailingIo {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("injected read error"))
    }
}

impl Write for FailingIo {
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("injected write error"))
    }
    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("injected flush error"))
    }
}

impl Seek for FailingIo {
    fn seek(&mut self, _pos: SeekFrom) -> io::Result<u64> {
        Err(io::Error::other("injected seek error"))
    }
}

fn sample_specfile() -> SpecFile {
    let mut sf = SpecFile::new();
    sf.set_manufacturer("TestMfg");
    sf.set_instrument_model("TestMod");
    sf.set_instrument_id("T-1");
    let mut cal = EnergyCalibration::new();
    cal.set_polynomial(64, &[0.0, 10.0], &[]).unwrap();
    let cal = Arc::new(cal);

    let mut m = Measurement::new();
    m.set_detector_name("Det1");
    m.set_sample_number(1);
    m.set_title("Sample 1");
    m.set_source_type(SourceType::Foreground);
    m.set_remarks(vec!["Basic remark".to_owned()]);
    m.set_start_time(TimePoint::from_micros(1_680_000_000_000_000));
    let loc = LocationState {
        state_type: StateType::Instrument,
        speed: 3.5,
        geo_location: Some(Arc::new(GeographicPoint {
            latitude: 37.68,
            longitude: -121.70,
            ..GeographicPoint::default()
        })),
        ..LocationState::default()
    };
    m.set_position(
        -121.70,
        37.68,
        TimePoint::from_micros(1_680_000_000_000_000),
    );
    let _ = loc;
    m.set_gamma_counts(
        Some(Arc::new((0..64).map(|i| (i + 1) as f64).collect())),
        50.0,
        52.0,
    );
    m.set_energy_calibration(cal).unwrap();
    sf.add_measurement(m, true).unwrap();
    sf
}

#[test]
fn test_calp_higher_orders_and_all_parse_errors() {
    // Valid 5th-order polynomial + deviation pairs CALp
    let valid_poly = concat!(
        "CALp File\n",
        "Detector Name: Poly5Det\n",
        "Offset: 1.0\n",
        "Gain: 10.0\n",
        "2nd Order: 0.01\n",
        "3rd Order: 0.00001\n",
        "4th Order: 0.0\n",
        "5th Order: 0.0\n",
        "Deviation Pairs: 2\n",
        "60.0 -2.0\n",
        "661.7 1.5\n",
    );
    let (cal, det) =
        energy_cal_from_calp_file(&mut Cursor::new(valid_poly.as_bytes()), 64).unwrap();
    assert_eq!(det, "Poly5Det");
    assert_eq!(cal.deviation_pairs().len(), 2);

    // Valid FRF 4th-order CALp
    let valid_frf = concat!(
        "CALp File\n",
        "Detector Name: FrfDet\n",
        "FRF Offset: 0.5\n",
        "FRF Gain: 640.0\n",
        "FRF 2nd Order: 5.0\n",
        "FRF 3rd Order: 0.1\n",
        "FRF 4th Order: 0.0\n",
    );
    let (fcal, fdet) =
        energy_cal_from_calp_file(&mut Cursor::new(valid_frf.as_bytes()), 64).unwrap();
    assert_eq!(fdet, "FrfDet");
    assert_eq!(fcal.num_channels(), 64);

    // Every CALp error branch
    let bad_calps = [
        "",
        "NotCalp\n",
        "CALp File\nOffset: bad\n",
        "CALp File\nGain: bad\n",
        "CALp File\n2nd Order: bad\n",
        "CALp File\n3rd Order: bad\n",
        "CALp File\n4th Order: bad\n",
        "CALp File\n5th Order: bad\n",
        "CALp File\nFRF Offset: bad\n",
        "CALp File\nFRF Gain: bad\n",
        "CALp File\nFRF 2nd Order: bad\n",
        "CALp File\nFRF 3rd Order: bad\n",
        "CALp File\nFRF 4th Order: bad\n",
        "CALp File\nDeviation Pairs: bad\n",
        "CALp File\nDeviation Pairs: 2\n60.0 -2.0\n",
        "CALp File\nDeviation Pairs: 1\n60.0\n",
        "CALp File\nExact Energies: bad\n",
        "CALp File\nExact Energies: 3\n0.0\n",
    ];
    for bad in bad_calps {
        assert!(
            energy_cal_from_calp_file(&mut Cursor::new(bad.as_bytes()), 64).is_err(),
            "expected error for CALp: {bad:?}"
        );
    }

    // Failing writer on write_calp_file
    assert!(write_calp_file(&mut FailingIo, &cal, "Det").is_err());
}

#[test]
fn test_failing_io_streams_across_all_loaders_and_writers() {
    let sf = sample_specfile();
    let samples = sf.sample_numbers().clone();
    let dets: BTreeSet<i32> = sf.detector_numbers().iter().copied().collect();

    // Every writer should cleanly return Err/false on a failing Write stream (never panic!)
    for fmt in [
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
        #[cfg(feature = "uri-spectra")]
        SaveSpectrumAsType::Uri,
    ] {
        assert!(
            sf.write(&mut FailingIo, &samples, &dets, fmt).is_err(),
            "expected write failure for {fmt:?}"
        );
    }

    // Every stream loader should cleanly return false on FailingIo (never panic!)
    let mut rsf = SpecFile::new();
    assert!(!rsf.load_from_n42(&mut FailingIo));
    assert!(!rsf.load_from_pcf(&mut FailingIo));
    assert!(!rsf.load_from_asc(&mut FailingIo));
    assert!(!rsf.load_from_txt_or_csv(&mut FailingIo));
    assert!(!rsf.load_from_gr135_txt(&mut FailingIo));
    assert!(!rsf.load_from_srpm210_csv(&mut FailingIo));
    assert!(!rsf.load_from_radassist_csv(&mut FailingIo));
    assert!(!rsf.load_from_d3s_raw(&mut FailingIo));
    assert!(!rsf.load_from_chn(&mut FailingIo));
    assert!(!rsf.load_from_binary_spc(&mut FailingIo));
    assert!(!rsf.load_from_iaea_spc(&mut FailingIo));
    assert!(!rsf.load_from_aspect_spc(&mut FailingIo));
    assert!(!rsf.load_from_binary_exploranium(&mut FailingIo));
    assert!(!rsf.load_from_iaea(&mut FailingIo));
    assert!(!rsf.load_from_cnf(&mut FailingIo));
    assert!(!rsf.load_from_tka(&mut FailingIo));
    assert!(!rsf.load_from_aram(&mut FailingIo));
    assert!(!rsf.load_from_amptek_mca(&mut FailingIo));
    assert!(!rsf.load_from_mpa(&mut FailingIo));
    assert!(!rsf.load_from_phd(&mut FailingIo));
    assert!(!rsf.load_from_lzs(&mut FailingIo));
    assert!(!rsf.load_from_tracs_mps(&mut FailingIo));
    assert!(!rsf.load_from_spectroscopic_daily_file(&mut FailingIo));
    assert!(!rsf.load_from_ortec_listmode(&mut FailingIo));
    assert!(!rsf.load_from_multiact(&mut FailingIo));
    assert!(!rsf.load_from_radiacode(&mut FailingIo));
    assert!(!rsf.load_from_radiacode_spectrogram(&mut FailingIo));
    assert!(!rsf.load_from_xml_scan_data(&mut FailingIo));
    assert!(!rsf.load_from_caen_gxml(&mut FailingIo));
    assert!(!rsf.load_from_spectraline_spe(&mut FailingIo));
    assert!(!rsf.load_from_spectraline_spex(&mut FailingIo));
    assert!(!rsf.load_from_spectraline_spef(&mut FailingIo));
    assert!(!rsf.load_from_spectraline_sps(&mut FailingIo));
    assert!(!rsf.load_from_spectraline_iec(&mut FailingIo));
    #[cfg(feature = "uri-spectra")]
    assert!(!rsf.load_from_uri(&mut FailingIo));

    // Missing file path across every ParserType variant
    for pt in [
        ParserType::N42_2006,
        ParserType::N42_2012,
        ParserType::Spc,
        ParserType::Exploranium,
        ParserType::Pcf,
        ParserType::Chn,
        ParserType::SpeIaea,
        ParserType::TxtOrCsv,
        ParserType::Cnf,
        ParserType::TracsMps,
        ParserType::Aram,
        ParserType::SPMDailyFile,
        ParserType::AmptekMca,
        ParserType::MicroRaider,
        ParserType::RadiaCode,
        ParserType::SpectraLine,
        ParserType::OrtecListMode,
        ParserType::Tka,
        ParserType::MultiAct,
        ParserType::Phd,
        ParserType::Lzs,
        ParserType::ScanDataXml,
        ParserType::Json,
        ParserType::CaenHexagonGXml,
        ParserType::AspectSpc,
        ParserType::Asc,
        #[cfg(feature = "uri-spectra")]
        ParserType::Uri,
        ParserType::Mpa,
        ParserType::Auto,
    ] {
        assert!(!rsf.load_file("/nonexistent/path/to/file.bin", pt, ""));
    }
}

#[test]
fn test_xml_dom_helpers_and_derived_variants_and_write_txt() {
    // XmlNode construction, escaping, unescaping, serialization, case-insensitive lookups
    let mut root = XmlNode::new("ns:Root");
    root.add_attr("id", "a\"b&c<d>");
    let mut child = XmlNode::with_value("ns:Child", "hello & <world> > '1'");
    child.add_attr("Key", "Val");
    root.append_child(child);
    root.prepend_child(XmlNode::with_value("First", "v0"));
    assert_eq!(root.local_name(), "Root");
    assert_eq!(root.namespace_prefix(), "ns:");
    assert!(root.name_eq("ns:Root"));
    assert!(root.name_ieq("NS:ROOT"));
    let mut xml_str = String::new();
    root.write_xml(&mut xml_str, Some(0));
    let mut xml_compact = String::new();
    root.write_xml(&mut xml_compact, None);
    let parsed = parse_xml(xml_str.as_bytes()).unwrap();
    assert_eq!(parsed.first_attr("id"), Some("a\"b&c<d>"));
    assert_eq!(parsed.first_iattr("ID"), Some("a\"b&c<d>"));
    let ch_node = parsed.first_node_nso("Child", "ns:", true).unwrap();
    assert!(ch_node.value_eq("hello & <world> > '1'"));
    assert!(ch_node.value_ieq("HELLO & <WORLD> > '1'"));
    assert_eq!(parsed.children_inamed("ns:child").count(), 1);
    assert_eq!(parsed.children_named_nso("Child", "ns:", true).count(), 1);
    assert_eq!(parsed.children_named_nso("child", "ns:", false).count(), 1);
    assert_eq!(
        unescape_xml(b"&amp;&lt;&gt;&quot;&apos;&#65;&#x42;&unknown;"),
        "&<>\"'AB&unknown;"
    );
    let mut esc = String::new();
    escape_xml_text("a&b<c>d", &mut esc);
    assert_eq!(esc, "a&amp;b&lt;c&gt;d");
    esc.clear();
    escape_xml_attr("a\"b&c<d>", &mut esc);
    assert_eq!(esc, "a&quot;b&amp;c&lt;d&gt;");

    // Measurement::write_txt & Measurement::write_csv direct calls
    let sf = sample_specfile();
    let m = sf.measurement_at_index(0).unwrap();
    let mut txt_out = Vec::new();
    assert!(m.write_txt(&mut txt_out));
    assert!(String::from_utf8_lossy(&txt_out).contains("Survey 1"));
    let mut csv_out = Vec::new();
    assert!(m.write_csv(&mut csv_out));
    assert!(String::from_utf8_lossy(&csv_out).contains("Energy, Data"));

    // keep_derived_data_variant on a SpecFile loaded from N42-2012 containing both derived & non-derived
    let n42 = r#"<?xml version="1.0"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadDetectorInformation id="d1"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <EnergyCalibration id="c1"><CoefficientValues>0 10</CoefficientValues></EnergyCalibration>
  <RadMeasurement id="m1">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum radDetectorInformationReference="d1" energyCalibrationReference="c1">
      <LiveTimeDuration>PT9S</LiveTimeDuration>
      <ChannelData>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16</ChannelData>
    </Spectrum>
  </RadMeasurement>
  <DerivedData id="dd1">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum radDetectorInformationReference="d1" energyCalibrationReference="c1">
      <LiveTimeDuration>PT9S</LiveTimeDuration>
      <ChannelData>2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2</ChannelData>
    </Spectrum>
  </DerivedData>
</RadInstrumentData>"#;
    let mut sf_d = SpecFile::new();
    assert!(sf_d.load_from_n42(&mut Cursor::new(n42.as_bytes())));
    assert!(sf_d.contains_derived_data());
    assert!(sf_d.contains_non_derived_data());
    let mut sf_keep_non = sf_d.clone();
    assert_eq!(
        sf_keep_non
            .keep_derived_data_variant(DerivedVariantToKeep::NonDerived)
            .unwrap(),
        1
    );
    let mut sf_keep_der = sf_d.clone();
    assert_eq!(
        sf_keep_der
            .keep_derived_data_variant(DerivedVariantToKeep::Derived)
            .unwrap(),
        1
    );
    assert_ne!(
        sf_keep_der
            .measurement_at_index(0)
            .unwrap()
            .derived_data_properties()
            & derived_data_properties::IS_DERIVED,
        0
    );
}

#[test]
fn test_load_from_bytes_and_f64_serde_roundtrip() {
    use specutils::spec_file::{
        DetectorAnalysis, DetectorAnalysisResult, MultimediaData, MultimediaEncodingType,
    };

    let sf = sample_specfile();
    let samples = sf.sample_numbers().clone();
    let dets: BTreeSet<i32> = sf.detector_numbers().iter().copied().collect();

    // Roundtrip through N42-2012, IAEA SPE, CHN, and CSV via load_from_bytes
    for (fmt, hint) in [
        (SaveSpectrumAsType::N42_2012, "sample.n42"),
        (SaveSpectrumAsType::SpeIaea, "sample.spe"),
        (SaveSpectrumAsType::Chn, "sample.chn"),
        (SaveSpectrumAsType::Csv, "sample.csv"),
    ] {
        let mut buf = Vec::new();
        sf.write(&mut buf, &samples, &dets, fmt).unwrap();

        let mut loaded = SpecFile::new();
        assert!(
            loaded.load_from_bytes(&buf, ParserType::Auto, hint),
            "load_from_bytes failed for {fmt:?}"
        );
        assert_eq!(loaded.num_measurements(), 1);
        assert_eq!(loaded.measurement_at_index(0).unwrap().num_gamma_channels(), 64);
    }

    // Empty / invalid bytes cleanly return false
    let mut empty_sf = SpecFile::new();
    assert!(!empty_sf.load_from_bytes(&[], ParserType::Auto, "empty.n42"));
    assert!(!empty_sf.load_from_bytes(b"not a spectrum file", ParserType::Auto, "bad.bin"));

    // Verify f64 precision above 2^24 (~16.77M) counts per channel
    let exact_high_count = 20_000_001.0_f64;
    let mut m = Measurement::new();
    m.set_gamma_counts(Some(Arc::new(vec![exact_high_count, 20_000_002.0])), 10.0, 10.5);
    let counts = m.gamma_counts().unwrap();
    assert_eq!(counts[0], 20_000_001.0_f64);
    assert_eq!(counts[1], 20_000_002.0_f64);

    // Verify serde roundtrip on DetectorAnalysis, MultimediaData, TimePoint
    let analysis = DetectorAnalysis {
        algorithm_name: "TestRIID".to_owned(),
        algorithm_creator: "Vendor".to_owned(),
        algorithm_description: "Test".to_owned(),
        algorithm_result_description: "Cs-137".to_owned(),
        algorithm_component_versions: vec![("core".to_owned(), "1.2.3".to_owned())],
        remarks: vec!["ok".to_owned()],
        results: vec![DetectorAnalysisResult {
            nuclide: "Cs-137".to_owned(),
            nuclide_type: "Industrial".to_owned(),
            id_confidence: "High".to_owned(),
            activity: 1234.567890123,
            dose_rate: 0.42,
            ..DetectorAnalysisResult::default()
        }],
        ..DetectorAnalysis::default()
    };
    let json = serde_json::to_string(&analysis).unwrap();
    let decoded: DetectorAnalysis = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, analysis);

    let media = MultimediaData {
        data_encoding: MultimediaEncodingType::BinaryBase64,
        mime_type: "image/png".to_owned(),
        descriptions: "sample photo".to_owned(),
        capture_start_time: TimePoint::from_micros(1_680_000_000_000_000),
        data: vec![0x89, 0x50, 0x4E, 0x47],
        ..MultimediaData::default()
    };
    let mjson = serde_json::to_string(&media).unwrap();
    let mdecoded: MultimediaData = serde_json::from_str(&mjson).unwrap();
    assert_eq!(mdecoded, media);
}
