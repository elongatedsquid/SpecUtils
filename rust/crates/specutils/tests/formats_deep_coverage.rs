// Deep parser & writer coverage tests for spectrum file formats:
// csv, spc, spe, pcf, gr135, radiacode, asc, camio, cnf (plus secondary format quick wins).
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::io::{Cursor, Seek, SeekFrom};
use std::sync::Arc;

use specutils::camio::{
    CamBlock, Camio, CnfGenieExtras, DetInfo, EfficiencyModel, EfficiencyPoint, LibraryLine, Line,
    Nuclide, Peak, cam_datetime_to_time_point, cam_duration_to_seconds, half_life_unit_to_seconds,
    ieee_to_vax_f32, ieee_to_vax_f64, seconds_to_cam_duration, time_point_to_cam_datetime,
    vax_to_ieee_f32, vax_to_ieee_f64,
};
use specutils::date_time::TimePoint;
use specutils::energy_calibration::{EnergyCalType, EnergyCalibration};
use specutils::spec_file::{
    DetectorType, Measurement, OccupancyStatus, SourceType, SpcBinaryType, SpecFile,
};

fn make_poly_cal(nch: usize, coeffs: &[f32]) -> Arc<EnergyCalibration> {
    let mut cal = EnergyCalibration::new();
    cal.set_polynomial(nch, coeffs, &[]).unwrap();
    Arc::new(cal)
}

fn make_frf_cal(nch: usize, coeffs: &[f32], dev: &[(f32, f32)]) -> Arc<EnergyCalibration> {
    let mut cal = EnergyCalibration::new();
    cal.set_full_range_fraction(nch, coeffs, dev).unwrap();
    Arc::new(cal)
}

fn make_lce_cal(nch: usize, edges: Vec<f32>) -> Arc<EnergyCalibration> {
    let mut cal = EnergyCalibration::new();
    cal.set_lower_channel_energy(nch, edges).unwrap();
    Arc::new(cal)
}

fn make_basic_meas(nch: usize, live: f32, real: f32) -> Measurement {
    let mut m = Measurement::new();
    m.set_detector_name("DetA");
    m.set_sample_number(1);
    m.set_title("Test Spectrum");
    m.set_source_type(SourceType::Foreground);
    m.set_start_time(TimePoint::from_micros(1_700_000_000_000_000));
    let counts: Vec<f32> = (0..nch).map(|i| (i % 25 + 1) as f32).collect();
    m.set_gamma_counts(Some(Arc::new(counts)), live, real);
    m.set_energy_calibration(make_poly_cal(nch, &[0.0, 3.0]))
        .unwrap();
    m
}

// ============================================================================
// 1. CSV / TXT / RadAssist / D3S / GR135_txt / SRPM210 / Avid
// ============================================================================

#[test]
fn test_csv_four_float_header_variants_and_heuristics() {
    // Variant A: 8 Remark lines + 4-float header + single line of 80 channel counts at EOF
    // (fails avid because first line has letters, exercises set_info_from_txt_or_csv_inner L2000-2028)
    let mut txt_a = String::new();
    for r in 0..8 {
        txt_a.push_str(&format!("Remark: header line {r}\n"));
    }
    txt_a.push_str("60.0 0.0 3.0 0.0001\n");
    for i in 0..80 {
        if i > 0 {
            txt_a.push(' ');
        }
        txt_a.push_str(&format!("{}", (i % 10) + 1));
    }
    let mut m = Measurement::new();
    let mut cur = Cursor::new(txt_a.as_bytes());
    m.set_info_from_txt_or_csv(&mut cur).unwrap();
    assert_eq!(m.num_gamma_channels(), 80);
    assert_eq!(m.energy_calibration_model(), EnergyCalType::Polynomial);
    assert!(m.gamma_count_sum() > 0.0);

    // Variant B: 4-float header + 2-column channel/count lines (80 channels, fails avid because <127,
    // exercises L2029-2058)
    let mut txt_b = String::from("45.5 0.0 3.0 0.0\n");
    for i in 0..80 {
        if i == 10 {
            txt_b.push('\n'); // blank line inside 2-column table
        }
        txt_b.push_str(&format!("{i} {}\n", i + 2));
    }
    let mut m_b = Measurement::new();
    let mut cur_b = Cursor::new(txt_b.as_bytes());
    m_b.set_info_from_txt_or_csv(&mut cur_b).unwrap();
    assert_eq!(m_b.num_gamma_channels(), 79); // line 0 peeked, remaining 79 pushed
    assert!((m_b.live_time() - 45.5).abs() < 1e-3);
    assert_eq!(m_b.energy_calibration_model(), EnergyCalType::Polynomial);

    // Variant C: 4-float line that is actually a 4-column data table (triggers rewind at L2061)
    let mut txt_c = String::new();
    for i in 0..20 {
        txt_c.push_str(&format!(
            "{i} {:.1} {:.1} 1.0\n",
            i as f32 * 5.0,
            (i + 1) as f32
        ));
    }
    let mut m_c = Measurement::new();
    let mut cur_c = Cursor::new(txt_c.as_bytes());
    m_c.set_info_from_txt_or_csv(&mut cur_c).unwrap();
    assert_eq!(m_c.num_gamma_channels(), 20);

    // Variant D: 3-column with float first column (Energy, Counts, extra) and scientific notation + semicolon
    let mut txt_d = String::new();
    for i in 0..20 {
        txt_d.push_str(&format!(
            "{:.2e};{};1\n",
            (i as f64) * 10.0 + 0.5,
            (i + 1) * 3
        ));
    }
    let mut m_d = Measurement::new();
    let mut cur_d = Cursor::new(txt_d.as_bytes());
    m_d.set_info_from_txt_or_csv(&mut cur_d).unwrap();
    assert_eq!(m_d.num_gamma_channels(), 20);
    assert_eq!(
        m_d.energy_calibration_model(),
        EnergyCalType::LowerChannelEdge
    );

    // Variant E: 2-column headerless with eV-scale energies (>20000 in ch 1 -> auto-scaled by 0.001)
    let mut txt_e = String::new();
    for i in 0..20 {
        txt_e.push_str(&format!("{:.1}, {}\n", (i as f64) * 25000.0, i + 5));
    }
    let mut m_e = Measurement::new();
    let mut cur_e = Cursor::new(txt_e.as_bytes());
    m_e.set_info_from_txt_or_csv(&mut cur_e).unwrap();
    assert_eq!(m_e.num_gamma_channels(), 20);
    assert!(m_e.gamma_energy_max() < 1000.0);

    // Error cases: headerless single column, efficiency CSV, decreasing energy, invalid digit line
    let mut cur_single = Cursor::new(b"10\n20\n30\n40\n50\n60\n70\n80\n90\n100\n".as_slice());
    assert!(
        Measurement::new()
            .set_info_from_txt_or_csv(&mut cur_single)
            .is_err()
    );

    let eff_csv = "Energy (keV), Efficiency\n60, 0.01\n122, 0.02\n662, 0.005\n";
    let mut cur_eff = Cursor::new(eff_csv.as_bytes());
    assert!(
        Measurement::new()
            .set_info_from_txt_or_csv(&mut cur_eff)
            .is_err()
    );

    let eff_csv2 = "Note, Energy, Efficiency\n1, 60, 0.01\n";
    let mut cur_eff2 = Cursor::new(eff_csv2.as_bytes());
    assert!(
        Measurement::new()
            .set_info_from_txt_or_csv(&mut cur_eff2)
            .is_err()
    );

    let dec_e = "Energy, Counts\n100, 5\n50, 10\n200, 3\n";
    let mut cur_dec = Cursor::new(dec_e.as_bytes());
    assert!(
        Measurement::new()
            .set_info_from_txt_or_csv(&mut cur_dec)
            .is_err()
    );
}

#[test]
fn test_csv_headers_metadata_calibcoeff_and_write_txt_csv() {
    // Rich TXT metadata: Remark with starttime/livetime/realtime/sample/speed/detector,
    // CalibCoeff a/b/c/d, Energy Calibration offset/slope/quadratic, MeV/eV units, inline keV counts,
    // NeutronCount, SampleNumber, DetectorName, DetectorType, Title, LiveTime/RealTime missing one.
    let mut txt = String::from(concat!(
        "Remark: StartTime, 2023-05-01T12:00:00, LiveTime, 30s, RealTime, 35s\n",
        "Remark: Survey 4 Speed 2.5 m/s Aa1\n",
        "Remark: Plain custom remark\n",
        "DetectorName, MyDet\n",
        "DetectorType, HPGe\n",
        "SampleNumber, 4\n",
        "Title: Custom TXT Title\n",
        "NeutronCount, 12.5\n",
        "CalibCoeff: d=0.0 c=3.0 b=0.0001 a=0.0\n",
        "Channel\tCounts\n",
    ));
    for i in 0..32 {
        txt.push_str(&format!("{i}\t{}\n", (i + 1) * 2));
    }
    let mut sf = SpecFile::new();
    let mut cur = Cursor::new(txt.as_bytes());
    assert!(sf.load_from_txt_or_csv(&mut cur));
    assert_eq!(sf.num_measurements(), 1);
    let m = &sf.measurements()[0];
    assert_eq!(m.num_gamma_channels(), 32);
    assert!(m.contained_neutron());
    assert!((m.neutron_counts_sum() - 12.5).abs() < 1e-4);
    assert_eq!(m.energy_calibration_model(), EnergyCalType::Polynomial);

    // Inline "Energy (keV) Counts" single header + MeV unit test + Energy Calibration header
    let mut txt2 = String::from(concat!(
        "Started at: 2023-06-15 10:20:30\n",
        "Live time: 20.0 s\n",
        "Energy calibration, offset: 0.0, slope: 2.5, quadratic: 0.0001\n",
        "Channel, Counts\n",
    ));
    for i in 0..24 {
        txt2.push_str(&format!("{i}, {}\n", i + 10));
    }
    let mut m2 = Measurement::new();
    let mut cur2 = Cursor::new(txt2.as_bytes());
    m2.set_info_from_txt_or_csv(&mut cur2).unwrap();
    assert!((m2.live_time() - 20.0).abs() < 1e-3);
    assert!((m2.real_time() - 20.0).abs() < 1e-3);
    assert!(m2.parse_warnings().iter().any(|w| w.contains("Real Time")));

    // Energy (MeV) + Real time only (auto-sets live_time)
    let mut txt3 = String::from("Real time: 15.0 s\nEnergy (MeV), Counts\n");
    for i in 0..16 {
        txt3.push_str(&format!("{:.4}, {}\n", (i as f64) * 0.05, i + 1));
    }
    let mut m3 = Measurement::new();
    let mut cur3 = Cursor::new(txt3.as_bytes());
    m3.set_info_from_txt_or_csv(&mut cur3).unwrap();
    assert!((m3.live_time() - 15.0).abs() < 1e-3);
    assert!(m3.gamma_energy_max() > 500.0);

    // Energy [eV] and combined "Energy (keV) Counts" column header
    let mut txt4 = String::from("Energy (keV) Counts\n");
    for i in 0..16 {
        txt4.push_str(&format!("{:.1} {}\n", (i as f64) * 10.0, i + 3));
    }
    let mut m4 = Measurement::new();
    let mut cur4 = Cursor::new(txt4.as_bytes());
    m4.set_info_from_txt_or_csv(&mut cur4).unwrap();
    assert_eq!(m4.num_gamma_channels(), 16);

    // write_txt and write_csv with GPS, position time, neutrons, remarks, scientific values,
    // and different calibration types (FRF, LCE, uncalibrated)
    let mut m_out = make_basic_meas(32, 1e-6, 1e7);
    m_out.set_remarks(vec!["First remark".to_owned(), "Second remark".to_owned()]);
    m_out.set_neutron_counts(vec![42.0], 10.0);
    m_out.set_position(
        -121.70,
        37.68,
        TimePoint::from_micros(1_700_000_000_000_000),
    );
    m_out.set_title("Line1\nLine2\rLine3");
    let mut txt_buf = Vec::new();
    assert!(m_out.write_txt(&mut txt_buf));
    let txt_str = String::from_utf8(txt_buf).unwrap();
    assert!(txt_str.contains("NeutronCount: 42"));
    assert!(txt_str.contains("Latitude:"));
    assert!(txt_str.contains("Position Time:"));
    assert!(txt_str.contains("Title: Line1 Line2 Line3"));
    assert!(txt_str.contains("1e-06"));
    assert!(txt_str.contains("1e+07"));

    // write_txt & write_csv with uncalibrated measurement
    let mut m_uncal = Measurement::new();
    m_uncal.set_gamma_counts(
        Some(Arc::new(vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0])),
        1.0,
        1.0,
    );
    let mut uncal_txt = Vec::new();
    assert!(m_uncal.write_txt(&mut uncal_txt));
    assert!(
        String::from_utf8(uncal_txt)
            .unwrap()
            .contains("EquationType: Unknown")
    );
    let mut uncal_csv = Vec::new();
    assert!(m_uncal.write_csv(&mut uncal_csv));
    assert!(
        String::from_utf8(uncal_csv)
            .unwrap()
            .contains("Channel, Data")
    );
}

#[test]
fn test_csv_radassist_d3s_gr135txt_srpm210_avid_edges() {
    // 1. RadAssist CSV: missing local time (UTC fallback warning), invalid counts, non-linear energies,
    //    Millisec & Microsec VD units, DetCount derived marking, Spect.An. results
    let mut ra = String::from(concat!(
        "RadAssist, , v2.1\n",
        "Device Type, , RS-700\n",
        "Device Serial, , SN-99\n",
        "Start Time, , UTC1700000000, 2023-11-14, badtime\n",
        "Analysis Time, , UTC1700000060, 2023-11-14, 12:01:00\n",
        "TemplLibVers, , 3.4\n",
        "Spect.An., , Det, 1\n",
        "[1], , Cs, 137, 12.5, 0.2, Ind\n",
        "\n",
        "Field, Unit, Det1, Sum\n",
        "LiveTime, Millisec, 15000, 15000\n",
        "AcqTime, Microsec, 16000000, 16000000\n",
        "DetCount, , 1, 2\n",
        "\n",
        "Linear Spectrum, \n",
        "Ch, keV, Det1, Sum\n",
    ));
    for ch in 0..32 {
        // Non-linear energy scale (quadratic) to hit set_lower_channel_energy branch
        let e = (ch as f64) * 5.0 + (ch as f64) * (ch as f64) * 0.2;
        if ch == 5 {
            ra.push_str(&format!("{ch}, {e:.2}, badval, 20\n"));
        } else {
            ra.push_str(&format!(
                "{ch}, {e:.2}, {}, {}\n",
                (ch + 1) * 10,
                (ch + 1) * 20
            ));
        }
    }
    let mut sf_ra = SpecFile::new();
    let mut cur_ra = Cursor::new(ra.as_bytes());
    assert!(sf_ra.load_from_radassist_csv(&mut cur_ra));
    assert_eq!(sf_ra.num_measurements(), 2);
    assert!(
        sf_ra
            .parse_warnings()
            .iter()
            .any(|w| w.contains("UTC time was used"))
    );
    assert!(
        sf_ra
            .parse_warnings()
            .iter()
            .any(|w| w.contains("missing or invalid"))
    );

    // RadAssist short export error: channel 0 energy not zero & channel 0 not looking like live time
    let mut ra_short_bad = String::from("Ch, keV, CustomSpec\n");
    for ch in 0..20 {
        ra_short_bad.push_str(&format!("{ch}, {:.1}, {}\n", (ch + 1) as f64 * 3.0, 50));
    }
    let mut sf_bad = SpecFile::new();
    assert!(!sf_bad.load_from_radassist_csv(&mut Cursor::new(ra_short_bad.as_bytes())));

    // 2. D3S raw CSV: without background line (line 3 starts directly with "Time,"),
    //    bad lat/lon warning, unknown dose unit warning, bad channel value warning
    let nbins = 128usize;
    let mut d3s = String::from("Bin Number");
    for i in 0..nbins {
        d3s.push_str(&format!(",{i}"));
    }
    d3s.push_str("\nEnergy[keV]");
    for i in 0..nbins {
        d3s.push_str(&format!(",{:.1}", i as f64 * 10.0));
    }
    d3s.push_str(
        "\nTime,Date,Livetime,Latitude,Longitude,Sensor Temp,Battery,Detection_ID,Confidence,Dose,Dose Unit,Neutron Count",
    );
    for i in 0..nbins {
        d3s.push_str(&format!(",Bin({i})"));
    }
    d3s.push_str("\n12:00:00,2023-05-01,1000,notalat,notalon,25.5,95,Cs137,90,1.5,foounit,3");
    for i in 0..nbins {
        if i == 10 {
            d3s.push_str(",badnum");
        } else {
            d3s.push_str(&format!(",{}", (i % 7) + 1));
        }
    }
    d3s.push('\n');
    let mut sf_d3s = SpecFile::new();
    assert!(sf_d3s.load_from_d3s_raw(&mut Cursor::new(d3s.as_bytes())));
    assert_eq!(sf_d3s.num_measurements(), 1);
    let m_d3s = &sf_d3s.measurements()[0];
    assert!(m_d3s.parse_warnings().iter().any(|w| w.contains("lat/lon")));
    assert!(
        m_d3s
            .parse_warnings()
            .iter()
            .any(|w| w.contains("Dose rate units"))
    );
    assert!(
        m_d3s
            .parse_warnings()
            .iter()
            .any(|w| w.contains("Not all gamma channel data"))
    );

    // D3S error paths: missing comma, missing Energy[keV], too few channels, missing headers
    for bad in [
        "NoCommaLine\n",
        "Wrong, 1, 2\n",
        "Bin Number, 0, 1\nNoComma\n",
        "Bin Number, 0, 1\nWrong, 0, 1\n",
        "Bin Number, 0, 1\nEnergy[keV], \n",
        "Bin Number, 0, 1\nEnergy[keV], 0, 10, 20\n",
    ] {
        assert!(!SpecFile::new().load_from_d3s_raw(&mut Cursor::new(bad.as_bytes())));
    }

    // 3. GR135 TXT: R/Q/counts delimiter variants, neutron + gieger remarks, error paths
    let mut gr = String::from(
        "1 2023-05-01 12:00:00 R Live time (s) 10.0 neutron 5 gieger 0.12\t2 2023-05-01 12:01:00 Q Live time (s) 12.0\n",
    );
    for ch in 0..32 {
        gr.push_str(&format!("{}\t{}\n", ch + 1, ch + 2));
    }
    let mut sf_gr = SpecFile::new();
    assert!(sf_gr.load_from_gr135_txt(&mut Cursor::new(gr.as_bytes())));
    assert_eq!(sf_gr.num_measurements(), 2);
    assert!(sf_gr.measurements()[0].contained_neutron());
    assert!(
        sf_gr.measurements()[0]
            .remarks()
            .iter()
            .any(|r| r.contains("gieger"))
    );

    // GR135 TXT non-power-of-two channel count -> error
    let mut gr_bad = String::from("1 2023-05-01 12:00:00 T Live time (s) 10.0\n");
    for ch in 0..17 {
        gr_bad.push_str(&format!("{ch}\n"));
    }
    assert!(!SpecFile::new().load_from_gr135_txt(&mut Cursor::new(gr_bad.as_bytes())));

    // 4. Avid mobile txt: 2-column format with >=127 channels + error paths
    let mut avid2 = String::from("30.0 0.0 3.0 0.0\n");
    for i in 0..128 {
        avid2.push_str(&format!("{i} {}\n", (i % 15) + 1));
    }
    let mut m_av = Measurement::new();
    m_av.set_info_from_avid_mobile_txt(&mut Cursor::new(avid2.as_bytes()))
        .unwrap();
    assert_eq!(m_av.num_gamma_channels(), 128);
    assert!((m_av.live_time() - 30.0).abs() < 1e-3);

    // Avid single-line >=127 channels + error paths (bad chars, negative realtime, non-sequential channel)
    let mut avid1 = String::from("25.0 0.0 3.0 0.0\n");
    for i in 0..128 {
        if i > 0 {
            avid1.push(' ');
        }
        avid1.push_str(&format!("{}", i + 1));
    }
    let mut m_av1 = Measurement::new();
    m_av1
        .set_info_from_avid_mobile_txt(&mut Cursor::new(avid1.as_bytes()))
        .unwrap();
    assert_eq!(m_av1.num_gamma_channels(), 128);

    assert!(
        Measurement::new()
            .set_info_from_avid_mobile_txt(&mut Cursor::new(b"-5.0 0.0 3.0 0.0\n0 1\n".as_slice()))
            .is_err()
    );
    assert!(
        Measurement::new()
            .set_info_from_avid_mobile_txt(&mut Cursor::new(b"10.0 0.0 3.0 0.0\n5 1\n".as_slice()))
            .is_err()
    );

    // 5. SRPM210 CSV edge case: missing live/real time or bad header
    assert!(!SpecFile::new().load_from_srpm210_csv(&mut Cursor::new(b"".as_slice())));
    assert!(
        !SpecFile::new().load_from_srpm210_csv(&mut Cursor::new(b"Fields, RSP 1\n".as_slice()))
    );
}

