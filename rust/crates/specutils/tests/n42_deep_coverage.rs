#![allow(clippy::unwrap_used)]

//! Deep coverage integration tests for ANSI N42.42-2006 & N42.42-2012 decoding,
//! encoding, analysis results, multimedia, calibration, and helper paths.

use std::io::{Cursor, Write};
use std::sync::Arc;

use specutils::date_time::{DateParseEndianType, TimePoint, time_from_str};
use specutils::energy_calibration::{EnergyCalType, EnergyCalibration};
use specutils::spec_file::SpecFile;
use specutils::spec_file::analysis::{
    DetectorAnalysis, DetectorAnalysisResult, MultimediaData, MultimediaEncodingType,
};
use specutils::spec_file::enums::{
    DetectorType, OccupancyStatus, QualityStatus, SourceType, cleanup_flags,
    derived_data_properties, detector_type_to_string,
};
use specutils::spec_file::measurement::Measurement;
use specutils::spec_file::n42::{
    add_analysis_results_to_2012_n42, convert_n42_utf16_xml_to_utf8, is_candidate_n42_file,
    rsi_portal_xml_to_n42_hack, set_analysis_info_from_n42,
};
use specutils::xml_dom::{XmlNode, parse_xml};

/// Pads an N42 XML string to at least 540 bytes so `is_candidate_n42_file` accepts it.
fn pad_n42(xml: &str) -> Vec<u8> {
    let mut s = xml.to_owned();
    if s.len() < 540 {
        let pad_len = 540 - s.len();
        s.push_str("\n<!-- ");
        for _ in 0..pad_len {
            s.push('p');
        }
        s.push_str(" -->\n");
    }
    s.into_bytes()
}

/// Generates `n` space-separated channel counts.
fn counts_str(n: usize, base: usize) -> String {
    (0..n)
        .map(|i| ((i + base) % 50 + 1).to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Encodes ASCII bytes as UTF-16LE with BOM.
fn to_utf16le(ascii: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ascii.len() * 2 + 2);
    out.push(0xFF);
    out.push(0xFE);
    for &b in ascii {
        out.push(b);
        out.push(0);
    }
    out
}

/// A writer that fails after `limit` bytes have been written.
struct FailAfterWriter {
    remaining: usize,
}

impl Write for FailAfterWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.remaining == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "simulated write failure",
            ));
        }
        let n = buf.len().min(self.remaining);
        self.remaining -= n;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn minimal_2012_xml(extra_body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42" n42DocUUID="11111111-2222-3333-4444-555555555555">
  <RadInstrumentInformation id="InstInfo1">
    <RadInstrumentManufacturerName>TestMfr</RadInstrumentManufacturerName>
    <RadInstrumentModelName>TestModel</RadInstrumentModelName>
    <RadInstrumentClassCode>Radionuclide Identifier</RadInstrumentClassCode>
  </RadInstrumentInformation>
  <RadDetectorInformation id="DetA">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>NaI</RadDetectorKindCode>
  </RadDetectorInformation>
  <EnergyCalibration id="Cal1">
    <CoefficientValues>0 3.0 0.0</CoefficientValues>
  </EnergyCalibration>
  {extra_body}
</RadInstrumentData>"#
    )
}

fn minimal_2006_xml(extra_body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<N42InstrumentData xmlns="http://physics.nist.gov/Divisions/Div846/Gp4/ANSIN4242/2005/ANSIN4242" xmlns:dndons="http://www.DNDO.gov/N42Schema/2006/DNDOSchema" xmlns:sym="sym" xmlns:ray="ray" xmlns:Nucsafe="Nucsafe" xmlns:Canberra="Canberra" xmlns:dndoarns="dndoarns">
  {extra_body}
</N42InstrumentData>"#
    )
}

// ============================================================================
// 1. n42/mod.rs: UTF-16, RSI portal, load_n42_from_data, load_from_n42_document,
//    load_from_n42 failure rewind, HPRDS 2-meas & >10-meas merging/filtering
// ============================================================================

#[test]
fn mod_utf16_rsi_and_data_entry_points() {
    // is_candidate_n42_file edge cases
    assert!(!is_candidate_n42_file(b"short"));
    let mut nul_heavy = vec![0u8; 20];
    nul_heavy.extend_from_slice(&[b'A'; 500]);
    assert!(!is_candidate_n42_file(&nul_heavy));
    assert!(!is_candidate_n42_file(&[b'X'; 600]));

    // convert_n42_utf16_xml_to_utf8:
    // Case 1: >= 32 alternations in 0..64, but < 480 in 0..512 -> leaves unchanged
    let mut partial_u16 = to_utf16le(&[b'A'; 40]);
    partial_u16.extend_from_slice(&[b'B'; 500]);
    let orig_len = partial_u16.len();
    convert_n42_utf16_xml_to_utf8(&mut partial_u16);
    assert_eq!(partial_u16.len(), orig_len);

    // Case 2: >= 480 alternations in 0..512, but no '<' in first 128 bytes -> leaves unchanged
    let mut no_lt_u16 = to_utf16le(&[b'A'; 300]);
    let orig_len2 = no_lt_u16.len();
    convert_n42_utf16_xml_to_utf8(&mut no_lt_u16);
    assert_eq!(no_lt_u16.len(), orig_len2);

    // Case 3: Valid UTF-16LE N42-2012 loaded via load_n42_from_data
    let counts = counts_str(16, 1);
    let xml = minimal_2012_xml(&format!(
        r#"<RadMeasurement id="Sample1">
          <MeasurementClassCode>Foreground</MeasurementClassCode>
          <StartDateTime>2020-05-01T12:00:00Z</StartDateTime>
          <RealTimeDuration>PT10S</RealTimeDuration>
          <Spectrum id="Sample1Det0Spectrum" radDetectorInformationReference="DetA" energyCalibrationReference="Cal1">
            <LiveTimeDuration>PT9.5S</LiveTimeDuration>
            <ChannelData>{counts}</ChannelData>
          </Spectrum>
        </RadMeasurement>"#
    ));
    let padded = pad_n42(&xml);
    let utf16_bytes = to_utf16le(&padded);
    let mut sf = SpecFile::new();
    assert!(sf.load_n42_from_data(&utf16_bytes));
    assert_eq!(sf.num_measurements(), 1);

    // Non-UTF16/non-RSI with trailing NUL bytes through load_n42_from_data
    let mut with_nuls = padded.clone();
    with_nuls.extend_from_slice(&[0, 0, 0, 0]);
    let mut sf2 = SpecFile::new();
    assert!(sf2.load_n42_from_data(&with_nuls));
    assert_eq!(sf2.num_measurements(), 1);

    // Non-candidate data through load_n42_from_data
    let mut sf_fail = SpecFile::new();
    assert!(!sf_fail.load_n42_from_data(b"not an n42 file"));

    // Candidate data with malformed XML
    let bad_xml = pad_n42("<RadInstrumentData><UnclosedTag></RadInstrumentData>");
    assert!(!sf_fail.load_n42_from_data(&bad_xml));

    // Candidate valid XML with no measurements (fails load_from_n42_documents)
    let empty_doc = pad_n42(
        r#"<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42"></RadInstrumentData>"#,
    );
    assert!(!sf_fail.load_n42_from_data(&empty_doc));

    // load_from_n42 rewind on failure
    let mut cur = Cursor::new(bad_xml);
    assert!(!sf_fail.load_from_n42(&mut cur));
    assert_eq!(cur.position(), 0);

    // rsi_portal_xml_to_n42_hack edge cases:
    // Missing <n42:RadInstrumentData>
    let mut rsi_no_rad = b"<MessageEnvelope>".to_vec();
    rsi_no_rad.extend_from_slice(&[b' '; 1100]);
    rsi_no_rad.extend_from_slice(b"</MessageEnvelope>");
    assert!(!rsi_portal_xml_to_n42_hack(&mut rsi_no_rad));

    // Missing closing </n42:RadInstrumentData>
    let mut rsi_no_end = b"<MessageEnvelope><n42:RadInstrumentData>".to_vec();
    rsi_no_end.extend_from_slice(&[b' '; 1100]);
    rsi_no_end.extend_from_slice(b"</MessageEnvelope>");
    assert!(!rsi_portal_xml_to_n42_hack(&mut rsi_no_end));

    // Valid RSI portal envelope >= 1024 bytes loaded via load_n42_from_data
    let rsi_inner = format!(
        r#"<MessageEnvelope xmlns:n42="http://physics.nist.gov/N42/2011/N42">
<Header>RSI Portal Envelope Padding {pad}</Header>
<n42:RadInstrumentData>
  <n42:RadInstrumentInformation id="InstInfo1">
    <n42:RadInstrumentManufacturerName>RSI</n42:RadInstrumentManufacturerName>
    <n42:RadInstrumentModelName>RS-701</n42:RadInstrumentModelName>
    <n42:RadInstrumentClassCode>Spectroscopic Portal Monitor</n42:RadInstrumentClassCode>
  </n42:RadInstrumentInformation>
  <n42:RadDetectorInformation id="Det1">
    <n42:RadDetectorCategoryCode>Gamma</n42:RadDetectorCategoryCode>
    <n42:RadDetectorKindCode>NaI</n42:RadDetectorKindCode>
  </n42:RadDetectorInformation>
  <n42:EnergyCalibration id="Cal1">
    <n42:CoefficientValues>0 3.0 0.0</n42:CoefficientValues>
  </n42:EnergyCalibration>
  <n42:RadMeasurement id="Sample1">
    <n42:MeasurementClassCode>Foreground</n42:MeasurementClassCode>
    <n42:StartDateTime>2021-01-01T00:00:00Z</n42:StartDateTime>
    <n42:RealTimeDuration>PT5S</n42:RealTimeDuration>
    <n42:Spectrum id="Sample1Det0Spectrum" radDetectorInformationReference="Det1" energyCalibrationReference="Cal1">
      <n42:LiveTimeDuration>PT4.8S</n42:LiveTimeDuration>
      <n42:ChannelData>{counts}</n42:ChannelData>
    </n42:Spectrum>
  </n42:RadMeasurement>
</n42:RadInstrumentData>
</MessageEnvelope>"#,
        pad = "X".repeat(250),
        counts = counts,
    );
    assert!(rsi_inner.len() >= 1024);
    let mut sf_rsi = SpecFile::new();
    assert!(sf_rsi.load_n42_from_data(rsi_inner.as_bytes()));
    assert_eq!(sf_rsi.manufacturer(), "RSI");
    assert_eq!(sf_rsi.num_measurements(), 1);

    // load_from_n42_document directly with XmlNode (valid + empty name)
    let node = parse_xml(xml.as_bytes()).unwrap();
    let mut sf_doc = SpecFile::new();
    assert!(sf_doc.load_from_n42_document(&node));
    assert_eq!(sf_doc.num_measurements(), 1);

    let empty_name_node = XmlNode::new("");
    assert!(!sf_doc.load_from_n42_document(&empty_name_node));
}

