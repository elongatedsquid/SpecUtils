#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Cursor;
use std::sync::Arc;

use rand::Rng;
use rand::SeedableRng;
use rand::rngs::StdRng;
use specutils::cubic_spline::{
    DerivativeType, create_cubic_spline, create_cubic_spline_for_dev_pairs, eval_cubic_spline,
};
use specutils::energy_calibration::{
    EnergyCalType, EnergyCalibration, apply_deviation_pair, correction_due_to_dev_pairs,
    deviation_pair_correction, energy_cal_from_calp_file, find_fullrangefraction_channel,
    find_polynomial_channel, fit_poly_energy_cal_from_points, fullrangefraction_binning,
    fullrangefraction_coef_to_polynomial, fullrangefraction_energy, polynomial_binning,
    polynomial_coef_to_fullrangefraction, polynomial_energy, rebin_by_lower_edge, write_calp_file,
};

fn is_similar(lhs: &[f64], rhs: &[f64]) -> bool {
    let minsize = lhs.len().min(rhs.len());
    for i in 0..minsize {
        let larger = lhs[i].abs().max(rhs[i].abs());
        if (lhs[i] - rhs[i]).abs() > 1.0e-5 * larger {
            return false;
        }
    }
    for &v in &lhs[minsize..] {
        if v.abs() > f64::EPSILON {
            return false;
        }
    }
    for &v in &rhs[minsize..] {
        if v.abs() > f64::EPSILON {
            return false;
        }
    }
    true
}

#[test]
fn test_calibration_roundtrip_and_binning() {
    let nbin = 1024;
    let frf_coefs = vec![0.0f64, 3072.0, 0.0];
    let poly_coefs = fullrangefraction_coef_to_polynomial(&frf_coefs, nbin);
    let new_frf_coefs = polynomial_coef_to_fullrangefraction(&poly_coefs, nbin);
    assert!(is_similar(&frf_coefs, &new_frf_coefs));

    let dev_pairs: Vec<(f64, f64)> = vec![];
    let frf_binning = fullrangefraction_binning(&frf_coefs, nbin, &dev_pairs, false).unwrap();
    assert_eq!(frf_binning.len(), nbin);

    for (i, &expected) in frf_binning.iter().enumerate() {
        let lower =
            fullrangefraction_energy(i as f64, &frf_coefs, nbin, &dev_pairs).unwrap() as f64;
        let larger = lower.abs().max(expected.abs());
        assert!((lower - expected).abs() <= 1.0e-5 * larger);
    }

    let poly_binning = polynomial_binning(&poly_coefs, nbin, &dev_pairs).unwrap();
    assert_eq!(poly_binning.len(), nbin);

    for i in 0..nbin {
        let fwf = frf_binning[i];
        let poly_eqn = polynomial_energy(i as f64, &poly_coefs, &dev_pairs).unwrap() as f64;
        let poly = poly_binning[i];
        let larger = fwf.abs().max(poly.abs());
        assert!((fwf - poly).abs() <= 1.0e-5 * larger);
        assert!((poly_eqn - poly).abs() <= 1.0e-5 * larger);
    }
}

#[test]
fn test_fullrangefraction_find_energy() {
    let nbin = 1024;
    let fwf_coefs = vec![-1.926_107f64, 3020.178, -8.720_629];
    let dev_pairs = vec![];
    let accuracy = 0.001;

    for energy in [1121.68f64, 1450.87, 1480.65] {
        let binnum =
            find_fullrangefraction_channel(energy, &fwf_coefs, nbin, &dev_pairs, accuracy).unwrap();
        let binenergy = fullrangefraction_energy(binnum, &fwf_coefs, nbin, &dev_pairs).unwrap();
        assert!((binenergy - energy).abs() < 0.1);
    }
}