// ============================================================================
// 2. SPC (ASCII identiFINDER / IAEA SPC + Binary Ortec SPC)
// ============================================================================

#[test]
fn test_spc_ascii_identifinder_variants_idresults_gps_and_multispec() {
    let counts_line = (0..16)
        .map(|i| format!("{}", i + 1))
        .collect::<Vec<_>>()
        .join(" ");

    // Test detector model heuristics: R500 NaI, LaBr, 400 T1, MicroRaider, Unknown + dimension fallbacks
    let cases = [
        (
            "SpectrumName          : identiFINDER R500 ULCS",
            "",
            "",
            DetectorType::IdentiFinderR500NaI,
        ),
        (
            "SpectrumName          : identiFINDER LaBr",
            "",
            "",
            DetectorType::IdentiFinderLaBr3,
        ),
        (
            "SpectrumName          : identiFINDER 400 T1",
            "",
            "",
            DetectorType::IdentiFinderTungsten,
        ),
        (
            "SpectrumName          : MicroRaider",
            "",
            "",
            DetectorType::MicroRaider,
        ),
        (
            "SpectrumName          : identiFINDER",
            "DetectorLength        : 51",
            "DetectorDiameter      : 35",
            DetectorType::IdentiFinderNG,
        ),
        (
            "SpectrumName          : identiFINDER",
            "DetectorLength        : 38",
            "DetectorDiameter      : 30",
            DetectorType::IdentiFinder,
        ),
        (
            "SpectrumName          : identiFINDER",
            "DetectorLength        : 30",
            "DetectorDiameter      : 30",
            DetectorType::IdentiFinderLaBr3,
        ),
        (
            "SpectrumName          : identiFINDER",
            "DetectorLength        : 21",
            "DetectorDiameter      : 23",
            DetectorType::IdentiFinderTungsten,
        ),
    ];

    for (name_line, len_line, dia_line, expected_det) in cases {
        let spc = format!(
            "{name_line}\n{len_line}\n{dia_line}\n\
             Realtime              : 30.0\n\
             Livetime              : 29.0\n\
             Starttime             : 2023-05-01 12:00:00\n\
             {counts_line}\n"
        );
        let mut sf = SpecFile::new();
        assert!(sf.load_from_iaea_spc(&mut Cursor::new(spc.as_bytes())));
        assert_eq!(sf.detector_type(), expected_det);
    }

    // Rich ASCII SPC with:
    // - version label, GammaDetector, XUnit != keV warning, caloff=/calfact=/calfact2=/calfact3=
    // - NuclideID1..4 (with category+dot, category without dot, unknown category, no confidence digit)
    // - Nuclide0 with Strength/Class/Confidence, Nuclide1 without Strength/Class/Confidence
    // - IDLibrary, SerialNumber, short UUID (<5 chars -> prefixed with SerialNumber), Manufacturer,
    //   ModelNumber, OperatorInformation, GPS valid then GPSValid: no (clears GPS), bad GPS warning
    // - DoseRate with bad units and unparseable DoseRate, NeutronCounts twice (sums),
    // - Multi-spectrum (two count blocks -> warning), trailing zeros after blank line when Length matches
    let rich_spc = format!(
        "SoftwareVersion       : 2.3.4\n\
         GammaDetector         : NaI 51x35\n\
         SpectrumName          : identiFINDER\n\
         XUnit                 : MeV\n\
         Length                : 16\n\
         Realtime              : 60.0\n\
         Starttime             : 2023-05-01 12:00:00\n\
         NeutronCounts         : 5\n\
         SumNeutrons           : 3\n\
         caloff=0.0\n\
         calfact=3.0\n\
         calfact2=0.0001\n\
         calfact3=0.0\n\
         NuclideID1            : 8 Ind. Cs-137\n\
         NuclideID2            : 5 NORM K-40\n\
         NuclideID3            : 7 Other UnknownNuc\n\
         NuclideID4            : RawNuclide\n\
         IDLibrary             : ANSI_N42\n\
         SerialNumber          : SN12345\n\
         UUID                  : 42\n\
         Manufacturer          : FLIR\n\
         ModelNumber           : R400\n\
         OperatorInformation   : Alice\n\
         GPS                   : 37 40 48.0 N / 121 42 00.0 W\n\
         GPSValid              : no\n\
         GPS                   : badgpsformat\n\
         DoseRate              : 1.25e-1 bogusunit\n\
         AvgDoseRate           : notanumber\n\
         Nuclide0              : Co-60\n\
         Strength              : High\n\
         Class                 : Industrial\n\
         Confidence            : 9\n\
         Nuclide1              : Ba-133\n\
         {counts_line}\n\
         \n\
         0 0 0 0\n\
         SpectrumText          : trailing header\n"
    );
    let mut sf_rich = SpecFile::new();
    assert!(sf_rich.load_from_iaea_spc(&mut Cursor::new(rich_spc.as_bytes())));
    assert_eq!(sf_rich.uuid(), "SN12345/42");
    assert_eq!(sf_rich.measurement_operator(), "Alice");
    assert_eq!(sf_rich.detector_type(), DetectorType::IdentiFinderNG);
    let m = &sf_rich.measurements()[0];
    assert_eq!(m.num_gamma_channels(), 16);
    assert!((m.neutron_counts_sum() - 8.0).abs() < 1e-4);
    assert!(!m.has_gps_info()); // cleared by GPSValid: no
    assert!(m.parse_warnings().iter().any(|w| w.contains("x-unit")));
    assert!(m.parse_warnings().iter().any(|w| w.contains("lat/lon")));
    assert!(m.parse_warnings().iter().any(|w| w.contains("dose units")));
    assert!(
        m.parse_warnings()
            .iter()
            .any(|w| w.contains("Failed to read dose"))
    );
    let ana = sf_rich.detectors_analysis().unwrap();
    assert_eq!(ana.results.len(), 6);
    assert!(ana.remarks.iter().any(|r| r.contains("ANSI_N42")));

    // Multi-spectrum warning & power-of-two truncation warning (Length: 1024 with 1024 + 10 counts)
    let mut multi_spc = String::from(
        "SpectrumName          : identiFINDER\n\
         Length                : 1024\n\
         Realtime              : 10.0\n",
    );
    for i in 0..1024 {
        multi_spc.push_str(&format!("{} ", (i % 5) + 1));
    }
    multi_spc.push_str("\nDetectorType          : NaI\n");
    for i in 0..10 {
        multi_spc.push_str(&format!("{} ", (i % 5) + 1));
    }
    multi_spc.push('\n');
    let mut sf_multi = SpecFile::new();
    assert!(sf_multi.load_from_iaea_spc(&mut Cursor::new(multi_spc.as_bytes())));
    let m_multi = &sf_multi.measurements()[0];
    assert_eq!(m_multi.num_gamma_channels(), 1024);
    assert!(
        m_multi
            .parse_warnings()
            .iter()
            .any(|w| w.contains("Multiple spectra elements"))
    );
    assert!(
        m_multi
            .parse_warnings()
            .iter()
            .any(|w| w.contains("Reducing channel counts"))
    );

    // write_ascii_spc on sf_rich (has OperatorInformation, component_versions, ModelNumber)
    // plus FWHMCCoeff remark -> covers L1092-1100, L1139, L1257-1265
    sf_rich.add_remark("FWHMCCoeff : 1.0 2.0 3.0");
    let sn: BTreeSet<i32> = [1].into_iter().collect();
    let dn: BTreeSet<i32> = BTreeSet::new();
    let mut ascii_rich_out = Vec::new();
    assert!(sf_rich.write_ascii_spc(&mut ascii_rich_out, &sn, &dn));
    let ascii_rich_str = String::from_utf8(ascii_rich_out).unwrap();
    assert!(ascii_rich_str.contains("OperatorInformation"));
    assert!(ascii_rich_str.contains("FWHMCCoeff"));
    assert!(ascii_rich_str.contains("SoftwareVersion"));

    // write_ascii_spc & write_binary_spc with FRF calibration and special start time
    let mut sf_w = SpecFile::new();
    sf_w.set_manufacturer("FLIR");
    sf_w.set_instrument_model("identiFINDER");
    let mut mw = make_basic_meas(64, 10.0, 12.0);
    mw.set_energy_calibration(make_frf_cal(64, &[0.0, 3000.0], &[]))
        .unwrap();
    mw.set_start_time(TimePoint::ZERO); // special time -> 01-Jan-001
    sf_w.add_measurement(mw, true).unwrap();

    let mut ascii_out = Vec::new();
    assert!(sf_w.write_ascii_spc(&mut ascii_out, &sn, &dn));

    let mut bin_out = Vec::new();
    assert!(sf_w.write_binary_spc(&mut bin_out, SpcBinaryType::FloatSpcType, &sn, &dn));
    let mut sf_bin_back = SpecFile::new();
    assert!(sf_bin_back.load_from_binary_spc(&mut Cursor::new(&bin_out)));
    assert_eq!(sf_bin_back.measurements()[0].num_gamma_channels(), 64);

    // Exercise all months in write_binary_spc
    for month in 1..=12u32 {
        let mut sfm = SpecFile::new();
        let mut mm = make_basic_meas(32, 5.0, 6.0);
        // Approximate 15th of each month in 2023
        let days = (month - 1) * 30 + 15;
        let unix_secs = 1_672_531_200_i64 + i64::from(days) * 86400;
        mm.set_start_time(TimePoint::from_micros(unix_secs * 1_000_000));
        sfm.add_measurement(mm, true).unwrap();
        let mut b = Vec::new();
        assert!(sfm.write_binary_spc(&mut b, SpcBinaryType::IntegerSpcType, &sn, &dn));
    }
}

#[test]
fn test_spc_binary_optional_blocks_analysis_toplines_gps_sample_detector() {
    // Construct a synthetic 128-byte-record binary SPC with:
    // rec 1 (idx 0): Primary header
    // rec 2 (idx 1): Acquisition info ("Detective" + date/time)
    // rec 3 (idx 2): Calibration record (w_calrp1 = 3, with "SN:998877" inside unused bytes? Actually put SN in w_caldes = 4)
    // rec 4 (idx 3): Cal description with "SN:DX100-12345"
    // rec 5 (idx 4): Sample description
    // rec 6 (idx 5): Detector description ("Detective EX100")
    // rec 7 (idx 6): Expansion header (record_id=111, first_report_ptr=8)
    // rec 8..10 (idx 7..9): Report text with neutron counts, neutron count time, Latitude, Longitude,
    //                       Found Nuclides (incl. "keep counting"), Suspect Nuclides, Top Lines (incl. >255 char line)
    // rec 11..12 (idx 10..11): Spectrum data (32 channels as i32 -> 128 bytes = 1 record)
    let mut buf = vec![0u8; 15 * 128];

    // Header (rec 1, offset 0)
    buf[0..2].copy_from_slice(&1i16.to_le_bytes()); // w_inftyp = 1
    buf[2..4].copy_from_slice(&1i16.to_le_bytes()); // w_filtyp = 1 (integer)
    buf[8..10].copy_from_slice(&2i16.to_le_bytes()); // w_acqirp = 2
    buf[10..12].copy_from_slice(&5i16.to_le_bytes()); // w_samdrp = 5
    buf[12..14].copy_from_slice(&6i16.to_le_bytes()); // w_detdrp = 6
    buf[32..34].copy_from_slice(&4i16.to_le_bytes()); // w_caldes = 4
    buf[34..36].copy_from_slice(&3i16.to_le_bytes()); // w_calrp1 = 3
    buf[60..62].copy_from_slice(&14i16.to_le_bytes()); // w_spctrp = 14 (off 1664)
    buf[62..64].copy_from_slice(&1i16.to_le_bytes()); // w_spcrcn = 1
    buf[64..66].copy_from_slice(&32u16.to_le_bytes()); // n_channel = 32
    buf[90..94].copy_from_slice(&120.0f32.to_le_bytes()); // s_rltmdt
    buf[94..98].copy_from_slice(&115.0f32.to_le_bytes()); // s_lvtmdt
    buf[110..112].copy_from_slice(&7i16.to_le_bytes()); // expansion_header = 7

    // Rec 2 (off 128): Acquisition info
    let acq = &mut buf[128..256];
    acq[0..9].copy_from_slice(b"Detective");
    acq[16..25].copy_from_slice(b"01-May-23");
    acq[28..36].copy_from_slice(b"12:34:56");

    // Rec 3 (off 256): Calibration record (s_ec1 at +20, s_ec2 at +24, s_ec3 at +28)
    let cal = &mut buf[256..384];
    cal[20..24].copy_from_slice(&0.5f32.to_le_bytes());
    cal[24..28].copy_from_slice(&3.0f32.to_le_bytes());
    cal[28..32].copy_from_slice(&0.0001f32.to_le_bytes());

    // Rec 4 (off 384): Cal description with SN:
    let caldes = b"Calibration info SN:EX100-5555\0";
    buf[384..384 + caldes.len()].copy_from_slice(caldes);

    // Rec 5 (off 512): Sample description
    let sam = b"Special Sample Description 42";
    buf[512..512 + sam.len()].copy_from_slice(sam);

    // Rec 6 (off 640): Detector description
    let det = b"MicroDetective 1234";
    buf[640..640 + det.len()].copy_from_slice(det);

    // Rec 7 (off 768): Expansion header
    buf[768..770].copy_from_slice(&111i16.to_le_bytes()); // record_id
    buf[772..774].copy_from_slice(&8i16.to_le_bytes()); // first_report_ptr = 8

    // Rec 8..10 (off 896..1280): Report record
    let long_top = "A".repeat(260);
    let report = format!(
        "Total Neutron Counts = 42.5\n\
         Total Neutron Count Time = 118.0\n\
         Latitude: 37 40 48.0 N\n\
         Longitude: 121 42 00.0 W\n\
         Found Nuclides: Cs-137, keep counting longer\n\
         Suspect Nuclides: Co-60, keep counting suspect\n\
         Top Lines\n\
         661.7\t1000\n\
         {long_top}\n\
         GPS: done\n"
    );
    let rbytes = report.as_bytes();
    buf[896..898].copy_from_slice(&(rbytes.len() as u16).to_le_bytes());
    buf[900..900 + rbytes.len()].copy_from_slice(rbytes);

    // Rec 14 (off 1664): 32 channels (i32)
    for ch in 0..32usize {
        let val = ((ch + 1) * 10) as i32;
        buf[1664 + ch * 4..1664 + (ch + 1) * 4].copy_from_slice(&val.to_le_bytes());
    }

    let mut sf = SpecFile::new();
    assert!(sf.load_from_binary_spc(&mut Cursor::new(&buf)));
    assert_eq!(sf.num_measurements(), 1);
    let m = &sf.measurements()[0];
    assert_eq!(m.num_gamma_channels(), 32);
    assert!(m.contained_neutron());
    assert!((m.neutron_counts_sum() - 42.5).abs() < 1e-4);
    assert!((m.neutron_live_time() - 118.0).abs() < 1e-3);
    assert!(m.has_gps_info());
    assert!(
        sf.remarks()
            .iter()
            .any(|r| r.contains("Sample Description"))
    );
    assert!(sf.remarks().iter().any(|r| r.contains("keep counting")));
    let ana = sf.detectors_analysis().unwrap();
    assert!(
        ana.results
            .iter()
            .any(|r| r.nuclide == "Cs137" && r.remark == "Found")
    );
    assert!(
        ana.results
            .iter()
            .any(|r| r.nuclide == "Co60" && r.remark == "Suspect")
    );
    assert!(ana.remarks.iter().any(|r| r.starts_with("Top Line 0:")));
    assert!(ana.remarks.iter().any(|r| r.len() == 255));

    // Also test invalid expansion header warning & alternate "neutron counts" branch & DetectiveX
    buf[768..770].copy_from_slice(&999i16.to_le_bytes()); // invalid record_id
    let mut sf_bad_exp = SpecFile::new();
    assert!(sf_bad_exp.load_from_binary_spc(&mut Cursor::new(&buf)));
    assert!(
        sf_bad_exp.measurements()[0]
            .parse_warnings()
            .iter()
            .any(|w| w.contains("invalid expansion header"))
    );
}

// ============================================================================
// 3. SPE (IAEA SPE & NCF)
// ============================================================================