#[test]
fn mod_hprds_event_documents() {
    let counts = counts_str(16, 2);

    // 1) <Event> without <N42InstrumentData> -> fails
    let bad_event = pad_n42("<Event><ThisDataFormat>HPRDS</ThisDataFormat></Event>");
    let mut sf = SpecFile::new();
    assert!(!sf.load_n42_from_data(&bad_event));

    // 2) <Event> without HPRDS format -> succeeds without HPRDS post-processing
    let non_hprds = pad_n42(&format!(
        r#"<Event>
  <ThisDataFormat>OtherFormat</ThisDataFormat>
  <N42InstrumentData>
    <Measurement>
      <DetectorData>
        <StartTime>2020-01-01T10:00:00Z</StartTime>
        <SampleRealTime>PT10S</SampleRealTime>
        <DetectorMeasurement Detector="Sys1">
          <SpectrumMeasurement>
            <Spectrum Detector="DetA" Type="PHA">
              <RealTime>PT10S</RealTime>
              <LiveTime>PT9S</LiveTime>
              <ChannelData>{counts}</ChannelData>
            </Spectrum>
          </SpectrumMeasurement>
        </DetectorMeasurement>
      </DetectorData>
    </Measurement>
  </N42InstrumentData>
</Event>"#
    ));
    assert!(sf.load_n42_from_data(&non_hprds));
    assert_eq!(sf.num_measurements(), 1);

    // 3) HPRDS <Event> with 2 measurements (Gamma + Neutron), neutron first AND gamma first
    for neutron_first in [false, true] {
        let gamma_spec = format!(
            r#"<Spectrum Detector="D_G" Type="PHA" SampleNumber="1">
              <DetectorType>Gamma NaI</DetectorType>
              <StartTime>2020-02-02T10:00:00Z</StartTime>
              <RealTime>PT10S</RealTime>
              <LiveTime>PT9.5S</LiveTime>
              <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
              <ChannelData>{counts}</ChannelData>
            </Spectrum>"#
        );
        let neut_spec = r#"<Spectrum Detector="D_N" Type="Neutron" SampleNumber="1">
              <DetectorType>Neutron He3</DetectorType>
              <StartTime>2020-02-02T10:00:00Z</StartTime>
              <RealTime>PT12S</RealTime>
              <LiveTime>PT12S</LiveTime>
              <ChannelData>42</ChannelData>
            </Spectrum>"#;
        let (first, second) = if neutron_first {
            (neut_spec, gamma_spec.as_str())
        } else {
            (gamma_spec.as_str(), neut_spec)
        };
        let hprds2 = pad_n42(&format!(
            r#"<Event>
  <ThisDataFormat>HPRDS v1</ThisDataFormat>
  <EventCategory>Alarm</EventCategory>
  <EventType>GammaNeutron</EventType>
  <EventCode>101</EventCode>
  <EventNumber>77</EventNumber>
  <N42InstrumentData>
    <InstrumentInformation>
      <Manufacturer>HPRDSCorp</Manufacturer>
      <InstrumentModel>ModelH</InstrumentModel>
    </InstrumentInformation>
    <Measurement>
      <DetectorData>
        <StartTime>2020-02-02T10:00:00Z</StartTime>
        <SampleRealTime>PT10S</SampleRealTime>
        <DetectorMeasurement Detector="HPRDS">
          <SpectrumMeasurement>
            {first}
            {second}
          </SpectrumMeasurement>
        </DetectorMeasurement>
      </DetectorData>
    </Measurement>
  </N42InstrumentData>
</Event>"#
        ));
        let mut sf2 = SpecFile::new();
        assert!(sf2.load_n42_from_data(&hprds2));
        assert_eq!(sf2.num_measurements(), 1);
        assert!(sf2.contained_neutron());
        assert!((sf2.neutron_counts_sum() - 42.0).abs() < 1e-4);
        assert!(sf2.remarks().iter().any(|r| r == "Event Category Alarm"));
        assert!(sf2.remarks().iter().any(|r| r == "Event Number 77"));
    }

    // 4) HPRDS <Event> with > 10 measurements: Background + "count" remarks + non-keepers +
    //    same-timestamp gamma + neutron + GMTube (in separate DetectorData blocks so 2006 decode
    //    keeps them distinct until HPRDS post-processing merges them), plus DNDORadiationMeasurement removal
    let mut det_data_blocks = String::new();
    // 3 keepers at t0: gamma, neutron, GMTube (Background)
    det_data_blocks.push_str(&format!(
        r#"<DetectorData>
        <StartTime>2020-03-01T10:00:00Z</StartTime>
        <SampleRealTime>PT5S</SampleRealTime>
        <Spectrum Detector="gamma" Type="PHA">
          <SourceType>Background</SourceType>
          <RealTime>PT5S</RealTime><LiveTime>PT4.9S</LiveTime>
          <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
          <ChannelData>{counts}</ChannelData>
        </Spectrum>
      </DetectorData>
      <DetectorData>
        <StartTime>2020-03-01T10:00:00Z</StartTime>
        <SampleRealTime>PT5S</SampleRealTime>
        <Spectrum Detector="neutron" Type="Neutron">
          <SourceType>Background</SourceType>
          <RealTime>PT5S</RealTime><LiveTime>PT5S</LiveTime>
          <ChannelData>15</ChannelData>
        </Spectrum>
      </DetectorData>
      <DetectorData>
        <StartTime>2020-03-01T10:00:00Z</StartTime>
        <SampleRealTime>PT5S</SampleRealTime>
        <Spectrum Detector="GMTube" Type="Neutron">
          <SourceType>Background</SourceType>
          <RealTime>PT5S</RealTime><LiveTime>PT5S</LiveTime>
          <ChannelData>3</ChannelData>
        </Spectrum>
      </DetectorData>"#
    ));
    // 3 keepers at t1: gamma, neutron, GMTube (remark contains "count")
    det_data_blocks.push_str(&format!(
        r#"<DetectorData>
        <StartTime>2020-03-01T10:01:00Z</StartTime>
        <SampleRealTime>PT5S</SampleRealTime>
        <Spectrum Detector="gamma" Type="PHA">
          <Remark>Foreground count spectrum</Remark>
          <RealTime>PT5S</RealTime><LiveTime>PT4.9S</LiveTime>
          <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
          <ChannelData>{counts}</ChannelData>
        </Spectrum>
      </DetectorData>
      <DetectorData>
        <StartTime>2020-03-01T10:01:00Z</StartTime>
        <SampleRealTime>PT5S</SampleRealTime>
        <Spectrum Detector="neutron" Type="Neutron">
          <Remark>Foreground count neutron</Remark>
          <RealTime>PT5S</RealTime><LiveTime>PT5S</LiveTime>
          <ChannelData>25</ChannelData>
        </Spectrum>
      </DetectorData>
      <DetectorData>
        <StartTime>2020-03-01T10:01:00Z</StartTime>
        <SampleRealTime>PT5S</SampleRealTime>
        <Spectrum Detector="GMTube" Type="Neutron">
          <Remark>Foreground count gm</Remark>
          <RealTime>PT5S</RealTime><LiveTime>PT5S</LiveTime>
          <ChannelData>4</ChannelData>
        </Spectrum>
      </DetectorData>"#
    ));
    // 10 non-keeper measurements at t2..t11 using two extra gamma detector names ("gamm2", "gamm3")
    // so ngammadet (3) != nneutdet (2) and cleanup_after_load does not pre-merge neutron/GMTube
    for k in 2..12 {
        let gdet = if k % 2 == 0 { "gamm2" } else { "gamm3" };
        det_data_blocks.push_str(&format!(
            r#"<DetectorData>
        <StartTime>2020-03-01T10:{k:02}:00Z</StartTime>
        <SampleRealTime>PT1S</SampleRealTime>
        <Spectrum Detector="{gdet}" Type="PHA">
          <Remark>Transient slice {k}</Remark>
          <RealTime>PT1S</RealTime><LiveTime>PT0.9S</LiveTime>
          <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
          <ChannelData>{counts}</ChannelData>
        </Spectrum>
      </DetectorData>"#
        ));
    }

    let hprds_many = pad_n42(&format!(
        r#"<Event>
  <ThisDataFormat>HPRDS</ThisDataFormat>
  <EventCategory>Search</EventCategory>
  <N42InstrumentData>
    <Remark>DNDORadiationMeasurement should be stripped</Remark>
    <Remark>Keep this file remark</Remark>
    <Measurement>
      {det_data_blocks}
    </Measurement>
  </N42InstrumentData>
</Event>"#
    ));
    let mut sf_many = SpecFile::new();
    assert!(sf_many.load_n42_from_data(&hprds_many));
    // After filtering & merging neutron + GMTube into gamma for the 2 timestamps -> 2 measurements
    assert_eq!(sf_many.num_measurements(), 2);
    assert!(sf_many.contained_neutron());
    assert!(
        (sf_many.neutron_counts_sum() - 40.0).abs() < 1e-4,
        "neutron_counts_sum was {}",
        sf_many.neutron_counts_sum()
    );
    assert!(
        !sf_many
            .remarks()
            .iter()
            .any(|r| r.contains("DNDORadiationMeasurement"))
    );
    assert!(
        sf_many
            .remarks()
            .iter()
            .any(|r| r == "Keep this file remark")
    );
}

// ============================================================================
// 2. n42/analysis.rs: RadSeeker parent <Algorithm>, all activity units,
//    DoseAnalysisResults total-only, public set_analysis_info_from_n42,
//    add_analysis_results_to_2012_n42
// ============================================================================

#[test]
fn analysis_radseeker_units_and_roundtrip() {
    let counts = counts_str(16, 3);

    // RadSeeker-style XML inside an N42-2006 document with <RadiationDataAnalysis> + sibling <Algorithm>
    let radseeker_2006 = pad_n42(&format!(
        r#"<RootWrapper>
  <N42InstrumentData>
    <Measurement>
      <DetectorData>
        <StartTime>2022-04-01T08:00:00Z</StartTime>
        <Spectrum Detector="DetRS" SpectrumID="SpecRS1" Type="PHA">
          <RealTime>PT20S</RealTime>
          <LiveTime>PT19S</LiveTime>
          <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
          <ChannelData>{counts}</ChannelData>
        </Spectrum>
      </DetectorData>
    </Measurement>
  </N42InstrumentData>
  <AnalysisResults>
    <Algorithm>
      <AlgorithmName>RadSeekerAlgo</AlgorithmName>
      <AlgorithmVersion>3.1</AlgorithmVersion>
      <AlgorithmVendor>Smiths</AlgorithmVendor>
      <FirmwareVersion>FW-1.2</FirmwareVersion>
      <SoftwareVersion>SW-4.5</SoftwareVersion>
      <Parameters ParameterName="Threshold" ParameterValue="3.5"/>
      <Parameters ParameterName="Mode" ParameterValue="High"/>
    </Algorithm>
    <RadiationDataAnalysis>
      <SpectrumID>SpecRS1</SpectrumID>
      <Remark></Remark>
      <Remark>Analysis note</Remark>
      <AnalysisAlgorithmVersion>
        <AnalysisAlgorithmComponentVersion>2.0</AnalysisAlgorithmComponentVersion>
      </AnalysisAlgorithmVersion>
      <AnalysisAlgorithmVersion>
        <AnalysisAlgorithmComponentName>EmptyVer</AnalysisAlgorithmComponentName>
        <AnalysisAlgorithmComponentVersion></AnalysisAlgorithmComponentVersion>
      </AnalysisAlgorithmVersion>
      <Nuclide>
        <NuclideName>Cs-137</NuclideName>
        <NuclideIDConfidenceIndication></NuclideIDConfidenceIndication>
        <NuclideIDConfidenceValue>95</NuclideIDConfidenceValue>
        <NuclideActivityValue units="milliBq">500</NuclideActivityValue>
        <NuclideExtension>
          <SampleRealTime>PT15S</SampleRealTime>
          <Detector>DetRS</Detector>
        </NuclideExtension>
      </Nuclide>
      <Nuclide>
        <NuclideName>Co-60</NuclideName>
        <NuclideActivityValue units="nBq">100</NuclideActivityValue>
        <NuclideExtension>
          <SampleRealTime></SampleRealTime>
        </NuclideExtension>
      </Nuclide>
      <Nuclide>
        <NuclideName>K-40</NuclideName>
        <NuclideActivityValue units="uCi">2.0</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>Am-241</NuclideName>
        <NuclideActivityValue units="MBq">1.0</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>Eu-152</NuclideName>
        <NuclideActivityValue units="mBq">10.0</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>Ba-133</NuclideName>
        <NuclideActivityValue units="Bq">25.0</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>Na-22</NuclideName>
        <NuclideActivityValue units="kBq">3.0</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>Th-232</NuclideName>
        <NuclideActivityValue units="GBq">0.5</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>U-235</NuclideName>
        <NuclideActivityValue units="unknownUnit">4.0</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <Remark>NameMissing</Remark>
      </Nuclide>
      <Nuclide/>
      <DoseAnalysisResults>
        <TotalDoseValue>12.5</TotalDoseValue>
      </DoseAnalysisResults>
      <DoseAnalysisResults/>
    </RadiationDataAnalysis>
  </AnalysisResults>
</RootWrapper>"#
    ));

    let mut sf = SpecFile::new();
    assert!(sf.load_n42_from_data(&radseeker_2006));
    let ana = sf.detectors_analysis().expect("analysis parsed");
    assert_eq!(ana.algorithm_name, "RadSeekerAlgo");
    assert_eq!(ana.algorithm_creator, "Smiths");
    assert!(
        ana.algorithm_description
            .contains("FirmwareVersion: FW-1.2")
    );
    assert!(
        ana.algorithm_description
            .contains("SoftwareVersion: SW-4.5")
    );
    assert!(ana.algorithm_description.contains("Threshold: 3.5"));
    assert!(ana.algorithm_description.contains("Mode: High"));
    // Cs-137 has confidence from fallback NuclideIDConfidenceValue
    assert_eq!(ana.results[0].nuclide, "Cs-137");
    assert_eq!(ana.results[0].id_confidence, "95");
    assert!((ana.results[0].activity - 0.5).abs() < 1e-4);
    assert!((ana.results[0].real_time - 15.0).abs() < 1e-4);
    assert_eq!(ana.results[0].detector, "DetRS");
    // DoseAnalysisResults with only TotalDoseValue sets dose_rate = total_dose
    let dose_res = ana.results.last().unwrap();
    assert!((dose_res.dose_rate - 12.5).abs() < 1e-4);

    // Direct public API call: set_analysis_info_from_n42 + add_analysis_results_to_2012_n42
    let mut direct_ana = DetectorAnalysis::new();
    direct_ana.remarks.push(String::new());
    direct_ana.remarks.push("Top remark".to_owned());
    direct_ana.algorithm_name.clear(); // tests empty algorithm_name path
    direct_ana.algorithm_creator = "CreatorX".to_owned();
    direct_ana.algorithm_description = "DescX".to_owned();
    direct_ana.algorithm_result_description = "Threat".to_owned();
    direct_ana.analysis_start_time = time_from_str(
        "2022-05-01T12:00:00Z",
        DateParseEndianType::MiddleEndianFirst,
    );
    direct_ana.analysis_computation_duration = 1.25;
    direct_ana
        .algorithm_component_versions
        .push((String::new(), "1.0".to_owned()));
    direct_ana
        .algorithm_component_versions
        .push(("Lib".to_owned(), "2.0".to_owned()));

    let mut r1 = DetectorAnalysisResult::new();
    r1.nuclide = "Cs-137".to_owned();
    r1.activity = 5000.0;
    r1.id_confidence = "High".to_owned();
    r1.nuclide_type = "Industrial".to_owned();
    r1.real_time = 60.0;
    r1.distance = 2500.0;
    r1.detector = "DetA".to_owned();
    r1.dose_rate = 0.75;
    r1.remark = "DoseAndNuc".to_owned();
    direct_ana.results.push(r1);

    let mut r2 = DetectorAnalysisResult::new();
    r2.dose_rate = f64::INFINITY; // hits format_sci_1_8_upper INF branch
    r2.real_time = 0.0;
    r2.distance = 0.0;
    direct_ana.results.push(r2);

    let mut root = XmlNode::new("RadInstrumentData");
    add_analysis_results_to_2012_n42(&direct_ana, &mut root);
    let ana_xml_node = root.first_node("AnalysisResults").unwrap();
    let mut parsed_back = DetectorAnalysis::new();
    set_analysis_info_from_n42(ana_xml_node, &mut parsed_back);
    assert_eq!(parsed_back.remarks, vec!["Top remark"]);
    assert_eq!(parsed_back.algorithm_component_versions.len(), 2);
    assert_eq!(parsed_back.algorithm_component_versions[0].0, "main");
    assert!(parsed_back.results.len() >= 2);
}

// ============================================================================
// 3. n42/decode_2012.rs & helpers.rs: Comprehensive N42-2012 quirks,
//    DetectorQuality, LocationState, GrossCounts, DoseRate, ExposureRate,
//    EnergyCalibration edge cases, identiFINDER 2010, Symetrica, SpirMobile,
//    Multimedia (UTF8/Hex/Base64), PCF tags, parse_c_percent_i
// ============================================================================