#[test]
fn test_fullrangefraction_find_energy_five_coeffs() {
    let nbin = 1024;
    let fwf_coefs = vec![-22.8_f64, 3_013.77, 828.0, -173.0, 31.1];
    let dev_pairs = vec![];
    let accuracy = 0.001;

    let energy_at_0 = fullrangefraction_energy(0.0, &fwf_coefs, nbin, &dev_pairs).unwrap();
    let energy_at_nbin =
        fullrangefraction_energy(nbin as f64, &fwf_coefs, nbin, &dev_pairs).unwrap();
    assert!(energy_at_0 > 8.0 && energy_at_0 < 9.0);

    let search_energy = 5.797_610_041_768_118_4;
    assert!(search_energy < energy_at_0);
    let channel =
        find_fullrangefraction_channel(search_energy, &fwf_coefs, nbin, &dev_pairs, accuracy)
            .unwrap();
    assert!(channel < 0.0);
    let expected = (search_energy - energy_at_0) * nbin as f64 / fwf_coefs[1];
    assert!((channel - expected).abs() < 0.001);

    let valid_energy = 100.0;
    let ch = find_fullrangefraction_channel(valid_energy, &fwf_coefs, nbin, &dev_pairs, accuracy)
        .unwrap();
    let found = fullrangefraction_energy(ch, &fwf_coefs, nbin, &dev_pairs).unwrap();
    assert!((found - valid_energy).abs() < 0.1);

    let high_energy = energy_at_nbin + 100.0;
    let ch_hi = find_fullrangefraction_channel(high_energy, &fwf_coefs, nbin, &dev_pairs, accuracy)
        .unwrap();
    assert!(ch_hi > nbin as f64);
    let expected_hi =
        nbin as f64 + (high_energy - energy_at_nbin) * nbin as f64 / fwf_coefs[1];
    assert!((ch_hi - expected_hi).abs() < 0.001);
}

#[test]
fn test_polynomial_find_energy_and_rand() {
    let nbin = 1024;
    let poly_coefs = vec![-1.926_107f64, 2.949_392_5, -0.000_008_316_64];
    let dev_pairs = vec![(0.0f64, 0.0f64), (1460.0, -10.0), (2614.0, 0.0)];
    let accuracy = 0.001;

    for energy in [-100.0f64, -10.0, 511.0, 1121.68, 1450.87, 1480.65, 60000.0] {
        let binnum =
            find_polynomial_channel(energy, &poly_coefs, nbin, &dev_pairs, accuracy).unwrap();
        let binenergy = polynomial_energy(binnum, &poly_coefs, &dev_pairs).unwrap();
        assert!((binenergy - energy).abs() < 0.1);
    }

    for energy in [
        -100.1f64, -10.0, 511.005, 1121.68, 1450.87, 1480.65, 60000.0,
    ] {
        let binnum = find_polynomial_channel(energy, &[0.0, 1.0], 1024, &[], 0.001).unwrap();
        assert!((binnum - energy).abs() < 0.1);
    }

    let poly_coefs_rand = vec![-10.0f64, 3.0, -1.0 / (4.0 * nbin as f64)];
    let dev_pairs_rand = vec![
        (0.0f64, 0.0f64),
        (661.0, -19.0),
        (1460.0, -10.0),
        (2614.0, 0.0),
    ];
    let mut rng = StdRng::seed_from_u64(0xE123_4567);
    for _ in 0..2000 {
        let channel: f64 = rng.random_range((-4.0 * nbin as f64)..(4.0 * nbin as f64));
        let channel_energy = polynomial_energy(channel, &poly_coefs_rand, &dev_pairs_rand).unwrap();
        let found = find_polynomial_channel(
            channel_energy,
            &poly_coefs_rand,
            nbin,
            &dev_pairs_rand,
            accuracy,
        )
        .unwrap();
        assert!((channel - found).abs() < 0.01);
    }
}