#[test]
fn test_spe_sections_warnings_device_ids_flir_and_multirecord() {
    // 1. Rich SPE with:
    // - $MCA_CAL parameter mismatch warning + trailing keV
    // - $SPEC_CAL
    // - $ENER_TABLE with invalid/non-increasing bins (triggers warning + "Calibration in file from:" remark with >5 entries)
    // - $GPS with Lat/Lon/Speed + extra remark
    // - $GPS_COORDINATES
    // - $NEUTRONS (valid + invalid warning) and $NEUTRONS_LIVETIME
    // - $NEUTRON_CPS with real_time=0 (triggers remark)
    // - $ROI:, $ROI_INFO:, $SHAPE_CAL:, $PEAKLABELS:, $CAMBIO:, $RT:, $DT:, $TRANSFORMED_DATA:
    // - $PRESETS: Live Time, $APPLICATION_ID:, $SPEC_INTEGRAL:
    // - $DEVICE_ID: identiFINDER NGH + SN# + extra remark
    // - $FLIR_SPECTRUM_TYPE: IntrinsicActivity, $FLIR_DOSE_RATE_SWMM:, $FLIR_ANALYSIS_RESULTS: (malformed)
    // - $FLIR_NEUTRON_SWMM: (multiple sections, bad 3rd/4th lines, mismatch live-time, negative counts, unparseable)
    // - $IDENTIFY_PARAMETER: offset/slope/quad
    // - $NON_LINEAR_DEVIATIONS: mismatch count warning
    // - $KROMEK_INFO: without valid start time (warning)
    // - $ENDRECORD: for multi-record SPE
    let spe = concat!(
        "$SPEC_ID:\n",
        "First Record Title\n",
        "$MEAS_TIM:\n",
        "0 0\n",
        "$MCA_CAL:\n",
        "3\n",
        "0.0 3.0 keV\n",
        "$SPEC_CAL:\n",
        "0.0 2.5e0\n",
        "$GPS:\n",
        "Lat=37.68\n",
        "Lon=-121.70\n",
        "Speed=1.5\n",
        "ExtraGpsRemark\n",
        "$GPS_COORDINATES:\n",
        "37.68 -121.70\n",
        "$NEUTRONS:\n",
        "bad_neut\n",
        "$NEUTRONS_LIVETIME:\n",
        "10.0\n",
        "$NEUTRON_CPS:\n",
        "2.5\n",
        "$ROI:\n",
        "1\n",
        "10 20\n",
        "$ROI_INFO:\n",
        "1 10 20 15.0 2.5 500 300 25\n",
        "$SHAPE_CAL:\n",
        "0.1 0.2\n",
        "$PEAKLABELS:\n",
        "Cs137\n",
        "$CAMBIO:\n",
        "meta\n",
        "$RT:\n",
        "10\n",
        "$DT:\n",
        "1\n",
        "$TRANSFORMED_DATA:\n",
        "0 1 2\n",
        "$PRESETS:\n",
        "Live Time\n",
        "100\n",
        "$APPLICATION_ID:\n",
        "TestApp 1.0\n",
        "$DEVICE_ID:\n",
        "identiFINDER NGH\n",
        "SN# FLIR-999\n",
        "ExtraDeviceInfo\n",
        "$FLIR_SPECTRUM_TYPE:\n",
        "IntrinsicActivity\n",
        "$FLIR_DOSE_RATE_SWMM:\n",
        "0.1 uSv/h\n",
        "Peak 0.2 uSv/h\n",
        "$FLIR_ANALYSIS_RESULTS:\n",
        "2\n",
        "Cs-137\n",
        "Ind\n",
        "$FLIR_NEUTRON_SWMM:\n",
        "bad_lt\n",
        "$FLIR_NEUTRON_SWMM:\n",
        "10.0\n",
        "bad_cnt\n",
        "$FLIR_NEUTRON_SWMM:\n",
        "10.0\n",
        "5.0\n",
        "0.500\n",
        "2.000\n",
        "$FLIR_NEUTRON_SWMM:\n",
        "15.0\n",
        "4.0\n",
        "0.000\n",
        "1.000\n",
        "$FLIR_NEUTRON_SWMM:\n",
        "-1.0\n",
        "2.0\n",
        "0.000\n",
        "1.000\n",
        "$NON_LINEAR_DEVIATIONS:\n",
        "3\n",
        "60.0 1.0\n",
        "661.7 -1.5\n",
        "$KROMEK_INFO:\n",
        "info\n",
        "$DATA:\n",
        "0 15\n",
        "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n",
        "$ENDRECORD:\n",
        "$SPEC_ID:\n",
        "Second Record\n",
        "$MEAS_TIM:\n",
        "10 12\n",
        "$ENER_TABLE:\n",
        "7\n",
        "0 0.0\n",
        "1 10.0\n",
        "2 20.0\n",
        "3 30.0\n",
        "4 40.0\n",
        "5 50.0\n",
        "7 70.0\n",
        "$DATA:\n",
        "0 15\n",
        "2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2\n",
    );

    let mut sf = SpecFile::new();
    assert!(sf.load_from_iaea(&mut Cursor::new(spe.as_bytes())));
    assert_eq!(sf.num_measurements(), 2);
    assert_eq!(sf.detector_type(), DetectorType::IdentiFinderNG);
    assert_eq!(sf.instrument_id(), "FLIR-999");
    let m0 = &sf.measurements()[0];
    assert_eq!(m0.source_type(), SourceType::IntrinsicActivity);
    assert!(m0.has_gps_info());
    assert!(m0.contained_neutron());
    assert!((m0.neutron_live_time() - 25.0).abs() < 1e-3);
    assert!(m0.remarks().iter().any(|r| r.contains("ROI in file")));
    assert!(m0.remarks().iter().any(|r| r.contains("counts per second")));
    assert!(
        sf.remarks()
            .iter()
            .any(|r| r.contains("FLIR_ANALYSIS_RESULTS not in expected format"))
    );
    assert!(
        sf.parse_warnings()
            .iter()
            .any(|w| w.contains("Unexpected number of calibration parameters"))
    );
    assert!(
        sf.parse_warnings()
            .iter()
            .any(|w| w.contains("Multiple $FLIR_NEUTRON_SWMM"))
    );

    let m1 = &sf.measurements()[1];
    assert!(
        m1.parse_warnings()
            .iter()
            .any(|w| w.contains("Invalid lower channel energies"))
    );
    assert!(
        m1.remarks()
            .iter()
            .any(|r| r.contains("Calibration in file from:") && r.contains("..."))
    );

    // Device ID variants: T1 and Unknown, plus $IDENTIFY_PARAMETER quad + $DOSE_RATE invalid
    for (dev_str, exp_type) in [
        ("identiFINDER T1", DetectorType::IdentiFinderTungsten),
        (
            "identiFINDER CustomModel",
            DetectorType::IdentiFinderUnknown,
        ),
    ] {
        let s = format!(
            "$DEVICE_ID:\n{dev_str}\n\
             $IDENTIFY_PARAMETER:\n\
             Energieeichung_Offset\n1.0\n\
             Energieeichung_Steigung\n3.0\n\
             Energieeichung_Quadrat\n0.0002\n\
             $DOSE_RATE:\nnot_a_float\n\
             $MEAS_TIM:\n10 10\n\
             $DATA:\n0 7\n1 2 3 4 5 6 7 8\n"
        );
        let mut sfi = SpecFile::new();
        assert!(sfi.load_from_iaea(&mut Cursor::new(s.as_bytes())));
        assert_eq!(sfi.detector_type(), exp_type);
        assert!(
            sfi.parse_warnings()
                .iter()
                .any(|w| w.contains("Error reading DOSE_RATE"))
        );
    }

    // NCF format ($GAIN/$ZERO/$OPTQUAD/$RLTIME/$LIVTIM/$STARTDATE/$EXPTID/$GEOM/$SAMPID/$FILENAME/$MCA)
    let ncf = concat!(
        "EXPTID: Exp42\n",
        "$EXPTID: Exp42\n",
        "$GEOM: PointSource\n",
        "$SAMPID: SampleA\n",
        "$FILENAME: test.ncf\n",
        "$MCA: MCA-7\n",
        "$ZERO: 0.5\n",
        "$GAIN: 2.5\n",
        "$OPTQUAD: 0.0001\n",
        "$RLTIME: 100.0\n",
        "$LIVTIM: 95.0\n",
        "$STARTDATE: 05/01/2023 12:00:00\n",
        "$DATA:\n",
        "0 7\n",
        "10 20 30 40 50 60 70 80\n",
    );
    let mut sf_ncf = SpecFile::new();
    assert!(sf_ncf.load_from_iaea(&mut Cursor::new(ncf.as_bytes())));
    assert_eq!(sf_ncf.instrument_id(), "MCA-7");
    let m_ncf = &sf_ncf.measurements()[0];
    assert!(m_ncf.title().eq_ignore_ascii_case("SampleA"));
    assert!((m_ncf.live_time() - 95.0).abs() < 1e-3);
    assert!((m_ncf.real_time() - 100.0).abs() < 1e-3);
}

// ============================================================================
// 4. PCF (format_trimmed_g4, mixed Survey=N/unnumbered, LCE, dev pairs, 0xFF titles)
// ============================================================================

#[test]
fn test_pcf_exposure_g4_extended_titles_lce_devpairs_and_mixed_samples() {
    // 1. Load an N42-2012 with GeographicPoint (Lat, Lon, Elev, AGL), Orientation (Azimuth),
    //    and ExposureRate values covering 0.0, fixed (1.25), scientific small (1.23e-6),
    //    scientific large (1.23e5), scientific 2-digit exp (1.2e12), then write_pcf to hit
    //    format_trimmed_g4 (L163-209) and L685-702!
    let exposure_vals = ["0.0", "1.25", "1.23e-6", "12345.0", "1.2e12"];
    let mut n42 = String::from(concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">"#,
        r#"<RadInstrumentInformation id="Inst"><RadInstrumentManufacturerName>Mfg</RadInstrumentManufacturerName><RadInstrumentModelName>Mod</RadInstrumentModelName></RadInstrumentInformation>"#,
        r#"<RadDetectorInformation id="Det1"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode><RadDetectorKindCode>NaI</RadDetectorKindCode></RadDetectorInformation>"#,
        r#"<EnergyCalibration id="Cal1"><CoefficientValues>0.0 10.0</CoefficientValues></EnergyCalibration>"#,
    ));
    for (idx, exp_val) in exposure_vals.iter().enumerate() {
        n42.push_str(&format!(
            r#"<RadMeasurement id="Meas{idx}">
                <MeasurementClassCode>Foreground</MeasurementClassCode>
                <StartDateTime>2023-05-01T12:00:{idx:02}Z</StartDateTime>
                <RealTimeDuration>PT10S</RealTimeDuration>
                <Spectrum id="Spec{idx}" radDetectorInformationReference="Det1" energyCalibrationReference="Cal1">
                    <LiveTimeDuration>PT9S</LiveTimeDuration>
                    <ChannelData>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16</ChannelData>
                </Spectrum>
                <ExposureRate id="Exp{idx}" radDetectorInformationReference="Det1">
                    <ExposureRateValue>{exp_val}</ExposureRateValue>
                </ExposureRate>
                <RadInstrumentState>
                    <StateVector>
                        <GeographicPoint>
                            <LatitudeValue>37.68</LatitudeValue>
                            <LongitudeValue>-121.70</LongitudeValue>
                            <ElevationValue>125.25</ElevationValue>
                            <ElevationOffsetValue>10.50</ElevationOffsetValue>
                        </GeographicPoint>
                        <Orientation>
                            <AzimuthValue>180.125</AzimuthValue>
                        </Orientation>
                        <SpeedValue>2.5</SpeedValue>
                    </StateVector>
                </RadInstrumentState>
            </RadMeasurement>"#
        ));
    }
    n42.push_str("</RadInstrumentData>");

    let mut sf_n42 = SpecFile::new();
    assert!(sf_n42.load_from_n42(&mut Cursor::new(n42.as_bytes())));
    assert_eq!(sf_n42.num_measurements(), 5);
    let mut pcf_buf = Vec::new();
    assert!(sf_n42.write_pcf(&mut pcf_buf));
    let mut sf_pcf_back = SpecFile::new();
    assert!(sf_pcf_back.load_from_pcf(&mut Cursor::new(&pcf_buf)));
    assert_eq!(sf_pcf_back.num_measurements(), 5);
    assert!(
        sf_pcf_back.measurements()[0]
            .title()
            .contains("Lat,Lon,E,AGL,H,D=")
    );

    // 2. Extended 0xFF titles (both <178 total and >=178 truncation path), LowerChannelEdge,
    //    deviation pairs (compressed & uncompressed), and mixed Survey = N / unnumbered records
    let mut sf_ext = SpecFile::new();
    let edges: Vec<f32> = (0..=16)
        .map(|i| i as f32 * 20.0 + (i * i) as f32 * 0.5)
        .collect();
    let lce_cal = make_lce_cal(16, edges);

    // Record 1: unnumbered, long title (>60 bytes, total < 178)
    let mut m0 = make_basic_meas(16, 10.0, 11.0);
    m0.set_detector_name("Aa1");
    m0.set_sample_number(1);
    m0.set_title("A".repeat(70));
    m0.set_remarks(vec![
        format!("Description: {}", "B".repeat(30)),
        format!("Source: {}", "C".repeat(30)),
    ]);
    m0.set_energy_calibration(Arc::clone(&lce_cal)).unwrap();
    sf_ext.add_measurement(m0, false).unwrap();

    // Record 2: long title + description + source > 178 bytes (hits 0xFF truncation branch)
    let mut m1 = make_basic_meas(16, 10.0, 11.0);
    m1.set_detector_name("Aa1");
    m1.set_sample_number(2);
    m1.set_title(format!("Survey 5 {}", "T".repeat(120)));
    m1.set_remarks(vec![
        format!("Description: {}", "D".repeat(90)),
        format!("Source: {}", "S".repeat(90)),
    ]);
    m1.set_energy_calibration(Arc::clone(&lce_cal)).unwrap();
    m1.set_occupancy_status(OccupancyStatus::NotOccupied);
    sf_ext.add_measurement(m1, false).unwrap();

    // Record 3: unnumbered after numbered, triggers mixed sample numbering in load_from_pcf (L1435-1479)
    let mut m2 = make_basic_meas(16, 10.0, 11.0);
    m2.set_detector_name("Aa1");
    m2.set_sample_number(3);
    m2.set_title("Unnumbered after survey OCC=TRUE");
    m2.set_energy_calibration(Arc::clone(&lce_cal)).unwrap();
    sf_ext.add_measurement(m2, false).unwrap();

    let mut ext_buf = Vec::new();
    assert!(sf_ext.write_pcf(&mut ext_buf));
    let mut sf_ext_back = SpecFile::new();
    assert!(sf_ext_back.load_from_pcf(&mut Cursor::new(&ext_buf)));
    assert_eq!(sf_ext_back.num_measurements(), 3);
    assert_eq!(
        sf_ext_back.measurements()[0].energy_calibration_model(),
        EnergyCalType::LowerChannelEdge
    );

    // 3. Multiple LowerChannelEdge calibrations that DIFFER -> falls back to fitting polynomial/FRF in write_pcf
    let mut sf_diff = SpecFile::new();
    let mut md0 = make_basic_meas(16, 5.0, 5.0);
    md0.set_sample_number(1);
    md0.set_energy_calibration(make_lce_cal(
        16,
        (0..=16).map(|i| i as f32 * 10.0).collect(),
    ))
    .unwrap();
    let mut md1 = make_basic_meas(16, 5.0, 5.0);
    md1.set_sample_number(2);
    md1.set_energy_calibration(make_lce_cal(
        16,
        (0..=16).map(|i| i as f32 * 25.0).collect(),
    ))
    .unwrap();
    sf_diff.add_measurement(md0, false).unwrap();
    sf_diff.add_measurement(md1, false).unwrap();
    let mut diff_buf = Vec::new();
    assert!(sf_diff.write_pcf(&mut diff_buf));
    let mut sf_diff_back = SpecFile::new();
    assert!(sf_diff_back.load_from_pcf(&mut Cursor::new(&diff_buf)));
    assert_eq!(sf_diff_back.num_measurements(), 2);

    // 4. Compressed & uncompressed deviation pairs in PCF (with clamped values)
    let mut sf_dev = SpecFile::new();
    for (idx, det) in ["Aa1", "Ab1", "Ba1"].iter().enumerate() {
        let mut md = make_basic_meas(32, 10.0, 10.0);
        md.set_detector_name(*det);
        md.set_sample_number(1);
        let devs = vec![(100.0, -5.0), (661.7, 3.0 + idx as f32)];
        md.set_energy_calibration(make_frf_cal(32, &[0.0, 3000.0], &devs))
            .unwrap();
        sf_dev.add_measurement(md, false).unwrap();
    }
    let mut dev_buf = Vec::new();
    assert!(sf_dev.write_pcf(&mut dev_buf));
    let mut sf_dev_back = SpecFile::new();
    assert!(sf_dev_back.load_from_pcf(&mut Cursor::new(&dev_buf)));
    assert_eq!(sf_dev_back.num_measurements(), 3);
    assert!(!sf_dev_back.measurements()[0].deviation_pairs().is_empty());
}

// ============================================================================
// 5. GR-135 / GR-130 Binary Exploranium
// ============================================================================