#[test]
fn decode_2012_comprehensive_quirks_and_roundtrip() {
    let counts = counts_str(16, 5);
    let det_type_str = detector_type_to_string(DetectorType::IdentiFinderLaBr3);

    // 1) Rich N42-2012 covering:
    // - Multiple RadInstrumentCharacteristics / RadInstrumentDescription (" at " location)
    // - RadDetectorCategoryCode="Other" with gamma/neut/other IDs
    // - EnergyCalibration: Remark, CalibrationDateTime, all-zeros, single-coeff invalid,
    //   mismatched dev pairs, EnergyBoundaryValues, duplicate ID with different devpairs/coeffs
    // - RadMeasurement with Calibration, IntrinsicActivity, NotSpecified, OccupancyIndicator false
    // - RadDetectorState with Fault Fatal / Warning / empty + LocationState StateVector
    // - RadMeasurementExtension InterSpec:Title & InterSpec:DetectorType
    // - Spectrum with missing radDetectorInformationReference, <LiveTime> fallback,
    //   Remarks: Parser Warning, RealTime, Title, Tag (all PCF tag variants)
    // - parse_c_percent_i: Sample, Sample-2, Sample+3, Sample+, Sample0x10, Sample07, SampleXYZ
    // - GrossCounts: unknown detector with "neut" vs non-neut, no id, Remarks (RealTime/Title/Tag),
    //   LiveTimeDuration differing >5% from RealTimeDuration, "2.5 cps" & "bad cps"
    // - DoseRate: unmatched non-geiger (warning), unmatched gmtu (no warning), invalid float,
    //   N/S/cm2 skipped, averageDoserate/minimumDoserate/maximumDoserate
    // - ExposureRate: missing det ref on single spec, unmatched det ref, invalid float
    // - DerivedData: BGGamma, Foreground, Sample1Foo non-specutils ID, Sample1Det0 specutils ID
    // - MultimediaData: BinaryUTF8Object, BinaryHexObject, BinaryBase64Object + capture time/URI/MIME
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42" xmlns:InterSpec="https://github.com/sandialabs/InterSpec" n42DocUUID="d72b7fa7-4a20-43d4-b1b2-7e3b8c6620c1">
  <RadInstrumentDataCreatorName>OrigApp</RadInstrumentDataCreatorName>
  <Remark>Parser Warning: File level warn</Remark>
  <RadInstrumentInformation id="InstInfo1">
    <RadInstrumentManufacturerName>TestCorp</RadInstrumentManufacturerName>
    <RadInstrumentIdentifier>SN-999</RadInstrumentIdentifier>
    <RadInstrumentModelName>ModelZ</RadInstrumentModelName>
    <RadInstrumentDescription>Unit at SiteAlpha</RadInstrumentDescription>
    <RadInstrumentClassCode>Other</RadInstrumentClassCode>
    <RadInstrumentVersion>
      <RadInstrumentComponentName>InterSpecN42Serialization</RadInstrumentComponentName>
      <RadInstrumentComponentVersion>5</RadInstrumentComponentVersion>
    </RadInstrumentVersion>
    <RadInstrumentVersion>
      <RadInstrumentComponentName>Original Software</RadInstrumentComponentName>
      <RadInstrumentComponentVersion>1.2.3</RadInstrumentComponentVersion>
    </RadInstrumentVersion>
    <RadInstrumentCharacteristics>
      <CharacteristicGroup>
        <Characteristic>
          <CharacteristicName>Operator Name</CharacteristicName>
          <CharacteristicValue>Alice</CharacteristicValue>
        </Characteristic>
      </CharacteristicGroup>
    </RadInstrumentCharacteristics>
    <RadInstrumentInformationExtension>
      <InterSpec:Inspection>Primary</InterSpec:Inspection>
      <InterSpec:DetectorType>{det_type_str}</InterSpec:DetectorType>
    </RadInstrumentInformationExtension>
  </RadInstrumentInformation>

  <RadDetectorInformation id="MyGammaDet">
    <RadDetectorCategoryCode>Other</RadDetectorCategoryCode>
    <RadDetectorKindCode>LaBr3</RadDetectorKindCode>
  </RadDetectorInformation>
  <RadDetectorInformation id="MyNeutDet">
    <RadDetectorCategoryCode>Other</RadDetectorCategoryCode>
    <RadDetectorKindCode>He3</RadDetectorKindCode>
  </RadDetectorInformation>
  <RadDetectorInformation id="OtherIgnored">
    <RadDetectorCategoryCode>Other</RadDetectorCategoryCode>
  </RadDetectorInformation>
  <RadDetectorInformation id="unamed">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>NaI</RadDetectorKindCode>
  </RadDetectorInformation>

  <EnergyCalibration id="CalPoly">
    <Remark>Custom cal note</Remark>
    <CalibrationDateTime>2022-01-01T00:00:00Z</CalibrationDateTime>
    <CoefficientValues>0 3.0 0.001</CoefficientValues>
    <EnergyValues>100 661.7</EnergyValues>
    <EnergyDeviationValues>0.5 -0.2</EnergyDeviationValues>
  </EnergyCalibration>
  <!-- Duplicate ID with different deviation pair offset -> triggers approx_eq & warning -->
  <EnergyCalibration id="CalPoly">
    <CoefficientValues>0 3.0 0.001</CoefficientValues>
    <EnergyValues>100 661.7</EnergyValues>
    <EnergyDeviationValues>0.5 1.5</EnergyDeviationValues>
  </EnergyCalibration>
  <!-- Duplicate ID with different deviation pair energy -->
  <EnergyCalibration id="CalPoly">
    <CoefficientValues>0 3.0 0.001</CoefficientValues>
    <EnergyValues>120 661.7</EnergyValues>
    <EnergyDeviationValues>0.5 -0.2</EnergyDeviationValues>
  </EnergyCalibration>
  <!-- Duplicate ID with different deviation pair count -->
  <EnergyCalibration id="CalPoly">
    <CoefficientValues>0 3.0 0.001</CoefficientValues>
    <EnergyValues>100</EnergyValues>
    <EnergyDeviationValues>0.5</EnergyDeviationValues>
  </EnergyCalibration>
  <!-- Duplicate ID with different coeff count -->
  <EnergyCalibration id="CalPoly">
    <CoefficientValues>0 3.0</CoefficientValues>
  </EnergyCalibration>
  <EnergyCalibration id="CalZeros">
    <CoefficientValues>0 0 0</CoefficientValues>
  </EnergyCalibration>
  <EnergyCalibration id="CalSingleBad">
    <CoefficientValues>5.0</CoefficientValues>
  </EnergyCalibration>
  <EnergyCalibration id="CalBadDev">
    <CoefficientValues>0 3.0</CoefficientValues>
    <EnergyValues>100 200 300</EnergyValues>
    <EnergyDeviationValues>1.0</EnergyDeviationValues>
  </EnergyCalibration>
  <EnergyCalibration id="CalBounds">
    <EnergyBoundaryValues>0 10 20 30 40 50 60 70 80 90 100 110 120 130 140 150 160</EnergyBoundaryValues>
  </EnergyCalibration>
  <EnergyCalibration id="CalEmpty"/>

  <!-- Sample 1: Calibration, Occupancy false, RadDetectorState Fault=Fatal + StateVector,
       RadMeasurementExtension, Remarks with Parser Warning/RealTime/Title/Tag -->
  <RadMeasurement id="Sample0x10">
    <MeasurementClassCode>Calibration</MeasurementClassCode>
    <StartDateTime>2022-06-01T10:00:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <OccupancyIndicator>false</OccupancyIndicator>
    <RadDetectorState radDetectorInformationReference="unamed">
      <Fault>Fatal</Fault>
      <StateVector>
        <SpeedValue>2.5</SpeedValue>
        <Orientation>
          <AzimuthValue>15.0</AzimuthValue>
          <InclinationValue>5.0</InclinationValue>
          <RollValue>1.0</RollValue>
        </Orientation>
        <GeographicPoint>
          <LatitudeValue>37.75</LatitudeValue>
          <LongitudeValue>-121.75</LongitudeValue>
          <ElevationValue>50.0</ElevationValue>
        </GeographicPoint>
      </StateVector>
    </RadDetectorState>
    <RadMeasurementExtension>
      <InterSpec:Title>ExtTitle</InterSpec:Title>
      <InterSpec:DetectorType>ExtDetDesc</InterSpec:DetectorType>
    </RadMeasurementExtension>
    <Spectrum id="Sample07Det0" radDetectorInformationReference="unamed" energyCalibrationReference="CalBounds">
      <Remark>Parser Warning: SpecWarn1</Remark>
      <Remark>RealTime: PT12S</Remark>
      <Remark>Title: SpecTitle</Remark>
      <Remark>Tag:A</Remark>
      <LiveTime>PT9.5S</LiveTime>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <!-- ExposureRate without det ref on single-spectrum meas -->
    <ExposureRate>
      <ExposureRateValue>1.25</ExposureRateValue>
    </ExposureRate>
    <!-- DoseRate unmatched non-geiger (warning) + gmtu (no warning) + N/S/cm2 (skip) -->
    <DoseRate id="d1" radDetectorInformationReference="UnknownDet">
      <DoseRateValue units="uSv/h">0.5</DoseRateValue>
    </DoseRate>
    <DoseRate id="d2" radDetectorInformationReference="GMTubeDet">
      <DoseRateValue>0.5</DoseRateValue>
    </DoseRate>
    <DoseRate id="d3" radDetectorInformationReference="unamed">
      <DoseRateValue units="N/S/cm2">9.9</DoseRateValue>
    </DoseRate>
  </RadMeasurement>

  <!-- Sample 2: IntrinsicActivity, Warning fault, missing cal ref (falls back to default poly),
       invalid dose/exposure rates, unmatched exposure rate, PCF tags -->
  <RadMeasurement id="Sample-2">
    <MeasurementClassCode>IntrinsicActivity</MeasurementClassCode>
    <StartDateTime>2022-06-01T10:01:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <LiveTime>PT9.0S</LiveTime>
    <RadDetectorState radDetectorInformationReference="MyGammaDet">
      <Fault>Warning</Fault>
    </RadDetectorState>
    <Spectrum id="Sample+3" radDetectorInformationReference="MyGammaDet">
      <Remark>Tag: B</Remark>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum id="Sample+" radDetectorInformationReference="MyNeutDet">
      <ChannelData>1 2 3</ChannelData>
    </Spectrum>
    <DoseRate radDetectorInformationReference="MyGammaDet">
      <DoseRateValue>not_a_float</DoseRateValue>
    </DoseRate>
    <ExposureRate radDetectorInformationReference="MyGammaDet">
      <ExposureRateValue>not_a_float</ExposureRateValue>
    </ExposureRate>
    <ExposureRate radDetectorInformationReference="NoSuchDet">
      <ExposureRateValue>2.0</ExposureRateValue>
    </ExposureRate>
  </RadMeasurement>

  <!-- Sample 3: NotSpecified, GrossCounts quirks (cps, bad cps, Remarks, live != real,
       unlisted neut detector, unlisted non-neut detector, asymmetric gamma/neutron merge) -->
  <RadMeasurement id="SampleXYZ">
    <MeasurementClassCode>NotSpecified</MeasurementClassCode>
    <StartDateTime>2022-06-01T10:02:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum id="Sample" radDetectorInformationReference="MyGammaDet" energyCalibrationReference="CalPoly">
      <Remark>Tag:   </Remark>
      <LiveTimeDuration>PT9.8S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum id="Spec2" radDetectorInformationReference="unamed" energyCalibrationReference="CalZeros">
      <Remark>Tag:  C </Remark>
      <LiveTimeDuration>PT9.8S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <GrossCounts radDetectorInformationReference="MyGammaDetNeutron">
      <Remark>RealTime: PT10S</Remark>
      <Remark>Title: NeutGross</Remark>
      <Remark>Tag: &#13;</Remark>
      <Remark>UniqueNeutRemark</Remark>
      <LiveTimeDuration>PT10S</LiveTimeDuration>
      <CountData>2.5 cps</CountData>
    </GrossCounts>
    <GrossCounts radDetectorInformationReference="UnlistedNeutDet">
      <LiveTimeDuration>PT20S</LiveTimeDuration>
      <CountData>bad cps</CountData>
    </GrossCounts>
    <GrossCounts radDetectorInformationReference="UnlistedNonNeut">
      <CountData>5</CountData>
    </GrossCounts>
  </RadMeasurement>

  <!-- Sample 4: Empty RadDetectorState -> QualityStatus::Missing, PCF tag invalid -->
  <RadMeasurement id="Sample10">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <StartDateTime>2022-06-01T10:03:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <RadDetectorState radDetectorInformationReference="MyGammaDet"/>
    <Spectrum id="Sample10Spec" radDetectorInformationReference="MyGammaDet" energyCalibrationReference="CalPoly">
      <Remark>Tag: invalid_tag</Remark>
      <LiveTimeDuration>PT9.5S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </RadMeasurement>

  <!-- DerivedData: Unknown SourceType inferred from BGGamma & Foreground, non-specutils ID Sample1Foo -->
  <DerivedData id="Sample1Foo">
    <StartDateTime>2022-06-01T10:04:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum id="BGGammaSpec" radDetectorInformationReference="MyGammaDet" energyCalibrationReference="CalPoly">
      <LiveTimeDuration>PT9.5S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </DerivedData>
  <DerivedData id="Sample2Det0-MeasureSum-Analysis-Processed-BGSub-DetSum">
    <StartDateTime>2022-06-01T10:05:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum id="Sample2Det0-MeasureSum-Analysis-Processed-BGSub-DetSumSpectrum" radDetectorInformationReference="MyGammaDet" energyCalibrationReference="CalPoly">
      <LiveTimeDuration>PT9.5S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </DerivedData>
  <DerivedData id="CustomDerived">
    <StartDateTime>2022-06-01T10:06:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum id="ForegroundDerived" radDetectorInformationReference="MyGammaDet" energyCalibrationReference="CalPoly">
      <LiveTimeDuration>PT9.5S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </DerivedData>

  <!-- MultimediaData: UTF8, Hex, Base64 -->
  <MultimediaData>
    <Remark>UTF8 rem</Remark>
    <MultimediaDataDescription>UTF8 desc</MultimediaDataDescription>
    <BinaryUTF8Object>hello utf8</BinaryUTF8Object>
    <MultimediaCaptureStartDateTime>2022-06-01T10:00:00Z</MultimediaCaptureStartDateTime>
    <MultimediaFileURI>file:///tmp/a.txt</MultimediaFileURI>
    <MultimediaDataMIMEKind>text/plain</MultimediaDataMIMEKind>
  </MultimediaData>
  <MultimediaData>
    <BinaryHexObject>48656C6C6F</BinaryHexObject>
    <MultimediaDataMIMEKind>application/octet-stream</MultimediaDataMIMEKind>
  </MultimediaData>
  <MultimediaData>
    <BinaryBase64Object>SGVsbG8=</BinaryBase64Object>
    <MultimediaDataMIMEKind>image/png</MultimediaDataMIMEKind>
  </MultimediaData>
</RadInstrumentData>"#
    );

    let mut sf = SpecFile::new();
    assert!(sf.load_n42_from_data(&pad_n42(&xml)));
    assert_eq!(sf.measurement_location_name(), "SiteAlpha");
    assert_eq!(sf.measurement_operator(), "Alice");
    assert_eq!(sf.inspection(), "Primary");
    assert_eq!(sf.detector_type(), DetectorType::IdentiFinderLaBr3);
    assert_eq!(sf.multimedia_data().len(), 3);
    assert_eq!(
        sf.multimedia_data()[0].data_encoding,
        MultimediaEncodingType::BinaryUTF8
    );
    assert_eq!(
        sf.multimedia_data()[1].data_encoding,
        MultimediaEncodingType::BinaryHex
    );
    assert_eq!(
        sf.multimedia_data()[2].data_encoding,
        MultimediaEncodingType::BinaryBase64
    );

    // Round-trip through write_2012_n42 AND write_2006_n42!
    let mut out_2012 = Vec::new();
    assert!(sf.write_2012_n42(&mut out_2012));
    let mut sf_rt = SpecFile::new();
    assert!(sf_rt.load_n42_from_data(&out_2012));
    assert_eq!(sf_rt.multimedia_data().len(), 3);
    assert_eq!(sf_rt.measurement_operator(), "Alice");

    let mut out_2006 = Vec::new();
    assert!(sf.write_2006_n42(&mut out_2006));
    assert!(!out_2006.is_empty());
}