#[test]
fn test_lower_channel_and_nudging_and_rejection() {
    let nbin = 1024;
    let lower_channel: Vec<f64> = (0..=nbin).map(|i| i as f64).collect();
    let mut cal = EnergyCalibration::new();
    cal.set_lower_channel_energy(nbin, lower_channel).unwrap();

    assert!(cal.channel_for_energy((nbin + 2) as f64).is_err());
    assert!(cal.channel_for_energy(-1.0).is_err());
    assert!(cal.energy_for_channel((nbin + 2) as f64).is_err());
    assert!(cal.energy_for_channel(-1.0).is_err());

    let mut rng = StdRng::seed_from_u64(0xCAFE_0001);
    for _ in 0..500 {
        let energy: f64 = rng.random_range(0.0..(nbin as f64));
        let found_ch = cal.channel_for_energy(energy).unwrap();
        assert!((found_ch - energy).abs() < 0.001);

        let channel: f64 = rng.random_range(0.0..(nbin as f64));
        let found_e = cal.energy_for_channel(channel).unwrap();
        assert!((found_e - channel).abs() < 0.001);
    }

    // Reject malformed without mutating state
    let mut c2 = EnergyCalibration::new();
    c2.set_polynomial(64, &[0.0, 1.0], &[]).unwrap();
    let orig_type = c2.cal_type();
    let orig_coefs = c2.coefficients().to_vec();
    assert!(
        c2.set_full_range_fraction(64, &[0.0, 100.0, -200.0], &[])
            .is_err()
    );
    assert_eq!(c2.cal_type(), orig_type);
    assert_eq!(c2.coefficients(), orig_coefs.as_slice());
    assert!(fullrangefraction_binning(&[0.0, f64::INFINITY], 64, &[], false).is_err());

    for edges in [
        vec![0.0f64, 1.0, 1.0],
        vec![0.0, f64::NAN, 2.0],
        vec![0.0, f64::INFINITY, 2.0],
        vec![0.0, f64::NEG_INFINITY, 2.0],
        vec![0.0, f64::MAX],
    ] {
        assert!(c2.set_lower_channel_energy(2, edges).is_err());
        assert_eq!(c2.cal_type(), orig_type);
        assert_eq!(c2.coefficients(), orig_coefs.as_slice());
    }

    // Leading equal energies are nudged down
    let edges = vec![0.0f64, 0.0, 0.0, 1.94, 4.64];
    let expected = [-2.0 * 1.94 / 3.0, -1.94 / 3.0, 0.0, 1.94, 4.64];
    let mut cal3 = EnergyCalibration::new();
    cal3.set_lower_channel_energy(4, edges).unwrap();
    let got = cal3.channel_energies().unwrap();
    assert_eq!(got.len(), expected.len());
    for (a, b) in got.iter().zip(expected.iter()) {
        assert!((a - b).abs() < 1e-5);
    }

    cal3.set_lower_channel_energy(3, vec![5.0, 5.0, 6.0])
        .unwrap();
    assert_eq!(
        cal3.channel_energies().unwrap().as_slice(),
        &[4.5f64, 5.0, 6.0, 7.0]
    );

    // Up to 9 leading equal allowed, 10 rejected
    let mut nine_eq = vec![0.0f64; 9];
    let mut ten_eq = vec![0.0f64; 10];
    for e in 1..20 {
        nine_eq.push(e as f64);
        ten_eq.push(e as f64);
    }
    cal3.set_lower_channel_energy(nine_eq.len() - 1, nine_eq)
        .unwrap();
    let before = cal3.channel_energies().unwrap().as_ref().clone();
    assert!(
        cal3.set_lower_channel_energy(ten_eq.len() - 1, ten_eq)
            .is_err()
    );
    assert_eq!(cal3.channel_energies().unwrap().as_ref(), &before);

    // Tiny width at 1e17 fails distinct-float check in f64
    let mut tiny = vec![1.0e17_f64; 9];
    tiny.push(1.0e17 + 8.0);
    tiny.push(1.0e17 + 16.0);
    assert!(cal3.set_lower_channel_energy(tiny.len() - 1, tiny).is_err());

    // polynomial_binning rejects NaN/Inf/decreasing
    assert!(polynomial_binning(&[0.0, 1.0, f64::INFINITY, f64::NEG_INFINITY], 64, &[]).is_err());
    assert!(polynomial_binning(&[1000.0, -1.0], 64, &[(1.0, 0.0), (2.0, 0.0)]).is_err());
}