#[test]
fn test_gr135_v1_v2_gr130_binary_parsers_and_writers() {
    // 1. GR-135 v1 record (2124 bytes, starts with ZZZZ, byte[4]=b'A')
    //    First record: invalid standard cal at offset 44, valid irregular cal embedded at offset 58
    //    -> exercises try_set_energy_cal (L161-213) and irregular cal search (L523-550)!
    //    Second record: GR-135 v1 2099 bytes, missing 1024 at 5..7 -> warning + fallback NaI cal
    //    Third record: GR-135 v2 CZT (2127 bytes, byte[8]=b'C') -> default CZT calibration warning!
    let mut rec_v1_irreg = vec![0u8; 2124];
    rec_v1_irreg[0..4].copy_from_slice(b"ZZZZ");
    rec_v1_irreg[4] = b'A'; // GR-135 v1 spectrum
    // Put 1024 at offset 5..7 (little endian 0x00, 0x04)
    rec_v1_irreg[5..7].copy_from_slice(&1024u16.to_le_bytes());
    // BCD date at offset 13: 2023-05-01 12:30:45
    rec_v1_irreg[13..19].copy_from_slice(&[0x23, 0x05, 0x01, 0x12, 0x30, 0x45]);
    // Serial number at offset 28
    rec_v1_irreg[28..30].copy_from_slice(&4321u16.to_le_bytes());
    // Valid irregular calibration at offset 58..70 (before datapos=75)
    rec_v1_irreg[58..62].copy_from_slice(&0.5f32.to_le_bytes());
    rec_v1_irreg[62..66].copy_from_slice(&3.0f32.to_le_bytes());
    rec_v1_irreg[66..70].copy_from_slice(&0.0001f32.to_le_bytes());
    // Live time in ms at offset 75
    rec_v1_irreg[75..79].copy_from_slice(&15000u32.to_le_bytes());
    // Some channel counts
    for ch in 2..100usize {
        rec_v1_irreg[75 + 2 * ch..75 + 2 * ch + 2]
            .copy_from_slice(&((ch as u16) + 1).to_le_bytes());
    }

    // Second record: GR-135 v1 2099 bytes, missing 1024 at 5..7 -> warning + fallback NaI cal
    let mut rec_v1_2099 = vec![0u8; 2099];
    rec_v1_2099[0..4].copy_from_slice(b"ZZZZ");
    rec_v1_2099[4] = b'A';
    rec_v1_2099[5..7].copy_from_slice(&512u16.to_le_bytes()); // triggers missing 1024 + channel mismatch warning
    rec_v1_2099[7..13].copy_from_slice(&[0x23, 0x06, 0x02, 0x08, 0x15, 0x00]);
    rec_v1_2099[50..54].copy_from_slice(&20000u32.to_le_bytes());
    for ch in 2..100usize {
        rec_v1_2099[50 + 2 * ch..50 + 2 * ch + 2].copy_from_slice(&5u16.to_le_bytes());
    }

    // Third record: GR-135 v2 CZT (2127 bytes, byte[8]=b'C')
    // With invalid cal -> default CZT calibration warning, and missing "135" header warning
    let mut rec_v2_czt = vec![0u8; 2127];
    rec_v2_czt[0..4].copy_from_slice(b"ZZZZ");
    rec_v2_czt[8] = b'C'; // v2 CZT
    rec_v2_czt[19..21].copy_from_slice(&1024u16.to_le_bytes());
    rec_v2_czt[21..25].copy_from_slice(&30000u32.to_le_bytes()); // real time
    rec_v2_czt[75..79].copy_from_slice(&28000u32.to_le_bytes()); // live time
    for ch in 2..100usize {
        rec_v2_czt[75 + 2 * ch..75 + 2 * ch + 2].copy_from_slice(&3u16.to_le_bytes());
    }

    let mut combined = Vec::new();
    combined.extend_from_slice(&rec_v1_irreg);
    combined.extend_from_slice(&rec_v1_2099);
    combined.extend_from_slice(&rec_v2_czt);

    let mut sf = SpecFile::new();
    assert!(sf.load_from_binary_exploranium(&mut Cursor::new(&combined)));
    assert_eq!(sf.num_measurements(), 3);
    assert!(
        sf.parse_warnings()
            .iter()
            .any(|w| w.contains("Irregular GR energy calibration"))
    );
    assert!(
        sf.parse_warnings()
            .iter()
            .any(|w| w.contains("Default GR135 energy calibration for NaI"))
    );
    assert!(
        sf.parse_warnings()
            .iter()
            .any(|w| w.contains("Default GR135 energy calibration for CZT"))
    );

    // Test write_binary_exploranium_gr135v2 with FRF calibration & uncalibrated (combine/truncate paths)
    let mut sf_w = SpecFile::new();
    let mut m_frf = make_basic_meas(1024, 10.0, 12.0);
    m_frf
        .set_energy_calibration(make_frf_cal(1024, &[0.0, 3000.0], &[]))
        .unwrap();
    sf_w.add_measurement(m_frf, true).unwrap();
    let mut gr135_out = Vec::new();
    assert!(sf_w.write_binary_exploranium_gr135v2(&mut gr135_out));
    let mut sf_back = SpecFile::new();
    assert!(sf_back.load_from_binary_exploranium(&mut Cursor::new(&gr135_out)));
    assert_eq!(sf_back.num_measurements(), 1);

    // Uncalibrated 2048-channel spectrum -> write_binary_exploranium_gr135v2 (truncate/combine) and gr130v0
    let mut sf_unc = SpecFile::new();
    let mut m_unc = Measurement::new();
    m_unc.set_gamma_counts(Some(Arc::new(vec![5.0; 2048])), 10.0, 10.0);
    sf_unc.add_measurement(m_unc, true).unwrap();
    let mut gr135_unc = Vec::new();
    assert!(sf_unc.write_binary_exploranium_gr135v2(&mut gr135_unc));
    let mut gr130_unc = Vec::new();
    assert!(sf_unc.write_binary_exploranium_gr130v0(&mut gr130_unc));
}

// ============================================================================
// 6. RadiaCode (XML + Spectrogram)
// ============================================================================

#[test]
fn test_radiacode_xml_models_entities_warnings_and_spectrogram_edges() {
    // 1. RadiaCode XML with UTF-8 BOM, CDATA, XML entities (&amp;, &lt;, &gt;, &quot;, &apos;, &#65;, &#x42;, &unknown;),
    //    empty self-closing elements, invalid MeasurementTime, invalid LiveTime, bad DataPoint,
    //    NumberOfChannels mismatch, bad Coefficient, and model variants (110, 101/generic)
    let mut dp = String::new();
    for i in 0..256 {
        if i == 3 {
            dp.push_str("<DataPoint>bad</DataPoint>");
        } else {
            dp.push_str(&format!("<DataPoint>{}</DataPoint>", (i + 1) * 50));
        }
    }

    for (device_name, serial, expected_det) in [
        (
            "RadiaCode-110",
            "RC-110-123456",
            DetectorType::RadiaCodeCsI14,
        ),
        (
            "RadiaCode-101",
            "RC-101-654321",
            DetectorType::RadiaCodeCsI10,
        ),
        (
            "RadiaCode-103G",
            "RC-103G-111111",
            DetectorType::RadiaCodeGAGG10,
        ),
    ] {
        let xml = format!(
            "\u{FEFF}<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <ResultDataFile>\
               <FormatVersion>120920</FormatVersion>\
               <ResultDataList>\
                 <ResultData>\
                   <DeviceConfigReference>\
                     <Name>{device_name}</Name>\
                     <EmptyTag attr=\"a&amp;b\"/>\
                   </DeviceConfigReference>\
                   <StartTime>2023-05-01T12:00:00</StartTime>\
                   <EnergySpectrum>\
                     <SerialNumber>{serial}</SerialNumber>\
                     <SpectrumName>Spec &amp; &lt;1&gt; &quot;a&quot; &apos;b&apos; &#65; &#x42; &unk; <![CDATA[CD]]></SpectrumName>\
                     <MeasurementTime>bad_rt</MeasurementTime>\
                     <LiveTime>bad_lt</LiveTime>\
                     <NumberOfChannels>512</NumberOfChannels>\
                     <EnergyCalibration>\
                       <Coefficients>\
                         <Coefficient>0.0</Coefficient>\
                         <Coefficient>bad_coef</Coefficient>\
                         <Coefficient>3.0</Coefficient>\
                       </Coefficients>\
                     </EnergyCalibration>\
                     <Spectrum>{dp}</Spectrum>\
                   </EnergySpectrum>\
                   <BackgroundEnergySpectrum>\
                     <MeasurementTime>20.0</MeasurementTime>\
                     <NumberOfChannels>256</NumberOfChannels>\
                     <Spectrum>{dp}</Spectrum>\
                   </BackgroundEnergySpectrum>\
                 </ResultData>\
               </ResultDataList>\
             </ResultDataFile>\0trailing_after_nul"
        );
        let mut sf = SpecFile::new();
        assert!(sf.load_from_radiacode(&mut Cursor::new(xml.as_bytes())));
        assert_eq!(sf.detector_type(), expected_det);
        assert_eq!(sf.num_measurements(), 2);
        let fg = &sf.measurements()[0];
        assert!(fg.title().contains("CD"));
        assert!(fg.title().contains('&'));
        assert!(
            fg.parse_warnings()
                .iter()
                .any(|w| w.contains("measurement duration"))
        );
        assert!(fg.parse_warnings().iter().any(|w| w.contains("live-time")));
        assert!(
            fg.parse_warnings()
                .iter()
                .any(|w| w.contains("Some channel counts"))
        );
        assert!(
            fg.parse_warnings()
                .iter()
                .any(|w| w.contains("didn't match"))
        );
        assert!(
            fg.parse_warnings()
                .iter()
                .any(|w| w.contains("calibration coefficient"))
        );
    }

    // 2. RadiaCode spectrogram with skipped/malformed lines (>5 & >10% -> "Many invalid lines detected"),
    //    bad calibration warning, timestamp wraparound / indeterminant real-time warning,
    //    negative real-time warning, valid implied real-time
    // Encode invalid calibration [0.0, -5.0, 0.0] in hex after "Spectrum: " (bytes 4..16)
    let mut cal_raw = [0u8; 16];
    cal_raw[4..8].copy_from_slice(&0.0f32.to_le_bytes());
    cal_raw[8..12].copy_from_slice(&(-5.0f32).to_le_bytes());
    cal_raw[12..16].copy_from_slice(&0.0f32.to_le_bytes());
    let hex_cal = cal_raw
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut spec = format!(
        "Spectrogram: Test\tAccumulation time: 1.0\tTimestamp: 1000000000\tTime: 2023-05-01 12:00:00\tChannels: 16\tDevice serial: RC-103-999999\tComment: Synthetic\n\
         Spectrum: {hex_cal}\n\
         not_a_digit_line\n\
         12345_no_tab\n\
         99999999999999999999999999\t1.0\t1 2 3 4\n\
         100000000\tno_second_tab\n\
         100000000\t1.0\tx\n\
         100000000\tbad_dur\t1 2 3 4 5\n\
         100000000\t1.0\t1\n\
         1000000000\t1.0\t1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n\
         1100000000\t1.0\t1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n\
         1050000000\t1.0\t1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n\
         18446744073659551615\t1.0\t1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n\
         50000000\t1.0\t1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n\
         1600000000\t-2.0\t1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n"
    );
    for i in 0..20u64 {
        let ts = 1_700_000_000 + i * 100_000_000;
        spec.push_str(&format!(
            "{ts}\t1.0\t1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n"
        ));
    }
    let mut sf_sg = SpecFile::new();
    assert!(sf_sg.load_from_radiacode_spectrogram(&mut Cursor::new(spec.as_bytes())));
    assert!(sf_sg.num_measurements() >= 10);
    assert!(
        sf_sg
            .parse_warnings()
            .iter()
            .any(|w| w.contains("Many invalid lines detected"))
    );
    assert!(
        sf_sg
            .parse_warnings()
            .iter()
            .any(|w| w.contains("Error interpreting energy calibration"))
    );
    // Backwards timestamp -> indeterminant real-time warning; negative duration -> clamped to 0
    assert!(sf_sg.measurements().iter().any(|m| {
        m.parse_warnings()
            .iter()
            .any(|w| w.contains("Indeterminant real-time"))
    }));
    assert!(sf_sg.measurements().iter().any(|m| {
        m.parse_warnings()
            .iter()
            .any(|w| w.contains("Real-time was negative"))
    }));
}

// ============================================================================
// 7. GADRAS ASC
// ============================================================================

#[test]
fn test_asc_lce_write_source_types_neutrons_and_parse_variants() {
    // 1. Write ASC with LowerChannelEdge calibration (hits L239-263), Calibration & IntrinsicActivity
    //    source types (L301-304), plus separate neutron-only measurement on same sample (L914-917)
    let mut sf = SpecFile::new();
    let edges: Vec<f32> = (0..=32)
        .map(|i| i as f32 * 10.0 + (i * i) as f32 * 0.05)
        .collect();
    let mut m_cal = make_basic_meas(32, 10.0, 12.0);
    m_cal.set_sample_number(1);
    m_cal.set_title("MySpec");
    m_cal.set_source_type(SourceType::Calibration);
    m_cal
        .set_energy_calibration(make_lce_cal(32, edges))
        .unwrap();
    sf.add_measurement(m_cal, false).unwrap();

    let mut m_int = make_basic_meas(32, 10.0, 12.0);
    m_int.set_sample_number(2);
    m_int.set_title("MySpec2");
    m_int.set_source_type(SourceType::IntrinsicActivity);
    // Uncalibrated to hit InvalidEquationType branch
    let mut m_uncal = Measurement::new();
    m_uncal.set_detector_name("DetA");
    m_uncal.set_sample_number(3);
    m_uncal.set_title("UncalSpec");
    m_uncal.set_gamma_counts(Some(Arc::new(vec![5.0; 32])), 5.0, 6.0);
    sf.add_measurement(m_int, false).unwrap();
    sf.add_measurement(m_uncal, false).unwrap();

    // Neutron-only measurement on sample 1
    let mut m_neut = Measurement::new();
    m_neut.set_detector_name("Neut1");
    m_neut.set_sample_number(1);
    m_neut.set_neutron_counts(vec![17.0], 10.0);
    sf.add_measurement(m_neut, true).unwrap();

    let mut asc_buf = Vec::new();
    assert!(sf.write_asc(&mut asc_buf));
    let asc_str = String::from_utf8(asc_buf.clone()).unwrap();
    assert!(asc_str.contains("Calibration"));
    assert!(asc_str.contains("Intrinsic Activity"));

    let mut sf_back = SpecFile::new();
    assert!(sf_back.load_from_asc(&mut Cursor::new(&asc_buf)));
    assert_eq!(sf_back.num_measurements(), 3);
    assert!((sf_back.measurements()[0].neutron_counts_sum() - 17.0).abs() < 1e-3);

    // 2. Write ASC on empty / neutron-only SpecFile -> returns false (L923-925)
    let sf_empty = SpecFile::new();
    assert!(!sf_empty.write_asc(&mut Vec::new()));

    // 3. Parse Format-A/B ASC with preamble lines (comma-separated remarks + timestamp),
    //    record channel count > file_nchan warning, and bad calibration warning
    let mut fmt_b = String::from(concat!(
        "16\n",
        "!Record 1\n",
        "Sample Title Det=MyDet\n",
        "RemarkOne, RemarkTwo\n",
        "PlainRemark\n",
        "2023-05-01 12:00:00\n",
        "10.0 12.0 20\n",
    ));
    // 10 parameter floats (idx 2 = multiplier 2.0, idx 3..8 = invalid cal [0, -100, 0, 0, 0], idx 8 = occupied 1.0, idx 9 = neutrons 4.0)
    fmt_b.push_str("0.0 0.0 2.0 0.0 -100.0 0.0 0.0 0.0 1.0 4.0\n");
    for i in 0..20 {
        fmt_b.push_str(&format!("{} ", i + 1));
    }
    fmt_b.push('\n');
    let mut sf_b = SpecFile::new();
    assert!(sf_b.load_from_asc(&mut Cursor::new(fmt_b.as_bytes())));
    let mb = &sf_b.measurements()[0];
    assert_eq!(mb.num_gamma_channels(), 20);
    assert!(mb.remarks().iter().any(|r| r == "RemarkOne"));
    assert!(mb.remarks().iter().any(|r| r == "PlainRemark"));
    assert!(
        mb.parse_warnings()
            .iter()
            .any(|w| w.contains("larger than the file-level"))
    );
    assert!(
        mb.parse_warnings()
            .iter()
            .any(|w| w.contains("Failed to interpret ASC energy calibration"))
    );

    // 4. Format-C ASC error paths (invalid channel count, negative times, invalid channel values)
    assert!(!SpecFile::new().load_from_asc(&mut Cursor::new(b"2 10.0 10.0 0.0\n1 2\n".as_slice())));
    assert!(
        !SpecFile::new().load_from_asc(&mut Cursor::new(b"16 -1.0 10.0 0.0\n1 2\n".as_slice()))
    );
    assert!(
        !SpecFile::new()
            .load_from_asc(&mut Cursor::new(b"16 10.0 10.0 0.0\nnot_nums\n".as_slice()))
    );
}

// ============================================================================
// 8 & 9. Camio & CNF (full API, Genie2kExtras, K-edge, DetectorInfo, SampleStrings, EmbeddedFile)
// ============================================================================