#[test]
fn decode_2012_missing_det_ref_cal_errors_and_identifinder_2010() {
    let counts = counts_str(16, 1);

    // 1) Missing radDetectorInformationReference:
    // Case A: 1 detector in RadDetectorInformation + 1 EnergyCalibration (missing energyCalibrationReference)
    let xml_1det = pad_n42(&minimal_2012_xml(&format!(
        r#"<RadMeasurement id="Sample1">
          <StartDateTime>2022-01-01T00:00:00Z</StartDateTime>
          <RealTimeDuration>PT10S</RealTimeDuration>
          <Spectrum id="S1">
            <LiveTimeDuration>PT9S</LiveTimeDuration>
            <ChannelData>{counts}</ChannelData>
          </Spectrum>
        </RadMeasurement>"#
    )));
    let mut sf = SpecFile::new();
    assert!(sf.load_n42_from_data(&xml_1det));
    assert_eq!(sf.measurements()[0].detector_name(), "DetA");

    // Case B: 2 detectors (1 gamma + 1 neutron) -> picks sole gamma detector
    let xml_2det = pad_n42(&format!(
        r#"<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadInstrumentInformation id="I1">
    <RadInstrumentVersion>
      <RadInstrumentComponentName>InterSpecN42Serialization</RadInstrumentComponentName>
      <RadInstrumentComponentVersion>3</RadInstrumentComponentVersion>
    </RadInstrumentVersion>
  </RadInstrumentInformation>
  <RadDetectorInformation id="Gam1"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <RadDetectorInformation id="Neut1"><RadDetectorCategoryCode>Neutron</RadDetectorCategoryCode></RadDetectorInformation>
  <RadMeasurement id="Sample5">
    <StartDateTime>2022-01-01T00:00:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum id="S1">
      <LiveTimeDuration>PT9S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <GrossCounts radDetectorInformationReference="Neut1">
      <LiveTimeDuration>PT8S</LiveTimeDuration>
      <CountData>12</CountData>
    </GrossCounts>
  </RadMeasurement>
</RadInstrumentData>"#
    ));
    let mut sf2 = SpecFile::new();
    assert!(sf2.load_n42_from_data(&xml_2det));
    assert_eq!(sf2.measurements()[0].detector_name(), "Gam1");
    assert_eq!(
        sf2.measurements()[0].energy_calibration_model(),
        EnergyCalType::UnspecifiedUsingDefaultPolynomial
    );

    // Case C: 3 detectors (2 gamma + 1 neutron) -> clears detector_name
    let xml_3det = pad_n42(&format!(
        r#"<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadDetectorInformation id="Gam1"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <RadDetectorInformation id="Gam2"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <RadDetectorInformation id="Neut1"><RadDetectorCategoryCode>Neutron</RadDetectorCategoryCode></RadDetectorInformation>
  <RadMeasurement id="Sample1">
    <StartDateTime>2022-01-01T00:00:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum id="S1">
      <LiveTimeDuration>PT9S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </RadMeasurement>
</RadInstrumentData>"#
    ));
    let mut sf3 = SpecFile::new();
    assert!(sf3.load_n42_from_data(&xml_3det));
    assert_eq!(sf3.num_measurements(), 1);

    // 2) Invalid calibration value errors (CoefficientValues and EnergyBoundaryValues)
    let bad_cal_coef = pad_n42(&format!(
        r#"<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <EnergyCalibration id="C1"><CoefficientValues>not valid floats</CoefficientValues></EnergyCalibration>
  <RadMeasurement id="Sample1"><Spectrum id="S1" energyCalibrationReference="C1"><ChannelData>{counts}</ChannelData></Spectrum></RadMeasurement>
</RadInstrumentData>"#
    ));
    assert!(!sf.load_n42_from_data(&bad_cal_coef));

    let bad_cal_bounds = pad_n42(&format!(
        r#"<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <EnergyCalibration id="C1"><EnergyBoundaryValues>not valid floats</EnergyBoundaryValues></EnergyCalibration>
  <RadMeasurement id="Sample1"><Spectrum id="S1" energyCalibrationReference="C1"><ChannelData>{counts}</ChannelData></Spectrum></RadMeasurement>
</RadInstrumentData>"#
    ));
    assert!(!sf.load_n42_from_data(&bad_cal_bounds));

    // 3) identiFINDER 2010 preliminary workaround: <RadInstrumentModel> + detectors "spectra" & "intrinsicActivity"
    let ident_2010 = pad_n42(&format!(
        r#"<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadInstrumentInformation id="Inst1">
    <RadInstrumentManufacturerName>FLIR</RadInstrumentManufacturerName>
    <RadInstrumentModel>identiFINDER</RadInstrumentModel>
  </RadInstrumentInformation>
  <RadDetectorInformation id="spectra"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <RadDetectorInformation id="intrinsicActivity"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <EnergyCalibration id="Cal1"><CoefficientValues>0 3.0</CoefficientValues></EnergyCalibration>
  <RadMeasurement id="Sample1">
    <StartDateTime>2020-01-01T00:00:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum id="S1" radDetectorInformationReference="spectra" energyCalibrationReference="Cal1">
      <LiveTimeDuration>PT9.5S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum id="S2" radDetectorInformationReference="intrinsicActivity" energyCalibrationReference="Cal1">
      <LiveTimeDuration>PT9.5S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </RadMeasurement>
</RadInstrumentData>"#
    ));
    let mut sf_id = SpecFile::new();
    assert!(sf_id.load_n42_from_data(&ident_2010));
    assert_eq!(sf_id.num_measurements(), 2);
    // Workaround clears detector_name on both measurements
    assert!(sf_id.measurements()[0].detector_name().is_empty());
    assert!(sf_id.measurements()[1].detector_name().is_empty());
    assert!(
        sf_id
            .measurements()
            .iter()
            .any(|m| m.source_type() == SourceType::IntrinsicActivity)
    );
}

// ============================================================================
// 4. n42/encode_2012.rs & encode_2006.rs & helpers.rs:
//    All calibration types, DetectorType kind codes, passthrough well_behaving_samples,
//    instrument_type mappings, XML escaping, multi-bin neutrons, failing writers
// ============================================================================