#[test]
fn test_calp_files_strict_and_roundtrip() {
    let calp = "#PeakEasy CALp File Ver:  4.00\n\
Offset (keV)           :  1.50000e+00\n\
Gain (keV / Chan)      :  3.00000e+00\n\
2nd Order Coef         :  0.00000e+00\n\
3rd Order Coef         :  0.00000e+00\n\
4th Order Coef         :  0.00000e+00\n\
Deviation Pairs        :  5\n\
7.70000e+01 -1.00000e+00\n\
1.22000e+02 -5.00000e+00\n\
2.39000e+02 -5.00000e+00\n\
6.61000e+02 -2.90000e+01\n\
2.61400e+03  0.00000e+00\n\
#END";
    let mut cur = Cursor::new(calp.as_bytes());
    let (cal, det_name) = energy_cal_from_calp_file(&mut cur, 1024).unwrap();
    assert!(cal.valid());
    assert_eq!(cal.cal_type(), EnergyCalType::Polynomial);
    assert_eq!(cal.coefficients(), &[1.5, 3.0]);
    assert_eq!(cal.deviation_pairs().len(), 5);
    assert!(det_name.is_empty());

    // Detector name injection prevention
    let cal_arc = Arc::new(cal);
    for bad_name in ["bad\n#END", "bad\r#END", "bad\r\n#END", "bad\n\r#END"] {
        let mut out = Vec::new();
        assert!(write_calp_file(&mut out, &cal_arc, bad_name).is_err());
        assert!(out.is_empty());
    }
    let mut out = Vec::new();
    write_calp_file(&mut out, &cal_arc, "Detector A").unwrap();
    assert!(String::from_utf8(out).unwrap().contains("Detector A"));

    // Exact energies roundtrip keeps channel widths
    let nch = 16384usize;
    let energies: Vec<f64> = (0..=nch)
        .map(|i| 0.7321 * i as f64 + 1.0e-7 * (i * i) as f64)
        .collect();
    let mut ecal = EnergyCalibration::new();
    ecal.set_lower_channel_energy(nch, energies.clone())
        .unwrap();
    let mut buf = Vec::new();
    write_calp_file(&mut buf, &ecal, "").unwrap();
    let mut rdr = Cursor::new(&buf);
    let (read_cal, _) = energy_cal_from_calp_file(&mut rdr, nch).unwrap();
    let res = read_cal.channel_energies().unwrap();
    assert_eq!(res.len(), energies.len());
    for (&actual, &expected) in res[..nch].iter().zip(&energies[..nch]) {
        assert!((actual - expected).abs() <= 1.0e-4 * expected.abs().max(1.0));
    }

    // Multiple calibrations in one CALp file
    let multi = "#PeakEasy CALp File Ver:  4.00\r\n\
Offset (keV)           :  1.0\r\n\
Gain (keV / Chan)      :  3.0\r\n\
Deviation Pairs        :  1\r\n\
661 -20\r\n\
Detector Name : Aa1\r\n\
#END\r\n\r\n\
#PeakEasy CALp File Ver:  4.00\r\n\
Detector Name : Ba1\r\n\
Offset (keV) : 0\r\n\
Gain (keV / Chan) : 2.5\r\n\
#END\r\n";
    let mut rdr2 = Cursor::new(multi.as_bytes());
    let (c1, d1) = energy_cal_from_calp_file(&mut rdr2, 1024).unwrap();
    assert_eq!(d1, "Aa1");
    assert_eq!(c1.deviation_pairs().len(), 1);
    let (c2, d2) = energy_cal_from_calp_file(&mut rdr2, 1024).unwrap();
    assert_eq!(d2, "Ba1");
    assert_eq!(c2.coefficients(), &[0.0, 2.5]);
    assert!(c2.deviation_pairs().is_empty());

    // Malformed numbers rejected
    for bad_gain in ["3,05", "3.0xyz", "3.0.5", "keV", ""] {
        let content = format!(
            "#PeakEasy CALp File Ver:  4.00\r\nOffset (keV) : 0.0\r\nGain (keV / Chan) : {bad_gain}\r\n#END\r\n"
        );
        let mut r = Cursor::new(content.as_bytes());
        assert!(energy_cal_from_calp_file(&mut r, 4).is_err());
    }
}

#[test]
fn test_fit_poly_energy_cal_from_points() {
    assert!(fit_poly_energy_cal_from_points(&[], 2).is_err());
    assert!(fit_poly_energy_cal_from_points(&[(0.0, 0.0), (100.0, 300.0)], 0).is_err());
    assert!(fit_poly_energy_cal_from_points(&[(0.0, 0.0), (100.0, 300.0)], 3).is_err());
    assert!(fit_poly_energy_cal_from_points(&[(0.0, 0.0), (0.0, 0.0), (0.0, 0.0)], 2).is_err());

    let c1 = fit_poly_energy_cal_from_points(&[(100.0, 300.0)], 1).unwrap();
    assert_eq!(c1.len(), 2);
    assert!(c1[0].abs() < 1e-4);
    assert!((c1[1] - 3.0).abs() < 1e-4);

    let c3 =
        fit_poly_energy_cal_from_points(&[(0.0, 1.0), (50.0, 126.0), (100.0, 301.0)], 3).unwrap();
    assert_eq!(c3.len(), 3);
    assert!((c3[0] - 1.0).abs() < 1e-3);
    assert!((c3[1] - 2.0).abs() < 1e-3);
    assert!((c3[2] - 0.01).abs() < 1e-3);
}