#[test]
fn test_camio_helpers_library_efficiency_peaks_and_roundtrip() {
    // Helper functions: half_life_unit_to_seconds, VAX floats, CAM datetime/duration, DetInfo
    assert!((half_life_unit_to_seconds("Y ").unwrap() - 31_557_600.0).abs() < 1.0);
    assert!((half_life_unit_to_seconds("d").unwrap() - 86_400.0).abs() < 1e-6);
    assert!((half_life_unit_to_seconds("H").unwrap() - 3_600.0).abs() < 1e-6);
    assert!((half_life_unit_to_seconds("m").unwrap() - 60.0).abs() < 1e-6);
    assert!((half_life_unit_to_seconds("S").unwrap() - 1.0).abs() < 1e-6);
    assert!(half_life_unit_to_seconds("Z").is_err());

    let f32_rt = vax_to_ieee_f32(ieee_to_vax_f32(123.456));
    assert!((f32_rt - 123.456).abs() < 1e-3);
    let f64_rt = vax_to_ieee_f64(ieee_to_vax_f64(-9876.54321));
    assert!((f64_rt - (-9876.54321)).abs() < 1e-6);

    let tp = TimePoint::from_micros(1_700_000_000_000_000);
    let dt_bytes = time_point_to_cam_datetime(tp).unwrap();
    let tp_back = cam_datetime_to_time_point(dt_bytes);
    assert!((tp_back.as_micros() - tp.as_micros()).abs() < 10_000);
    assert!((cam_duration_to_seconds(seconds_to_cam_duration(42.5)) - 42.5).abs() < 1e-3);

    let di = DetInfo::new("Ge", "HPGe1", "SN-42", "Lynx");
    assert_eq!(di.det_type, "Ge");
    assert_eq!(di.mca_type, "Lynx");

    // Nuclide::new error paths (decompose_isotope_name)
    assert!(Nuclide::new("123", 1.0, 0.1, "S", 1, 0.0, 0.0, 0.0).is_err());
    assert!(Nuclide::new("Cs", 1.0, 0.1, "S", 1, 0.0, 0.0, 0.0).is_err());
    assert!(Nuclide::new("Cs137!", 1.0, 0.1, "S", 1, 0.0, 0.0, 0.0).is_err());
    assert!(Nuclide::new("Cs99999999999999999999", 1.0, 0.1, "S", 1, 0.0, 0.0, 0.0).is_err());

    // Build a full CAM file via Camio public API:
    // add_nuclide_params, add_line_params, add_line_and_nuclide, key line interference limit,
    // add_energy_calibration, add_detector_type("NaI"), add_shape_calibration, add_low_tail_calibration,
    // add_efficiency_model, add_efficiency_point/points, add_efficiency_fit (plus error cases),
    // add_peak/add_peaks, add_acquisition_time, add_real_time, add_live_time, add_sample_title,
    // add_gps_data_with_time, add_spectrum_u32
    let mut cam = Camio::new();
    cam.set_key_line_interference_limit(3.5);
    assert!((cam.get_key_line_interference_limit() - 3.5).abs() < 1e-5);

    // Add line with nuc_no=1 first so add_nuclide_params finds it, then add a 2nd line with
    // nuc_no=0 (index into self.nucs) to trigger add_lines_to_nuclide (L3648-3668)
    cam.add_line_params(661.66, 0.05, 85.1, 0.2, 1, true)
        .unwrap();
    cam.add_nuclide_params("Cs-137", 30.17, 0.03, "Y", 1)
        .unwrap();
    cam.add_line_params(32.19, 0.05, 5.6, 0.1, 0, false)
        .unwrap();
    // Invalid nuclide_index > 255
    let bad_line = Line::new(
        100.0, 0.1, 50.0, 0.5, 300, false, false, 0.0, 0.0, 0.0, 0.0, 0.0,
    );
    assert!(cam.add_line(&bad_line).is_err());

    cam.add_detector_type("NaI").unwrap();
    cam.add_shape_calibration(1.2, 0.04).unwrap();
    cam.add_low_tail_calibration(0.5, 0.001).unwrap();
    cam.add_energy_calibration(&[0.5, 3.0, 0.0001]).unwrap();
    cam.add_efficiency_model(EfficiencyModel::Dual);
    cam.add_efficiency_points(&[
        EfficiencyPoint {
            index: 0,
            energy: 60.0,
            efficiency: 0.05,
            efficiency_uncertainty: 0.002,
        },
        EfficiencyPoint {
            index: 1,
            energy: 661.7,
            efficiency: 0.012,
            efficiency_uncertainty: 0.0005,
        },
    ]);

    // add_efficiency_fit error paths
    assert!(
        cam.add_efficiency_fit(&[0.0; 25], 100.0, 1.0, "Det")
            .is_err()
    );
    assert!(
        cam.add_efficiency_fit(&[f32::NAN], 100.0, 1.0, "Det")
            .is_err()
    );
    assert!(
        cam.add_efficiency_fit(&[-4.0, -0.5], f32::INFINITY, 1.0, "Det")
            .is_err()
    );
    // empty clears fit
    cam.add_efficiency_fit(&[], 0.0, 0.0, "").unwrap();
    // valid fit with default ref_energy (0.0 -> default) and chi_square (0.0 -> 1.0)
    cam.add_efficiency_fit(&[-4.2, -0.7, 0.02], 0.0, 0.0, "HPGeDet")
        .unwrap();

    cam.add_peak(Peak::new(
        661.66,
        220.5,
        0.1,
        1.8,
        Peak::NO_LOW_TAIL,
        5000.0,
        75.0,
        200.0,
        10.0,
        50.0,
        1.5,
        215,
        226,
    ));
    cam.add_acquisition_time(tp).unwrap();
    cam.add_real_time(105.0).unwrap();
    cam.add_live_time(100.0).unwrap();
    cam.add_sample_title("Camio Full Test").unwrap();
    cam.add_gps_data_with_time(37.68, -121.70, 2.5, tp).unwrap();
    cam.add_spectrum_u32(&(0..64u32).map(|i| (i + 1) * 10).collect::<Vec<_>>())
        .unwrap();

    let raw = cam.create_cam_file().unwrap().to_vec();

    // Read back with a fresh Camio reader and verify every accessor
    let mut reader = Camio::new();
    reader.read_file(&raw).unwrap();
    assert_eq!(reader.get_sample_title().unwrap(), "Camio Full Test");
    assert!(reader.get_sample_time().is_ok());
    assert!((reader.get_live_time().unwrap() - 100.0).abs() < 1e-2);
    assert!((reader.get_real_time().unwrap() - 105.0).abs() < 1e-2);
    assert_eq!(reader.get_spectrum().unwrap().len(), 64);
    assert!(reader.get_energy_calibration().unwrap().len() >= 3);
    assert!(!reader.get_shape_calibration().unwrap().is_empty());
    assert_eq!(reader.get_efficiency_points().unwrap().len(), 2);
    assert_eq!(reader.get_efficiency_model(), EfficiencyModel::Dual);
    assert_eq!(reader.get_peaks().unwrap().len(), 1);
    assert_eq!(reader.get_lines().unwrap().len(), 2);
    assert_eq!(reader.get_nuclides().unwrap().len(), 1);
    assert!(reader.get_gps_data().is_some());
    assert_eq!(reader.get_num_channels_from_acqp(), 64);
    assert!(reader.is_single_row_and_group());
    assert!(reader.get_embedded_file().unwrap().is_none());

    // Error paths on empty Camio reader
    let mut empty = Camio::new();
    assert!(empty.get_lines().is_err());
    assert!(empty.get_nuclides().is_err());
    assert!(empty.get_peaks().is_err());
    assert!(empty.get_efficiency_points().is_err());
    assert!(empty.get_sample_time().is_err());
    assert!(empty.get_acquisition_time().is_err());
    assert!(empty.get_live_time().is_err());
    assert!(empty.get_real_time().is_err());
    assert!(empty.get_shape_calibration().is_err());
    assert!(empty.get_energy_calibration().is_err());
    assert!(empty.get_spectrum().is_err());
    assert!(empty.get_sample_title().is_err());
    assert!(empty.get_detector_info().is_err());
    assert_eq!(empty.get_num_channels_from_acqp(), 0);
    assert!(!empty.is_single_row_and_group());
}

#[test]
fn test_cnf_write_with_extras_and_patched_detinfo_kedge_samplestrings_embedded() {
    // 1. SpecFile::write_cnf_with_extras with FRF calibration, CnfGenieExtras (shape, low_tail,
    //    library_lines with interference, eff_model, eff_points, eff_fit, peaks)
    let mut sf = SpecFile::new();
    let mut m = make_basic_meas(64, 50.0, 55.0);
    m.set_energy_calibration(make_frf_cal(64, &[0.0, 3000.0], &[]))
        .unwrap();
    m.set_position(
        -121.70,
        37.68,
        TimePoint::from_micros(1_700_000_000_000_000),
    );
    sf.add_measurement(m, true).unwrap();

    let extras = CnfGenieExtras {
        library_lines: vec![
            LibraryLine {
                nuclide_name: "Cs-137".to_owned(),
                half_life_seconds: 9.5e8,
                energy: 661.66,
                yield_pct: 85.1,
                is_key_line: false,
                ..LibraryLine::default()
            },
            LibraryLine {
                nuclide_name: "Co-60".to_owned(),
                half_life_seconds: 1.66e8,
                energy: 1173.23,
                yield_pct: 99.85,
                is_key_line: false,
                ..LibraryLine::default()
            },
            LibraryLine {
                nuclide_name: "Co-60".to_owned(),
                half_life_seconds: 1.66e8,
                energy: 1332.49,
                yield_pct: 99.98,
                is_key_line: false,
                ..LibraryLine::default()
            },
        ],
        shape_cal: Some((1.1, 0.035)),
        low_tail_cal: Some((0.2, 0.0005)),
        eff_model: EfficiencyModel::Empirical,
        eff_points: vec![EfficiencyPoint {
            index: 0,
            energy: 661.7,
            efficiency: 0.015,
            efficiency_uncertainty: 0.001,
        }],
        eff_fit_coeffs: vec![-4.0, -0.6],
        eff_fit_reference_energy: 661.7,
        eff_fit_chi_square: 1.2,
        eff_detector_name: "GeDet".to_owned(),
        peaks: vec![Peak::new(
            661.66,
            220.0,
            0.1,
            1.5,
            Peak::NO_LOW_TAIL,
            1000.0,
            35.0,
            100.0,
            5.0,
            20.0,
            3.5,
            215,
            225,
        )],
        omit_spectrum: false,
        omit_energy_calibration: false,
    };

    let sn: BTreeSet<i32> = [1].into_iter().collect();
    let dn: BTreeSet<i32> = BTreeSet::new();
    let mut cnf_bytes = Vec::new();
    assert!(sf.write_cnf_with_extras(&mut cnf_bytes, &sn, &dn, Some(&extras)));

    // Empty SpecFile write_cnf -> false
    assert!(!SpecFile::new().write_cnf(&mut Vec::new(), &sn, &dn));

    // 2. Patch the generated CNF binary to populate:
    //    - ACQP DetectorInfo (det_type, mca_type, name, serial_no)
    //    - SAMP SampleStrings (sample_id, sample_type, sample_units, sample_geometry, user_name, sample_desc)
    //    - SAMP K-edge fields (temperature at +0x22A, u235 at +0xD3B, pu_awt at +0xD3F)
    //    - K_EDGE_CONFIG block (0x0001_2024) with path_length at +0x60
    //    - EMBEDDED_FILE block (0x0000_4006) containing a stored (method 0) embedded CNF!
    let embedded_cnf = cnf_bytes.clone();

    // Locate ACQP and SAMP block offsets in the 0x800-byte header table (entries of 48 bytes starting at 0x70)
    let mut acqp_pos = None;
    let mut samp_pos = None;
    let mut free_slot_off = None;
    for slot in 0..40usize {
        let off = 0x70 + slot * 48;
        if off + 48 > 0x800 {
            break;
        }
        let bid = u32::from_le_bytes(cnf_bytes[off..off + 4].try_into().unwrap());
        let bpos = u32::from_le_bytes(cnf_bytes[off + 10..off + 14].try_into().unwrap()) as usize;
        if bid == CamBlock::Acqp.as_u32() {
            acqp_pos = Some(bpos);
        } else if bid == CamBlock::Samp.as_u32() {
            samp_pos = Some(bpos);
        } else if bid == 0 && free_slot_off.is_none() {
            free_slot_off = Some(off);
        }
    }

    // Patch ACQP DetectorInfo
    if let Some(apos) = acqp_pos {
        let head_size =
            u16::from_le_bytes(cnf_bytes[apos + 0x10..apos + 0x12].try_into().unwrap()) as usize;
        let common_flag =
            u16::from_le_bytes(cnf_bytes[apos + 0x04..apos + 0x06].try_into().unwrap());
        let rec_off = if common_flag == 0x700 || common_flag == 0x300 {
            0usize
        } else {
            u16::from_le_bytes(cnf_bytes[apos + 0x22..apos + 0x24].try_into().unwrap()) as usize
        };
        let loc = apos + head_size + rec_off;
        cnf_bytes[loc + 0x2DC..loc + 0x2DC + 4].copy_from_slice(b"HPGe");
        cnf_bytes[loc + 0x9C..loc + 0x9C + 4].copy_from_slice(b"Lynx");
        cnf_bytes[loc + 0x108..loc + 0x108 + 5].copy_from_slice(b"Det01");
        cnf_bytes[loc + 0x1CB..loc + 0x1CB + 6].copy_from_slice(b"SN7788");
    }

    // Patch SAMP SampleStrings & move/append expanded SAMP block (size 0x1000) for K-edge fields (+0xD3F)
    if let Some(spos) = samp_pos {
        let head_size =
            u16::from_le_bytes(cnf_bytes[spos + 0x10..spos + 0x12].try_into().unwrap()) as usize;
        // Copy existing SAMP block to the end of file with room for 0x1000 bytes
        let new_samp_pos = cnf_bytes.len();
        let old_samp = cnf_bytes[spos..spos + 0x0A00].to_vec();
        cnf_bytes.extend_from_slice(&old_samp);
        cnf_bytes.resize(new_samp_pos + 0x1000, 0);
        // Update SAMP header slot offset
        for slot in 0..40usize {
            let off = 0x70 + slot * 48;
            if off + 48 > 0x800 {
                break;
            }
            let bid = u32::from_le_bytes(cnf_bytes[off..off + 4].try_into().unwrap());
            if bid == CamBlock::Samp.as_u32() {
                cnf_bytes[off + 10..off + 14].copy_from_slice(&(new_samp_pos as u32).to_le_bytes());
                break;
            }
        }
        let d = new_samp_pos + head_size;
        cnf_bytes[d + 0x40..d + 0x40 + 6].copy_from_slice(b"SmpID1");
        cnf_bytes[d + 0x80..d + 0x80 + 6].copy_from_slice(b"Liquid");
        cnf_bytes[d + 0x94..d + 0x94 + 2].copy_from_slice(b"mL");
        cnf_bytes[d + 0xA4..d + 0xA4 + 4].copy_from_slice(b"Vial");
        cnf_bytes[d + 0x2A6..d + 0x2A6 + 5].copy_from_slice(b"Carol");
        cnf_bytes[d + 0x33E..d + 0x33E + 11].copy_from_slice(b"HKED Sample");
        cnf_bytes[d + 0x22A..d + 0x22E].copy_from_slice(&ieee_to_vax_f32(23.5)); // temperature
        cnf_bytes[d + 0xD3B..d + 0xD3F].copy_from_slice(&ieee_to_vax_f32(4.25)); // u235 enrichment
        cnf_bytes[d + 0xD3F..d + 0xD43].copy_from_slice(&ieee_to_vax_f32(239.12)); // pu atomic weight
    }

    // Append K_EDGE_CONFIG block (0x0001_2024)
    let kedge_pos = cnf_bytes.len();
    let mut kedge_block = vec![0u8; 0x100];
    kedge_block[0x10..0x12].copy_from_slice(&0x30u16.to_le_bytes()); // head_size
    kedge_block[0x30 + 0x60..0x30 + 0x64].copy_from_slice(&ieee_to_vax_f32(2.0)); // path_length
    cnf_bytes.extend_from_slice(&kedge_block);

    // Append EMBEDDED_FILE block (0x0000_4006) with uncompressed (method 0) ZIP local header + embedded_cnf
    let emb_pos = cnf_bytes.len();
    let orig_path = b"C:\\GENIE2K\\BKG.CNF";
    let header_size = 12 + orig_path.len();
    let member_name = b"bkg.cnf";
    let crc32 = |data: &[u8]| -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
            }
        }
        !crc
    };
    let emb_crc = crc32(&embedded_cnf);
    let mut zip = Vec::new();
    zip.extend_from_slice(&0x0403_4B50u32.to_le_bytes()); // local file header sig
    zip.extend_from_slice(&20u16.to_le_bytes()); // version
    zip.extend_from_slice(&0u16.to_le_bytes()); // flags
    zip.extend_from_slice(&0u16.to_le_bytes()); // method = 0 (stored)
    zip.extend_from_slice(&0u16.to_le_bytes()); // mod time
    zip.extend_from_slice(&0u16.to_le_bytes()); // mod date
    zip.extend_from_slice(&emb_crc.to_le_bytes()); // crc
    zip.extend_from_slice(&(embedded_cnf.len() as u32).to_le_bytes()); // compressed_size
    zip.extend_from_slice(&(embedded_cnf.len() as u32).to_le_bytes()); // uncompressed_size
    zip.extend_from_slice(&(member_name.len() as u16).to_le_bytes()); // name_len
    zip.extend_from_slice(&0u16.to_le_bytes()); // extra_len
    zip.extend_from_slice(member_name);
    zip.extend_from_slice(&embedded_cnf);

    let total_size = header_size + zip.len();
    cnf_bytes.extend_from_slice(&(header_size as u32).to_le_bytes());
    cnf_bytes.extend_from_slice(&(total_size as u32).to_le_bytes());
    cnf_bytes.extend_from_slice(&CamBlock::EmbeddedFile.as_u32().to_le_bytes());
    cnf_bytes.extend_from_slice(orig_path);
    cnf_bytes.extend_from_slice(&zip);

    // Register K_EDGE_CONFIG and EMBEDDED_FILE in free header slots
    let slot0 = free_slot_off.unwrap();
    cnf_bytes[slot0..slot0 + 4].copy_from_slice(&CamBlock::KEdgeConfig.as_u32().to_le_bytes());
    cnf_bytes[slot0 + 10..slot0 + 14].copy_from_slice(&(kedge_pos as u32).to_le_bytes());

    let slot1 = slot0 + 48;
    cnf_bytes[slot1..slot1 + 4].copy_from_slice(&CamBlock::EmbeddedFile.as_u32().to_le_bytes());
    cnf_bytes[slot1 + 10..slot1 + 14].copy_from_slice(&(emb_pos as u32).to_le_bytes());

    let mut sf_loaded = SpecFile::new();
    assert!(sf_loaded.load_from_cnf(&mut Cursor::new(&cnf_bytes)));
    #[cfg(feature = "uri-spectra")]
    assert_eq!(sf_loaded.num_measurements(), 2);
    #[cfg(not(feature = "uri-spectra"))]
    assert_eq!(sf_loaded.num_measurements(), 1);
    assert_eq!(sf_loaded.instrument_id(), "SN7788");
    assert_eq!(sf_loaded.measurement_operator(), "Carol");
    assert!(
        sf_loaded
            .remarks()
            .iter()
            .any(|r| r.contains("MCA Type: Lynx"))
    );
    assert!(
        sf_loaded
            .remarks()
            .iter()
            .any(|r| r.contains("Detector Type: HPGe"))
    );
    assert!(
        sf_loaded
            .remarks()
            .iter()
            .any(|r| r.contains("K-edge Sample Temperature"))
    );
    assert!(
        sf_loaded
            .remarks()
            .iter()
            .any(|r| r.contains("K-edge Path Length"))
    );
    assert!(
        sf_loaded
            .remarks()
            .iter()
            .any(|r| r.contains("U-235 Enrichment"))
    );
    assert!(
        sf_loaded
            .remarks()
            .iter()
            .any(|r| r.contains("Pu Atomic Weight"))
    );
    let m0 = &sf_loaded.measurements()[0];
    assert_eq!(m0.detector_name(), "Det01");
    assert!(
        m0.remarks()
            .iter()
            .any(|r| r.contains("Sample Type: SmpID1"))
    );
    assert!(
        m0.remarks()
            .iter()
            .any(|r| r.contains("Sample Preparation: Liquid"))
    );
    assert!(m0.remarks().iter().any(|r| r.contains("Sample Units: mL")));
    assert!(
        m0.remarks()
            .iter()
            .any(|r| r.contains("Sample Geometry: Vial"))
    );
    assert!(
        m0.remarks()
            .iter()
            .any(|r| r.contains("Sample Description: HKED Sample"))
    );

    // Test malformed embedded file error paths in Camio::get_embedded_file
    // (bad block ID, bad ZIP signature, unsupported compression method, encrypted flag)
    let mut bad_zip = cnf_bytes.clone();
    bad_zip[emb_pos + header_size..emb_pos + header_size + 4]
        .copy_from_slice(&0xDEADBEEFu32.to_le_bytes());
    let mut r_bad = Camio::new();
    r_bad.read_file(&bad_zip).unwrap();
    assert!(r_bad.get_embedded_file().is_err());

    let mut bad_flags = cnf_bytes.clone();
    bad_flags[emb_pos + header_size + 6..emb_pos + header_size + 8]
        .copy_from_slice(&0x0001u16.to_le_bytes());
    let mut r_flags = Camio::new();
    r_flags.read_file(&bad_flags).unwrap();
    assert!(r_flags.get_embedded_file().is_err());

    let mut bad_method = cnf_bytes.clone();
    bad_method[emb_pos + header_size + 8..emb_pos + header_size + 10]
        .copy_from_slice(&99u16.to_le_bytes());
    let mut r_meth = Camio::new();
    r_meth.read_file(&bad_method).unwrap();
    assert!(r_meth.get_embedded_file().is_err());

    // Stream position rewind on load_from_cnf failure
    let mut cur_fail = Cursor::new(b"NOT_A_CNF_FILE_DATA".as_slice());
    cur_fail.seek(SeekFrom::Start(4)).unwrap();
    assert!(!SpecFile::new().load_from_cnf(&mut cur_fail));
    assert_eq!(cur_fail.stream_position().unwrap(), 4);
}