#[test]
fn encode_2012_and_2006_all_variants_and_helpers() {
    // 1) Test all DetectorType -> RadDetectorKindCode arms in helpers.rs
    let det_types = [
        (DetectorType::DetectiveX, "HPGe", "ORTEC", "Detective-X"),
        (DetectorType::IdentiFinder, "NaI", "FLIR", "identiFINDER"),
        (
            DetectorType::IdentiFinderLaBr3,
            "LaBr3",
            "FLIR",
            "identiFINDER-LaBr",
        ),
        (
            DetectorType::OrtecRadEagleCeBr2Inch,
            "CeBr3",
            "ORTEC",
            "RadEagle",
        ),
        (DetectorType::SAIC8, "PVT", "SAIC", "Exploranium"),
        (DetectorType::KromekGR1, "CZT", "Kromek", "GR1"),
        (DetectorType::KromekD3S, "CsI", "Kromek", "D3S"),
        (DetectorType::RadiaCodeGAGG10, "GAGG", "RadiaCode", "103G"),
        (DetectorType::KromekD5, "CLLBC", "Kromek", "D5"),
        (DetectorType::Unknown, "NaI", "Raytheon", "Variant"),
        (DetectorType::Unknown, "PVT", "Nucsafe", "Predator"),
        (DetectorType::Unknown, "Other", "", ""),
    ];

    for (dt, expected_kind, mfr, model) in det_types {
        let mut sf = SpecFile::new();
        sf.set_detector_type(dt);
        sf.set_manufacturer(mfr);
        sf.set_instrument_model(model);
        let mut m = Measurement::new();
        m.set_detector_name("Det1");
        m.set_gamma_counts(Some(Arc::new(vec![1.0; 32])), 9.0, 10.0);
        sf.add_measurement(m, true).unwrap();

        let mut buf = Vec::new();
        assert!(sf.write_2012_n42(&mut buf));
        let xml = String::from_utf8(buf).unwrap();
        assert!(
            xml.contains(&format!(
                "<RadDetectorKindCode>{expected_kind}</RadDetectorKindCode>"
            )),
            "Expected {expected_kind} for {dt:?}, got:\n{xml}"
        );
    }

    // 2) Calibration types in encode_2012 & encode_2006:
    //    InvalidEquationType, FullRangeFraction (with dev pairs), LowerChannelEdge, Polynomial
    let mut sf_cals = SpecFile::new();
    sf_cals.set_manufacturer("Mfr & <Co> \"Inc\" 'Ltd'");
    sf_cals.set_instrument_model("Model <1>");
    sf_cals.set_instrument_id("ID-1");
    sf_cals.set_measurement_location_name("LocA");
    sf_cals.set_inspection("Secondary");
    sf_cals.set_lane_number(3);
    sf_cals.set_remarks(vec![
        String::new(),
        "N42 file created by: OtherTool InterSpec".to_owned(),
        "Normal file remark".to_owned(),
    ]);
    sf_cals.set_parse_warnings(vec![
        "Parser Warning: AlreadyPrefixed".to_owned(),
        "NeedsPrefix".to_owned(),
    ]);

    // M1: FullRangeFraction + dev pairs + multi-bin neutrons + parse warnings + pcf_tag alphanumeric
    let mut m1 = Measurement::new();
    m1.set_detector_name("DetFRF");
    m1.set_sample_number(1);
    m1.set_title("Title <FRF>");
    m1.set_pcf_tag(b'Z');
    m1.set_source_type(SourceType::Calibration);
    m1.set_occupancy_status(OccupancyStatus::NotOccupied);
    m1.set_start_time(time_from_str(
        "2023-01-01T12:00:00Z",
        DateParseEndianType::MiddleEndianFirst,
    ));
    m1.set_gamma_counts(Some(Arc::new(vec![1.0; 1024])), 9.0, 10.0);
    m1.set_neutron_counts(vec![1.0, 2.0, 3.0], 10.0);
    m1.set_parse_warnings(vec![
        String::new(),
        "Parser Warning: MeasWarnPrefixed".to_owned(),
        "MeasWarnPlain".to_owned(),
    ]);
    let mut cal_frf = EnergyCalibration::new();
    cal_frf
        .set_full_range_fraction(1024, &[0.0, 3000.0], &[(500.0, 1.5), (1500.0, -0.5)])
        .unwrap();
    m1.set_energy_calibration(Arc::new(cal_frf)).unwrap();
    sf_cals.add_measurement(m1, false).unwrap();

    // M2: LowerChannelEdge + IntrinsicActivity
    let mut m2 = Measurement::new();
    m2.set_detector_name("DetLCE");
    m2.set_sample_number(2);
    m2.set_source_type(SourceType::IntrinsicActivity);
    m2.set_gamma_counts(Some(Arc::new(vec![10.0; 16])), 4.0, 5.0);
    let mut cal_lce = EnergyCalibration::new();
    cal_lce
        .set_lower_channel_energy(16, (0..16).map(|i| (i * 100) as f64).collect())
        .unwrap();
    m2.set_energy_calibration(Arc::new(cal_lce)).unwrap();
    sf_cals.add_measurement(m2, false).unwrap();

    // M3: InvalidEquationType (no cal set) + extreme float values (1e-6, 1e9) for format_g
    let mut m3 = Measurement::new();
    m3.set_detector_name("DetNoCal");
    m3.set_sample_number(3);
    m3.set_gamma_counts(
        Some(Arc::new(vec![
            1.0e-6,
            1.0e9,
            0.0,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            1.0,
            2.0,
            3.0,
            4.0,
            5.0,
            6.0,
            7.0,
            8.0,
            9.0,
            10.0,
        ])),
        5.0,
        5.0,
    );
    sf_cals.add_measurement(m3, false).unwrap();

    // M4: Neutron-only measurement with title, pcf_tag, remarks, dose_rate via CountDoseData
    let mut m4 = Measurement::new();
    m4.set_detector_name("NeutOnly");
    m4.set_sample_number(4);
    m4.set_title("NeutOnlyTitle");
    m4.set_pcf_tag(7); // non-alphanumeric -> &#7;
    m4.set_remarks(vec!["NeutRem".to_owned()]);
    m4.set_neutron_counts(vec![10.0], 5.0);
    let cd_node =
        parse_xml(br#"<CountDoseData DetectorType="Neutron"><DoseRate Units="uSv/h">2.0</DoseRate></CountDoseData>"#).unwrap();
    m4.set_n42_2006_count_dose_data_info(&cd_node);
    sf_cals.add_measurement(m4, false).unwrap();

    // Add multimedia data with all 3 encodings + capture time
    let mm1 = MultimediaData {
        remark: "mm rem".to_owned(),
        descriptions: "mm desc".to_owned(),
        data: b"abc".to_vec(),
        data_encoding: MultimediaEncodingType::BinaryUTF8,
        capture_start_time: time_from_str(
            "2023-01-01T12:00:00Z",
            DateParseEndianType::MiddleEndianFirst,
        ),
        file_uri: "file:///a".to_owned(),
        mime_type: "text/plain".to_owned(),
    };
    sf_cals.add_multimedia_data(mm1);

    let mm2 = MultimediaData {
        data: b"deadbeef".to_vec(),
        data_encoding: MultimediaEncodingType::BinaryHex,
        ..MultimediaData::default()
    };
    sf_cals.add_multimedia_data(mm2);

    let mut out12 = Vec::new();
    assert!(sf_cals.write_2012_n42(&mut out12));
    let xml12 = String::from_utf8(out12).unwrap();
    assert!(xml12.contains("EnergyBoundaryValues"));
    assert!(xml12.contains("full-range-fraction"));
    assert!(xml12.contains("Energy calibration not available."));
    assert!(xml12.contains("InterSpec. Original file by OtherTool"));
    assert!(xml12.contains("BinaryUTF8Object"));
    assert!(xml12.contains("BinaryHexObject"));

    // 3) encode_2006: all instrument_type match arms + direct Measurement::write_2006_n42_xml
    let inst_types = [
        "PortalMonitor",
        "Portal Monitor",
        "Radionuclide Identifier",
        "Spectroscopic Portal Monitor",
        "Personal Radiation Detector",
        "Spectroscopic Personal Radiation Detector",
        "Transportable System",
        "Gamma Handheld",
        "UnknownCustomInst",
    ];
    for itype in inst_types {
        sf_cals.set_instrument_type(itype);
        let mut out06 = Vec::new();
        assert!(sf_cals.write_2006_n42(&mut out06));
        assert!(!out06.is_empty());
    }

    // Direct Measurement::write_2006_n42_xml + failing writer tests for encode_2006
    let mut single_buf = Vec::new();
    assert!(sf_cals.measurements()[0].write_2006_n42_xml(&mut single_buf));
    assert!(sf_cals.measurements()[3].write_2006_n42_xml(&mut single_buf));
    for limit in [0usize, 10, 50, 150, 300] {
        let mut fw = FailAfterWriter { remaining: limit };
        let _ = sf_cals.write_2006_n42(&mut fw);
        let mut fw2 = FailAfterWriter { remaining: limit };
        let _ = sf_cals.measurements()[0].write_2006_n42_xml(&mut fw2);
    }

    // 4) Passthrough mode with >7 samples, 2 detectors, NOT_TIME_SORTED_ORDER,
    //    first sample Background with live_time > 10s, and mismatched detector real_times
    //    to cover encode_2012.rs L757-780 & L873-880!
    let mut sf_pt = SpecFile::new();
    let t0 = time_from_str(
        "2023-05-01T10:00:00Z",
        DateParseEndianType::MiddleEndianFirst,
    );
    // Sample 1: Background, live_time = 30.0 > 10.0 on both detectors
    for det in ["DetA", "DetB"] {
        let mut m = Measurement::new();
        m.set_detector_name(det);
        m.set_sample_number(1);
        m.set_source_type(SourceType::Background);
        m.set_start_time(t0);
        m.set_gamma_counts(Some(Arc::new(vec![5.0; 32])), 30.0, 30.0);
        sf_pt.add_measurement(m, false).unwrap();
    }
    // Samples 2..=10: put sample 5 with earlier time than sample 4 (NOT_TIME_SORTED_ORDER)
    // and sample 9 with different real_time between DetA and DetB (well_behaving_samples = false)
    for s in 2..=10 {
        let offset_sec = if s == 5 { 2 } else { s * 2 };
        let ts = TimePoint::from_micros(t0.as_micros() + i64::from(offset_sec) * 1_000_000);
        for (di, det) in ["DetA", "DetB"].iter().enumerate() {
            let mut m = Measurement::new();
            m.set_detector_name(*det);
            m.set_sample_number(s);
            m.set_source_type(SourceType::Foreground);
            m.set_start_time(ts);
            let rt = if s == 9 && di == 1 { 2.5 } else { 1.0 };
            m.set_gamma_counts(Some(Arc::new(vec![1.0; 32])), 0.9, rt);
            sf_pt.add_measurement(m, false).unwrap();
        }
    }
    // Load via round-trip through 2012 N42 so cleanup_after_load sets PASSTHROUGH & NOT_TIME_SORTED_ORDER
    let mut pt_buf = Vec::new();
    assert!(sf_pt.write_2012_n42(&mut pt_buf));
    let mut sf_pt_loaded = SpecFile::new();
    assert!(
        sf_pt_loaded.load_n42_from_data_with_cleanup(
            &pt_buf,
            cleanup_flags::DONT_CHANGE_OR_REORDER_SAMPLES
        )
    );
    let mut pt_buf2 = Vec::new();
    assert!(sf_pt_loaded.write_2012_n42(&mut pt_buf2));
    assert!(!pt_buf2.is_empty());

    // Also test passthrough where samples ARE well-behaving (first sample Background > 10s)
    let mut sf_pt_good = SpecFile::new();
    for det in ["DetA", "DetB"] {
        let mut m = Measurement::new();
        m.set_detector_name(det);
        m.set_sample_number(1);
        m.set_source_type(SourceType::Background);
        m.set_start_time(t0);
        m.set_gamma_counts(Some(Arc::new(vec![5.0; 32])), 30.0, 30.0);
        sf_pt_good.add_measurement(m, false).unwrap();
    }
    for s in 2..=10 {
        let ts = TimePoint::from_micros(t0.as_micros() + i64::from(s) * 1_000_000);
        for det in ["DetA", "DetB"] {
            let mut m = Measurement::new();
            m.set_detector_name(det);
            m.set_sample_number(s);
            m.set_source_type(SourceType::Foreground);
            m.set_start_time(ts);
            m.set_gamma_counts(Some(Arc::new(vec![1.0; 32])), 0.9, 1.0);
            sf_pt_good.add_measurement(m, false).unwrap();
        }
    }
    let mut pt_g1 = Vec::new();
    assert!(sf_pt_good.write_2012_n42(&mut pt_g1));
    let mut sf_pt_g_loaded = SpecFile::new();
    assert!(sf_pt_g_loaded.load_n42_from_data(&pt_g1));
    assert!(sf_pt_g_loaded.passthrough());
    let mut pt_g2 = Vec::new();
    assert!(sf_pt_g_loaded.write_2012_n42(&mut pt_g2));
    let xml_pt_g2 = String::from_utf8(pt_g2).unwrap();
    assert!(xml_pt_g2.contains(r#"id="Background""#));
    assert!(xml_pt_g2.contains(r#"id="Survey1""#));
}

// ============================================================================
// 5. n42/decode_2006.rs: Direct public Measurement helpers + calibrations +
//    NonlinearityCorrection + Symetrica DetectorSetup + Detective-EX100 ddmm.mmmm +
//    Spectrometer CountDoseData + Nucsafe BackgroundRate + SSC Pacific MPS Pod +
//    Portal neutron/gross-count merges + Raytheon dual-cal + ICD2 AnalyzedGammaData
// ============================================================================

#[test]
fn decode_2006_direct_measurement_methods_and_count_dose() {
    // 1) Measurement::set_info_from_2006_n42_spectrum_node (public API)
    let counts = counts_str(16, 1);
    let spec_xml = format!(
        r#"<Spectrum Detector="DetPub" SampleNumber="4" Quality="Suspect" Type="PHA">
          <Remark>Parser Warning: DirectWarn</Remark>
          <Remark>Title: DirectTitle</Remark>
          <Remark>Tag: Q</Remark>
          <Remark>Survey 2 DetOld Speed 2.5 m/s</Remark>
          <Remark>Survey 3 DetOther</Remark>
          <SourceType>Calibration</SourceType>
          <Occupied>true</Occupied>
          <DetectorType>NaI 2x2</DetectorType>
          <RealTime>PT20S</RealTime>
          <LiveTime>PT18S</LiveTime>
          <StartTime>2021-03-01T12:00:00Z</StartTime>
          <Calibration Type="Energy" EnergyUnits="keV">
            <Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation>
          </Calibration>
          <ChannelData Compression="MysteryComp">{counts}</ChannelData>
        </Spectrum>"#
    );
    let spec_node = parse_xml(spec_xml.as_bytes()).unwrap();
    let mut m = Measurement::new();
    m.set_info_from_2006_n42_spectrum_node(&spec_node).unwrap();
    assert_eq!(m.detector_name(), "DetPub");
    assert_eq!(m.sample_number(), 4);
    assert_eq!(m.quality_status(), QualityStatus::Suspect);
    assert_eq!(m.source_type(), SourceType::Calibration);
    assert_eq!(m.occupied(), OccupancyStatus::Occupied);
    assert_eq!(m.title(), "DirectTitle");
    assert_eq!(m.pcf_tag(), b'Q');
    assert!(m.parse_warnings().iter().any(|w| w.contains("DirectWarn")));
    assert!(
        m.parse_warnings()
            .iter()
            .any(|w| w.contains("Unknown spectrum Compression"))
    );

    // 2) Measurement::set_n42_2006_count_dose_data_info (public API) — all success & error branches
    // DoseRate: uSv/h, µrem/h UTF-8 fallback (adds to existing), missing Units, bad Units
    for cd_str in [
        r#"<CountDoseData><DetectorType>Neutron</DetectorType><DoseRate Units="uSv/h">1.5</DoseRate></CountDoseData>"#,
        "<CountDoseData><DoseRate Units=\"\u{00b5}rem/h\">100.0</DoseRate></CountDoseData>",
        r#"<CountDoseData><DoseRate>1.5</DoseRate></CountDoseData>"#,
        r#"<CountDoseData><DoseRate Units="bogusUnit">1.5</DoseRate></CountDoseData>"#,
        // CountRate errors: missing SampleRealTime, non-CPS units, non-numeric, mismatched realtime & starttime
        r#"<CountDoseData DetectorType="Neutron"><CountRate Units="CPS">5.0</CountRate></CountDoseData>"#,
        r#"<CountDoseData DetectorType="Neutron"><SampleRealTime>PT20S</SampleRealTime><CountRate Units="CPM">5.0</CountRate></CountDoseData>"#,
        r#"<CountDoseData DetectorType="Neutron"><SampleRealTime>PT20S</SampleRealTime><CountRate Units="CPS">abc</CountRate></CountDoseData>"#,
        r#"<CountDoseData DetectorType="Neutron"><StartTime>2021-03-01T12:05:00Z</StartTime><SampleRealTime>PT5S</SampleRealTime><CountRate Units="CPS">3.0</CountRate></CountDoseData>"#,
        // Counts: valid twice (accumulates into neutron_counts[0]), bad live time, non-numeric counts
        r#"<CountDoseData DetectorType="Neutron"><SampleLiveTime>PT10S</SampleLiveTime><Counts>7</Counts></CountDoseData>"#,
        r#"<CountDoseData DetectorType="Neutron"><SampleLiveTime>invalid_dur</SampleLiveTime><Counts>3</Counts></CountDoseData>"#,
        r#"<CountDoseData DetectorType="Neutron"><SampleLiveTime>PT5S</SampleLiveTime><Counts>not_num</Counts></CountDoseData>"#,
    ] {
        let node = parse_xml(cd_str.as_bytes()).unwrap();
        m.set_n42_2006_count_dose_data_info(&node);
    }
    assert!((m.dose_rate() - 2.5).abs() < 1e-3);
    assert!(m.contained_neutron());
    assert!(
        m.parse_warnings()
            .iter()
            .any(|w| w.contains("neutron live time"))
    );
    assert!(
        m.parse_warnings()
            .iter()
            .any(|w| w.contains("neutron start time"))
    );

    // 3) Measurement::set_n42_2006_gross_count_node_info (public API)
    let mut mg = Measurement::new();
    let non_neut = parse_xml(br#"<GrossCountMeasurement DetectorType="Gamma"><GrossCounts>5</GrossCounts></GrossCountMeasurement>"#).unwrap();
    assert!(mg.set_n42_2006_gross_count_node_info(&non_neut).is_err());

    let neut_gc = parse_xml(br#"<GrossCountMeasurement DetectorType="Neutron" Detector="DetNG"><GrossCounts>10 20</GrossCounts></GrossCountMeasurement>"#).unwrap();
    mg.set_n42_2006_gross_count_node_info(&neut_gc).unwrap();
    assert!((mg.neutron_counts_sum() - 30.0).abs() < 1e-4);
    assert_eq!(mg.detector_name(), "DetNG");
    // Calling again when neutron_counts_sum > 0.0001 returns Err
    assert!(mg.set_n42_2006_gross_count_node_info(&neut_gc).is_err());
}

#[test]
fn decode_2006_calibrations_gps_spectrometer_and_symetrica_setup() {
    let counts = counts_str(8, 2);

    // 1) Spectrometer mode with 2 spectra (Foreground + Background), Nucsafe BackgroundRate,
    //    Detective-EX100 ddmm.mmmm GPS, sym:DetectorSetup, InstrumentVersion tabs,
    //    NonlinearityCorrection, and various Calibration models/units/ArrayXY
    let spec_2006 = pad_n42(&minimal_2006_xml(&format!(
        r#"<Measurement>
    <InstrumentInformation>
      <Manufacturer>Nucsafe</Manufacturer>
      <InstrumentModel>Guardian</InstrumentModel>
      <InstrumentVersion>App:1.0&#9;FW:2.0</InstrumentVersion>
      <dndons:NonlinearityCorrection Detector="DetA">
        <dndons:Deviation>661.7 1.5</dndons:Deviation>
        <dndons:Deviation>1332.5 -0.8</dndons:Deviation>
      </dndons:NonlinearityCorrection>
      <sym:DetectorSetup>
        <Detector Type="GM"/>
        <Detector Type="MCA">
          <IdentificationSettings Material="NaI" Size="2x2" Name="Probe1"/>
        </Detector>
      </sym:DetectorSetup>
      <MeasuredItemInformation>
        <MeasurementLocation>
          <Coordinates>3745.5 -12145.5</Coordinates>
          <MeasurementLocationName>DDMM_Site</MeasurementLocationName>
        </MeasurementLocation>
        <MeasurementOperator>OpBob</MeasurementOperator>
      </MeasuredItemInformation>
    </InstrumentInformation>
    <Calibration ID="SharedCal" Type="Energy" EnergyUnits="MeV">
      <Equation Model="Polynomial"><Coefficients Subequation="0 0.003"/></Equation>
    </Calibration>
    <Spectrum Detector="DetA" CalibrationIDs="SharedCal" Quality="Bad" SampleNumber="bad_int">
      <SourceType>Item</SourceType>
      <Occupied>false</Occupied>
      <RealTime>PT20S</RealTime>
      <LiveTime>PT19S</LiveTime>
      <StartTime>2022-07-01T10:00:00Z</StartTime>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum Detector="DetA" CalibrationIDs="SharedCal" Quality="BogusQual">
      <SourceType>Background</SourceType>
      <Occupied>maybe</Occupied>
      <RealTime>PT10S</RealTime>
      <LiveTime>PT9.5S</LiveTime>
      <StartTime>2022-07-01T09:50:00Z</StartTime>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <CountDoseData DetectorType="Neutron">
      <StartTime>2022-07-01T10:00:00Z</StartTime>
      <SampleRealTime>PT20S</SampleRealTime>
      <CountRate Units="CPS">2.0</CountRate>
      <Nucsafe:BackgroundRate>1.5</Nucsafe:BackgroundRate>
    </CountDoseData>
  </Measurement>"#
    )));

    let mut sf = SpecFile::new();
    assert!(sf.load_n42_from_data(&spec_2006));
    assert_eq!(sf.num_measurements(), 2);
    assert!(sf.instrument_model().contains("NaI 2x2 Probe1"));
    assert_eq!(sf.measurement_location_name(), "DDMM_Site");
    assert_eq!(sf.measurement_operator(), "OpBob");
    // DDMM conversion: 3745.5 -> 37 + 45.5/60 = 37.758333, -12145.5 -> -121.758333
    assert!(sf.has_gps_info());
    assert!((sf.mean_latitude() - 37.758333).abs() < 0.01);
    assert!((sf.mean_longitude() - (-121.758333)).abs() < 0.01);
    // Both Foreground (from CountRate 2*20=40) and Background (from Nucsafe:BackgroundRate 1.5*10=15) got neutrons!
    assert!((sf.neutron_counts_sum() - 55.0).abs() < 1e-3);
    assert!(!sf.measurements()[0].deviation_pairs().is_empty());

    // 2) Single-spectrum spectrometer with unapplied CountDoseData in second Measurement,
    //    InstrumentLocation with scientific notation GPS, and calibration model variants:
    //    LowerChannelEdge, Other+Form="Lower edge", Other->inferred Poly/FRF, ArrayXY 1pt FRF & bad ArrayXY,
    //    fallback calibration from earlier spectrum on same detector, Quality="Missing" all-zeros rejected
    let spec_cals = pad_n42(&minimal_2006_xml(&format!(
        r#"<Measurement>
    <InstrumentInformation>
      <InstrumentVersion>App:1.0&#9;BadNoColon</InstrumentVersion>
    </InstrumentInformation>
    <InstrumentLocation>
      <Coordinates>3.775e+1 -1.2175e+2</Coordinates>
    </InstrumentLocation>
    <Spectrum Detector="D1" Type="PHA">
      <SourceType>Stabilization</SourceType>
      <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
      <Calibration Type="Energy" EnergyUnits="eV">
        <Equation Model="LowerChannelEdge"><Coefficients>0 1000 2000 3000 4000 5000 6000 7000 8000</Coefficients></Equation>
      </Calibration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum Detector="D1" Type="PHA">
      <SourceType>Other</SourceType>
      <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
      <!-- Invalid inline calibration -> falls back to D1's previous calibration -->
      <Calibration Type="Energy">
        <Equation Model="Polynomial"><Coefficients>0 -5.0</Coefficients></Equation>
      </Calibration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum Detector="D2" Type="PHA">
      <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
      <Calibration Type="Energy">
        <Equation Model="Other" Form="Lower edge energies"><Coefficients>0 10 20 30 40 50 60 70 80</Coefficients></Equation>
      </Calibration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum Detector="D3" Type="PHA">
      <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
      <Calibration Type="Energy">
        <Equation Model="Other" Form="Unrecognized"><Coefficients>0 3.0</Coefficients></Equation>
      </Calibration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum Detector="D4" Type="PHA">
      <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
      <Calibration Type="Energy">
        <Equation Model="Mystery"><Coefficients>0 3000.0</Coefficients></Equation>
      </Calibration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum Detector="D5" Type="PHA">
      <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
      <Calibration Type="Energy">
        <ArrayXY><PointXY><X>1</X><Y>3000</Y></PointXY></ArrayXY>
      </Calibration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum Detector="D6" Type="PHA">
      <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
      <Calibration Type="Energy">
        <!-- Non-monotonic ArrayXY > 6 points -> returns None -->
        <ArrayXY>
          <PointXY><X>0</X><Y>10</Y></PointXY>
          <PointXY><X>1</X><Y>20</Y></PointXY>
          <PointXY><X>2</X><Y>15</Y></PointXY>
          <PointXY><X>3</X><Y>30</Y></PointXY>
          <PointXY><X>4</X><Y>40</Y></PointXY>
          <PointXY><X>5</X><Y>50</Y></PointXY>
          <PointXY><X>6</X><Y>60</Y></PointXY>
        </ArrayXY>
      </Calibration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum Detector="D7" Quality="Missing" Type="PHA">
      <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
      <ChannelData>0 0 0 0 0 0 0 0</ChannelData>
    </Spectrum>
  </Measurement>"#
    )));
    let mut sf2 = SpecFile::new();
    assert!(sf2.load_n42_from_data(&spec_cals));
    // D7 (Missing + all zeros) was rejected -> 7 valid spectra remain
    assert_eq!(sf2.num_measurements(), 7);
    assert!(sf2.has_gps_info());
    assert!((sf2.mean_latitude() - 37.75).abs() < 1e-3);
    assert!((sf2.mean_longitude() - (-121.75)).abs() < 1e-3);

    // Single spectrum in Measurement 1 + CountDoseData in Measurement 2 -> hits decoded.len() == 1 unapplied CountDoseData!
    let single_spec_cd = pad_n42(&minimal_2006_xml(&format!(
        r#"<Measurement>
    <Spectrum Detector="Solo" Type="PHA">
      <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </Measurement>
  <Measurement>
    <CountDoseData DetectorType="Neutron">
      <SampleLiveTime>PT10S</SampleLiveTime>
      <Counts>9</Counts>
    </CountDoseData>
  </Measurement>"#
    )));
    let mut sf_solo = SpecFile::new();
    assert!(sf_solo.load_n42_from_data(&single_spec_cd));
    assert_eq!(sf_solo.num_measurements(), 1);
    assert!(sf_solo.contained_neutron());
    assert!((sf_solo.neutron_counts_sum() - 9.0).abs() < 1e-4);
}

#[test]
fn decode_2006_portal_merges_raytheon_icd2_and_ssc_pacific() {
    let counts16 = counts_str(16, 1);
    let counts32 = counts_str(32, 1);

    // 1) Portal / ICD2 / Raytheon / Avid / Speed edge cases / CountDoseData under Measurement
    let portal_xml = pad_n42(&format!(
        r#"<N42InstrumentData xmlns:dndons="http://www.DNDO.gov/N42Schema/2006/DNDOSchema" xmlns:ray="ray" xmlns:dndoarns="dndoarns">
  <Measurement UUID="short-id-1">
    <DetectorData>
      <StartTime>2022-08-01T10:00:00Z</StartTime>
      <SampleRealTime>PT10S</SampleRealTime>
      <Speed Units="km/h">5.0</Speed>
      <!-- Avid 1-to-1 GrossCountMeasurement pairing + Detector attr from ancestor + CountDoseData by Detector -->
      <DetectorMeasurement Detector="DetAvid" DetectorType="NaI">
        <CountDoseData Detector="DetAvid" DetectorType="Gamma">
          <DoseRate Units="uSv/h">0.4</DoseRate>
        </CountDoseData>
        <SpectrumMeasurement>
          <StartTime>2022-08-01T10:00:00Z</StartTime>
          <Spectrum Detector="DetAvid">
            <RealTime>PT10S</RealTime><LiveTime>PT9.5S</LiveTime>
            <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
            <ChannelData>{counts16}</ChannelData>
          </Spectrum>
          <Spectrum Detector="DetOther">
            <RealTime>PT10S</RealTime><LiveTime>PT9.5S</LiveTime>
            <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
            <ChannelData>{counts16}</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
        <GrossCountMeasurement DetectorType="Neutron">
          <GrossCounts>11</GrossCounts>
        </GrossCountMeasurement>
      </DetectorMeasurement>
    </DetectorData>

    <!-- DetectorData: neutron-only spectrum combined into matching gamma spectrum (with >1% rt diff) -->
    <DetectorData>
      <StartTime>2022-08-01T10:01:00Z</StartTime>
      <Speed></Speed>
      <DetectorMeasurement Detector="ORTEC Portal">
        <SpectrumMeasurement>
          <Spectrum Detector="PortalGamma" Type="PHA">
            <RealTime>PT10S</RealTime><LiveTime>PT9.5S</LiveTime>
            <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
            <ChannelData>{counts16}</ChannelData>
          </Spectrum>
          <Spectrum Detector="PortalNeutron" Type="Neutron">
            <RealTime>PT10.3S</RealTime><LiveTime>PT10.3S</LiveTime>
            <ChannelData>22</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
      </DetectorMeasurement>
    </DetectorData>

    <!-- DetectorData: 2 gamma spectra + 1 GrossCountMeasurement ("Gamma"->"Neutron" name match) -->
    <DetectorData>
      <StartTime>2022-08-01T10:02:00Z</StartTime>
      <Speed>not_a_float</Speed>
      <DetectorMeasurement Detector="PortalSys">
        <SpectrumMeasurement>
          <Spectrum Detector="Lane1Gamma" Type="PHA">
            <RealTime>PT10S</RealTime><LiveTime>PT9.5S</LiveTime>
            <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
            <ChannelData>{counts16}</ChannelData>
          </Spectrum>
          <Spectrum Detector="Lane2Gamma" Type="PHA">
            <RealTime>PT10S</RealTime><LiveTime>PT9.5S</LiveTime>
            <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
            <ChannelData>{counts16}</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
        <GrossCountMeasurement Detector="Lane1Neutron" DetectorType="Neutron">
          <GrossCounts>33</GrossCounts>
        </GrossCountMeasurement>
      </DetectorMeasurement>
    </DetectorData>

    <!-- DetectorData: Avid 1-to-1 match (1 spectrum + 1 gross count) -->
    <DetectorData>
      <StartTime>2022-08-01T10:03:00Z</StartTime>
      <Speed>0.0</Speed>
      <DetectorMeasurement Detector="Avid1">
        <SpectrumMeasurement>
          <Spectrum Detector="Avid1" Type="PHA">
            <RealTime>PT10S</RealTime><LiveTime>PT9.5S</LiveTime>
            <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
            <ChannelData>{counts16}</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
        <GrossCountMeasurement Detector="Avid1" DetectorType="Neutron">
          <GrossCounts>7</GrossCounts>
        </GrossCountMeasurement>
      </DetectorMeasurement>
    </DetectorData>

    <!-- DetectorData: Raytheon dual-calibration with 1 valid + 1 invalid coefficient set -->
    <DetectorData>
      <StartTime>2022-08-01T10:04:00Z</StartTime>
      <DetectorMeasurement Detector="RayDet">
        <SpectrumMeasurement>
          <Spectrum Detector="RayDet" Type="PHA">
            <RealTime>PT10S</RealTime><LiveTime>PT9.5S</LiveTime>
            <ray:SpectrumSize>16</ray:SpectrumSize>
            <Calibration Type="Energy">
              <Equation Model="Polynomial">
                <Coefficients>0 -1.0</Coefficients>
                <Coefficients>0 -2.0</Coefficients>
              </Equation>
            </Calibration>
            <ChannelData>{counts32}</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
      </DetectorMeasurement>
    </DetectorData>

    <!-- ICD2 dndoarns:AnalysisResults -> AnalyzedGammaData with BackgroundSpectrum & SpectrumSummed -->
    <dndoarns:AnalysisResults>
      <dndoarns:AnalyzedGammaData>
        <dndoarns:BackgroundSpectrum Detector="ICD2Det" Type="PHA">
          <RealTime>PT30S</RealTime><LiveTime>PT29S</LiveTime>
          <ChannelData>{counts16}</ChannelData>
        </dndoarns:BackgroundSpectrum>
        <dndoarns:SpectrumSummed Detector="ICD2Det" Type="PHA" dndoarns:NuclidesIdentified="Cs-137, K-40">
          <RealTime>PT15S</RealTime><LiveTime>PT14S</LiveTime>
          <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
          <dndoarns:SubsetSampleList Detector="DetA">1 2 3 5</dndoarns:SubsetSampleList>
          <dndoarns:SubsetSampleList Detector="DetB">1 2 4</dndoarns:SubsetSampleList>
          <dndoarns:SubsetSampleList Detector="DetC">non_int_list</dndoarns:SubsetSampleList>
          <ChannelData>{counts16}</ChannelData>
        </dndoarns:SpectrumSummed>
      </dndoarns:AnalyzedGammaData>
    </dndoarns:AnalysisResults>

    <!-- IdentiFINDER / RadEagle CountDoseData under Measurement -->
    <CountDoseData DetectorType="Neutron">
      <Remark>Minimum</Remark>
      <StartTime>2022-08-01T10:00:00Z</StartTime>
      <SampleRealTime>PT10S</SampleRealTime>
      <CountRate Units="CPS">1.0</CountRate>
    </CountDoseData>
    <CountDoseData DetectorType="Neutron">
      <Remark>Maximum</Remark>
      <StartTime>2022-08-01T10:00:00Z</StartTime>
      <SampleRealTime>PT10S</SampleRealTime>
      <CountRate Units="CPM">1.0</CountRate>
    </CountDoseData>
    <CountDoseData DetectorType="Neutron">
      <StartTime>invalid_time_str</StartTime>
      <SampleRealTime>PT10S</SampleRealTime>
      <Counts>5</Counts>
    </CountDoseData>
  </Measurement>
  <!-- Second Measurement appends short UUID -->
  <Measurement UUID="short-id-2">
    <DetectorData>
      <DetectorMeasurement Detector="NoTimeDet">
        <SpectrumMeasurement>
          <Spectrum Detector="NoTimeDet" Type="PHA">
            <RealTime>PT10S</RealTime><LiveTime>PT9.5S</LiveTime>
            <ChannelData>{counts16}</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
      </DetectorMeasurement>
    </DetectorData>
    <CountDoseData DetectorType="Neutron">
      <StartTime>invalid_time_str</StartTime>
      <SampleRealTime>PT10S</SampleRealTime>
      <Counts>14</Counts>
    </CountDoseData>
  </Measurement>
</N42InstrumentData>"#
    ));

    let mut sf = SpecFile::new();
    assert!(sf.load_n42_from_data(&portal_xml));
    assert_eq!(sf.uuid(), "short-id-1 short-id-2");
    assert_eq!(sf.detector_type(), DetectorType::DetectiveEx200);
    // Check PortalGamma got PortalNeutron's counts + remark about Neutron Real Time
    assert!(
        sf.measurements()
            .iter()
            .any(|m| m.detector_name() == "PortalGamma"
                && m.contained_neutron()
                && (m.neutron_counts_sum() - 22.0).abs() < 1e-4
                && m.remarks().iter().any(|r| r.contains("Neutron Real Time")))
    );
    // Check ICD2 SpectrumSummed title contains Nuclides Reported & Detectors
    assert!(
        sf.measurements()
            .iter()
            .any(|m| m.title().contains("Nuclides Reported: Cs-137, K-40.")
                && m.title().contains("Detectors: DetA, DetB, DetC."))
    );

    // 2) SSC Pacific MPS Pod CPS -> counts multiplication fix (live_time >= 1.0 and < 1.0)
    let ssc_xml = pad_n42(&minimal_2006_xml(
        r#"<Measurement>
    <InstrumentInformation>
      <InstrumentType>SpecPortal</InstrumentType>
      <Manufacturer>SSC Pacific</Manufacturer>
      <InstrumentModel>MPS Pod v2</InstrumentModel>
    </InstrumentInformation>
    <DetectorData>
      <StartTime>2022-09-01T10:00:00Z</StartTime>
      <DetectorMeasurement Detector="Pod1">
        <SpectrumMeasurement>
          <Spectrum Detector="Pod1" Type="PHA">
            <RealTime>PT10S</RealTime>
            <LiveTime>PT10S</LiveTime>
            <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
            <ChannelData>1 2 3 4 5 6 7 8</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
        <GrossCountMeasurement Detector="Pod1" DetectorType="Neutron">
          <GrossCounts>2</GrossCounts>
        </GrossCountMeasurement>
      </DetectorMeasurement>
    </DetectorData>
    <DetectorData>
      <StartTime>2022-09-01T10:01:00Z</StartTime>
      <DetectorMeasurement Detector="Pod1">
        <SpectrumMeasurement>
          <Spectrum Detector="Pod1" Type="PHA">
            <RealTime>PT0.5S</RealTime>
            <LiveTime>PT0.5S</LiveTime>
            <Calibration Type="Energy"><Equation Model="Polynomial"><Coefficients>0 3.0</Coefficients></Equation></Calibration>
            <ChannelData>1 2 3 4 5 6 7 8</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
      </DetectorMeasurement>
    </DetectorData>
  </Measurement>"#,
    ));
    let mut sf_ssc = SpecFile::new();
    assert!(sf_ssc.load_n42_from_data(&ssc_xml));
    assert_eq!(sf_ssc.num_measurements(), 2);
    // First meas (lt=10): gamma sum = (1+..+8)*10 = 360, neutron = 2*10 = 20
    let m_long = sf_ssc
        .measurements()
        .iter()
        .find(|m| m.live_time() > 5.0)
        .unwrap();
    assert!((m_long.gamma_count_sum() - 360.0).abs() < 1e-3);
    assert!((m_long.neutron_counts_sum() - 20.0).abs() < 1e-3);
    assert!(
        m_long
            .remarks()
            .iter()
            .any(|r| r.contains("mutliplied by live time"))
    );
    // Second meas (lt=0.5 < 1.0): unchanged gamma sum = 36
    let m_short = sf_ssc
        .measurements()
        .iter()
        .find(|m| m.live_time() < 1.0)
        .unwrap();
    assert!((m_short.gamma_count_sum() - 36.0).abs() < 1e-3);
}

#[test]
fn decode_2006_xmlns_prefix_discovery_and_wrapper_parent() {
    let counts = counts_str(8, 1);

    // 1) Prefix on grandchild / custom xmlns:myn42 attribute
    let ns_xml = pad_n42(&format!(
        r#"<N42InstrumentData xmlns:myn42="http://example.com/n42">
  <Measurement>
    <myn42:DetectorData>
      <myn42:Spectrum Detector="DetNS" Type="PHA">
        <myn42:RealTime>PT5S</myn42:RealTime>
        <myn42:LiveTime>PT4.5S</myn42:LiveTime>
        <myn42:ChannelData>{counts}</myn42:ChannelData>
      </myn42:Spectrum>
    </myn42:DetectorData>
  </Measurement>
</N42InstrumentData>"#
    ));
    let mut sf = SpecFile::new();
    assert!(sf.load_n42_from_data(&ns_xml));
    assert_eq!(sf.num_measurements(), 1);

    // 2) Wrapper where doc_parent holds sibling N42InstrumentData (hits find_n42_instrument_data_node L272-281)
    let wrapped_xml = pad_n42(&format!(
        r#"<OuterDoc>
  <InnerHolder>
    <Measurement>
      <Spectrum Detector="DetW" Type="PHA">
        <RealTime>PT5S</RealTime>
        <LiveTime>PT4.5S</LiveTime>
        <ChannelData>{counts}</ChannelData>
      </Spectrum>
    </Measurement>
  </InnerHolder>
  <N42InstrumentData>
    <InstrumentInformation>
      <dndons:NonlinearityCorrection Detector="DetW">
        <dndons:Deviation>661.7 0.5</dndons:Deviation>
      </dndons:NonlinearityCorrection>
    </InstrumentInformation>
  </N42InstrumentData>
</OuterDoc>"#
    ));
    let mut sf_w = SpecFile::new();
    assert!(sf_w.load_n42_from_data(&wrapped_xml));
    assert_eq!(sf_w.num_measurements(), 1);

    // Verify derived_data_properties constants are exercised in decode/encode
    assert_ne!(derived_data_properties::IS_DERIVED, 0);
}

// ============================================================================
// 6. Pass-2 targeted coverage tests: closing remaining gaps in decode_2012,
//    encode_2006, decode_2006, encode_2012, helpers, and mod
// ============================================================================

#[test]
fn pass2_decode_2012_and_encode_2012_remaining_paths() {
    let counts = counts_str(16, 4);

    // 1) Multi-spectrum unmatched DoseRate (non-geiger warning + gmtu silent),
    //    RadMeasurement Parser Warning, Spectrum RealTimeDuration override,
    //    invalid calibration error warning, non-derived "-DetSum" spectrum,
    //    RadDetectorState with Good quality + StateVector (hits encode_2012 L477-479),
    //    ExposureRate missing det ref on named single detector,
    //    RadInstrumentInformation Remark, short RadInstrumentDescription (<8 chars),
    //    direct-text RadInstrumentVersion, Software="Unknown" skipped on encode,
    //    RadDetectorInformation without id (RadDetectorName + Reference attr),
    //    RadDetectorCharacteristics Sensor Make/Model/Serial + other,
    //    _intercal_ duplicate calibs on same detector/time,
    //    Tag: &amp;#13; (literal &#13; after XML unescaping -> hits helpers L106-111!)
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadInstrumentInformation id="InstInfo1">
    <Remark>InstInfo Remark 1</Remark>
    <RadInstrumentManufacturerName>ORTEC</RadInstrumentManufacturerName>
    <RadInstrumentModelName>Detective-X</RadInstrumentModelName>
    <RadInstrumentDescription>Tiny</RadInstrumentDescription>
    <RadInstrumentVersion>v9.8.7</RadInstrumentVersion>
    <RadInstrumentVersion>
      <RadInstrumentComponentName>Software</RadInstrumentComponentName>
      <RadInstrumentComponentVersion>Unknown</RadInstrumentComponentVersion>
    </RadInstrumentVersion>
  </RadInstrumentInformation>

  <RadDetectorInformation id="DetGoodLoc">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>HPGe</RadDetectorKindCode>
    <RadDetectorDescription>Primary HPGe, Gamma and Neutron</RadDetectorDescription>
    <RadDetectorCharacteristics>
      <Characteristic>
        <CharacteristicName>Sensor Make</CharacteristicName>
        <CharacteristicValue>ORTEC</CharacteristicValue>
      </Characteristic>
      <Characteristic>
        <CharacteristicName>Sensor Model</CharacteristicName>
        <CharacteristicValue>Detective-X</CharacteristicValue>
      </Characteristic>
      <Characteristic>
        <CharacteristicName>Sensor Serial</CharacteristicName>
        <CharacteristicValue>DX-001</CharacteristicValue>
      </Characteristic>
      <Characteristic>
        <CharacteristicName>ExtraAttr</CharacteristicName>
        <CharacteristicValue>ExtraVal</CharacteristicValue>
      </Characteristic>
    </RadDetectorCharacteristics>
  </RadDetectorInformation>
  <RadDetectorInformation>
    <RadDetectorName>DetByName</RadDetectorName>
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
  </RadDetectorInformation>
  <RadDetectorInformation Reference="DetByRef">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
  </RadDetectorInformation>
  <RadDetectorInformation id="DetNeut">
    <RadDetectorCategoryCode>Neutron</RadDetectorCategoryCode>
  </RadDetectorInformation>

  <EnergyCalibration id="CalGood1"><CoefficientValues>0 3.0 0.0</CoefficientValues></EnergyCalibration>
  <EnergyCalibration id="CalGood2"><CoefficientValues>0 3.5 0.0</CoefficientValues></EnergyCalibration>
  <EnergyCalibration id="CalInvalid"><CoefficientValues>0 -5.0</CoefficientValues></EnergyCalibration>

  <!-- Sample 1: 2 spectra + unmatched DoseRate (non-geiger & gmtu) + Parser Warning + -DetSum + _intercal_ -->
  <RadMeasurement id="Sample1">
    <Remark>Parser Warning: RadMeasWarn</Remark>
    <MeasurementClassCode></MeasurementClassCode>
    <StartDateTime>2023-06-01T10:00:00Z</StartDateTime>
    <RealTimeDuration></RealTimeDuration>
    <OccupancyIndicator></OccupancyIndicator>
    <RadDetectorState radDetectorInformationReference="DetGoodLoc">
      <StateVector>
        <SpeedValue>3.5</SpeedValue>
        <GeographicPoint>
          <LatitudeValue>37.5</LatitudeValue>
          <LongitudeValue>-121.5</LongitudeValue>
        </GeographicPoint>
      </StateVector>
    </RadDetectorState>
    <Spectrum id="Sample1Det0-DetSum" radDetectorInformationReference="DetGoodLoc" energyCalibrationReference="CalGood1">
      <Remark>Tag: &amp;#13;</Remark>
      <RealTimeDuration>PT10S</RealTimeDuration>
      <LiveTimeDuration>PT9S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum id="Sample1Det0B" radDetectorInformationReference="DetGoodLoc" energyCalibrationReference="CalGood2">
      <RealTimeDuration>PT10S</RealTimeDuration>
      <LiveTimeDuration>PT9S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum id="Sample1BadCal" radDetectorInformationReference="DetByName" energyCalibrationReference="CalInvalid">
      <RealTimeDuration>PT10S</RealTimeDuration>
      <LiveTimeDuration></LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <!-- Detective-X GrossCounts (hits ORTEC Detective-X neutron live time override L928-929) -->
    <GrossCounts id="Sample1Neut" radDetectorInformationReference="DetNeut">
      <LiveTimeDuration>PT8S</LiveTimeDuration>
      <CountData>15</CountData>
    </GrossCounts>
    <!-- Unmatched DoseRates on multi-spectrum measurement -> hits L1062-1073! -->
    <DoseRate id="dr_unmatched" radDetectorInformationReference="MissingDetX">
      <DoseRateValue units="uSv/h">0.42</DoseRateValue>
    </DoseRate>
    <DoseRate id="dr_geiger" radDetectorInformationReference="GMTube0">
      <DoseRateValue units="uSv/h">0.42</DoseRateValue>
    </DoseRate>
  </RadMeasurement>

  <!-- Sample 2: single named spectrum + ExposureRate without radDetectorInformationReference -> hits L1113-1115! -->
  <RadMeasurement id="Sample2">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <StartDateTime>2023-06-01T10:01:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum id="Sample2Det0" radDetectorInformationReference="DetByRef" energyCalibrationReference="CalGood1">
      <LiveTimeDuration>PT9.5S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <ExposureRate>
      <ExposureRateValue>2.5</ExposureRateValue>
    </ExposureRate>
  </RadMeasurement>

  <!-- Empty AverageDoseRateValue to hit helpers::xml_value_to_flt L75 -->
  <AnalysisResults>
    <DoseAnalysisResults>
      <AverageDoseRateValue></AverageDoseRateValue>
      <TotalDoseValue>3.0</TotalDoseValue>
    </DoseAnalysisResults>
  </AnalysisResults>
</RadInstrumentData>"#
    );

    let mut sf = SpecFile::new();
    assert!(sf.load_n42_from_data(&pad_n42(&xml)));
    assert!(sf.remarks().iter().any(|r| r == "InstInfo Remark 1"));
    assert!(
        sf.remarks()
            .iter()
            .any(|r| r == "Instrument Description: Tiny")
    );
    assert!(sf.measurements().iter().any(|m| m.pcf_tag() == 13));
    assert!(
        sf.measurements()
            .iter()
            .any(|m| (m.exposure_rate() - 2.5).abs() < 1e-4)
    );
    assert!(sf.measurements().iter().any(|m| {
        m.parse_warnings()
            .iter()
            .any(|w| w.contains("Unable to match dose rate"))
    }));
    assert!(
        sf.measurements()
            .iter()
            .any(|m| m.detector_name().contains("_intercal_"))
    );

    // Round-trip through write_2012_n42 (exercises Good-quality RadDetectorState L477-479,
    // Software="Unknown" skip L609, gamma+neutron det description L709)
    let mut out12 = Vec::new();
    assert!(sf.write_2012_n42(&mut out12));
    assert!(!out12.is_empty());

    // 2) Symetrica special measurement combining with exposure_rate + StabMeasurement + CalMeasurementGamma
    let sym_xml = pad_n42(&format!(
        r#"<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadInstrumentInformation id="I1">
    <RadInstrumentManufacturerName>Symetrica</RadInstrumentManufacturerName>
    <RadInstrumentModelName>VeriFinder</RadInstrumentModelName>
  </RadInstrumentInformation>
  <RadDetectorInformation id="GammaDet"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <RadDetectorInformation id="NeutDet"><RadDetectorCategoryCode>Neutron</RadDetectorCategoryCode></RadDetectorInformation>
  <EnergyCalibration id="C1"><CoefficientValues>0 3.0</CoefficientValues></EnergyCalibration>
  <RadMeasurement id="BackgroundMeasureGamma">
    <MeasurementClassCode>Background</MeasurementClassCode>
    <StartDateTime>2023-07-01T10:00:00Z</StartDateTime>
    <RealTimeDuration>PT30S</RealTimeDuration>
    <Spectrum id="BG1" radDetectorInformationReference="GammaDet" energyCalibrationReference="C1">
      <LiveTimeDuration>PT29S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <ExposureRate radDetectorInformationReference="GammaDet"><ExposureRateValue>1.0</ExposureRateValue></ExposureRate>
    <DoseRate radDetectorInformationReference="GammaDet"><DoseRateValue>0.2</DoseRateValue></DoseRate>
  </RadMeasurement>
  <RadMeasurement id="BackgroundMeasureNeut">
    <MeasurementClassCode>Background</MeasurementClassCode>
    <StartDateTime>2023-07-01T10:00:02Z</StartDateTime>
    <RealTimeDuration>PT30S</RealTimeDuration>
    <GrossCounts id="BGN1" radDetectorInformationReference="NeutDet">
      <LiveTimeDuration>PT30S</LiveTimeDuration>
      <CountData>18</CountData>
    </GrossCounts>
    <ExposureRate radDetectorInformationReference="NeutDet"><ExposureRateValue>0.5</ExposureRateValue></ExposureRate>
    <DoseRate radDetectorInformationReference="NeutDet"><DoseRateValue>0.1</DoseRateValue></DoseRate>
  </RadMeasurement>
  <RadMeasurement id="StabMeasurement">
    <MeasurementClassCode>IntrinsicActivity</MeasurementClassCode>
    <StartDateTime>2023-07-01T10:01:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum id="Stab1" radDetectorInformationReference="GammaDet" energyCalibrationReference="C1">
      <LiveTimeDuration>PT9.5S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </RadMeasurement>
  <RadMeasurement id="CalMeasurementGamma">
    <MeasurementClassCode>Calibration</MeasurementClassCode>
    <StartDateTime>2023-07-01T10:02:00Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum id="Cal1" radDetectorInformationReference="GammaDet" energyCalibrationReference="C1">
      <LiveTimeDuration>PT9.5S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </RadMeasurement>
</RadInstrumentData>"#
    ));
    let mut sf_sym = SpecFile::new();
    assert!(sf_sym.load_n42_from_data(&sym_xml));
    // Combined gamma+neutron background should have exposure_rate = 1.5 and dose_rate = 0.3
    let bg = sf_sym
        .measurements()
        .iter()
        .find(|m| m.source_type() == SourceType::Background)
        .unwrap();
    assert!(bg.contained_neutron());
    assert!((bg.exposure_rate() - 1.5).abs() < 1e-4);
    assert!((bg.dose_rate() - 0.3).abs() < 1e-4);
}

#[test]
fn pass2_decode_2006_and_encode_2006_remaining_paths() {
    let counts = counts_str(16, 2);

    // 1) Remark detector_name_from_remark & sample_num_from_remark replacement warnings,
    //    <ChannelData><Data>...</Data></ChannelData>, empty & invalid <Coordinates>,
    //    Measurement & N42InstrumentData Parser Warning remarks,
    //    <Event><N42InstrumentData> nested inside wrapper (find_n42_instrument_data_node L267-269),
    //    and <OtherChild><N42InstrumentData> under doc_parent (L275-281),
    //    GrossCounts non-numeric, neutron spectrum different start time (L2479-2482),
    //    gamma already containing different neutron counts (L2548-2550)
    let spec_remark_xml = format!(
        r#"<Spectrum Detector="DetAttr" SampleNumber="5" Type="PHA">
          <Remark>Sample 3 Detector Aa1 Speed 2.5 m/s</Remark>
          <Remark>Sample 4 Detector Ba2</Remark>
          <RealTime>PT10S</RealTime>
          <LiveTime>PT9S</LiveTime>
          <ChannelData><Data>{counts}</Data></ChannelData>
        </Spectrum>"#
    );
    let node = parse_xml(spec_remark_xml.as_bytes()).unwrap();
    let mut m = Measurement::new();
    m.set_sample_number(-1);
    m.set_info_from_2006_n42_spectrum_node(&node).unwrap();
    assert_eq!(m.detector_name(), "DetAttr");
    assert_eq!(m.sample_number(), 5);
    assert!(
        m.parse_warnings()
            .iter()
            .any(|w| w.contains("Found another detector name"))
    );
    assert!(
        m.parse_warnings()
            .iter()
            .any(|w| w.contains("Replaced sample number"))
    );
    assert!(
        m.parse_warnings()
            .iter()
            .any(|w| w.contains("Replacing detector name"))
    );

    // GrossCountMeasurement with non-numeric GrossCounts (hits L1577-1579)
    let bad_gc = parse_xml(br#"<GrossCountMeasurement DetectorType="Neutron"><GrossCounts>not_a_float</GrossCounts></GrossCountMeasurement>"#).unwrap();
    let mut mg = Measurement::new();
    mg.set_n42_2006_gross_count_node_info(&bad_gc).unwrap();
    assert!((mg.neutron_counts_sum() - 0.0).abs() < 1e-6);

    // Spectrometer 2 spectra + CountDoseData in SECOND Measurement (hits L2059-2065!) + bad/empty Coordinates
    let spec2_cd = pad_n42(&minimal_2006_xml(&format!(
        r#"<Remark>Parser Warning: TopDocWarn</Remark>
  <Measurement>
    <InstrumentLocation><Coordinates>abc def</Coordinates></InstrumentLocation>
    <Spectrum Detector="Det1" Type="PHA">
      <SourceType>Item</SourceType>
      <StartTime>2023-08-01T10:00:00Z</StartTime>
      <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <Spectrum Detector="Det1" Type="PHA">
      <SourceType>Background</SourceType>
      <StartTime>2023-08-01T09:50:00Z</StartTime>
      <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </Measurement>
  <Measurement>
    <InstrumentLocation><Coordinates></Coordinates></InstrumentLocation>
    <CountDoseData DetectorType="Neutron">
      <StartTime>2023-08-01T10:00:00Z</StartTime>
      <SampleRealTime>PT10S</SampleRealTime>
      <CountRate Units="CPS">4.0</CountRate>
    </CountDoseData>
  </Measurement>"#
    )));
    let mut sf_cd = SpecFile::new();
    assert!(sf_cd.load_n42_from_data(&spec2_cd));
    assert!((sf_cd.neutron_counts_sum() - 40.0).abs() < 1e-3);
    assert!(
        sf_cd
            .parse_warnings()
            .iter()
            .any(|w| w.contains("TopDocWarn"))
    );

    // Portal: Parser Warning on Measurement + SpectrumMeasurement, neutron/gamma start_time mismatch (L2479-2482),
    // and existing neutron counts mismatch with GrossCountMeasurement (L2548-2550)
    let portal2 = pad_n42(&minimal_2006_xml(&format!(
        r#"<Measurement>
    <Remark>Parser Warning: MeasLvlWarn</Remark>
    <DetectorData>
      <DetectorMeasurement Detector="Sys1">
        <SpectrumMeasurement>
          <Remark>Parser Warning: SpecMeasWarn</Remark>
          <Spectrum Detector="DetXGamma" Type="PHA">
            <StartTime>2023-08-01T11:00:00Z</StartTime>
            <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
            <ChannelData>{counts}</ChannelData>
          </Spectrum>
          <Spectrum Detector="DetXNeutron" Type="Neutron">
            <StartTime>2023-08-01T11:05:00Z</StartTime>
            <RealTime>PT10S</RealTime><LiveTime>PT10S</LiveTime>
            <ChannelData>5</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
      </DetectorMeasurement>
    </DetectorData>
    <DetectorData>
      <StartTime>2023-08-01T11:10:00Z</StartTime>
      <DetectorMeasurement Detector="Sys2">
        <CountDoseData Detector="DetY" DetectorType="Neutron">
          <SampleLiveTime>PT10S</SampleLiveTime>
          <Counts>5</Counts>
        </CountDoseData>
        <SpectrumMeasurement>
          <Spectrum Detector="DetY" Type="PHA">
            <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
            <ChannelData>{counts}</ChannelData>
          </Spectrum>
          <Spectrum Detector="DetZ" Type="PHA">
            <RealTime>PT10S</RealTime><LiveTime>PT9S</LiveTime>
            <ChannelData>{counts}</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
        <GrossCountMeasurement Detector="DetY" DetectorType="Neutron">
          <GrossCounts>99</GrossCounts>
        </GrossCountMeasurement>
      </DetectorMeasurement>
    </DetectorData>
  </Measurement>"#
    )));
    let mut sf_p2 = SpecFile::new();
    assert!(sf_p2.load_n42_from_data(&portal2));
    assert!(
        sf_p2
            .parse_warnings()
            .iter()
            .any(|w| w.contains("MeasLvlWarn"))
    );

    // Wrapper with <Event><N42InstrumentData> (hits L267-269) & wrapper with sibling <Sub><N42InstrumentData> (L275-281)
    let wrap_event = pad_n42(&format!(
        r#"<OuterWrap>
  <FirstHolder>
    <Measurement>
      <Spectrum Detector="W1" Type="PHA"><RealTime>PT5S</RealTime><LiveTime>PT4S</LiveTime><ChannelData>{counts}</ChannelData></Spectrum>
    </Measurement>
  </FirstHolder>
  <Event>
    <N42InstrumentData>
      <InstrumentInformation>
        <dndons:NonlinearityCorrection Detector="W1"><dndons:Deviation>661.7 0.2</dndons:Deviation></dndons:NonlinearityCorrection>
      </InstrumentInformation>
    </N42InstrumentData>
  </Event>
</OuterWrap>"#
    ));
    let mut sf_we = SpecFile::new();
    assert!(sf_we.load_n42_from_data(&wrap_event));
    assert_eq!(sf_we.num_measurements(), 1);

    let wrap_sub = pad_n42(&format!(
        r#"<OuterWrap>
  <FirstHolder>
    <Measurement>
      <Spectrum Detector="W2" Type="PHA"><RealTime>PT5S</RealTime><LiveTime>PT4S</LiveTime><ChannelData>{counts}</ChannelData></Spectrum>
    </Measurement>
  </FirstHolder>
  <OtherChild>
    <N42InstrumentData>
      <InstrumentInformation>
        <dndons:NonlinearityCorrection Detector="W2"><dndons:Deviation>661.7 0.3</dndons:Deviation></dndons:NonlinearityCorrection>
      </InstrumentInformation>
    </N42InstrumentData>
  </OtherChild>
</OuterWrap>"#
    ));
    let mut sf_ws = SpecFile::new();
    assert!(sf_ws.load_n42_from_data(&wrap_sub));
    assert_eq!(sf_ws.num_measurements(), 1);

    // Prefix on first child (hits helpers::get_n42_xmlns L157)
    let first_child_ns = pad_n42(&format!(
        r#"<N42InstrumentData xmlns:custom="http://example.com/c">
  <custom:Measurement>
    <custom:DetectorData>
      <custom:Spectrum Detector="FC1" Type="PHA">
        <custom:RealTime>PT5S</custom:RealTime>
        <custom:LiveTime>PT4.5S</custom:LiveTime>
        <custom:ChannelData>{counts}</custom:ChannelData>
      </custom:Spectrum>
    </custom:DetectorData>
  </custom:Measurement>
</N42InstrumentData>"#
    ));
    let mut sf_fc = SpecFile::new();
    assert!(sf_fc.load_n42_from_data(&first_child_ns));

    // encode_2006: multi-detector sample with earlier start_time, NaN -> valid -> max speed,
    // Unknown -> NotOccupied -> Occupied, empty remarks with speed, non-empty remarks,
    // AND sweep FailAfterWriter across output length to exercise all write! error paths!
    let multi_2012 = pad_n42(&format!(
        r#"<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadInstrumentInformation id="I1">
    <RadInstrumentManufacturerName>MfrA</RadInstrumentManufacturerName>
    <RadInstrumentModelName>ModA</RadInstrumentModelName>
    <RadInstrumentIdentifier>ID-A</RadInstrumentIdentifier>
    <RadInstrumentDescription>Lane 2 Location SiteB Inspection: Sec</RadInstrumentDescription>
    <RadInstrumentClassCode>Portal Monitor</RadInstrumentClassCode>
    <RadInstrumentCharacteristics>
      <CharacteristicGroup>
        <Characteristic><CharacteristicName>Operator Name</CharacteristicName><CharacteristicValue>Bob</CharacteristicValue></Characteristic>
      </CharacteristicGroup>
    </RadInstrumentCharacteristics>
  </RadInstrumentInformation>
  <RadDetectorInformation id="D1"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <RadDetectorInformation id="D2"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <RadDetectorInformation id="D3"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <EnergyCalibration id="C1">
    <CoefficientValues>0 3.0</CoefficientValues>
    <EnergyValues>661.7</EnergyValues>
    <EnergyDeviationValues>1.0</EnergyDeviationValues>
  </EnergyCalibration>
  <RadMeasurement id="Sample1">
    <StartDateTime>2023-09-01T10:00:10Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <Spectrum id="Sample1Det0" radDetectorInformationReference="D1" energyCalibrationReference="C1">
      <LiveTimeDuration>PT9S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
    <DoseRate radDetectorInformationReference="D1"><DoseRateValue>1.2</DoseRateValue></DoseRate>
    <GrossCounts id="Sample1N0" radDetectorInformationReference="D1">
      <LiveTimeDuration>PT10S</LiveTimeDuration>
      <CountData>5</CountData>
    </GrossCounts>
  </RadMeasurement>
  <RadMeasurement id="Sample1">
    <StartDateTime>2023-09-01T10:00:05Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <OccupancyIndicator>false</OccupancyIndicator>
    <RadInstrumentState><StateVector><SpeedValue>2.0</SpeedValue></StateVector></RadInstrumentState>
    <Spectrum id="Sample1Det1" radDetectorInformationReference="D2" energyCalibrationReference="C1">
      <LiveTimeDuration>PT9S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </RadMeasurement>
  <RadMeasurement id="Sample1">
    <StartDateTime>2023-09-01T10:00:05Z</StartDateTime>
    <RealTimeDuration>PT10S</RealTimeDuration>
    <OccupancyIndicator>true</OccupancyIndicator>
    <RadInstrumentState><StateVector><SpeedValue>5.5</SpeedValue></StateVector></RadInstrumentState>
    <Spectrum id="Sample1Det2" radDetectorInformationReference="D3" energyCalibrationReference="C1">
      <Remark>Survey 1 D3 Speed 5.5 m/s</Remark>
      <LiveTimeDuration>PT9S</LiveTimeDuration>
      <ChannelData>{counts}</ChannelData>
    </Spectrum>
  </RadMeasurement>
</RadInstrumentData>"#
    ));
    let mut sf_m = SpecFile::new();
    assert!(sf_m.load_n42_from_data_with_cleanup(
        &multi_2012,
        cleanup_flags::DONT_CHANGE_OR_REORDER_SAMPLES
    ));
    let mut full06 = Vec::new();
    assert!(sf_m.write_2006_n42(&mut full06));
    let full_len = full06.len();
    // Sweep FailAfterWriter across every ~20-byte boundary to test all write! error paths cleanly
    let mut pos = 0usize;
    while pos < full_len {
        let mut fw = FailAfterWriter { remaining: pos };
        assert!(!sf_m.write_2006_n42(&mut fw));
        pos += 20;
    }
    // Also sweep over every instrument_type branch with tiny fail limits
    for itype in [
        "PortalMonitor",
        "Portal Monitor",
        "Radionuclide Identifier",
        "Spectroscopic Portal Monitor",
        "Personal Radiation Detector",
        "Transportable System",
        "Gamma Handheld",
        "CustomOther",
    ] {
        sf_m.set_instrument_type(itype);
        for lim in [420usize, 460, 490, 520, 560, 600] {
            let mut fw = FailAfterWriter { remaining: lim };
            let _ = sf_m.write_2006_n42(&mut fw);
        }
    }
}