#[test]
fn test_cubic_spline_steep_convergence_and_apply_dev_pairs() {
    let data = vec![
        (0.1f64, 0.1f64),
        (0.4, 0.7),
        (1.2, 0.6),
        (1.8, 1.1),
        (2.0, 0.9),
    ];
    let nodes = create_cubic_spline(
        &data,
        DerivativeType::Second,
        0.0,
        DerivativeType::Second,
        0.0,
    )
    .unwrap();
    let val = eval_cubic_spline(1.5, &nodes);
    assert!((0.915_345 - val).abs() < 0.000_01);

    let devpairs = vec![
        (60.0f64, -23.0f64),
        (81.0, -20.6),
        (239.0, -32.0),
        (356.0, -37.0),
        (661.0, -37.0),
        (898.0, -23.5),
        (1332.0, -12.0),
        (1460.0, 0.0),
        (1836.0, 35.0),
        (2223.0, 70.0),
        (2614.0, 201.0),
        (3000.0, 320.0),
    ];
    let binning: Vec<f64> = (0..1024).map(|i| i as f64 * (3000.0 / 1024.0)).collect();
    let newbinning = apply_deviation_pair(&binning, &devpairs).unwrap();
    for i in 0..binning.len() {
        let from_eval = binning[i]
            + deviation_pair_correction(binning[i], &devpairs).unwrap();
        let maxval = newbinning[i].abs().max(from_eval.abs());
        assert!((newbinning[i] - from_eval).abs() < maxval * 1.0e-6);
    }

    let steep_dev_pairs = vec![
        (29.14f64, 1.86f64),
        (60.0, 0.0),
        (236.78, 2.22),
        (330.0, 1.74),
        (370.0, 7.95),
        (431.0, -6.51),
        (440.0, -3.93),
        (477.0, 2.57),
        (507.0, 1.16),
        (565.0, -0.06),
        (608.0, -0.02),
        (652.0, -1.05),
        (709.0, -12.09),
        (745.0, 0.93),
        (807.0, -13.0),
        (853.0, -6.45),
        (892.0, 0.60),
        (950.0, -9.42),
        (988.0, 2.04),
        (1029.0, 9.92),
        (1076.0, 11.26),
        (1137.0, -0.82),
        (1173.0, 12.95),
        (1234.0, 2.81),
        (1283.0, 0.28),
        (1331.0, 0.79),
        (1381.0, 0.07),
        (1429.0, 0.87),
        (1485.0, -6.22),
        (1515.0, 18.55),
        (1555.0, 27.48),
        (1610.0, 20.53),
        (1640.0, 41.66),
        (1691.0, 32.54),
        (1720.0, 50.21),
        (1782.0, 38.67),
        (1815.0, 54.65),
        (1879.0, 40.06),
        (1914.0, 53.63),
        (1973.0, 50.07),
        (2018.0, 47.28),
        (2070.0, 44.28),
        (2124.0, 39.65),
        (2178.0, 34.58),
        (2232.0, 29.29),
        (2286.0, 24.01),
        (2340.0, 18.98),
        (2394.0, 14.39),
        (2462.0, -4.40),
        (2515.0, -7.50),
        (2567.0, -9.59),
        (2617.0, -10.55),
        (2667.0, -10.60),
        (2716.0, -10.60),
        (2751.0, 4.24),
        (2815.0, -10.60),
        (2850.0, 4.24),
        (2899.0, 4.24),
        (2963.0, -10.60),
        (2998.0, 4.24),
        (3055.0, -3.18),
    ];
    let spline = create_cubic_spline_for_dev_pairs(&steep_dev_pairs).unwrap();
    for energy in [1640.4f64, 1360.2]
        .into_iter()
        .chain((130..=200).map(|k| k as f64 * 10.0))
    {
        let corr = correction_due_to_dev_pairs(energy, &steep_dev_pairs).unwrap();
        let check = eval_cubic_spline(energy - corr, &spline);
        assert!((corr - check).abs() < 0.001, "failed at {energy}");
    }
}

#[test]
fn test_rebin_conservation() {
    let orig_e: Vec<f64> = (0..100)
        .map(|i| 0.2338573 + i as f64 * 0.187422)
        .chain((0..99).map(|i| 3051.8503 + i as f64 * 0.1873))
        .collect();
    let mut orig_c = vec![0.0f64; orig_e.len()];
    orig_c[0] = 10.0;
    orig_c[1] = 9.0;
    orig_c[3] = 8.0;
    orig_c[80] = 216.0;
    orig_c[99] = 277.0;
    orig_c[197] = 2.0;

    let new_e: Vec<f64> = (0..100)
        .map(|i| -0.029755 + i as f64 * 0.188269)
        .chain((0..99).map(|i| 3065.9272 + i as f64 * 0.188269))
        .collect();

    let out = rebin_by_lower_edge(&orig_e, &orig_c, &new_e).unwrap();
    let orig_sum: f64 = orig_c.iter().copied().sum();
    let new_sum: f64 = out.iter().copied().sum();
    assert!((new_sum - orig_sum).abs() < 1.0e-5 * orig_sum);
}