// ============================================================================
// PASS 2: Deep gap closure across csv, spe, pcf, spc, radiacode, camio
//         + quick wins across chn, tka, lzs, aram, phd, spmdf, xml_other, json
// ============================================================================

#[test]
fn test_csv_pass2_default_cal_remarks_radassist_dispatch_sdf_and_errors() {
    // 1. Channel, Counts ONLY (no energy column, no CalibCoeff) -> default polynomial cal (L2499-2514)
    //    Plus comma-separated Remark (starttime, livetime, realtime -> L2226-2249),
    //    parse_prefix_f64 with scientific notation (1.5e+2) and starts_with_number with +.5 / -.5
    let mut txt = String::from(concat!(
        "Remark, starttime, 2023-05-01T12:00:00, livetime, 10s, realtime, 12s\n",
        "NeutronCount, 1.5e+2\n",
        "Channel, Counts\n",
    ));
    for i in 0..24 {
        txt.push_str(&format!("{i}, {}\n", (i + 1) * 3));
    }
    let mut m = Measurement::new();
    m.set_info_from_txt_or_csv(&mut Cursor::new(txt.as_bytes()))
        .unwrap();
    assert_eq!(
        m.energy_calibration_model(),
        EnergyCalType::UnspecifiedUsingDefaultPolynomial
    );
    assert!((m.neutron_counts_sum() - 150.0).abs() < 1e-3);
    assert!((m.live_time() - 10.0).abs() < 1e-3);
    assert!((m.real_time() - 12.0).abs() < 1e-3);

    // starts_with_number with "+.5" and "-.5" (L153-160), plus parse_prefix_f64 inf / -infinity / nan
    for special_n in ["inf", "-infinity", "nan", "1.2e-1"] {
        let mut s = format!("NeutronCount, {special_n}\nEnergy, Counts\n");
        for i in 0..16 {
            s.push_str(&format!("+{:.1}, {}\n", (i as f64) + 0.5, i + 1));
        }
        let mut mm = Measurement::new();
        mm.set_info_from_txt_or_csv(&mut Cursor::new(s.as_bytes()))
            .unwrap();
        assert_eq!(mm.num_gamma_channels(), 16);
    }

    // "+.5" leading dot after sign
    let mut dot_txt = String::from("Energy, Counts\n+.5, 10\n");
    for i in 1..16 {
        dot_txt.push_str(&format!("{:.1}, {}\n", i as f64 * 5.0, i + 1));
    }
    let mut m_dot = Measurement::new();
    m_dot
        .set_info_from_txt_or_csv(&mut Cursor::new(dot_txt.as_bytes()))
        .unwrap();
    assert_eq!(m_dot.num_gamma_channels(), 16);

    // Invalid NeutronCount / SampleNumber / empty Remark / empty Title error paths
    for bad in [
        "NeutronCount, notanum\nChannel, Counts\n0, 1\n",
        "SampleNumber, notanint\nChannel, Counts\n0, 1\n",
        "Remark:   \nChannel, Counts\n0, 1\n",
        "Title:   \nChannel, Counts\n0, 1\n",
    ] {
        assert!(
            Measurement::new()
                .set_info_from_txt_or_csv(&mut Cursor::new(bad.as_bytes()))
                .is_err()
        );
    }

    // load_from_txt_or_csv dispatching to RadAssist full (valid & broken -> L565-576)
    let mut ra_ok = String::from(concat!(
        "RadAssist, , v2.0\n",
        "Linear Spectrum, \n",
        "Ch, keV, Det1\n",
    ));
    for ch in 0..24 {
        ra_ok.push_str(&format!(
            "{ch}, {:.1}, {}\n",
            ch as f64 * 10.0,
            if ch == 0 { 10_000_000 } else { ch + 5 }
        ));
    }
    let mut sf_ra_ok = SpecFile::new();
    assert!(sf_ra_ok.load_from_txt_or_csv(&mut Cursor::new(ra_ok.as_bytes())));
    assert_eq!(sf_ra_ok.num_measurements(), 1);

    // Broken full RadAssist fails without falling through to generic parser (L571-576)
    let mut sf_ra_bad = SpecFile::new();
    assert!(!sf_ra_bad.load_from_txt_or_csv(&mut Cursor::new(
        b"RadAssist, broken\nno spectrum\n".as_slice()
    )));

    // RadAssist short export valid ("Last Sample") + duplicate Linear Spectrum error + missing header error
    let mut ra_short = String::from("Ch, Energy keV, Last Sample\n");
    for ch in 0..20 {
        let cnt = if ch == 0 { 5_000_000 } else { ch + 1 };
        ra_short.push_str(&format!("{ch}, {:.1}, {cnt}\n", ch as f64 * 5.0));
    }
    let mut sf_rs = SpecFile::new();
    assert!(sf_rs.load_from_radassist_csv(&mut Cursor::new(ra_short.as_bytes())));
    assert_eq!(sf_rs.num_measurements(), 1);

    let ra_dup = format!("{ra_ok}\nLinear Spectrum, \nCh, keV, Det1\n");
    assert!(!SpecFile::new().load_from_radassist_csv(&mut Cursor::new(ra_dup.as_bytes())));
    assert!(!SpecFile::new().load_from_radassist_csv(&mut Cursor::new(
        b"RadAssist, , v1\nLinear Spectrum, \n".as_slice()
    )));

    // load_txt_or_csv_file on tempfile starting with "ID" (hits SDF fallback L483-492)
    let tmp = tempfile::NamedTempFile::new().unwrap();
    let mut sdf_like = String::from("ID, custom header line\nChannel, Counts\n");
    for i in 0..16 {
        sdf_like.push_str(&format!("{i}, {}\n", i + 2));
    }
    std::fs::write(tmp.path(), sdf_like).unwrap();
    let mut sf_file = SpecFile::new();
    assert!(sf_file.load_txt_or_csv_file(tmp.path().to_str().unwrap()));
    assert_eq!(sf_file.num_measurements(), 1);

    // D3S error paths: missing background/header line, missing CSV headers, Bin count mismatch
    let nbins = 128usize;
    let mut d3s_hdr = String::from("Bin Number");
    for i in 0..nbins {
        d3s_hdr.push_str(&format!(",{i}"));
    }
    d3s_hdr.push_str("\nEnergy[keV]");
    for i in 0..nbins {
        d3s_hdr.push_str(&format!(",{:.1}", i as f64 * 10.0));
    }
    d3s_hdr.push('\n');
    // Missing line 3
    assert!(!SpecFile::new().load_from_d3s_raw(&mut Cursor::new(d3s_hdr.as_bytes())));
    // Line 3 present (background), line 4 missing
    let d3s_no_hdr = format!("{d3s_hdr}Background,1,2\n");
    assert!(!SpecFile::new().load_from_d3s_raw(&mut Cursor::new(d3s_no_hdr.as_bytes())));
    // Missing required CSV columns
    let d3s_bad_cols = format!("{d3s_hdr}Time,Other\n12:00,1\n");
    assert!(!SpecFile::new().load_from_d3s_raw(&mut Cursor::new(d3s_bad_cols.as_bytes())));
    // Mismatched Bin(...) count (only 2 bins instead of 128)
    let d3s_bad_bins = format!("{d3s_hdr}Time,Livetime,Bin(0),Bin(1)\n12:00,1000,1,2\n");
    assert!(!SpecFile::new().load_from_d3s_raw(&mut Cursor::new(d3s_bad_bins.as_bytes())));

    // GR135 TXT error paths
    for bad_gr in [
        "",
        "NoSpaceHeader\n1\n",
        "1 2023-05-01 NoDelimiter Live time (s) 10\n1\n",
        "1 2023-05-01 T NoLiveTime\n1\n",
        "1 2023-05-01 T Live time (s) badflt\n1\n",
        "1 2023-05-01 T Live time (s) 10 neutron badflt\n1\n",
        "1 2023-05-01 T Live time (s) 10\n1 2 3\n",
    ] {
        assert!(!SpecFile::new().load_from_gr135_txt(&mut Cursor::new(bad_gr.as_bytes())));
    }

    // write_txt fmt_cpp_g6 with NaN, +inf, -inf
    let mut m_weird = make_basic_meas(8, f32::NAN, f32::INFINITY);
    m_weird.set_gamma_counts(
        Some(Arc::new(vec![
            1.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            2.0,
            3.0,
            4.0,
            5.0,
        ])),
        f32::NAN,
        f32::INFINITY,
    );
    let mut weird_txt = Vec::new();
    assert!(m_weird.write_txt(&mut weird_txt));
    let w_str = String::from_utf8(weird_txt).unwrap();
    assert!(w_str.contains("nan"));
    assert!(w_str.contains("inf"));
    assert!(w_str.contains("-inf"));
}

#[test]
fn test_spe_pass2_radeagle_longline_cal_edges_files_and_writer() {
    // 1. $SPEC_ID with RadEagle "RE SGA", "SN#", "HW# HW 1.2 SW 3.4" (L720-759)
    //    + $ENER_FIT invalid -> clears cal_coeffs + $SPEC_CAL + $GAIN_OFFSET_XIA skipped (L780-789)
    //    + $NEUTRON_CPS bad value + COMMENT: inline (L979-990)
    //    + $NON_LINEAR_DEVIATIONS with scientific notation & bad exponent (L96-106)
    //    + $FLIR_NEUTRON_SWMM live time differing from gamma real time > 5s (L1548-1551)
    //    + both valid polynomial cal AND $ENER_TABLE (L273-276)
    //    + SafeLineReader hitting MAX_LINE_LEN (65536) followed by \r\n and \n (L197-209)
    let long_rem_crlf = "X".repeat(65536);
    let long_rem_lf = "Y".repeat(65536);
    let spe = format!(
        "$SPEC_ID:\n\
         RE SGA 100\n\
         SN# RE-555\n\
         HW# HW 1.2 SW 3.4\n\
         RadEagle Sample\n\
         $SPEC_REM:\n\
         {long_rem_crlf}\r\n\
         {long_rem_lf}\n\
         $MEAS_TIM:\n\
         20.0 25.0\n\
         COMMENT: Inline comment remark\n\
         $ENER_FIT:\n\
         bad_cal_vals\n\
         $SPEC_CAL:\n\
         0.0 3.0\n\
         $GAIN_OFFSET_XIA:\n\
         $ENER_TABLE:\n\
         2\n\
         0 0.0\n\
         1 3.0\n\
         $NEUTRON_CPS:\n\
         not_a_float\n\
         $NON_LINEAR_DEVIATIONS:\n\
         2\n\
         6.0e+1 1.5e-1\n\
         6.6e+2 -2.0e-1\n\
         $FLIR_NEUTRON_SWMM:\n\
         5.0\n\
         10.0\n\
         0.000\n\
         1.000\n\
         $PRESETS:\n\
         Live Time\n\
         $DATA:\n\
         0 7\n\
         1 2 3 4 5 6 7 8\n"
    );
    let mut sf = SpecFile::new();
    assert!(sf.load_from_iaea(&mut Cursor::new(spe.as_bytes())));
    assert_eq!(sf.manufacturer(), "Ortec");
    assert!(sf.instrument_model().contains("RadEagle"));
    assert_eq!(sf.instrument_id(), "RE-555");
    assert!(sf.remarks().iter().any(|r| r.contains("under water")));
    assert!(
        sf.parse_warnings()
            .iter()
            .any(|w| w.contains("Error parsing neutron cps"))
    );
    assert!(
        sf.parse_warnings()
            .iter()
            .any(|w| w.contains("Neutron live-time is different"))
    );
    let m0 = &sf.measurements()[0];
    assert!(
        m0.remarks()
            .iter()
            .any(|r| r.eq_ignore_ascii_case("Inline comment remark"))
    );
    assert!(
        m0.parse_warnings()
            .iter()
            .any(|w| w.contains("lower channel energy calibration was also specified"))
    );

    // 2. Invalid polynomial cal (L280-282), non-increasing $ENER_TABLE with matching len (L300-302),
    //    malformed exponent in $NON_LINEAR_DEVIATIONS (L104-106), $DATA with 3 fields on first line (L599-604),
    //    $SPEC_CAL immediately followed by $DATA
    let spe_errs = concat!(
        "$SPEC_CAL:\n",
        "$SPEC_CAL:\n",
        "0.0 -5.0\n",
        "$ENER_TABLE:\n",
        "8\n",
        "0 0.0\n",
        "1 10.0\n",
        "3 30.0\n",
        "4 40.0\n",
        "5 50.0\n",
        "6 60.0\n",
        "7 70.0\n",
        "8 80.0\n",
        "$NON_LINEAR_DEVIATIONS:\n",
        "1\n",
        "1.0e 2.0\n",
        "$MEAS_TIM:\n",
        "10 10\n",
        "$DATA:\n",
        "0 7 99\n",
        "1 2 3 4 5 6 7 8\n",
    );
    let mut sf_e = SpecFile::new();
    assert!(sf_e.load_from_iaea(&mut Cursor::new(spe_errs.as_bytes())));
    assert!(
        sf_e.parse_warnings()
            .iter()
            .any(|w| w.contains("unexpected number of fields"))
    );
    let me = &sf_e.measurements()[0];
    assert!(
        me.parse_warnings()
            .iter()
            .any(|w| w.contains("Energy cal provided invalid"))
    );
    assert!(
        me.parse_warnings()
            .iter()
            .any(|w| w.contains("Channels not in increasing number"))
    );

    // 3. load_iaea_file from disk: NCF file (L393-397), UTF-8 BOM, UTF-16 LE & BE BOM,
    //    alphanumeric-prefixed SPE (with and without $DATA/$MEAS_TIM -> L439-442)
    let tmp_ncf = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        tmp_ncf.path(),
        "EXPTID: E1\nSAMPID: S1\nRLTIME: 10\nLIVTIM: 9\nDATA:\n0 7\n1 2 3 4 5 6 7 8\n",
    )
    .unwrap();
    assert!(SpecFile::new().load_iaea_file(tmp_ncf.path().to_str().unwrap()));

    let tmp_alpha = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        tmp_alpha.path(),
        "HeaderLine\n$DATE_MEA:\n05/01/2023 12:00:00\n$MEAS_TIM:\n10 10\n$DATA:\n0 7\n1 2 3 4 5 6 7 8\n",
    )
    .unwrap();
    assert!(SpecFile::new().load_iaea_file(tmp_alpha.path().to_str().unwrap()));

    let tmp_bad_alpha = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp_bad_alpha.path(), "JustPlainTextWithoutMarkers\n").unwrap();
    assert!(!SpecFile::new().load_iaea_file(tmp_bad_alpha.path().to_str().unwrap()));

    // UTF-16 LE & BE BOM SPE files (>256 bytes)
    let mut base_spe = String::from("$SPEC_ID:\nUTF16 Test\n$MEAS_TIM:\n10 10\n$DATA:\n0 31\n");
    for i in 0..32 {
        base_spe.push_str(&format!("{}\n", i + 1));
    }
    let mut utf16_le = vec![0xFFu8, 0xFE];
    let mut utf16_be = vec![0xFEu8, 0xFF];
    for u in base_spe.encode_utf16() {
        utf16_le.extend_from_slice(&u.to_le_bytes());
        utf16_be.extend_from_slice(&u.to_be_bytes());
    }
    let tmp_le = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp_le.path(), &utf16_le).unwrap();
    assert!(SpecFile::new().load_iaea_file(tmp_le.path().to_str().unwrap()));
    let tmp_be = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp_be.path(), &utf16_be).unwrap();
    assert!(SpecFile::new().load_iaea_file(tmp_be.path().to_str().unwrap()));

    // 4. write_iaea_spe with FRF cal, LCE cal, and fractional/zero/NaN/inf counts (L125-133, L1744-1748)
    let sn: BTreeSet<i32> = [1].into_iter().collect();
    let dn: BTreeSet<i32> = BTreeSet::new();
    let mut sf_frf = SpecFile::new();
    let mut m_frf = make_basic_meas(16, 10.0, 12.0);
    m_frf
        .set_energy_calibration(make_frf_cal(16, &[0.0, 3000.0], &[]))
        .unwrap();
    m_frf.set_gamma_counts(
        Some(Arc::new(vec![
            0.0,
            1.5,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            1.0e-6,
            2.0,
            3.0,
            4.0,
            5.0,
            6.0,
            7.0,
            8.0,
            9.0,
            10.0,
            11.0,
        ])),
        10.0,
        12.0,
    );
    sf_frf.add_measurement(m_frf, true).unwrap();
    let mut spe_out = Vec::new();
    assert!(sf_frf.write_iaea_spe(&mut spe_out, &sn, &dn));
    let spe_out_s = String::from_utf8(spe_out).unwrap();
    assert!(spe_out_s.contains("nan"));
    assert!(spe_out_s.contains("inf"));
    assert!(spe_out_s.contains("-inf"));

    let mut sf_lce = SpecFile::new();
    let mut m_lce = make_basic_meas(16, 10.0, 12.0);
    m_lce
        .set_energy_calibration(make_lce_cal(
            16,
            (0..=16).map(|i| i as f32 * 10.0).collect(),
        ))
        .unwrap();
    sf_lce.add_measurement(m_lce, true).unwrap();
    assert!(sf_lce.write_iaea_spe(&mut Vec::new(), &sn, &dn));
}

#[test]
fn test_pcf_pass2_gps_header_non_dhs_lce_mismatch_and_cal_warnings() {
    // 1. DHS PCF with GPS coordinates in fileid[220..236] (>2 tokens: valid AND invalid -> L1064-1084),
    //    plus mixed detector names ("" and "Aa1" -> L1423-1430),
    //    plus 1-coeff FRF (L1534-1541), 0-coeff FRF (L1531), NaN live/true/neutron/cal (L1214-1224)
    let mut sf_base = SpecFile::new();
    let mut m0 = make_basic_meas(16, 10.0, 11.0);
    m0.set_detector_name("Aa1");
    m0.set_sample_number(1);
    m0.set_title("Aa1 Survey 1");
    let mut m1 = make_basic_meas(16, 10.0, 11.0);
    m1.set_detector_name("");
    m1.set_sample_number(2);
    m1.set_title("Survey 2");
    sf_base.add_measurement(m0, false).unwrap();
    sf_base.add_measurement(m1, false).unwrap();
    let mut pcf = Vec::new();
    assert!(sf_base.write_pcf(&mut pcf));

    // Patch fileid[220..236] with valid 3-token coords "37.6,-121.7,10  "
    let mut pcf_gps = pcf.clone();
    pcf_gps[220..236].copy_from_slice(b"37.6,-121.7,10  ");
    // Patch record 2 (starts at 256 + 512 = 768? Find NRPS!)
    let nrps = u16::from_le_bytes([pcf_gps[0], pcf_gps[1]]) as usize;
    let rec_bytes = 256 * nrps;
    // Record 1 starts at 256 (no deviation pairs); Record 2 starts at 256 + rec_bytes
    let r2 = 256 + rec_bytes;
    // Set record 2 live_time=-1, true_time=NaN, neutron=NaN, energy_cal=[5.0, 0, 0, 0, 0]
    pcf_gps[r2 + 204..r2 + 208].copy_from_slice(&(-1.0f32).to_le_bytes());
    pcf_gps[r2 + 208..r2 + 212].copy_from_slice(&f32::NAN.to_le_bytes());
    pcf_gps[r2 + 248..r2 + 252].copy_from_slice(&f32::NAN.to_le_bytes());
    pcf_gps[r2 + 224..r2 + 228].copy_from_slice(&5.0f32.to_le_bytes());
    pcf_gps[r2 + 228..r2 + 232].copy_from_slice(&f32::NAN.to_le_bytes());
    pcf_gps[r2 + 232..r2 + 236].copy_from_slice(&0.0f32.to_le_bytes());
    pcf_gps[r2 + 236..r2 + 240].copy_from_slice(&0.0f32.to_le_bytes());
    pcf_gps[r2 + 240..r2 + 244].copy_from_slice(&0.0f32.to_le_bytes());

    let mut sf_gps = SpecFile::new();
    assert!(sf_gps.load_from_pcf(&mut Cursor::new(&pcf_gps)));
    assert_eq!(sf_gps.num_measurements(), 2);
    assert!(sf_gps.measurements()[0].has_gps_info());
    assert_eq!(sf_gps.measurements()[1].detector_name(), "Aa1");
    assert!(
        sf_gps.measurements()[1]
            .parse_warnings()
            .iter()
            .any(|w| w.contains("only had one coefficient"))
    );

    // Invalid GPS coords in fileid[220..236] -> warning (L1081-1084)
    let mut pcf_bad_gps = pcf.clone();
    pcf_bad_gps[220..236].copy_from_slice(b"bad,gps,coord   ");
    let mut sf_bgps = SpecFile::new();
    assert!(sf_bgps.load_from_pcf(&mut Cursor::new(&pcf_bad_gps)));
    assert!(
        sf_bgps
            .parse_warnings()
            .iter()
            .any(|w| w.contains("Could not interpret GPS coordinates"))
    );

    // Non-DHS header with " - MM/DD/YY HH:MM" signature (L952-963)
    let mut pcf_nondhs = pcf.clone();
    pcf_nondhs[2..25].copy_from_slice(b"XX - 05/01/23 12:34:56 ");
    let mut sf_nd = SpecFile::new();
    assert!(sf_nd.load_from_pcf(&mut Cursor::new(&pcf_nondhs)));
    assert_eq!(sf_nd.num_measurements(), 2);

    // 2. PCF LCE mismatch warning (L1374-1386) + pcf_file_channel_info extrapolation (L264-270, L316-328)
    let mut sf_lce_mix = SpecFile::new();
    let mut ml0 = make_basic_meas(16, 10.0, 10.0);
    ml0.set_sample_number(1);
    ml0.set_energy_calibration(make_lce_cal(
        16,
        (0..=16).map(|i| i as f32 * 10.0).collect(),
    ))
    .unwrap();
    // Uncalibrated 32-channel measurement -> hits L264-270 & L316-328 extrapolation in pcf_file_channel_info!
    let mut ml1 = Measurement::new();
    ml1.set_detector_name("DetA");
    ml1.set_sample_number(2);
    ml1.set_gamma_counts(Some(Arc::new(vec![5.0; 32])), 10.0, 10.0);
    sf_lce_mix.add_measurement(ml0, false).unwrap();
    sf_lce_mix.add_measurement(ml1, false).unwrap();
    let (nch, lce_opt) = sf_lce_mix.pcf_file_channel_info();
    assert_eq!(nch, 64);
    assert!(lce_opt.is_some());
    let mut lce_mix_buf = Vec::new();
    assert!(sf_lce_mix.write_pcf(&mut lce_mix_buf));
    // Now reload -> record 1 has 16 channels while LCE has 33 edges (expects 32 ch) -> hits L1374-1386!
    let mut sf_lce_back = SpecFile::new();
    assert!(sf_lce_back.load_from_pcf(&mut Cursor::new(&lce_mix_buf)));
    assert!(sf_lce_back.measurements().iter().any(|m| {
        m.parse_warnings()
            .iter()
            .any(|w| w.contains("number of channels didnt match up"))
    }));
}

#[test]
fn test_spc_pass2_write_analysis_gps_rollover_and_detective_models() {
    // 1. Load ASCII SPC with NuclideID1 (has nuclide_type + nuclide) -> set GPS with .99999 deg
    //    so seconds/minutes roll over in write_binary_spc -> hits L1629-1641 & L1653-1658!
    let spc = concat!(
        "SpectrumName          : identiFINDER\n",
        "Realtime              : 30.0\n",
        "Livetime              : 29.0\n",
        "NuclideID1            : 8 Ind. Cs-137\n",
        "NuclideID2            : 6 NORM K-40\n",
        "GPS                   : 37 59 59.9 N / 121 59 59.9 W\n",
        "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n",
    );
    let mut sf = SpecFile::new();
    assert!(sf.load_from_iaea_spc(&mut Cursor::new(spc.as_bytes())));
    let sn: BTreeSet<i32> = [1].into_iter().collect();
    let dn: BTreeSet<i32> = BTreeSet::new();
    let mut bin_out = Vec::new();
    assert!(sf.write_binary_spc(&mut bin_out, SpcBinaryType::IntegerSpcType, &sn, &dn));
    let mut sf_back = SpecFile::new();
    assert!(sf_back.load_from_binary_spc(&mut Cursor::new(&bin_out)));
    assert!(sf_back.detectors_analysis().is_some());

    // 2. Binary SPC with:
    //    - "neutron counts 7.5" alternate string (L1958-1964)
    //    - invalid calibration [0.0, -5.0, 0.0] (L2314-2318)
    //    - DetectiveDX100 (no neutron), Detective200, DetectiveX detector strings (L2232-2244)
    for (det_desc, with_neut, exp_type) in [
        ("Detective 100", false, DetectorType::DetectiveEx100),
        ("Detective 200", true, DetectorType::DetectiveEx200),
        ("Detective X", false, DetectorType::DetectiveX),
    ] {
        let mut buf = vec![0u8; 8 * 128];
        buf[0..2].copy_from_slice(&1i16.to_le_bytes());
        buf[2..4].copy_from_slice(&1i16.to_le_bytes());
        buf[12..14].copy_from_slice(&3i16.to_le_bytes()); // w_detdrp = 3 (off 256)
        buf[34..36].copy_from_slice(&2i16.to_le_bytes()); // w_calrp1 = 2 (off 128)
        buf[60..62].copy_from_slice(&7i16.to_le_bytes()); // w_spctrp = 7 (off 768)
        buf[62..64].copy_from_slice(&1i16.to_le_bytes()); // w_spcrcn = 1
        buf[64..66].copy_from_slice(&32u16.to_le_bytes());
        buf[90..94].copy_from_slice(&10.0f32.to_le_bytes());
        buf[94..98].copy_from_slice(&9.0f32.to_le_bytes());
        buf[110..112].copy_from_slice(&4i16.to_le_bytes()); // expansion_header = 4 (off 384)

        // Invalid cal at rec 2 (off 128)
        buf[128 + 20..128 + 24].copy_from_slice(&0.0f32.to_le_bytes());
        buf[128 + 24..128 + 28].copy_from_slice(&(-5.0f32).to_le_bytes());
        buf[128 + 28..128 + 32].copy_from_slice(&0.0f32.to_le_bytes());

        // Detector description at rec 3 (off 256)
        buf[256..256 + det_desc.len()].copy_from_slice(det_desc.as_bytes());

        // Expansion header at rec 4 (off 384) -> report at rec 5 (off 512)
        buf[384..386].copy_from_slice(&111i16.to_le_bytes());
        buf[388..390].copy_from_slice(&5i16.to_le_bytes());
        let rep = if with_neut {
            b"Neutron Counts 7.5\n".as_slice()
        } else {
            b"No neutron data\n".as_slice()
        };
        buf[512..514].copy_from_slice(&(rep.len() as u16).to_le_bytes());
        buf[516..516 + rep.len()].copy_from_slice(rep);

        // 32 channels at rec 7 (off 768)
        for ch in 0..32usize {
            buf[768 + ch * 4..768 + (ch + 1) * 4].copy_from_slice(&((ch as i32) + 1).to_le_bytes());
        }

        let mut sfb = SpecFile::new();
        assert!(sfb.load_from_binary_spc(&mut Cursor::new(&buf)));
        assert_eq!(sfb.detector_type(), exp_type);
        assert!(
            sfb.measurements()[0]
                .parse_warnings()
                .iter()
                .any(|w| w.contains("Invalid SPC energy cal"))
        );
    }
}

#[test]
fn test_radiacode_pass2_sci_unclosed_xml_and_error_paths() {
    // 1. RadiaCode XML with unclosed root tag at EOF (L230-237) + bad BackgroundEnergySpectrum (L656-658)
    let mut dp = String::new();
    for i in 0..256 {
        dp.push_str(&format!("<DataPoint>{}</DataPoint>", i + 1));
    }
    let unclosed = format!(
        "<ResultDataFile><FormatVersion>120920</FormatVersion><ResultDataList><ResultData>\
         <DeviceConfigReference><Name>RadiaCode-102</Name></DeviceConfigReference>\
         <EnergySpectrum><MeasurementTime>10.0</MeasurementTime><Spectrum>{dp}</Spectrum></EnergySpectrum>\
         <BackgroundEnergySpectrum><MeasurementTime>10.0</MeasurementTime><Spectrum><DataPoint>1</DataPoint></Spectrum></BackgroundEnergySpectrum>"
    );
    let mut sf = SpecFile::new();
    assert!(sf.load_from_radiacode(&mut Cursor::new(unclosed.as_bytes())));
    assert_eq!(sf.num_measurements(), 1);
    assert!(
        sf.parse_warnings()
            .iter()
            .any(|w| w.contains("Failed to parse background spectrum"))
    );

    // 2. RadiaCode XML error paths (L566-575): missing DCR, missing EnergySpectrum, wrong order
    let pad = " ".repeat(5200);
    for bad_xml in [
        format!(
            "<ResultDataFile><FormatVersion>1</FormatVersion><EnergySpectrum/>{pad}</ResultDataFile>"
        ),
        format!(
            "<ResultDataFile><FormatVersion>1</FormatVersion><DeviceConfigReference/>{pad}</ResultDataFile>"
        ),
        format!(
            "<ResultDataFile><FormatVersion>1</FormatVersion><EnergySpectrum/><DeviceConfigReference/>{pad}</ResultDataFile>"
        ),
    ] {
        assert!(!SpecFile::new().load_from_radiacode(&mut Cursor::new(bad_xml.as_bytes())));
    }

    // 3. Spectrogram with scientific duration (L318-328), leading space / "+1000" timestamp (L253-263),
    //    bad float inside counts (L890), too many counts error (L899-901), invalid Timestamp/Channels (L765-772)
    let mut sg = String::from(
        "Spectrogram: T\tAccumulation time: 1.0\tTimestamp:  +1000000000\tTime: 2023-05-01 12:00:00\tChannels: 16\n",
    );
    sg.push_str("1000000000\t1.5e+0\t1 2 bad 4 5 6 7 8 9 10 11 12 13 14 15 16\n");
    for i in 1..25u64 {
        let ts = 1_000_000_000 + i * 100_000_000;
        sg.push_str(&format!(
            "{ts}\t1.0e+0\t1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n"
        ));
    }
    let mut sf_sg = SpecFile::new();
    assert!(sf_sg.load_from_radiacode_spectrogram(&mut Cursor::new(sg.as_bytes())));
    assert!(
        sf_sg.measurements()[0]
            .parse_warnings()
            .iter()
            .any(|w| w.contains("All channel counts may not have been read"))
    );

    // Too many counts on a spectrogram line -> error (L899-901)
    let sg_too_many =
        format!("{sg}9999999999\t1.0\t1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18\n");
    assert!(
        !SpecFile::new().load_from_radiacode_spectrogram(&mut Cursor::new(sg_too_many.as_bytes()))
    );

    // Bad Timestamp and bad Channels (L765-772)
    let pad1k = " ".repeat(1100);
    for bad_hdr in [
        format!(
            "Spectrogram: T\tAccumulation time: 1\tTimestamp: -5\tTime: 2023-05-01\tChannels: 16\n{pad1k}"
        ),
        format!(
            "Spectrogram: T\tAccumulation time: 1\tTimestamp: 100\tTime: 2023-05-01\tChannels: bad\n{pad1k}"
        ),
        format!(
            "Spectrogram: T\tAccumulation time: 1\tTimestamp: 100\tTime: 2023-05-01\tChannels: 4\n{pad1k}"
        ),
    ] {
        assert!(
            !SpecFile::new().load_from_radiacode_spectrogram(&mut Cursor::new(bad_hdr.as_bytes()))
        );
    }
}

#[test]
fn test_camio_pass2_defaults_interference_models_and_corrupt_blocks() {
    // 1. CnfGenieExtras::default() (L672-687)
    let def_extras = CnfGenieExtras::default();
    assert_eq!(def_extras.eff_model, EfficiencyModel::NotReadin);
    assert!(!def_extras.omit_spectrum);

    // 2. assign_key_lines interference (L4140-4154): two nuclides with lines at 661.6 & 662.0 keV
    //    (within interference limit 3.5 keV), plus a non-interfering 2nd line on Nuclide 1
    let mut cam = Camio::new();
    cam.set_key_line_interference_limit(3.5);
    cam.add_line_and_nuclide(
        661.6, 85.0, "Cs-137", 9.5e8, "S", false, -1.0, -1.0, -1.0, false,
    )
    .unwrap();
    cam.add_line_and_nuclide(
        32.2, 5.6, "Cs-137", 9.5e8, "S", false, -1.0, -1.0, -1.0, false,
    )
    .unwrap();
    cam.add_line_and_nuclide(
        662.0, 90.0, "Ba-137m", 153.0, "S", false, -1.0, -1.0, -1.0, false,
    )
    .unwrap();
    cam.add_energy_calibration(&[0.0, 3.0]).unwrap();
    cam.add_spectrum_u32(&[10u32; 32]).unwrap();
    let bytes = cam.create_cam_file().unwrap().to_vec();
    let mut r = Camio::new();
    r.read_file(&bytes).unwrap();
    assert_eq!(r.get_nuclides().unwrap().len(), 2);
    assert_eq!(r.get_lines().unwrap().len(), 3);

    // 3. All EfficiencyModel variants roundtrip (L3291-3295)
    for model in [
        EfficiencyModel::Spline,
        EfficiencyModel::Empirical,
        EfficiencyModel::Average,
        EfficiencyModel::Dual,
        EfficiencyModel::Linear,
        EfficiencyModel::Interpol,
        EfficiencyModel::Unknown,
    ] {
        let mut cm = Camio::new();
        cm.add_efficiency_model(model);
        cm.add_efficiency_point(661.7, 0.01, 0.001);
        cm.add_energy_calibration(&[0.0, 3.0]).unwrap();
        cm.add_spectrum_u32(&[5u32; 32]).unwrap();
        let data = cm.create_cam_file().unwrap().to_vec();
        let mut rd = Camio::new();
        rd.read_file(&data).unwrap();
        assert_eq!(rd.get_efficiency_points().unwrap().len(), 1);
        let expected_model = if model == EfficiencyModel::Unknown {
            EfficiencyModel::Interpol
        } else {
            model
        };
        assert_eq!(rd.get_efficiency_model(), expected_model);
    }

    // 4. get_embedded_file error paths: wrong block ID, header_size < 12, compressed_size > block_end
    for (bid, hsz, tsz, csz) in [
        (0x1234_5678u32, 16u32, 64u32, 0u32), // wrong block_id
        (CamBlock::EmbeddedFile.as_u32(), 8u32, 64u32, 0u32), // header_size < 12
        (CamBlock::EmbeddedFile.as_u32(), 16u32, 50u32, 9999u32), // compressed_size past block_end
    ] {
        let mut raw = bytes.clone();
        let emb_pos = raw.len();
        raw.extend_from_slice(&hsz.to_le_bytes());
        raw.extend_from_slice(&tsz.to_le_bytes());
        raw.extend_from_slice(&bid.to_le_bytes());
        raw.resize(emb_pos + 16, 0);
        // ZIP local header
        raw.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        raw.extend_from_slice(&[0u8; 14]);
        raw.extend_from_slice(&csz.to_le_bytes());
        raw.extend_from_slice(&[0u8; 12]);
        raw.resize(emb_pos + tsz as usize + 16, 0);

        // Register in a free slot
        for slot in 0..40usize {
            let off = 0x70 + slot * 48;
            if u32::from_le_bytes(raw[off..off + 4].try_into().unwrap()) == 0 {
                raw[off..off + 4].copy_from_slice(&CamBlock::EmbeddedFile.as_u32().to_le_bytes());
                raw[off + 10..off + 14].copy_from_slice(&(emb_pos as u32).to_le_bytes());
                break;
            }
        }
        let mut rd = Camio::new();
        rd.read_file(&raw).unwrap();
        assert!(rd.get_embedded_file().is_err());
    }
}

#[test]
fn test_secondary_formats_chn_tka_lzs_aram_phd_spmdf_xml_json_quick_wins() {
    let sn: BTreeSet<i32> = [1].into_iter().collect();
    let dn: BTreeSet<i32> = BTreeSet::new();

    // 1. CHN: all 12 months + FRF & LCE write_integer_chn + load_from_chn FRF heuristic & unidentifiable cal
    for month in 1..=12u32 {
        let mut sf = SpecFile::new();
        let mut m = make_basic_meas(32, 10.0, 12.0);
        let days = (month - 1) * 30 + 15;
        m.set_start_time(TimePoint::from_micros(
            (1_672_531_200_i64 + i64::from(days) * 86400) * 1_000_000,
        ));
        if month == 1 {
            m.set_energy_calibration(make_frf_cal(32, &[0.0, 3000.0], &[]))
                .unwrap();
        } else if month == 2 {
            m.set_energy_calibration(make_lce_cal(
                32,
                (0..=32).map(|i| i as f32 * 10.0).collect(),
            ))
            .unwrap();
        }
        sf.add_measurement(m, true).unwrap();
        let mut out = Vec::new();
        assert!(sf.write_integer_chn(&mut out, &sn, &dn));
        if month == 1 {
            // Patch CHN trailer (starts at 32 + 32*4 = 160; cal floats at +4, +8, +12) to test FRF heuristic (L226-238)
            let tr = 32 + 32 * 4;
            let mut chn_frf = out.clone();
            chn_frf[tr + 4..tr + 8].copy_from_slice(&0.0f32.to_le_bytes());
            chn_frf[tr + 8..tr + 12].copy_from_slice(&3000.0f32.to_le_bytes());
            chn_frf[tr + 12..tr + 16].copy_from_slice(&900.0f32.to_le_bytes()); // >= 0.25*3000 -> cleared to 0
            let mut sf_frf = SpecFile::new();
            assert!(sf_frf.load_from_chn(&mut Cursor::new(&chn_frf)));
            assert_eq!(
                sf_frf.measurements()[0].energy_calibration_model(),
                EnergyCalType::FullRangeFraction
            );

            // Invalid polynomial cal (gain < 0 -> L244-246)
            let mut chn_bad_poly = out.clone();
            chn_bad_poly[tr + 4..tr + 8].copy_from_slice(&5000.0f32.to_le_bytes());
            chn_bad_poly[tr + 8..tr + 12].copy_from_slice(&(-10.0f32).to_le_bytes());
            let mut sf_bp = SpecFile::new();
            assert!(sf_bp.load_from_chn(&mut Cursor::new(&chn_bad_poly)));
            assert!(
                sf_bp.measurements()[0]
                    .parse_warnings()
                    .iter()
                    .any(|w| w.contains("Invalid polynomial energy cal"))
            );

            // Unidentifiable cal (gain >= 16000 -> L248-253)
            let mut chn_bad = out.clone();
            chn_bad[tr + 4..tr + 8].copy_from_slice(&5000.0f32.to_le_bytes());
            chn_bad[tr + 8..tr + 12].copy_from_slice(&20000.0f32.to_le_bytes());
            let mut sf_bad = SpecFile::new();
            assert!(sf_bad.load_from_chn(&mut Cursor::new(&chn_bad)));
            assert!(
                sf_bad.measurements()[0]
                    .parse_warnings()
                    .iter()
                    .any(|w| w.contains("Could not identify CHN energy calibration"))
            );
        }
    }

    // 2. TKA: scientific notation (L62-72), Georadis microsecond live/real times (L388-392)
    //    + non-zero odd Georadis cal coeffs warning (L439-443)
    let mut tka = String::from("2.0e+7\n2.5e+7\n");
    for i in 0..32 {
        tka.push_str(&format!("{}\n", i + 1));
    }
    tka.push_str("0.0 0.1 3.0 0.01\n");
    let mut sf_tka = SpecFile::new();
    assert!(sf_tka.load_from_tka(&mut Cursor::new(tka.as_bytes())));
    assert!(
        sf_tka.measurements()[0]
            .parse_warnings()
            .iter()
            .any(|w| w.contains("microseconds"))
    );

    // 3. LZS: XML entities, CDATA, empty self-closing tag with attrs, invalid calibration warning
    let chans: String = (0..64).map(|i| format!("{} ", i + 1)).collect();
    let lzs = format!(
        "<nanoMCA attr=\"1\">\n\
           <empty a=\"x&amp;y\"/>\n\
           <spectrum>\n\
             <tag>Tag &amp; &lt;1&gt; &quot;q&quot; &apos;p&apos; &#65; &#x42; &unk; <![CDATA[CD]]></tag>\n\
             <data>{chans}</data>\n\
           </spectrum>\n\
           <time><real>10.0</real><live>9.0</live></time>\n\
           <calibration><channelA>0</channelA><energyA>0</energyA><channelB>1</channelB><energyB>10000000</energyB></calibration>\n\
         </nanoMCA>\n"
    );
    let mut sf_lzs = SpecFile::new();
    assert!(sf_lzs.load_from_lzs(&mut Cursor::new(lzs.as_bytes())));
    assert!(
        sf_lzs.measurements()[0]
            .parse_warnings()
            .iter()
            .any(|w| w.contains("Invalid energy calibration"))
    );

    // 4. ARAM: XML entities & CDATA & empty tag inside <event>
    let aram = format!(
        "Site Name: Site1\r\n\
         <event monitor_type=\"ARAM\" start_iso8601=\"2023-05-01T12:00:00Z\">\r\n\
           <meta attr=\"a&amp;b\"/>\r\n\
           <note>N &amp; &lt;x&gt; &quot;q&quot; &apos;p&apos; &#65; &#x42; &unk; <![CDATA[CD]]></note>\r\n\
           <detectors><gamma><sample><channels realtime=\"5000\" livetime=\"4800\">{chans}</channels></sample></gamma></detectors>\r\n\
         </event>\r\n"
    );
    let mut sf_aram = SpecFile::new();
    assert!(sf_aram.load_from_aram(&mut Cursor::new(aram.as_bytes())));
    assert_eq!(sf_aram.num_measurements(), 1);

    // 5. SPMDF: filename instrument inference (SPM-T, SPM-C, RDSC1, RDSC2, MRDIS2) + >10 bad lines fail
    let dir = tempfile::tempdir().unwrap();
    let sdf_body = format!(
        "GS,01,000001,2023-05-01,12:00:00,1.0,{}\n",
        (0..16)
            .map(|i| (i + 1).to_string())
            .collect::<Vec<_>>()
            .join(",")
    );
    for (tag, exp_mfg) in [
        ("SPM-T", "Thermo"),
        ("SPM-C", "Canberra"),
        ("RDSC1", ""),
        ("RDSC2", ""),
        ("MRDIS2", ""),
    ] {
        let p = dir.path().join(format!("a_b_c_{tag}_file.sdf"));
        std::fs::write(&p, &sdf_body).unwrap();
        let mut sf_sdf = SpecFile::new();
        let _ = sf_sdf.load_spectroscopic_daily_file(p.to_str().unwrap());
        if !exp_mfg.is_empty() && sf_sdf.num_measurements() > 0 {
            assert_eq!(sf_sdf.manufacturer(), exp_mfg);
        }
    }
    let bad_sdf = "GS,01,bad\n".to_owned() + &"UNRECOGNIZED_LINE\n".repeat(15);
    assert!(
        !SpecFile::new().load_from_spectroscopic_daily_file(&mut Cursor::new(bad_sdf.as_bytes()))
    );

    // 6. JSON: nested array/object search (find_first_string_key, find_histo_registers),
    //    missing run_time/dead_time warnings (L48-58), and <16 channels error (L41-43)
    let regs: String = (0..64)
        .map(|i| (i + 1).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let nested_json = format!(
        r#"{{
          "wrapper": [
            {{ "serial_number": "EM-NESTED" }},
            {{ "comment": "Nested comment" }},
            {{ "rates": {{ "user": {{ "bank_0": {{ "run_time": 0.0, "dead_time": 0.0 }} }} }} }},
            {{ "histo": {{ "registers": [{regs}] }} }}
          ],
          "padding": "{}"
        }}"#,
        "p".repeat(900)
    );
    let mut sf_json = SpecFile::new();
    assert!(sf_json.load_from_json(&mut Cursor::new(nested_json.as_bytes())));
    assert_eq!(sf_json.instrument_id(), "EM-NESTED");
    let mj = &sf_json.measurements()[0];
    assert!(mj.parse_warnings().iter().any(|w| w.contains("realtime")));
    assert!(mj.parse_warnings().iter().any(|w| w.contains("deadtime")));

    let short_json = format!(
        r#"{{"histo": {{"registers": [1, 2, 3]}}, "pad": "{}"}}"#,
        "p".repeat(1100)
    );
    assert!(!SpecFile::new().load_from_json(&mut Cursor::new(short_json.as_bytes())));

    // 7. xml_other (ScanData XML): entities, CDATA, empty tag, lane description, bad NeutronBackground
    let scan_xml = concat!(
        r#"<?xml version="1.0" encoding="utf-8"?>"#,
        r#"<scanData>"#,
        r#"<EmptyTag a="1&amp;2"/>"#,
        r#"<RpmID>RPM &amp; &lt;1&gt; &quot;q&quot; &apos;p&apos; &#65; &#x42; &unk; <![CDATA[CD]]></RpmID>"#,
        r#"<LaneDescription><type>Cargo</type><vector>N</vector><conveyance>Truck</conveyance><width>4.0</width></LaneDescription>"#,
        r#"<SegmentResults><RspId>1</RspId><GammaBackground>5</GammaBackground><GammaBackground>10</GammaBackground>"#,
        r#"<GammaBackground>20</GammaBackground><GammaBackground>30</GammaBackground><GammaBackground>40</GammaBackground>"#,
        r#"<GammaBackground>50</GammaBackground><GammaBackground>60</GammaBackground><GammaBackground>70</GammaBackground></SegmentResults>"#,
        r#"<PanelDataList><item><SampleDateTime>2023-05-01T12:00:00</SampleDateTime><SampleId>1</SampleId>"#,
        r#"<GammaData>10</GammaData><GammaData>20</GammaData><GammaData>30</GammaData><GammaData>40</GammaData>"#,
        r#"<GammaData>50</GammaData><GammaData>60</GammaData><GammaData>70</GammaData><GammaData>80</GammaData></item></PanelDataList>"#,
        r#"</scanData>"#,
    );
    let mut sf_xml = SpecFile::new();
    assert!(sf_xml.load_from_xml_scan_data(&mut Cursor::new(scan_xml.as_bytes())));
    assert!(sf_xml.remarks().iter().any(|r| r.contains("Lane Width")));
}

#[test]
fn test_pass3_push_spe_phd_aram_lzs_over_90() {
    // 1. SPE remaining gaps:
    //    - HW# with SW before HW (L743), $NON_LINEAR_DEVIATIONS with non-digits (L90-92)
    //    - $FLIR_ANALYSIS_RESULTS empty / non-int / 0 (L1248, L1252, L1255)
    //    - $FLIR_NEUTRON_SWMM truncated at lines 1/2/3/4 (L1480-1537)
    //    - $KROMEK_INFO with valid start_time and real_time (L1573-1574)
    //    - EOF right after required single-line sections ($DATA, $DATE_MEA, $MEAS_TIM, $SPEC_CAL,
    //      $ENER_FIT, $NEUTRONS, $NEUTRONS_LIVETIME, $NEUTRON_CPS, $DOSE_RATE)
    //    - write_iaea_spe on empty SpecFile & with remarks containing \r\n
    let spe_misc = concat!(
        "$SPEC_ID:\n",
        "HW# SW 3.4 HW 1.2\n",
        "Sample Title\n",
        "$DATE_MEA:\n",
        "05/01/2023 12:00:10\n",
        "$MEAS_TIM:\n",
        "9.0 10.0\n",
        "$KROMEK_INFO:\n",
        "info\n",
        "$NON_LINEAR_DEVIATIONS:\n",
        "1\n",
        "abc def\n",
        "$FLIR_ANALYSIS_RESULTS:\n",
        "$FLIR_ANALYSIS_RESULTS:\n",
        "notanint\n",
        "$FLIR_ANALYSIS_RESULTS:\n",
        "0\n",
        "$FLIR_NEUTRON_SWMM:\n",
        "$FLIR_NEUTRON_SWMM:\n",
        "10.0\n",
        "$FLIR_NEUTRON_SWMM:\n",
        "10.0\n",
        "5.0\n",
        "$FLIR_NEUTRON_SWMM:\n",
        "10.0\n",
        "5.0\n",
        "0.000\n",
        "$DATA:\n",
        "0 7\n",
        "1 2 3 4 5 6 7 8\n",
    );
    let mut sf_spe = SpecFile::new();
    assert!(sf_spe.load_from_iaea(&mut Cursor::new(spe_misc.as_bytes())));
    assert_eq!(sf_spe.num_measurements(), 1);

    // Truncated EOF right after section markers
    for trunc in [
        "$DATA:",
        "$DATE_MEA:",
        "$MEAS_TIM:",
        "$ENER_FIT:",
        "$SPEC_CAL:",
        "$NEUTRONS:",
        "$NEUTRONS_LIVETIME:",
        "$NEUTRON_CPS:",
        "$DOSE_RATE:",
        "$DATA:\n0 7\n1 2 3 4 5 6 7 8\n$FLIR_NEUTRON_SWMM:",
        "$DATA:\n0 7\n1 2 3 4 5 6 7 8\n$FLIR_NEUTRON_SWMM:\n10.0",
        "$DATA:\n0 7\n1 2 3 4 5 6 7 8\n$FLIR_NEUTRON_SWMM:\n10.0\n5.0",
        "$DATA:\n0 7\n1 2 3 4 5 6 7 8\n$FLIR_NEUTRON_SWMM:\n10.0\n5.0\n0.000",
    ] {
        let mut s = SpecFile::new();
        let _ = s.load_from_iaea(&mut Cursor::new(trunc.as_bytes()));
    }

    // write_iaea_spe edge cases: empty SpecFile -> false; remarks with \r\n & real_time = 0
    let sn: BTreeSet<i32> = [1].into_iter().collect();
    let dn: BTreeSet<i32> = BTreeSet::new();
    assert!(!SpecFile::new().write_iaea_spe(&mut Vec::new(), &sn, &dn));
    let mut sf_rem = SpecFile::new();
    let mut m_rem = make_basic_meas(8, 0.0, 0.0);
    m_rem.set_remarks(vec!["Line1\r\nLine2\nLine3".to_owned()]);
    sf_rem.add_measurement(m_rem, true).unwrap();
    let mut spe_rem_out = Vec::new();
    assert!(sf_rem.write_iaea_spe(&mut spe_rem_out, &sn, &dn));
    assert!(
        String::from_utf8(spe_rem_out)
            .unwrap()
            .contains("Line1 Line2 Line3")
    );

    // 2. LZS: UTF-8 BOM + unclosed <nanoMCA> at EOF (L57, L138-141)
    let chans: String = (0..256).map(|i| format!("{} ", i + 1)).collect();
    let lzs_unclosed = format!(
        "\u{FEFF}<nanoMCA><spectrum><data>{chans}</data></spectrum><time><real>5.0</real><live>4.5</live></time>"
    );
    let mut sf_lzs = SpecFile::new();
    assert!(sf_lzs.load_from_lzs(&mut Cursor::new(lzs_unclosed.as_bytes())));
    assert_eq!(sf_lzs.num_measurements(), 1);

    // 3. ARAM: UTF-8 BOM + background with DIFFERENT channel count than foreground (64 vs 128)
    //    + gamma peaks calibration -> covers L70, L181-190, L374-376, L467-468!
    let fore128: String = (0..128).map(|i| format!("{} ", i + 1)).collect();
    let back64: String = (0..64).map(|i| format!("{} ", i + 2)).collect();
    let aram_diff = format!(
        "\u{FEFF}Site Name: Portal2\r\n\
         Site Longitude: 37deg 40min 10sec N\r\n\
         Site Latitude: 121deg 42min 10sec W\r\n\
         gamma peaks 10.0 100.0 100.0 500.0 8.0 50.0 500.0 500.0 1000.0 7.0\r\n\
         <event monitor_type=\"ARAM\" start_iso8601=\"2023-05-01T12:00:00Z\">\r\n\
           <detectors>\r\n\
             <gamma>\r\n\
               <sample><channels realtime=\"5000\" livetime=\"4800\">{fore128}</channels></sample>\r\n\
               <background><channels realtime=\"60000\" livetime=\"59000\">{back64}</channels></background>\r\n\
             </gamma>\r\n\
             <neutron><sample><counts total=\"10\" realtime=\"5000\" livetime=\"4900\"/></sample></neutron>\r\n\
           </detectors>\r\n\
         </event>\r\n"
    );
    let mut sf_aram = SpecFile::new();
    assert!(sf_aram.load_from_aram(&mut Cursor::new(aram_diff.as_bytes())));
    assert_eq!(sf_aram.num_measurements(), 2);

    // 4. PHD: scientific notation (L63-73), single pair <=100 keV error (L364-366),
    //    single pair >100 keV valid (L367), >10% diff warning (L404-409),
    //    upper energy <300 (L392) & >15000 (L395), 0 pairs (L360)
    // 4a. Scientific notation + single pair >100 keV + >10% diff vs upper energy 640.0
    let phd_1pt_diff = concat!(
        "BEGIN IMS2.0\n",
        "#g_Spectrum\n",
        "64 640.0\n",
        "1 5 6 7 8\n",
        "#g_Energy\n",
        "5.0e+2 2.0e+1 1.0e-2\n",
        "STOP\n",
    );
    let mut sf_p1 = SpecFile::new();
    assert!(sf_p1.load_from_phd(&mut Cursor::new(phd_1pt_diff.as_bytes())));
    assert!(
        sf_p1.measurements()[0]
            .parse_warnings()
            .iter()
            .any(|w| w.contains("differs significantly"))
    );

    // 4b. Single pair <=100 keV error + malformed exponent "1.0e" (L71-72, L364-365)
    let phd_1pt_low = concat!(
        "BEGIN IMS2.0\n",
        "#g_Spectrum\n",
        "64 640.0\n",
        "1 5 6 7 8\n",
        "#g_Energy\n",
        "1.0e 2.0 0.01\n",
        "50.0 5.0 0.01\n",
        "STOP\n",
    );
    let mut sf_p2 = SpecFile::new();
    assert!(sf_p2.load_from_phd(&mut Cursor::new(phd_1pt_low.as_bytes())));
    assert!(
        sf_p2.measurements()[0]
            .parse_warnings()
            .iter()
            .any(|w| w.contains("energy <= 100 keV"))
    );

    // 4c. Upper energy < 300 keV (L392)
    let phd_low_upper = concat!(
        "BEGIN IMS2.0\n",
        "#g_Spectrum\n",
        "64 200.0\n",
        "1 5 6 7 8\n",
        "#g_Energy\n",
        "10.0 10.0 0.01\n",
        "20.0 20.0 0.01\n",
        "STOP\n",
    );
    let mut sf_p3 = SpecFile::new();
    assert!(sf_p3.load_from_phd(&mut Cursor::new(phd_low_upper.as_bytes())));
    assert!(
        sf_p3.measurements()[0]
            .parse_warnings()
            .iter()
            .any(|w| w.contains("< 300 keV"))
    );

    // 4d. Upper energy > 15000 keV (19.2 MeV -> passes set_polynomial, hits L395)
    let phd_hi_upper = concat!(
        "BEGIN IMS2.0\n",
        "#g_Spectrum\n",
        "64 640.0\n",
        "1 5 6 7 8\n",
        "#g_Energy\n",
        "300.0 1.0 0.01\n",
        "600.0 2.0 0.01\n",
        "STOP\n",
    );
    let mut sf_p4 = SpecFile::new();
    assert!(sf_p4.load_from_phd(&mut Cursor::new(phd_hi_upper.as_bytes())));
    assert!(
        sf_p4.measurements()[0]
            .parse_warnings()
            .iter()
            .any(|w| w.contains("> 15 MeV"))
    );

    // 4e. Empty #g_Energy section (0 pairs -> L360)
    let phd_empty_en = concat!(
        "BEGIN IMS2.0\n",
        "#g_Spectrum\n",
        "64 640.0\n",
        "1 5 6 7 8\n",
        "#g_Energy\n",
        "bad line\n",
        "STOP\n",
    );
    let mut sf_p5 = SpecFile::new();
    assert!(sf_p5.load_from_phd(&mut Cursor::new(phd_empty_en.as_bytes())));
    assert!(
        sf_p5.measurements()[0]
            .parse_warnings()
            .iter()
            .any(|w| w.contains("No valid energy-channel pairs"))
    );
}
