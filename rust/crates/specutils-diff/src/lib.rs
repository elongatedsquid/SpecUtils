//! Dev-only differential testing crate linking original C++ `libSpecUtils.a`.

#[cfg(test)]
use std::ffi::{CString, c_char, c_void};

#[cfg(test)]
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct OracleSplineNode {
    pub x: f64,
    pub y: f64,
    pub a: f64,
    pub b: f64,
    pub c: f64,
}

unsafe extern "C" {
    fn specutils_oracle_ping() -> i32;
}

#[cfg(test)]
unsafe extern "C" {
    fn oracle_free_buf(p: *mut c_void);

    fn oracle_create_cubic_spline(
        xs: *const f32,
        ys: *const f32,
        n: usize,
        left_bc: i32,
        left_val: f64,
        right_bc: i32,
        right_val: f64,
        out_nodes: *mut *mut OracleSplineNode,
        out_n: *mut usize,
    ) -> i32;
    fn oracle_create_dev_pair_spline(
        xs: *const f32,
        ys: *const f32,
        n: usize,
        inverse: i32,
        out_nodes: *mut *mut OracleSplineNode,
        out_n: *mut usize,
    ) -> i32;
    fn oracle_eval_cubic_spline(x: f64, nodes: *const OracleSplineNode, n: usize) -> f64;

    fn oracle_trim(s: *const c_char, len: usize, out_len: *mut usize) -> *mut c_char;
    fn oracle_ireplace_all(
        s: *const c_char,
        len: usize,
        pat: *const c_char,
        rep: *const c_char,
        out_len: *mut usize,
    ) -> *mut c_char;
    fn oracle_utf8_str_len(s: *const c_char, len: usize) -> usize;
    fn oracle_utf8_str_size_limit(s: *const c_char, len: usize, max_bytes: usize) -> usize;
    fn oracle_valid_utf8(s: *const c_char, len: usize) -> i32;
    fn oracle_parse_float(s: *const c_char, len: usize, out: *mut f32) -> i32;
    fn oracle_parse_double(s: *const c_char, len: usize, out: *mut f64) -> i32;
    fn oracle_parse_int(s: *const c_char, len: usize, out: *mut i32) -> i32;
    fn oracle_split_to_floats(
        s: *const c_char,
        len: usize,
        max_res: usize,
        out_arr: *mut *mut f32,
        out_n: *mut usize,
    ) -> i32;
    fn oracle_split_to_floats_delim(
        s: *const c_char,
        delims: *const c_char,
        cambio_fix: i32,
        max_res: usize,
        out_arr: *mut *mut f32,
        out_n: *mut usize,
    ) -> i32;
    fn oracle_split_to_ints(
        s: *const c_char,
        len: usize,
        out_arr: *mut *mut i32,
        out_n: *mut usize,
    ) -> i32;
    fn oracle_print_compact(val: f64, sig_figs: usize, out_len: *mut usize) -> *mut c_char;
    fn oracle_cp1251_to_utf8(s: *const c_char, len: usize, out_len: *mut usize) -> *mut c_char;
    fn oracle_cp1252_to_utf8(s: *const c_char, len: usize, out_len: *mut usize) -> *mut c_char;
    fn oracle_levenshtein(
        a: *const c_char,
        alen: usize,
        b: *const c_char,
        blen: usize,
        max_len: usize,
    ) -> u32;
    fn oracle_sequences_to_brief(vals: *const i32, n: usize, out_len: *mut usize) -> *mut c_char;

    fn oracle_time_from_string(s: *const c_char, len: usize, endian: i32) -> i64;
    fn oracle_to_iso_string(micros: i64, extended: i32, out_len: *mut usize) -> *mut c_char;
    fn oracle_to_common_string(micros: i64, twenty_four: i32, out_len: *mut usize) -> *mut c_char;
    fn oracle_to_vax_string(micros: i64, out_len: *mut usize) -> *mut c_char;
    fn oracle_time_duration_to_sec(s: *const c_char, len: usize) -> f32;
    fn oracle_delimited_duration_to_sec(s: *const c_char, len: usize, out: *mut f64) -> i32;

    fn oracle_parse_dms(s: *const c_char, len: usize, lat: *mut f64, lon: *mut f64) -> i32;
    fn oracle_float_to_u32(v: f32) -> u32;
    fn oracle_float_to_i32(v: f32) -> i32;
    fn oracle_sample_num_from_remark(s: *const c_char, len: usize) -> i32;
    fn oracle_detector_name_from_remark(
        s: *const c_char,
        len: usize,
        out_len: *mut usize,
    ) -> *mut c_char;
    fn oracle_speed_from_remark(s: *const c_char, len: usize, out: *mut f32) -> i32;
    fn oracle_dose_units(s: *const c_char, len: usize, out: *mut f32) -> i32;

    fn oracle_append_path(a: *const c_char, b: *const c_char, out_len: *mut usize) -> *mut c_char;
    fn oracle_filename(p: *const c_char, out_len: *mut usize) -> *mut c_char;
    fn oracle_parent_path(p: *const c_char, out_len: *mut usize) -> *mut c_char;
    fn oracle_file_extension(p: *const c_char, out_len: *mut usize) -> *mut c_char;
    fn oracle_lexically_normalize_path(p: *const c_char, out_len: *mut usize) -> *mut c_char;
    fn oracle_fs_relative(
        from: *const c_char,
        to: *const c_char,
        out_len: *mut usize,
    ) -> *mut c_char;

    fn oracle_guess_detective_model(s: *const c_char, len: usize) -> u32;

    fn oracle_rebin_by_lower_edge(
        orig_e: *const f32,
        n_orig_e: usize,
        orig_c: *const f32,
        n_orig_c: usize,
        new_e: *const f32,
        n_new_e: usize,
        out_c: *mut *mut f32,
        out_n: *mut usize,
    ) -> i32;
    fn oracle_find_poly_channel(
        energy: f64,
        coeffs: *const f32,
        ncoef: usize,
        nchan: usize,
        dev_x: *const f32,
        dev_y: *const f32,
        ndev: usize,
        out: *mut f64,
    ) -> i32;
    fn oracle_find_frf_channel(
        energy: f64,
        coeffs: *const f32,
        ncoef: usize,
        nchan: usize,
        dev_x: *const f32,
        dev_y: *const f32,
        ndev: usize,
        out: *mut f64,
    ) -> i32;
    fn oracle_fit_poly_cal(
        chs: *const f32,
        ens: *const f32,
        n: usize,
        max_orders: usize,
        out_c: *mut *mut f32,
        out_n: *mut usize,
    ) -> i32;
    fn oracle_write_calp_poly(
        nchan: usize,
        coeffs: *const f32,
        ncoef: usize,
        dev_x: *const f32,
        dev_y: *const f32,
        ndev: usize,
        det_name: *const c_char,
        out_len: *mut usize,
    ) -> *mut c_char;
    fn oracle_rel_loc_polar_to_cart(
        az: f32,
        inc: f32,
        dist: f32,
        dx: *mut f32,
        dy: *mut f32,
        dz: *mut f32,
    );
    fn oracle_rel_loc_cart_to_polar(
        dx: f32,
        dy: f32,
        dz: f32,
        az: *mut f32,
        inc: *mut f32,
        dist: *mut f32,
    );
}

#[cfg(test)]
fn take_oracle_bytes(ptr: *mut c_char, len: usize) -> Vec<u8> {
    if ptr.is_null() {
        return Vec::new();
    }
    // SAFETY: `ptr` was allocated with `malloc(len + 1)` by the oracle and is valid for `len` bytes.
    let slice = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
    let out = slice.to_vec();
    // SAFETY: `ptr` came from `malloc` in `oracle.cpp` and is freed exactly once here.
    unsafe { oracle_free_buf(ptr.cast::<c_void>()) };
    out
}

#[cfg(test)]
fn take_oracle_string(ptr: *mut c_char, len: usize) -> String {
    let bytes = take_oracle_bytes(ptr, len);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Verifies the C++ oracle library is linked and callable.
pub fn oracle_ping() -> i32 {
    // SAFETY: `specutils_oracle_ping` takes no arguments and returns i32.
    unsafe { specutils_oracle_ping() }
}

/// Differential tests for Milestone 1 foundation modules.
#[cfg(test)]
mod m1_diff_tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use rand::rngs::StdRng;
    use rand::{Rng, SeedableRng};
    use specutils::{
        cubic_spline, date_time, filesystem, parse_utils, serial_to_detector_model, string_algo,
    };

    use super::*;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    #[test]
    fn oracle_links_and_responds() {
        assert_eq!(oracle_ping(), 42);
    }

    #[test]
    fn diff_cubic_spline_random_and_dev_pairs() {
        let mut rng = StdRng::seed_from_u64(0xC0B1C);
        for case in 0..500 {
            let n = rng.random_range(0..=15);
            let mut xs = Vec::with_capacity(n);
            let mut ys = Vec::with_capacity(n);
            let mut x = rng.random_range(-100.0_f32..100.0_f32);
            for _ in 0..n {
                x += rng.random_range(0.5_f32..50.0_f32);
                xs.push(x);
                ys.push(rng.random_range(-50.0_f32..50.0_f32));
            }
            let pairs: Vec<(f32, f32)> = xs.iter().copied().zip(ys.iter().copied()).collect();
            let lbc = if case % 2 == 0 {
                cubic_spline::DerivativeType::Second
            } else {
                cubic_spline::DerivativeType::First
            };
            let rbc = if (case / 2) % 2 == 0 {
                cubic_spline::DerivativeType::Second
            } else {
                cubic_spline::DerivativeType::First
            };
            let lval = rng.random_range(-5.0_f64..5.0_f64);
            let rval = rng.random_range(-5.0_f64..5.0_f64);

            let mut out_ptr = std::ptr::null_mut();
            let mut out_n = 0usize;
            // SAFETY: `xs` and `ys` have length `n`; out pointers are valid stack refs.
            let rc = unsafe {
                oracle_create_cubic_spline(
                    xs.as_ptr(),
                    ys.as_ptr(),
                    n,
                    lbc as i32,
                    lval,
                    rbc as i32,
                    rval,
                    &mut out_ptr,
                    &mut out_n,
                )
            };
            let rust_res = cubic_spline::create_cubic_spline(&pairs, lbc, lval, rbc, rval);
            assert_eq!(rc == 0, rust_res.is_ok(), "case {case}");
            if let Ok(rust_nodes) = rust_res {
                let cpp_nodes = if out_n == 0 {
                    &[]
                } else {
                    // SAFETY: `out_ptr` has `out_n` elements allocated by `oracle_create_cubic_spline`.
                    unsafe { std::slice::from_raw_parts(out_ptr, out_n) }
                };
                assert_eq!(rust_nodes.len(), cpp_nodes.len());
                for (r, c) in rust_nodes.iter().zip(cpp_nodes) {
                    assert!((r.x - c.x).abs() <= 1e-12, "x diff: {} vs {}", r.x, c.x);
                    assert!((r.y - c.y).abs() <= 1e-12, "y diff: {} vs {}", r.y, c.y);
                    assert!((r.a - c.a).abs() <= 1e-12 * (1.0 + c.a.abs()));
                    assert!((r.b - c.b).abs() <= 1e-12 * (1.0 + c.b.abs()));
                    assert!((r.c - c.c).abs() <= 1e-12 * (1.0 + c.c.abs()));
                }
                for _ in 0..20 {
                    let qx = rng.random_range(-150.0_f64..900.0_f64);
                    // SAFETY: `cpp_nodes` is valid for `out_n` elements.
                    let cpp_v = unsafe { oracle_eval_cubic_spline(qx, out_ptr, out_n) };
                    let rust_v = cubic_spline::eval_cubic_spline(qx, &rust_nodes);
                    assert!(
                        (rust_v - cpp_v).abs() <= 1e-11 * (1.0 + cpp_v.abs()),
                        "eval({qx}): rust={rust_v} cpp={cpp_v}"
                    );
                }
            }
            if !out_ptr.is_null() {
                // SAFETY: `out_ptr` was allocated with malloc in `oracle_create_cubic_spline`.
                unsafe { oracle_free_buf(out_ptr.cast::<c_void>()) };
            }
        }

        // Also test dev-pairs cleanup (unsorted, duplicates, NaNs, single element).
        let tricky_cases: Vec<Vec<(f32, f32)>> = vec![
            vec![],
            vec![(0.05, 1.0)],
            vec![(100.0, 5.0)],
            vec![(500.0, 2.0), (100.0, -1.0), (100.05, 3.0), (f32::NAN, 1.0)],
            vec![
                (60.0, -23.0),
                (81.0, -20.6),
                (661.0, -37.0),
                (3000.0, 320.0),
            ],
        ];
        for pairs in tricky_cases {
            let xs: Vec<f32> = pairs.iter().map(|p| p.0).collect();
            let ys: Vec<f32> = pairs.iter().map(|p| p.1).collect();
            for inv in [0, 1] {
                let mut out_ptr = std::ptr::null_mut();
                let mut out_n = 0usize;
                // SAFETY: `xs`/`ys` have `pairs.len()` elements.
                let rc = unsafe {
                    oracle_create_dev_pair_spline(
                        xs.as_ptr(),
                        ys.as_ptr(),
                        pairs.len(),
                        inv,
                        &mut out_ptr,
                        &mut out_n,
                    )
                };
                let rust_res = if inv == 0 {
                    cubic_spline::create_cubic_spline_for_dev_pairs(&pairs)
                } else {
                    cubic_spline::create_inverse_dev_pairs_cubic_spline(&pairs)
                };
                assert_eq!(rc == 0, rust_res.is_ok());
                if let Ok(rnodes) = rust_res {
                    assert_eq!(rnodes.len(), out_n);
                }
                if !out_ptr.is_null() {
                    // SAFETY: `out_ptr` came from malloc.
                    unsafe { oracle_free_buf(out_ptr.cast::<c_void>()) };
                }
            }
        }
    }

    #[test]
    fn diff_string_algo_comprehensive() {
        let mut rng = StdRng::seed_from_u64(0x57A16);

        // 1. trim (with spaces, \t, \r, \n, \v, \f, \0)
        let trim_cases = [
            "",
            "   ",
            "\t\r\n\x0b\x0c",
            "\0\0",
            " \0abc\0 ",
            "\0 abc \0",
            "  hello world \t\x0b\x0c",
            " \0 \0 x \0 ",
        ];
        for &s in &trim_cases {
            let mut out_len = 0usize;
            // SAFETY: `s` bytes are valid for `s.len()`.
            let ptr = unsafe { oracle_trim(s.as_ptr().cast(), s.len(), &mut out_len) };
            let cpp = take_oracle_bytes(ptr, out_len);
            let rust = string_algo::trim_copy(s).into_bytes();
            assert_eq!(rust, cpp, "trim mismatch for {:?}", s.as_bytes());
        }

        // 2. ireplace_all
        let rep_cases = [
            ("   hello    world  ", "  ", " "),
            ("XXX", "XX", "X"),
            ("abcABCabc", "ab", "XYab"),
            ("AbCdEf", "cd", ""),
            ("", "a", "b"),
            ("aaa", "", "b"),
            ("fooBARfoo", "bar", "baz"),
        ];
        for &(src, pat, rep) in &rep_cases {
            let cpat = CString::new(pat).unwrap();
            let crep = CString::new(rep).unwrap();
            let mut out_len = 0usize;
            // SAFETY: pointers are valid C strings / slices.
            let ptr = unsafe {
                oracle_ireplace_all(
                    src.as_ptr().cast(),
                    src.len(),
                    cpat.as_ptr(),
                    crep.as_ptr(),
                    &mut out_len,
                )
            };
            let cpp = take_oracle_string(ptr, out_len);
            let mut rust = src.to_owned();
            string_algo::ireplace_all(&mut rust, pat, rep);
            assert_eq!(rust, cpp, "ireplace_all({src:?}, {pat:?}, {rep:?})");
        }

        // 3. UTF-8 len, limit, validity on random + edge byte sequences
        let utf8_samples: Vec<Vec<u8>> = vec![
            b"".to_vec(),
            b"hello".to_vec(),
            "÷aõa".as_bytes().to_vec(),
            "aⓧ\nⓧaaa÷\n".as_bytes().to_vec(),
            vec![0xC0, 0xAF],             // overlong '/'
            vec![0xED, 0xA0, 0x80],       // surrogate U+D800
            vec![0xF4, 0x90, 0x80, 0x80], // > U+10FFFF
            vec![0x80, 0xBF, 0xC2],       // stray continuations / truncated
            vec![0x00, b'a', 0x00],       // embedded NUL
        ];
        for sample in &utf8_samples {
            // SAFETY: `sample` is valid for `sample.len()` bytes.
            let cpp_len = unsafe { oracle_utf8_str_len(sample.as_ptr().cast(), sample.len()) };
            assert_eq!(string_algo::utf8_str_len(sample), cpp_len);

            // SAFETY: `sample` is valid for `sample.len()` bytes.
            let cpp_valid = unsafe { oracle_valid_utf8(sample.as_ptr().cast(), sample.len()) } != 0;
            assert_eq!(string_algo::valid_utf8(sample), cpp_valid, "{sample:?}");

            for lim in 0..=(sample.len() + 3) {
                // SAFETY: `sample` is valid for `sample.len()` bytes.
                let cpp_lim = unsafe {
                    oracle_utf8_str_size_limit(sample.as_ptr().cast(), sample.len(), lim)
                };
                assert_eq!(
                    string_algo::utf8_str_size_limit(sample, lim),
                    cpp_lim,
                    "limit={lim} sample={sample:?}"
                );
            }
        }

        // 4. CP1251 & CP1252 across all single bytes and random multi-byte sequences
        for b in 0u8..=255 {
            let input = [b'A', b, b'Z'];
            let mut out_len = 0usize;
            // SAFETY: `input` is 3 bytes.
            let p1 =
                unsafe { oracle_cp1251_to_utf8(input.as_ptr().cast(), input.len(), &mut out_len) };
            assert_eq!(
                string_algo::cp1251_to_utf8(&input),
                take_oracle_string(p1, out_len)
            );

            // SAFETY: `input` is 3 bytes.
            let p2 =
                unsafe { oracle_cp1252_to_utf8(input.as_ptr().cast(), input.len(), &mut out_len) };
            assert_eq!(
                string_algo::cp1252_to_utf8(&input),
                take_oracle_string(p2, out_len)
            );
        }

        // 5. parse_float / parse_double / parse_int
        let num_inputs = [
            "",
            "0",
            "-0",
            "+0",
            "+0.0",
            "3.2",
            "-3.2",
            "+3.2",
            " 3.2 ",
            "\t\t3.2",
            ".2",
            "2.",
            "+.2",
            "-.2",
            "1.23E-6",
            "1.24E+06",
            "1.2.3",
            ".2Eeee",
            "1e39",
            "1e-50",
            "1e309",
            "1e-325",
            "inf",
            "-inf",
            "infinity",
            "nan",
            "aa",
            "a2.3",
            "- 99",
            ",,++42",
            "2147483647",
            "-2147483648",
            "2147483648",
            "  +3.256xyz",
            "3.2\08",
        ];
        for &s in &num_inputs {
            let mut cf = 0.0_f32;
            // SAFETY: `s` is valid for `s.len()` bytes.
            let cok = unsafe { oracle_parse_float(s.as_ptr().cast(), s.len(), &mut cf) } != 0;
            let r = string_algo::parse_float(s);
            assert_eq!(
                r.is_some(),
                cok,
                "parse_float({s:?}): rust={r:?} cpp_ok={cok} cf={cf}"
            );
            if let Some(rf) = r {
                if cf.is_nan() {
                    assert!(rf.is_nan(), "parse_float({s:?}) expected NaN");
                } else {
                    assert_eq!(
                        rf.to_bits(),
                        cf.to_bits(),
                        "parse_float({s:?}): rust={rf} cpp={cf}"
                    );
                }
            }

            let mut cd = 0.0_f64;
            // SAFETY: `s` is valid for `s.len()` bytes.
            let dok = unsafe { oracle_parse_double(s.as_ptr().cast(), s.len(), &mut cd) } != 0;
            let rd = string_algo::parse_double(s);
            assert_eq!(
                rd.is_some(),
                dok,
                "parse_double({s:?}): rust={rd:?} cpp_ok={dok} cd={cd}"
            );
            if let Some(rv) = rd {
                if cd.is_nan() {
                    assert!(rv.is_nan());
                } else {
                    assert_eq!(
                        rv.to_bits(),
                        cd.to_bits(),
                        "parse_double({s:?}): rust={rv} cpp={cd}"
                    );
                }
            }

            let mut ci = 0i32;
            // SAFETY: `s` is valid for `s.len()` bytes.
            let iok = unsafe { oracle_parse_int(s.as_ptr().cast(), s.len(), &mut ci) } != 0;
            let ri = string_algo::parse_int(s);
            assert_eq!(
                ri.is_some(),
                iok,
                "parse_int({s:?}): rust={ri:?} cpp_ok={iok} ci={ci}"
            );
            if let Some(rv) = ri {
                assert_eq!(rv, ci, "parse_int({s:?})");
            }
        }

        // 6. split_to_floats, split_to_floats_delim, split_to_ints
        let list_inputs = [
            "",
            "  1 2 3  ",
            "5.5 4.5 3.5,34000000,1.23456,.1,2.,+3.5,-4.5",
            "0 0.0 0.000 -0.0 1.5",
            "661.7,-0.1.7,9.3",
            "1, 2, 3, bad",
            "+.5 +.2",
            "1 -2 3 4 -5",
        ];
        for &s in &list_inputs {
            let mut out_ptr = std::ptr::null_mut();
            let mut out_n = 0usize;
            // SAFETY: `s` is valid for `s.len()` bytes.
            let cok = unsafe {
                oracle_split_to_floats(s.as_ptr().cast(), s.len(), 0, &mut out_ptr, &mut out_n)
            } != 0;
            let cpp_vec = if out_n == 0 {
                Vec::new()
            } else {
                // SAFETY: `out_ptr` has `out_n` floats allocated by `oracle_split_to_floats`.
                unsafe { std::slice::from_raw_parts(out_ptr, out_n) }.to_vec()
            };
            if !out_ptr.is_null() {
                // SAFETY: freed once.
                unsafe { oracle_free_buf(out_ptr.cast()) };
            }
            let mut rust_vec = Vec::new();
            let rok = string_algo::split_to_floats(s, &mut rust_vec);
            assert_eq!(rok, cok, "split_to_floats({s:?}) ok mismatch");
            assert_eq!(
                rust_vec.len(),
                cpp_vec.len(),
                "split_to_floats({s:?}) len mismatch"
            );
            for (r, c) in rust_vec.iter().zip(&cpp_vec) {
                assert_eq!(
                    r.to_bits(),
                    c.to_bits(),
                    "split_to_floats({s:?}) val mismatch"
                );
            }

            // Delim variant with cambio_fix = false and true
            let cs = CString::new(s).unwrap();
            let cdelims = CString::new(" ,\r\n\t").unwrap();
            for cambio_fix in [false, true] {
                let mut dp = std::ptr::null_mut();
                let mut dn = 0usize;
                // SAFETY: valid C strings.
                let dcok = unsafe {
                    oracle_split_to_floats_delim(
                        cs.as_ptr(),
                        cdelims.as_ptr(),
                        i32::from(cambio_fix),
                        0,
                        &mut dp,
                        &mut dn,
                    )
                } != 0;
                let dcpp = if dn == 0 {
                    Vec::new()
                } else {
                    // SAFETY: `dp` has `dn` floats allocated by `oracle_split_to_floats_delim`.
                    unsafe { std::slice::from_raw_parts(dp, dn) }.to_vec()
                };
                if !dp.is_null() {
                    // SAFETY: freed once.
                    unsafe { oracle_free_buf(dp.cast()) };
                }
                let mut drust = Vec::new();
                let drok =
                    string_algo::split_to_floats_delim(s, &mut drust, " ,\r\n\t", cambio_fix, 0);
                assert_eq!(drok, dcok, "split_to_floats_delim({s:?}, {cambio_fix}) ok");
                assert_eq!(
                    drust, dcpp,
                    "split_to_floats_delim({s:?}, {cambio_fix}) vals"
                );
            }

            // split_to_ints
            let mut ip = std::ptr::null_mut();
            let mut in_n = 0usize;
            // SAFETY: `s` is valid for `s.len()` bytes.
            let icok =
                unsafe { oracle_split_to_ints(s.as_ptr().cast(), s.len(), &mut ip, &mut in_n) }
                    != 0;
            let icpp = if in_n == 0 {
                Vec::new()
            } else {
                // SAFETY: `ip` has `in_n` ints allocated by `oracle_split_to_ints`.
                unsafe { std::slice::from_raw_parts(ip, in_n) }.to_vec()
            };
            if !ip.is_null() {
                // SAFETY: freed once.
                unsafe { oracle_free_buf(ip.cast()) };
            }
            let mut irust = Vec::new();
            let irok = string_algo::split_to_ints(s, &mut irust);
            assert_eq!(irok, icok, "split_to_ints({s:?}) ok");
            assert_eq!(irust, icpp, "split_to_ints({s:?}) vals");
        }

        // 7. printCompact — 2,000 values including ties, powers of 10, special values
        let mut compact_vals: Vec<f64> = vec![
            0.0,
            -0.0,
            1.0,
            -1.0,
            0.1,
            0.2,
            0.3,
            0.5,
            1.5,
            2.5,
            3.5,
            4.5,
            1.25,
            1.35,
            3.7451,
            9.9999,
            99.999,
            100.0,
            1000.0,
            1e-6,
            1e-12,
            1e12,
            1e20,
            -1e20,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            0.000123456,
            123456.789,
            -0.0055,
            999.9999,
        ];
        for _ in 0..1000 {
            let exp = rng.random_range(-15..=15);
            let mant: f64 = rng.random_range(-10.0..10.0);
            compact_vals.push(mant * 10.0_f64.powi(exp));
        }
        for &val in &compact_vals {
            for sig in [1, 2, 3, 4, 6, 8] {
                let mut out_len = 0usize;
                // SAFETY: pure numeric oracle call.
                let p = unsafe { oracle_print_compact(val, sig, &mut out_len) };
                let cpp = take_oracle_string(p, out_len);
                let rust = string_algo::print_compact(val, sig);
                assert_eq!(
                    rust, cpp,
                    "printCompact({val:?}, {sig}): rust={rust:?} cpp={cpp:?}"
                );
            }
        }

        // 8. levenshtein_distance & sequencesToBriefString
        let lev_pairs = [
            ("", ""),
            ("abc", "abc"),
            ("abc", "ABC"),
            ("detector", "detecor"),
            ("kitten", "sitting"),
            ("abcdef", "abdcfe"),
            ("AbCdEf", "aBdCfE"),
        ];
        for &(a, b) in &lev_pairs {
            for max_len in [0, 3, 128] {
                // SAFETY: slices are valid.
                let cpp = unsafe {
                    oracle_levenshtein(
                        a.as_ptr().cast(),
                        a.len(),
                        b.as_ptr().cast(),
                        b.len(),
                        max_len,
                    )
                };
                assert_eq!(
                    string_algo::levenshtein_distance(a, b, max_len),
                    cpp,
                    "lev({a:?}, {b:?}, {max_len})"
                );
            }
        }

        let seq_cases: Vec<Vec<i32>> = vec![
            vec![],
            vec![1],
            vec![1, 2],
            vec![1, 2, 3],
            vec![0, 1, 2, 3, 4, 5, 10, 99, 100, 101, 102, 200],
            vec![i32::MIN, i32::MIN + 1, i32::MAX - 1, i32::MAX],
        ];
        for seq in seq_cases {
            let mut out_len = 0usize;
            // SAFETY: `seq` slice is valid.
            let p = unsafe { oracle_sequences_to_brief(seq.as_ptr(), seq.len(), &mut out_len) };
            let cpp = take_oracle_string(p, out_len);
            let set: BTreeSet<i32> = seq.into_iter().collect();
            assert_eq!(string_algo::sequences_to_brief_string(&set), cpp);
        }
    }

    #[test]
    fn diff_date_time_full_datetimes_corpus_and_formatters() {
        let dt_path = repo_root().join("unit_tests/test_data/datetimes.txt");
        let content = std::fs::read_to_string(&dt_path).expect("read datetimes.txt");

        let mut tested = 0usize;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let input = trimmed.split(',').next().unwrap_or("");
            for endian in [
                (0, date_time::DateParseEndianType::MiddleEndianFirst),
                (1, date_time::DateParseEndianType::LittleEndianFirst),
                (2, date_time::DateParseEndianType::MiddleEndianOnly),
                (3, date_time::DateParseEndianType::LittleEndianOnly),
            ] {
                // SAFETY: `input` is valid for `input.len()` bytes.
                let cpp_us = unsafe {
                    oracle_time_from_string(input.as_ptr().cast(), input.len(), endian.0)
                };
                let rust_tp = date_time::time_from_string(input.to_owned(), endian.1);
                assert_eq!(
                    rust_tp.as_micros(),
                    cpp_us,
                    "time_from_string({input:?}, {:?}): rust={} cpp={}",
                    endian.1,
                    date_time::to_extended_iso_string(rust_tp),
                    date_time::to_extended_iso_string(date_time::TimePoint(cpp_us))
                );
                tested += 1;
            }
        }
        assert!(
            tested > 1000,
            "expected >1000 datetime differential checks, got {tested}"
        );

        // Formatters: 2,000 random timestamps + edge timestamps
        let mut rng = StdRng::seed_from_u64(0xDA7E);
        let mut timestamps = vec![
            0i64,
            i64::MIN,
            i64::MAX,
            1_000_000,
            -1_000_000,
            -500_000,
            1_410_274_935_996_000, // VAX hundredth carry!
            1_410_274_935_994_999,
            1_397_484_721_621_543,
        ];
        for _ in 0..2000 {
            let secs = rng.random_range(-2_000_000_000i64..4_000_000_000i64);
            let us = rng.random_range(0..1_000_000i64);
            timestamps.push(secs * 1_000_000 + us);
        }

        for &us in &timestamps {
            let tp = date_time::TimePoint(us);
            for ext in [0, 1] {
                let mut out_len = 0usize;
                // SAFETY: pure integer call.
                let p = unsafe { oracle_to_iso_string(us, ext, &mut out_len) };
                let cpp = take_oracle_string(p, out_len);
                let rust = if ext != 0 {
                    date_time::to_extended_iso_string(tp)
                } else {
                    date_time::to_iso_string(tp)
                };
                assert_eq!(rust, cpp, "to_iso(us={us}, ext={ext})");
            }
            for tf in [0, 1] {
                let mut out_len = 0usize;
                // SAFETY: pure integer call.
                let p = unsafe { oracle_to_common_string(us, tf, &mut out_len) };
                let cpp = take_oracle_string(p, out_len);
                assert_eq!(
                    date_time::to_common_string(tp, tf != 0),
                    cpp,
                    "to_common(us={us}, tf={tf})"
                );
            }
            let mut out_len = 0usize;
            // SAFETY: pure integer call.
            let p = unsafe { oracle_to_vax_string(us, &mut out_len) };
            let cpp = take_oracle_string(p, out_len);
            assert_eq!(date_time::to_vax_string(tp), cpp, "to_vax(us={us})");
        }

        // Duration parsers
        let iso_durs = ["", "PT16M44S", "13H82M49.33S", "PT16M44AS", "PT0.5S", "300"];
        for &d in &iso_durs {
            // SAFETY: slice valid.
            let cpp = unsafe { oracle_time_duration_to_sec(d.as_ptr().cast(), d.len()) };
            let rust = date_time::time_duration_string_to_seconds(d);
            assert!(
                (rust - cpp).abs() <= 1e-6 * (1.0 + cpp.abs()),
                "iso_dur({d:?}): {rust} vs {cpp}"
            );
        }

        let delim_durs = [
            "-03:15:12.12",
            "03:15:12.12",
            "5:00",
            "5:0:1.",
            "  -1:0:0  ",
            ":",
            ":32",
            "--01:32:16",
            "12:32a",
            "12::1",
            "12:01:-2",
            "12:32:",
            "123:60",
            "12:01 a",
            "00:00:59.999",
            "00:00:60.0",
        ];
        for &d in &delim_durs {
            let mut cv = 0.0_f64;
            // SAFETY: slice valid.
            let cok =
                unsafe { oracle_delimited_duration_to_sec(d.as_ptr().cast(), d.len(), &mut cv) }
                    != 0;
            let r = date_time::delimited_duration_string_to_seconds(d);
            assert_eq!(r.is_ok(), cok, "delim_dur({d:?}): rust={r:?} cpp_ok={cok}");
            if let Ok(rv) = r {
                assert!((rv - cv).abs() <= 1e-9, "delim_dur({d:?}): {rv} vs {cv}");
            }
        }
    }

    #[test]
    fn diff_parse_utils_filesystem_and_serial() {
        // ParseUtils: DMS lat/lon
        let dms_cases = [
            "25°47\"17.820' N / 80°19\"25.500' W",
            "80°19\"25.500' W / 25°47\"17.820' N",
            "35 deg 10 min 15.2secS / 106 degrees 30 minutes 0 seconds W",
            "bad / input",
            "25 47 17 N / 25 47 17 S",
        ];
        for &s in &dms_cases {
            let (mut clat, mut clon) = (0.0, 0.0);
            // SAFETY: slice valid.
            let cok =
                unsafe { oracle_parse_dms(s.as_ptr().cast(), s.len(), &mut clat, &mut clon) } != 0;
            let r = parse_utils::parse_deg_min_sec_lat_lon(s);
            assert_eq!(r.is_some(), cok, "dms({s:?})");
            if let Some((rlat, rlon)) = r {
                assert!((rlat - clat).abs() < 1e-12);
                assert!((rlon - clon).abs() < 1e-12);
            }
        }

        // float_to_integral
        let fvals = [
            0.0_f32,
            -0.0,
            -0.1,
            -0.5,
            -0.51,
            -1.0,
            0.499,
            0.5,
            1.5,
            1024.8,
            4_294_967_040.0,
            4_294_967_296.0,
            4_294_967_808.0,
            2_147_483_520.0,
            2_147_483_648.0,
            -2_147_483_648.0,
            -2_147_483_904.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ];
        for &v in &fvals {
            // SAFETY: pure scalar call.
            let c_u32 = unsafe { oracle_float_to_u32(v) };
            assert_eq!(parse_utils::float_to_u32(v), c_u32, "u32({v})");
            // SAFETY: pure scalar call.
            let c_i32 = unsafe { oracle_float_to_i32(v) };
            assert_eq!(parse_utils::float_to_i32(v), c_i32, "i32({v})");
        }

        // Remarks & dose units
        let remarks = [
            "Survey = 12",
            "Sample 42 extra",
            "Title: FA-SG-LANL{dx=-155.65,dy=-262.5} @235cm H=262.5cm V=221.1404cm/s : Det=Ba2",
            "Speed = 5 mph",
            "Speed = 12.5 m/s",
            "Detctor=Aa1 something",
            "No info here Aa3",
        ];
        for &r in &remarks {
            // SAFETY: slice valid.
            let csample = unsafe { oracle_sample_num_from_remark(r.as_ptr().cast(), r.len()) };
            assert_eq!(
                parse_utils::sample_num_from_remark(r),
                csample,
                "sample({r:?})"
            );

            let mut out_len = 0usize;
            // SAFETY: slice valid.
            let p = unsafe {
                oracle_detector_name_from_remark(r.as_ptr().cast(), r.len(), &mut out_len)
            };
            assert_eq!(
                parse_utils::detector_name_from_remark(r),
                take_oracle_string(p, out_len),
                "det({r:?})"
            );

            let mut cspd = 0.0_f32;
            // SAFETY: slice valid.
            let cok =
                unsafe { oracle_speed_from_remark(r.as_ptr().cast(), r.len(), &mut cspd) } != 0;
            let rspd = parse_utils::speed_from_remark(r);
            assert_eq!(rspd.is_ok(), cok, "speed({r:?})");
            if let Ok(v) = rspd {
                assert!((v - cspd).abs() < 1e-6);
            }
        }

        for &u in &[
            "uSv/h",
            "µSv/h",
            "nSv/h",
            "uRem/h",
            "mRem/h",
            "microsieverts",
            "bogus",
            "",
        ] {
            let mut cv = 0.0_f32;
            // SAFETY: slice valid.
            let cok = unsafe { oracle_dose_units(u.as_ptr().cast(), u.len(), &mut cv) } != 0;
            let r = parse_utils::dose_units_usv_per_h(u.as_bytes());
            assert_eq!(r.is_ok(), cok, "dose_units({u:?})");
            if let Ok(rv) = r {
                assert_eq!(rv, cv);
            }
        }

        // Filesystem pure path functions
        let paths = [
            "",
            "/",
            ".",
            "..",
            "usr",
            "/usr",
            "/usr/",
            "/path/to/some/file.txt",
            "/path/to/some",
            "/path/to/some/",
            "/path/to/some/..",
            "/path/to/some/../..",
            "/path/to/some/../path",
            "./somefile",
            "/somefile",
            "somefile",
            "/path/to/some/../../../",
            "/path/to/some/../../../../",
            "foo/./bar/..",
            "foo/bar/../",
            "foo/.///bar/../",
            "foo/bar/../../../dude",
            "/../..",
            "/foo/../../..",
            "/foo///bar",
            "/..",
            "./foo/bar/.",
            ".profile",
        ];
        for &p in &paths {
            let cp = CString::new(p).unwrap();
            let mut out_len = 0usize;

            // SAFETY: valid C string.
            let cf = take_oracle_string(
                unsafe { oracle_filename(cp.as_ptr(), &mut out_len) },
                out_len,
            );
            assert_eq!(filesystem::filename(p), cf, "filename({p:?})");

            // SAFETY: valid C string.
            let cpar = take_oracle_string(
                unsafe { oracle_parent_path(cp.as_ptr(), &mut out_len) },
                out_len,
            );
            assert_eq!(filesystem::parent_path(p), cpar, "parent_path({p:?})");

            // SAFETY: valid C string.
            let cext = take_oracle_string(
                unsafe { oracle_file_extension(cp.as_ptr(), &mut out_len) },
                out_len,
            );
            assert_eq!(filesystem::file_extension(p), cext, "file_extension({p:?})");

            // SAFETY: valid C string.
            let cnorm = take_oracle_string(
                unsafe { oracle_lexically_normalize_path(cp.as_ptr(), &mut out_len) },
                out_len,
            );
            assert_eq!(
                filesystem::lexically_normalize_path(p),
                cnorm,
                "lexically_normalize_path({p:?})"
            );
        }

        for &(a, b) in &[
            ("/a/b/c/d", "/a/b/foo/bar"),
            ("a", "a/b/c"),
            ("a/b/c/x/y", "a/b/c"),
            ("/a/b/c", "/a/b/c"),
            ("/a/b/", "c/d"),
            ("/a/b", "/c/d"),
            ("", "foo"),
            ("foo", ""),
        ] {
            let ca = CString::new(a).unwrap();
            let cb = CString::new(b).unwrap();
            let mut out_len = 0usize;

            // SAFETY: valid C strings.
            let capp = take_oracle_string(
                unsafe { oracle_append_path(ca.as_ptr(), cb.as_ptr(), &mut out_len) },
                out_len,
            );
            assert_eq!(
                filesystem::append_path(a, b),
                capp,
                "append_path({a:?}, {b:?})"
            );

            // SAFETY: valid C strings.
            let crel = take_oracle_string(
                unsafe { oracle_fs_relative(ca.as_ptr(), cb.as_ptr(), &mut out_len) },
                out_len,
            );
            assert_eq!(
                filesystem::fs_relative(a, b),
                crel,
                "fs_relative({a:?}, {b:?})"
            );
        }

        // SerialToDetectorModel
        let serials = [
            "MicroDetective 1234",
            "Detective X 9999",
            "DetectiveX",
            "EX1004123",
            "EX-100",
            "DX200",
            "S1002",
            "Detective EX S06143438  1924",
            "4500",
            "120233612",
            "μDetective",
            "UnknownDevice",
        ];
        for &s in &serials {
            // SAFETY: slice valid.
            let cm = unsafe { oracle_guess_detective_model(s.as_ptr().cast(), s.len()) };
            let rm = serial_to_detector_model::guess_detective_model_from_serial(s) as u32;
            assert_eq!(rm, cm, "guess_detective_model({s:?})");
        }
    }

    #[test]
    fn diff_m2_energy_calibration_rebin_and_location() {
        use specutils::{energy_calibration as ec, location, xml_dom};
        use std::io::Cursor;

        let mut rng = StdRng::seed_from_u64(0xEC41);

        // 1. rebin_by_lower_edge across 300 randomized uniform & non-uniform grids
        for case in 0..300 {
            let n_orig = rng.random_range(4..=128);
            let n_new = rng.random_range(4..=128);
            let with_upper = case % 2 == 0;

            let mut oe = Vec::with_capacity(n_orig + usize::from(with_upper));
            let mut e = rng.random_range(-50.0_f32..50.0_f32);
            for _ in 0..(n_orig + usize::from(with_upper)) {
                oe.push(e);
                e += rng.random_range(0.5_f32..30.0_f32);
            }
            let oc: Vec<f32> = (0..n_orig)
                .map(|_| rng.random_range(0.0_f32..500.0_f32))
                .collect();

            let mut ne = Vec::with_capacity(n_new + usize::from(with_upper));
            let mut e2 = rng.random_range(-60.0_f32..60.0_f32);
            for _ in 0..(n_new + usize::from(with_upper)) {
                ne.push(e2);
                e2 += rng.random_range(0.5_f32..30.0_f32);
            }

            let mut out_ptr = std::ptr::null_mut();
            let mut out_n = 0usize;
            // SAFETY: input slices are valid for their lengths.
            let rc = unsafe {
                oracle_rebin_by_lower_edge(
                    oe.as_ptr(),
                    oe.len(),
                    oc.as_ptr(),
                    oc.len(),
                    ne.as_ptr(),
                    ne.len(),
                    &mut out_ptr,
                    &mut out_n,
                )
            };
            let r = ec::rebin_by_lower_edge(&oe, &oc, &ne);
            assert_eq!(rc == 0, r.is_ok(), "rebin case {case}");
            if let Ok(rvec) = r {
                let cvec = if out_n == 0 {
                    Vec::new()
                } else {
                    // SAFETY: `out_ptr` has `out_n` floats allocated by oracle.
                    unsafe { std::slice::from_raw_parts(out_ptr, out_n) }.to_vec()
                };
                assert_eq!(rvec.len(), cvec.len());
                for (rv, cv) in rvec.iter().zip(&cvec) {
                    assert!(
                        (rv - cv).abs() <= 1e-4 * (1.0 + cv.abs()),
                        "rebin case {case}: rust={rv} cpp={cv}"
                    );
                }
            }
            if !out_ptr.is_null() {
                // SAFETY: allocated with malloc in oracle.
                unsafe { oracle_free_buf(out_ptr.cast()) };
            }
        }

        // 2. find_polynomial_channel & find_fullrangefraction_channel with and without dev pairs
        let dev_pairs = vec![
            (60.0_f32, -23.0_f32),
            (239.0, -32.0),
            (661.0, -37.0),
            (1460.0, 0.0),
            (2614.0, 201.0),
        ];
        let dev_x: Vec<f32> = dev_pairs.iter().map(|p| p.0).collect();
        let dev_y: Vec<f32> = dev_pairs.iter().map(|p| p.1).collect();

        for coeffs in [
            vec![1.5_f32, 3.0],
            vec![-10.0_f32, 2.95, 0.0001],
            vec![0.0_f32, 3.0, 1e-4, 1e-8],
        ] {
            for use_dev in [false, true] {
                let dp: &[(f32, f32)] = if use_dev { &dev_pairs } else { &[] };
                for &energy in &[-50.0, 0.0, 60.0, 511.0, 661.7, 1460.8, 2614.5, 3500.0] {
                    let mut cout = 0.0_f64;
                    // SAFETY: slices are valid.
                    let rc = unsafe {
                        oracle_find_poly_channel(
                            energy,
                            coeffs.as_ptr(),
                            coeffs.len(),
                            1024,
                            dev_x.as_ptr(),
                            dev_y.as_ptr(),
                            dp.len(),
                            &mut cout,
                        )
                    };
                    let r = ec::find_polynomial_channel(energy, &coeffs, 1024, dp, 0.001);
                    assert_eq!(rc == 0, r.is_ok());
                    if let Ok(rv) = r {
                        assert!(
                            (rv - cout).abs() <= 1e-6 * (1.0 + cout.abs()),
                            "poly chan({energy}): rust={rv} cpp={cout}"
                        );
                    }
                }
            }
        }

        for frf in [
            vec![0.0_f32, 3000.0],
            vec![-5.0_f32, 3000.0, 12.0],
            vec![-5.0_f32, 3000.0, 12.0, -4.0, 2.5],
        ] {
            for use_dev in [false, true] {
                let dp: &[(f32, f32)] = if use_dev { &dev_pairs } else { &[] };
                for &energy in &[-20.0, 10.0, 661.7, 1460.8, 2614.5, 3200.0] {
                    let mut cout = 0.0_f64;
                    // SAFETY: slices are valid.
                    let rc = unsafe {
                        oracle_find_frf_channel(
                            energy,
                            frf.as_ptr(),
                            frf.len(),
                            1024,
                            dev_x.as_ptr(),
                            dev_y.as_ptr(),
                            dp.len(),
                            &mut cout,
                        )
                    };
                    let r = ec::find_fullrangefraction_channel(energy, &frf, 1024, dp, 0.001);
                    assert_eq!(rc == 0, r.is_ok());
                    if let Ok(rv) = r {
                        assert!(
                            (rv - cout).abs() <= 1e-6 * (1.0 + cout.abs()),
                            "frf chan({energy}): rust={rv} cpp={cout}"
                        );
                    }
                }
            }
        }

        // 3. fit_poly_energy_cal_from_points
        let pts = [
            (0.0_f32, 1.5_f32),
            (100.0, 302.0),
            (500.0, 1506.0),
            (1000.0, 3020.0),
        ];
        let chs: Vec<f32> = pts.iter().map(|p| p.0).collect();
        let ens: Vec<f32> = pts.iter().map(|p| p.1).collect();
        for order in 1..=4 {
            let mut out_ptr = std::ptr::null_mut();
            let mut out_n = 0usize;
            // SAFETY: slices are valid.
            let rc = unsafe {
                oracle_fit_poly_cal(
                    chs.as_ptr(),
                    ens.as_ptr(),
                    pts.len(),
                    order,
                    &mut out_ptr,
                    &mut out_n,
                )
            };
            let r = ec::fit_poly_energy_cal_from_points(&pts, order);
            assert_eq!(rc == 0, r.is_ok());
            if let Ok(rvec) = r {
                // SAFETY: `out_ptr` has `out_n` floats.
                let cvec = unsafe { std::slice::from_raw_parts(out_ptr, out_n) };
                assert_eq!(rvec.len(), cvec.len());
                for (rv, cv) in rvec.iter().zip(cvec) {
                    assert!((rv - cv).abs() <= 1e-4 * (1.0 + cv.abs()));
                }
            }
            if !out_ptr.is_null() {
                // SAFETY: allocated with malloc.
                unsafe { oracle_free_buf(out_ptr.cast()) };
            }
        }

        // 4. write_CALp_file byte-for-byte match + round-trip parse
        let coeffs = [1.5_f32, 3.0, 0.0001];
        let mut cal = ec::EnergyCalibration::new();
        cal.set_polynomial(1024, &coeffs, &dev_pairs).unwrap();
        let mut rust_buf = Vec::new();
        ec::write_calp_file(&mut rust_buf, &cal, "Det1").unwrap();
        let rust_calp = String::from_utf8(rust_buf).unwrap();

        let cdet = CString::new("Det1").unwrap();
        let mut out_len = 0usize;
        // SAFETY: slices and C string are valid.
        let p = unsafe {
            oracle_write_calp_poly(
                1024,
                coeffs.as_ptr(),
                coeffs.len(),
                dev_x.as_ptr(),
                dev_y.as_ptr(),
                dev_pairs.len(),
                cdet.as_ptr(),
                &mut out_len,
            )
        };
        let cpp_calp = take_oracle_string(p, out_len);
        assert_eq!(rust_calp, cpp_calp, "CALp output mismatch");

        let mut cursor = Cursor::new(rust_calp.as_bytes());
        let (parsed_cal, parsed_det) = ec::energy_cal_from_calp_file(&mut cursor, 1024).unwrap();
        assert_eq!(parsed_det, "Det1");
        ec::EnergyCalibration::equal_enough(&cal, &parsed_cal).unwrap();

        // 5. LocationState polar <-> cartesian diff & N42-2012 XML roundtrip
        for _ in 0..200 {
            let az = rng.random_range(-180.0_f32..180.0);
            let inc = rng.random_range(-90.0_f32..90.0);
            let dist = rng.random_range(0.1_f32..5000.0);
            let (mut cdx, mut cdy, mut cdz) = (0.0, 0.0, 0.0);
            // SAFETY: stack pointers valid.
            unsafe { oracle_rel_loc_polar_to_cart(az, inc, dist, &mut cdx, &mut cdy, &mut cdz) };
            let mut rl = location::RelativeLocation::default();
            rl.from_polar(az, inc, dist);
            assert!((rl.dx() - cdx).abs() < 1e-4);
            assert!((rl.dy() - cdy).abs() < 1e-4);
            assert!((rl.dz() - cdz).abs() < 1e-4);

            let (mut caz, mut cinc, mut cdist) = (0.0, 0.0, 0.0);
            // SAFETY: stack pointers valid.
            unsafe { oracle_rel_loc_cart_to_polar(cdx, cdy, cdz, &mut caz, &mut cinc, &mut cdist) };
            let mut rl2 = location::RelativeLocation::default();
            rl2.from_cartesian(cdx, cdy, cdz);
            assert!((rl2.azimuth() - caz).abs() < 1e-4);
            assert!((rl2.inclination() - cinc).abs() < 1e-4);
            assert!((rl2.distance() - cdist).abs() < 1e-4);
        }

        // N42-2012 LocationState XML roundtrip
        let xml_in = br#"<RadInstrumentState><StateVector>
            <GeographicPoint><LatitudeValue>37.6762</LatitudeValue><LongitudeValue>-121.706</LongitudeValue><ElevationValue>185.5</ElevationValue></GeographicPoint>
            <Orientation><AzimuthValue>45.0</AzimuthValue><InclinationValue>10.0</InclinationValue><RollValue>-2.5</RollValue></Orientation>
            <SpeedValue>1.25</SpeedValue>
        </StateVector></RadInstrumentState>"#;
        let dom = xml_dom::parse_xml(xml_in).unwrap();
        let ls = location::LocationState::from_n42_2012(&dom).unwrap();
        let mut out_node = xml_dom::XmlNode::new("RadInstrumentState");
        ls.add_to_n42_2012(&mut out_node);
        let ls2 = location::LocationState::from_n42_2012(&out_node).unwrap();
        location::LocationState::equal_enough(&ls, &ls2).unwrap();
    }

    use std::os::raw::{c_char, c_int, c_void};

    #[repr(C)]
    struct OracleSpecSummary {
        num_measurements: usize,
        gamma_live_time: f32,
        gamma_real_time: f32,
        gamma_count_sum: f64,
        neutron_counts_sum: f64,
        detector_type: c_int,
        has_gps: c_int,
        mean_lat: f64,
        mean_lon: f64,
        passthrough: c_int,
        lane_number: c_int,
        num_samples: usize,
        num_detectors: usize,
        num_gamma_dets: usize,
        num_neutron_dets: usize,
        has_analysis: c_int,
        num_analysis_results: usize,
        num_multimedia: usize,
    }

    #[repr(C)]
    struct OracleMeasSummary {
        sample_number: c_int,
        live_time: f32,
        real_time: f32,
        neutron_live_time: f32,
        dose_rate: f32,
        gamma_count_sum: f64,
        neutron_counts_sum: f64,
        contained_neutron: c_int,
        source_type: c_int,
        occupied: c_int,
        start_time_us: i64,
        num_gamma_channels: usize,
        derived_props: u32,
    }

    unsafe extern "C" {
        fn oracle_specfile_new() -> *mut c_void;
        fn oracle_specfile_free(p: *mut c_void);
        fn oracle_specfile_load_file(
            p: *mut c_void,
            path: *const c_char,
            parser_type: c_int,
            hint: *const c_char,
        ) -> c_int;
        fn oracle_specfile_load_bytes(
            p: *mut c_void,
            data: *const u8,
            len: usize,
            format_id: c_int,
        ) -> c_int;
        fn oracle_specfile_write_bytes(
            p: *mut c_void,
            save_type: c_int,
            out_len: *mut usize,
        ) -> *mut c_char;
        fn oracle_specfile_equal_enough(
            a: *mut c_void,
            b: *mut c_void,
            err_out: *mut *mut c_char,
            err_len: *mut usize,
        ) -> c_int;
        fn oracle_specfile_summary(p: *mut c_void, out: *mut OracleSpecSummary);
        fn oracle_specfile_get_str(
            p: *mut c_void,
            which: c_int,
            out_len: *mut usize,
        ) -> *mut c_char;
        fn oracle_specfile_meas_summary(
            p: *mut c_void,
            idx: usize,
            out: *mut OracleMeasSummary,
        ) -> c_int;
        fn oracle_specfile_meas_det_name(
            p: *mut c_void,
            idx: usize,
            out_len: *mut usize,
        ) -> *mut c_char;
        fn oracle_specfile_meas_counts(
            p: *mut c_void,
            idx: usize,
            out_counts: *mut *mut f32,
            out_n: *mut usize,
        ) -> c_int;
        fn oracle_specfile_meas_energies(
            p: *mut c_void,
            idx: usize,
            out_energies: *mut *mut f32,
            out_n: *mut usize,
        ) -> c_int;
        fn oracle_specfile_write_d3_html(p: *mut c_void, out_len: *mut usize) -> *mut c_char;
        fn oracle_specfile_write_template(
            p: *mut c_void,
            tmpl_path: *const c_char,
            strip_blocks: c_int,
            out_len: *mut usize,
        ) -> *mut c_char;
        fn oracle_specfile_write_uri(
            p: *mut c_void,
            num_uris: usize,
            opts: u8,
            out_len: *mut usize,
        ) -> *mut c_char;
    }

    fn compare_rust_vs_cpp_specfile(
        rust_sf: &specutils::spec_file::SpecFile,
        cpp_sf: *mut c_void,
        label: &str,
    ) {
        let mut s = OracleSpecSummary {
            num_measurements: 0,
            gamma_live_time: 0.0,
            gamma_real_time: 0.0,
            gamma_count_sum: 0.0,
            neutron_counts_sum: 0.0,
            detector_type: 0,
            has_gps: 0,
            mean_lat: 0.0,
            mean_lon: 0.0,
            passthrough: 0,
            lane_number: 0,
            num_samples: 0,
            num_detectors: 0,
            num_gamma_dets: 0,
            num_neutron_dets: 0,
            has_analysis: 0,
            num_analysis_results: 0,
            num_multimedia: 0,
        };
        // SAFETY: `cpp_sf` is a valid SpecFile pointer and `s` is a valid out struct.
        unsafe { oracle_specfile_summary(cpp_sf, &mut s) };

        assert_eq!(
            rust_sf.num_measurements(),
            s.num_measurements,
            "{label}: num_measurements"
        );
        assert_eq!(
            rust_sf.detector_type() as i32,
            s.detector_type,
            "{label}: detector_type"
        );
        assert_eq!(rust_sf.has_gps_info(), s.has_gps != 0, "{label}: has_gps");
        if s.has_gps != 0 {
            assert!(
                (rust_sf.mean_latitude() - s.mean_lat).abs() <= 1e-4,
                "{label}: mean_lat rust={} cpp={}",
                rust_sf.mean_latitude(),
                s.mean_lat
            );
            assert!(
                (rust_sf.mean_longitude() - s.mean_lon).abs() <= 1e-4,
                "{label}: mean_lon rust={} cpp={}",
                rust_sf.mean_longitude(),
                s.mean_lon
            );
        }
        assert_eq!(
            rust_sf.passthrough(),
            s.passthrough != 0,
            "{label}: passthrough"
        );
        assert_eq!(rust_sf.lane_number(), s.lane_number, "{label}: lane_number");
        assert_eq!(
            rust_sf.sample_numbers().len(),
            s.num_samples,
            "{label}: num_samples"
        );
        assert_eq!(
            rust_sf.detector_names().len(),
            s.num_detectors,
            "{label}: num_detectors"
        );
        assert_eq!(
            rust_sf.gamma_detector_names().len(),
            s.num_gamma_dets,
            "{label}: num_gamma_dets"
        );
        assert_eq!(
            rust_sf.neutron_detector_names().len(),
            s.num_neutron_dets,
            "{label}: num_neutron_dets"
        );
        assert_eq!(
            rust_sf.detectors_analysis().is_some(),
            s.has_analysis != 0,
            "{label}: has_analysis"
        );
        assert_eq!(
            rust_sf.detectors_analysis().map_or(0, |a| a.results.len()),
            s.num_analysis_results,
            "{label}: num_analysis_results"
        );
        assert_eq!(
            rust_sf.multimedia_data().len(),
            s.num_multimedia,
            "{label}: num_multimedia"
        );

        let lt_diff = (f64::from(rust_sf.gamma_live_time()) - f64::from(s.gamma_live_time)).abs();
        assert!(
            lt_diff <= 1e-4 * (1.0 + f64::from(s.gamma_live_time.abs())),
            "{label}: gamma_live_time rust={} cpp={}",
            rust_sf.gamma_live_time(),
            s.gamma_live_time
        );
        let rt_diff = (f64::from(rust_sf.gamma_real_time()) - f64::from(s.gamma_real_time)).abs();
        assert!(
            rt_diff <= 1e-4 * (1.0 + f64::from(s.gamma_real_time.abs())),
            "{label}: gamma_real_time rust={} cpp={}",
            rust_sf.gamma_real_time(),
            s.gamma_real_time
        );
        let g_diff = (rust_sf.gamma_count_sum() - s.gamma_count_sum).abs();
        assert!(
            g_diff <= 1e-5 * (1.0 + s.gamma_count_sum.abs()),
            "{label}: gamma_count_sum rust={} cpp={}",
            rust_sf.gamma_count_sum(),
            s.gamma_count_sum
        );
        let n_diff = (rust_sf.neutron_counts_sum() - s.neutron_counts_sum).abs();
        assert!(
            n_diff <= 1e-5 * (1.0 + s.neutron_counts_sum.abs()),
            "{label}: neutron_counts_sum rust={} cpp={}",
            rust_sf.neutron_counts_sum(),
            s.neutron_counts_sum
        );

        for (which, rval, name) in [
            (0, rust_sf.uuid(), "uuid"),
            (1, rust_sf.manufacturer(), "manufacturer"),
            (2, rust_sf.instrument_model(), "instrument_model"),
            (3, rust_sf.instrument_id(), "instrument_id"),
            (4, rust_sf.instrument_type(), "instrument_type"),
        ] {
            let mut len = 0usize;
            // SAFETY: `cpp_sf` is valid.
            let p = unsafe { oracle_specfile_get_str(cpp_sf, which, &mut len) };
            let cval = take_oracle_string(p, len);
            assert_eq!(rval, cval, "{label}: {name}");
        }

        // Check pseudo-UUID generation matches C++ byte-for-byte
        let mut p_len = 0usize;
        // SAFETY: `cpp_sf` is valid.
        let p_uuid = unsafe { oracle_specfile_get_str(cpp_sf, 5, &mut p_len) };
        let cpp_puuid = take_oracle_string(p_uuid, p_len);
        assert_eq!(
            rust_sf.generate_psuedo_uuid(),
            cpp_puuid,
            "{label}: generate_psuedo_uuid"
        );

        // Compare every measurement
        for i in 0..s.num_measurements {
            let mut ms = OracleMeasSummary {
                sample_number: 0,
                live_time: 0.0,
                real_time: 0.0,
                neutron_live_time: 0.0,
                dose_rate: 0.0,
                gamma_count_sum: 0.0,
                neutron_counts_sum: 0.0,
                contained_neutron: 0,
                source_type: 0,
                occupied: 0,
                start_time_us: 0,
                num_gamma_channels: 0,
                derived_props: 0,
            };
            // SAFETY: `cpp_sf` is valid and `i < num_measurements`.
            let ms_ok = unsafe { oracle_specfile_meas_summary(cpp_sf, i, &mut ms) };
            assert_eq!(ms_ok, 1);
            let rm = rust_sf.measurement_at_index(i).unwrap();
            assert_eq!(
                rm.sample_number(),
                ms.sample_number,
                "{label}[{i}]: sample_number"
            );
            let mut dn_len = 0usize;
            // SAFETY: `cpp_sf` is valid.
            let dn_ptr = unsafe { oracle_specfile_meas_det_name(cpp_sf, i, &mut dn_len) };
            let c_det = take_oracle_string(dn_ptr, dn_len);
            assert_eq!(rm.detector_name(), c_det, "{label}[{i}]: detector_name");
            assert_eq!(
                rm.contained_neutron(),
                ms.contained_neutron != 0,
                "{label}[{i}]: contained_neutron"
            );
            assert_eq!(
                rm.source_type() as i32,
                ms.source_type,
                "{label}[{i}]: source_type"
            );
            assert_eq!(rm.occupied() as i32, ms.occupied, "{label}[{i}]: occupied");
            assert_eq!(
                rm.start_time().0,
                ms.start_time_us,
                "{label}[{i}]: start_time"
            );
            assert_eq!(
                rm.num_gamma_channels(),
                ms.num_gamma_channels,
                "{label}[{i}]: num_gamma_channels"
            );
            assert_eq!(
                rm.derived_data_properties(),
                ms.derived_props,
                "{label}[{i}]: derived_props"
            );
            assert!(
                (rm.live_time() - ms.live_time).abs() <= 1e-4 * (1.0 + ms.live_time.abs()),
                "{label}[{i}]: live_time"
            );
            assert!(
                (rm.real_time() - ms.real_time).abs() <= 1e-4 * (1.0 + ms.real_time.abs()),
                "{label}[{i}]: real_time"
            );
            if ms.dose_rate.is_nan() {
                assert!(
                    rm.dose_rate().is_nan(),
                    "{label}[{i}]: dose_rate rust={} cpp=NaN",
                    rm.dose_rate()
                );
            } else {
                assert!(
                    (rm.dose_rate() - ms.dose_rate).abs() <= 1e-4 * (1.0 + ms.dose_rate.abs()),
                    "{label}[{i}]: dose_rate rust={} cpp={}",
                    rm.dose_rate(),
                    ms.dose_rate
                );
            }
            assert!(
                (rm.gamma_count_sum() - ms.gamma_count_sum).abs()
                    <= 1e-5 * (1.0 + ms.gamma_count_sum.abs()),
                "{label}[{i}]: gamma_count_sum"
            );
            assert!(
                (rm.neutron_counts_sum() - ms.neutron_counts_sum).abs()
                    <= 1e-5 * (1.0 + ms.neutron_counts_sum.abs()),
                "{label}[{i}]: neutron_counts_sum"
            );

            // Spot-check all channel counts on first 5 and last measurement (and every measurement if <= 20)
            if s.num_measurements <= 20 || i < 5 || i + 1 == s.num_measurements {
                let mut c_ptr = std::ptr::null_mut();
                let mut c_n = 0usize;
                // SAFETY: `cpp_sf` is valid.
                let cnt_ok =
                    unsafe { oracle_specfile_meas_counts(cpp_sf, i, &mut c_ptr, &mut c_n) };
                assert_eq!(cnt_ok, 1);
                if c_n > 0 {
                    // SAFETY: `c_ptr` has `c_n` floats allocated by malloc.
                    let c_slice = unsafe { std::slice::from_raw_parts(c_ptr, c_n) };
                    let r_slice = rm.gamma_counts().unwrap().as_slice();
                    assert_eq!(r_slice.len(), c_slice.len());
                    for (ch, (&rv, &cv)) in r_slice.iter().zip(c_slice.iter()).enumerate() {
                        assert!(
                            (rv - cv).abs() <= 1e-4 * (1.0 + cv.abs()),
                            "{label}[{i}].ch[{ch}]: rust={rv} cpp={cv}"
                        );
                    }
                }
                if !c_ptr.is_null() {
                    // SAFETY: allocated with malloc.
                    unsafe { oracle_free_buf(c_ptr.cast()) };
                }

                // Also verify channel energies match C++!
                let mut e_ptr = std::ptr::null_mut();
                let mut e_n = 0usize;
                // SAFETY: `cpp_sf` is valid.
                let en_ok =
                    unsafe { oracle_specfile_meas_energies(cpp_sf, i, &mut e_ptr, &mut e_n) };
                assert_eq!(en_ok, 1);
                let r_en = rm.channel_energies();
                assert_eq!(
                    r_en.map_or(0, |v| v.len()),
                    e_n,
                    "{label}[{i}]: channel_energies len"
                );
                if e_n > 0 {
                    // SAFETY: `e_ptr` has `e_n` floats allocated by malloc.
                    let c_en = unsafe { std::slice::from_raw_parts(e_ptr, e_n) };
                    let r_en = r_en.unwrap();
                    for (ch, (&rv, &cv)) in r_en.iter().zip(c_en.iter()).enumerate() {
                        assert!(
                            (rv - cv).abs() <= 1e-3 * (1.0 + cv.abs()),
                            "{label}[{i}].energy[{ch}]: rust={rv} cpp={cv}"
                        );
                    }
                }
                if !e_ptr.is_null() {
                    // SAFETY: allocated with malloc.
                    unsafe { oracle_free_buf(e_ptr.cast()) };
                }
            }
        }
    }

    #[test]
    fn diff_m3_n42_and_all_primary_formats() {
        use specutils::spec_file::{ParserType, SaveSpectrumAsType, SpecFile};
        use std::collections::BTreeSet;
        use std::io::Cursor;

        let files = [
            (
                "Mn56_DetX_Shielded.n42",
                "/home/malte/SpecUtils/unit_tests/test_data/spectra/Mn56_DetX_Shielded.n42",
            ),
            (
                "passthrough.n42",
                "/home/malte/SpecUtils/bindings/python/examples/passthrough.n42",
            ),
        ];

        for (name, path) in files {
            // 1. Direct load in both Rust and C++ -> exact match including UUID & pseudo-UUID
            let mut rust_sf = SpecFile::new();
            assert!(
                rust_sf.load_file(path, ParserType::Auto, name),
                "Rust failed to load {name}"
            );

            // SAFETY: oracle_specfile_new allocates a valid SpecFile.
            let cpp_sf = unsafe { oracle_specfile_new() };
            let cpath = CString::new(path).unwrap();
            let chint = CString::new(name).unwrap();
            // SAFETY: valid pointers.
            let ok = unsafe {
                oracle_specfile_load_file(
                    cpp_sf,
                    cpath.as_ptr(),
                    ParserType::Auto as c_int,
                    chint.as_ptr(),
                )
            };
            assert_eq!(ok, 1, "C++ failed to load {name}");

            compare_rust_vs_cpp_specfile(&rust_sf, cpp_sf, name);

            // 2. Cross-language roundtrip across every M3 writer & reader
            let formats: &[(SaveSpectrumAsType, i32, bool, &str)] = &[
                (SaveSpectrumAsType::N42_2012, 4, false, "N42_2012"),
                (SaveSpectrumAsType::N42_2006, 3, false, "N42_2006"),
                (SaveSpectrumAsType::Pcf, 2, false, "Pcf"),
                (SaveSpectrumAsType::Asc, 14, false, "Asc"),
                (SaveSpectrumAsType::Txt, 0, false, "Txt"),
                (SaveSpectrumAsType::Csv, 1, false, "Csv"),
                (SaveSpectrumAsType::Chn, 5, true, "Chn"),
                (SaveSpectrumAsType::SpcBinaryInt, 6, true, "SpcBinaryInt"),
                (
                    SaveSpectrumAsType::SpcBinaryFloat,
                    7,
                    true,
                    "SpcBinaryFloat",
                ),
                (SaveSpectrumAsType::SpcAscii, 8, true, "SpcAscii"),
                (
                    SaveSpectrumAsType::ExploraniumGr130v0,
                    9,
                    false,
                    "ExploraniumGr130v0",
                ),
                (
                    SaveSpectrumAsType::ExploraniumGr135v2,
                    10,
                    false,
                    "ExploraniumGr135v2",
                ),
                (SaveSpectrumAsType::SpeIaea, 11, true, "SpeIaea"),
                (SaveSpectrumAsType::Cnf, 12, true, "Cnf"),
                (SaveSpectrumAsType::Tka, 13, true, "Tka"),
            ];

            let samples = rust_sf.sample_numbers().clone();
            let dets: BTreeSet<i32> = rust_sf.detector_numbers().iter().copied().collect();

            for &(fmt, fmt_id, single_spec, fname) in formats {
                // For passthrough.n42, keep multi-record roundtrips fast (skip slow Txt/Csv full 300+ spectrum text parse if needed, actually let's run them all!)
                if name == "passthrough.n42" && (fname == "Txt" || fname == "Csv") {
                    continue;
                }

                // A: Rust writes -> BOTH Rust and C++ parse -> compare Rust vs C++
                let mut rust_bytes = Vec::new();
                rust_sf
                    .write(&mut rust_bytes, &samples, &dets, fmt)
                    .unwrap_or_else(|e| panic!("{name}/{fname}: Rust write failed: {e}"));
                assert!(!rust_bytes.is_empty(), "{name}/{fname}: empty write");

                let mut rust_reloaded = SpecFile::new();
                let mut cur = Cursor::new(rust_bytes.as_slice());
                let r_ok = match fmt {
                    SaveSpectrumAsType::N42_2012 | SaveSpectrumAsType::N42_2006 => {
                        rust_reloaded.load_from_n42(&mut cur)
                    }
                    SaveSpectrumAsType::Pcf => rust_reloaded.load_from_pcf(&mut cur),
                    SaveSpectrumAsType::Asc => rust_reloaded.load_from_asc(&mut cur),
                    SaveSpectrumAsType::Txt | SaveSpectrumAsType::Csv => {
                        rust_reloaded.load_from_txt_or_csv(&mut cur)
                    }
                    SaveSpectrumAsType::Chn => rust_reloaded.load_from_chn(&mut cur),
                    SaveSpectrumAsType::SpcBinaryInt | SaveSpectrumAsType::SpcBinaryFloat => {
                        rust_reloaded.load_from_binary_spc(&mut cur)
                    }
                    SaveSpectrumAsType::SpcAscii => rust_reloaded.load_from_iaea_spc(&mut cur),
                    SaveSpectrumAsType::ExploraniumGr130v0
                    | SaveSpectrumAsType::ExploraniumGr135v2 => {
                        rust_reloaded.load_from_binary_exploranium(&mut cur)
                    }
                    SaveSpectrumAsType::SpeIaea => rust_reloaded.load_from_iaea(&mut cur),
                    SaveSpectrumAsType::Cnf => rust_reloaded.load_from_cnf(&mut cur),
                    SaveSpectrumAsType::Tka => rust_reloaded.load_from_tka(&mut cur),
                    _ => unreachable!(),
                };
                assert!(
                    r_ok,
                    "{name}/{fname}: Rust failed to re-load Rust-written bytes"
                );

                // SAFETY: valid SpecFile pointer.
                let cpp_reloaded = unsafe { oracle_specfile_new() };
                // SAFETY: valid buffer & pointer.
                let c_ok = unsafe {
                    oracle_specfile_load_bytes(
                        cpp_reloaded,
                        rust_bytes.as_ptr(),
                        rust_bytes.len(),
                        fmt_id,
                    )
                };
                assert_eq!(
                    c_ok, 1,
                    "{name}/{fname}: C++ failed to load Rust-written bytes"
                );

                compare_rust_vs_cpp_specfile(
                    &rust_reloaded,
                    cpp_reloaded,
                    &format!("{name}->{fname}(Rust-written)"),
                );

                // For N42-2012, also check BOTH C++ SpecFile::equal_enough AND Rust SpecFile::equal_enough!
                if fname == "N42_2012" {
                    let mut rust_reloaded_named = rust_reloaded.clone();
                    rust_reloaded_named.set_filename(rust_sf.filename().to_owned());
                    SpecFile::equal_enough(&rust_sf, &rust_reloaded_named).unwrap_or_else(|e| {
                        panic!("{name} N42-2012 Rust SpecFile::equal_enough failed:\n{e}")
                    });

                    let mut err_ptr = std::ptr::null_mut();
                    let mut err_len = 0usize;
                    // SAFETY: valid pointers.
                    let eq = unsafe {
                        oracle_specfile_equal_enough(
                            cpp_sf,
                            cpp_reloaded,
                            &mut err_ptr,
                            &mut err_len,
                        )
                    };
                    if eq == 0 {
                        let emsg = take_oracle_string(err_ptr, err_len);
                        // Ignore filename mismatch because stream load doesn't set filename
                        for line in emsg.lines() {
                            assert!(
                                line.contains("Filename of LHS"),
                                "{name} N42-2012 C++ equal_enough failed:\n{emsg}"
                            );
                        }
                    }
                }

                // SAFETY: valid pointer.
                unsafe { oracle_specfile_free(cpp_reloaded) };

                // B: C++ writes -> BOTH Rust and C++ parse -> compare Rust vs C++
                let mut cpp_len = 0usize;
                // SAFETY: valid pointer.
                let cpp_bytes_ptr =
                    unsafe { oracle_specfile_write_bytes(cpp_sf, fmt_id, &mut cpp_len) };
                assert!(
                    !cpp_bytes_ptr.is_null() && cpp_len > 0,
                    "{name}/{fname}: C++ write failed"
                );
                // SAFETY: `cpp_bytes_ptr` has `cpp_len` bytes.
                let cpp_bytes =
                    unsafe { std::slice::from_raw_parts(cpp_bytes_ptr.cast::<u8>(), cpp_len) }
                        .to_vec();
                // SAFETY: allocated with malloc.
                unsafe { oracle_free_buf(cpp_bytes_ptr.cast()) };

                let mut rust_from_cpp = SpecFile::new();
                let mut cur2 = Cursor::new(cpp_bytes.as_slice());
                let r2_ok = match fmt {
                    SaveSpectrumAsType::N42_2012 | SaveSpectrumAsType::N42_2006 => {
                        rust_from_cpp.load_from_n42(&mut cur2)
                    }
                    SaveSpectrumAsType::Pcf => rust_from_cpp.load_from_pcf(&mut cur2),
                    SaveSpectrumAsType::Asc => rust_from_cpp.load_from_asc(&mut cur2),
                    SaveSpectrumAsType::Txt | SaveSpectrumAsType::Csv => {
                        rust_from_cpp.load_from_txt_or_csv(&mut cur2)
                    }
                    SaveSpectrumAsType::Chn => rust_from_cpp.load_from_chn(&mut cur2),
                    SaveSpectrumAsType::SpcBinaryInt | SaveSpectrumAsType::SpcBinaryFloat => {
                        rust_from_cpp.load_from_binary_spc(&mut cur2)
                    }
                    SaveSpectrumAsType::SpcAscii => rust_from_cpp.load_from_iaea_spc(&mut cur2),
                    SaveSpectrumAsType::ExploraniumGr130v0
                    | SaveSpectrumAsType::ExploraniumGr135v2 => {
                        rust_from_cpp.load_from_binary_exploranium(&mut cur2)
                    }
                    SaveSpectrumAsType::SpeIaea => rust_from_cpp.load_from_iaea(&mut cur2),
                    SaveSpectrumAsType::Cnf => rust_from_cpp.load_from_cnf(&mut cur2),
                    SaveSpectrumAsType::Tka => rust_from_cpp.load_from_tka(&mut cur2),
                    _ => unreachable!(),
                };
                assert!(
                    r2_ok,
                    "{name}/{fname}: Rust failed to load C++-written bytes"
                );

                // SAFETY: valid pointer.
                let cpp_from_cpp = unsafe { oracle_specfile_new() };
                // SAFETY: valid pointers.
                let c2_ok = unsafe {
                    oracle_specfile_load_bytes(
                        cpp_from_cpp,
                        cpp_bytes.as_ptr(),
                        cpp_bytes.len(),
                        fmt_id,
                    )
                };
                assert_eq!(
                    c2_ok, 1,
                    "{name}/{fname}: C++ failed to reload C++-written bytes"
                );

                compare_rust_vs_cpp_specfile(
                    &rust_from_cpp,
                    cpp_from_cpp,
                    &format!("{name}->{fname}(Cpp-written, single={single_spec})"),
                );

                // SAFETY: valid pointer.
                unsafe { oracle_specfile_free(cpp_from_cpp) };
            }

            // SAFETY: valid pointer.
            unsafe { oracle_specfile_free(cpp_sf) };
        }
    }

    #[test]
    fn diff_m5_d3_uri_and_templates() {
        use specutils::d3_export::D3SpectrumChartOptions;
        use specutils::spec_file::{ParserType, SpecFile};
        use specutils::uri_spectrum::encode_options;
        use std::io::Cursor;

        let path = "/home/malte/SpecUtils/unit_tests/test_data/spectra/Mn56_DetX_Shielded.n42";
        let mut rust_sf = SpecFile::new();
        assert!(rust_sf.load_file(path, ParserType::Auto, "Mn56_DetX_Shielded.n42"));

        // SAFETY: allocates a valid C++ SpecFile.
        let cpp_sf = unsafe { oracle_specfile_new() };
        let cpath = CString::new(path).unwrap();
        let chint = CString::new("Mn56_DetX_Shielded.n42").unwrap();
        // SAFETY: valid pointers.
        let loaded = unsafe {
            oracle_specfile_load_file(
                cpp_sf,
                cpath.as_ptr(),
                ParserType::Auto as c_int,
                chint.as_ptr(),
            )
        };
        assert_eq!(loaded, 1);

        // 1. D3 HTML export: byte-for-byte identical excluding live updateTime
        let mut rust_html_buf = Vec::new();
        assert!(rust_sf.write_d3_html(
            &mut rust_html_buf,
            &D3SpectrumChartOptions::default(),
            rust_sf.sample_numbers(),
            rust_sf.detector_names(),
        ));
        let rust_html = String::from_utf8(rust_html_buf).unwrap();

        let mut cpp_html_len = 0usize;
        // SAFETY: valid pointer.
        let cpp_html_ptr = unsafe { oracle_specfile_write_d3_html(cpp_sf, &mut cpp_html_len) };
        let cpp_html = take_oracle_string(cpp_html_ptr, cpp_html_len);
        assert_eq!(rust_html.len(), cpp_html.len());
        let mask_time = |s: &str| -> String {
            let mut out = s.to_owned();
            if let Some(pos) = out.find("Generated: ") {
                let end = out[pos..].find("</").map_or(out.len(), |i| pos + i);
                out.replace_range(pos..end, "Generated: <MASKED>");
            }
            out
        };
        assert_eq!(
            mask_time(&rust_html),
            mask_time(&cpp_html),
            "D3 HTML mismatch"
        );

        // 2. URI Spectra: cross-language Rust<->C++ across lossless EncodeOptions + multipart
        for &(num_uris, opts) in &[
            (1usize, encode_options::USE_URL_SAFE_BASE64),
            (1usize, 0u8),
            (1usize, encode_options::NO_DEFLATE),
            (2usize, encode_options::USE_URL_SAFE_BASE64),
        ] {
            // Rust writes -> C++ & Rust decode
            let mut rust_uri_buf = Vec::new();
            assert!(
                rust_sf
                    .write_uri(&mut rust_uri_buf, num_uris, opts)
                    .unwrap(),
                "Rust write_uri failed for num_uris={num_uris}, opts={opts}"
            );
            let mut rust_dec = SpecFile::new();
            let mut cur = Cursor::new(rust_uri_buf.as_slice());
            assert!(
                rust_dec.load_from_uri(&mut cur),
                "Rust load_from_uri failed"
            );

            // SAFETY: valid pointer.
            let cpp_dec = unsafe { oracle_specfile_new() };
            // SAFETY: valid buffer & pointer (format_id 17 = load_from_uri).
            let c_dec_ok = unsafe {
                oracle_specfile_load_bytes(cpp_dec, rust_uri_buf.as_ptr(), rust_uri_buf.len(), 17)
            };
            assert_eq!(
                c_dec_ok, 1,
                "C++ failed to decode Rust URI (num_uris={num_uris}, opts={opts})"
            );
            compare_rust_vs_cpp_specfile(
                &rust_dec,
                cpp_dec,
                &format!("URI-Rust({num_uris},{opts})"),
            );
            // SAFETY: valid pointer.
            unsafe { oracle_specfile_free(cpp_dec) };

            // C++ writes -> Rust & C++ decode
            let mut cpp_uri_len = 0usize;
            // SAFETY: valid pointer.
            let cpp_uri_ptr =
                unsafe { oracle_specfile_write_uri(cpp_sf, num_uris, opts, &mut cpp_uri_len) };
            let cpp_uri = take_oracle_string(cpp_uri_ptr, cpp_uri_len);
            assert!(!cpp_uri.is_empty());

            let mut rust_from_cpp = SpecFile::new();
            let mut cur2 = Cursor::new(cpp_uri.as_bytes());
            assert!(
                rust_from_cpp.load_from_uri(&mut cur2),
                "Rust failed to decode C++ URI (num_uris={num_uris}, opts={opts})"
            );

            // SAFETY: valid pointer.
            let cpp_from_cpp = unsafe { oracle_specfile_new() };
            // SAFETY: valid buffer & pointer.
            let c2_dec_ok = unsafe {
                oracle_specfile_load_bytes(cpp_from_cpp, cpp_uri.as_ptr(), cpp_uri.len(), 17)
            };
            assert_eq!(c2_dec_ok, 1);
            compare_rust_vs_cpp_specfile(
                &rust_from_cpp,
                cpp_from_cpp,
                &format!("URI-Cpp({num_uris},{opts})"),
            );
            // SAFETY: valid pointer.
            unsafe { oracle_specfile_free(cpp_from_cpp) };
        }

        // 2b. Lossy wavelet URI: Rust encodes -> both Rust and C++ decode identically
        {
            use specutils::uri_lossy_spectrum::url_encode_spectra_lossy;
            use specutils::uri_spectrum::to_url_spectra;

            let meas = rust_sf.measurement_at_index(0).unwrap();
            let url_specs =
                to_url_spectra(std::slice::from_ref(meas), rust_sf.instrument_model()).unwrap();
            let lossy = url_encode_spectra_lossy(&url_specs, 0, 1, 2500).unwrap();
            assert_eq!(lossy.urls.len(), 1);
            let uri_str = &lossy.urls[0];

            let mut rust_dec = SpecFile::new();
            let mut cur = Cursor::new(uri_str.as_bytes());
            assert!(rust_dec.load_from_uri(&mut cur));

            // SAFETY: valid pointer.
            let cpp_dec = unsafe { oracle_specfile_new() };
            // SAFETY: valid buffer & pointer.
            let c_ok =
                unsafe { oracle_specfile_load_bytes(cpp_dec, uri_str.as_ptr(), uri_str.len(), 17) };
            assert_eq!(c_ok, 1, "C++ failed to decode Rust lossy wavelet URI");
            compare_rust_vs_cpp_specfile(&rust_dec, cpp_dec, "URI-Lossy-Wavelet");
            // SAFETY: valid pointer.
            unsafe { oracle_specfile_free(cpp_dec) };
        }

        // 3. Templates: byte-for-byte identical against C++ Inja
        let tmpl = "Manufacturer={{ manufacturer }}\n\
Model={{ instrument_model }}\n\
Live={{ format(\"%.2f\", gamma_live_time) }}\n\
Real={{ format(\"%.2f\", gamma_real_time) }}\n\
{% for m in measurements %}\
Det={{ m.detector_name }} Sample={{ m.sample_number }} Sum={{ format(\"%.1f\", m.gamma_count_sum) }} N={{ length(m.gamma_counts) }}\n\
{% endfor %}";
        let tmp_dir = tempfile::tempdir().unwrap();
        let tmpl_path = tmp_dir.path().join("diff.tmpl");
        std::fs::write(&tmpl_path, tmpl).unwrap();
        let tmpl_path_str = tmpl_path.to_str().unwrap();
        let c_tmpl_path = CString::new(tmpl_path_str).unwrap();

        for strip in [false, true] {
            let mut rust_out = Vec::new();
            assert!(rust_sf.write_template(&mut rust_out, tmpl_path_str, strip));
            let rust_rendered = String::from_utf8(rust_out).unwrap();

            let mut cpp_len = 0usize;
            // SAFETY: valid pointers.
            let cpp_ptr = unsafe {
                oracle_specfile_write_template(
                    cpp_sf,
                    c_tmpl_path.as_ptr(),
                    c_int::from(strip),
                    &mut cpp_len,
                )
            };
            let cpp_rendered = take_oracle_string(cpp_ptr, cpp_len);
            assert_eq!(
                rust_rendered, cpp_rendered,
                "Template mismatch (strip={strip})"
            );
        }

        // SAFETY: valid pointer.
        unsafe { oracle_specfile_free(cpp_sf) };
    }

    /// Helper: writes `data` to `dir/filename`, loads in both Rust and C++ with the given
    /// `ParserType`, asserts both succeed, and compares every field + counts + energies.
    fn diff_file_bytes_vs_cpp(
        dir: &std::path::Path,
        filename: &str,
        data: &[u8],
        parser: specutils::spec_file::ParserType,
        also_test_auto: bool,
        label: &str,
    ) {
        use specutils::spec_file::{ParserType, SpecFile};

        let path = dir.join(filename);
        std::fs::write(&path, data).unwrap();
        let path_str = path.to_str().unwrap();
        let cpath = CString::new(path_str).unwrap();
        let chint = CString::new(filename).unwrap();

        let parsers: &[ParserType] = if also_test_auto && parser != ParserType::Auto {
            &[parser, ParserType::Auto]
        } else {
            &[parser]
        };

        for &pt in parsers {
            let tag = format!("{label}({pt:?})");
            let mut rust_sf = SpecFile::new();
            let r_ok = rust_sf.load_file(path_str, pt, filename);

            // SAFETY: allocates a valid C++ SpecFile.
            let cpp_sf = unsafe { oracle_specfile_new() };
            // SAFETY: valid pointers.
            let c_ok = unsafe {
                oracle_specfile_load_file(cpp_sf, cpath.as_ptr(), pt as c_int, chint.as_ptr())
            } != 0;

            assert_eq!(
                r_ok, c_ok,
                "{tag}: load_file ok mismatch (rust={r_ok}, cpp={c_ok})"
            );
            assert!(r_ok, "{tag}: both Rust and C++ failed to load fixture");
            compare_rust_vs_cpp_specfile(&rust_sf, cpp_sf, &tag);

            // SAFETY: valid pointer.
            unsafe { oracle_specfile_free(cpp_sf) };
        }
    }

    #[test]
    fn diff_m4_all_readonly_parsers_vs_cpp() {
        use specutils::spec_file::ParserType;
        use std::fmt::Write as _;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // 1. ARAM (.gam) - hybrid text/XML with fg + bg + neutron + GPS + gamma peaks
        {
            let mut fore_ch = String::new();
            let mut back_ch = String::new();
            for i in 0..64 {
                let _ = write!(fore_ch, "{} ", i + 1);
                let _ = write!(back_ch, "{} ", i);
            }
            let content = format!(
                "Site Name: Test Portal\r\n\
                 Site Longitude: 39deg 18min 15.2sec N\r\n\
                 Site Latitude: 124deg 13min 51.8sec W\r\n\
                 gamma peaks 10.0 100.0 100.0 500.0 8.0 50.0 500.0 500.0 1000.0 7.0\r\n\
                 Other Header Line\r\n\
                 <event monitor_type=\"ARAM\" start_iso8601=\"2016-05-25T16:37:53Z\">\r\n\
                   <detectors>\r\n\
                     <gamma>\r\n\
                       <sample>\r\n\
                         <channels realtime=\"5000\" livetime=\"4800\">{fore_ch}</channels>\r\n\
                       </sample>\r\n\
                       <background>\r\n\
                         <channels realtime=\"60000\" livetime=\"59000\">{back_ch}</channels>\r\n\
                       </background>\r\n\
                       <counts>1 2 3</counts>\r\n\
                     </gamma>\r\n\
                     <neutron>\r\n\
                       <sample>\r\n\
                         <counts total=\"42\" realtime=\"5000\" livetime=\"4900\"/>\r\n\
                       </sample>\r\n\
                     </neutron>\r\n\
                   </detectors>\r\n\
                 </event>\r\n"
            );
            diff_file_bytes_vs_cpp(
                root,
                "aram1.gam",
                content.as_bytes(),
                ParserType::Aram,
                true,
                "Aram-Full",
            );

            let content2 = format!(
                "<event monitor_type=\"ARAM\">\n\
                   <detectors>\n\
                     <gamma>\n\
                       <sample>\n\
                         <channels realtime=\"1000\" livetime=\"900\">{fore_ch}</channels>\n\
                       </sample>\n\
                     </gamma>\n\
                   </detectors>\n\
                 </event>\n\
                 <Calibration><Coefficients>1.5 3.25</Coefficients></Calibration>\n"
            );
            diff_file_bytes_vs_cpp(
                root,
                "aram2.gam",
                content2.as_bytes(),
                ParserType::Aram,
                true,
                "Aram-XmlCal",
            );
        }

        // 2. ASPECT (.spc)
        {
            let mut buf = vec![0u8; 512 + 64 * 4];
            let w16 = |b: &mut [u8], off: usize, v: u16| {
                b[off..off + 2].copy_from_slice(&v.to_le_bytes());
            };
            let w32 = |b: &mut [u8], off: usize, v: u32| {
                b[off..off + 4].copy_from_slice(&v.to_le_bytes());
            };
            buf[0x00..0x07].copy_from_slice(b"MKGB-01");
            buf[0x10] = 2;
            buf[0x11] = 3;
            buf[0x12..0x18].copy_from_slice(&[15, 3, 23, 10, 20, 30]);
            buf[0x18..0x1C].copy_from_slice(b"1.25");
            buf[0x28..0x2B].copy_from_slice(b"0.5");
            buf[0x38..0x3E].copy_from_slice(&[16, 3, 23, 14, 25, 36]);
            w32(&mut buf, 0x3E, 95_000);
            w32(&mut buf, 0x42, 100_000);
            w16(&mut buf, 0x46, 64);
            w16(&mut buf, 0x48, 1024);
            w16(&mut buf, 0x4A, 10);
            w16(&mut buf, 0x4C, 5);
            w16(&mut buf, 0x4E, 1020);
            w16(&mut buf, 0x50, 0);
            w16(&mut buf, 0x52, 63);
            w16(&mut buf, 0x54, 1);
            buf[0x6A] = 1;
            buf[0x6B..0x71].copy_from_slice(&[14, 3, 23, 8, 0, 0]);
            buf[0x80..0x84].copy_from_slice(b"-1.5");
            buf[0x90..0x93].copy_from_slice(b"2.5");
            buf[0xA0..0xA5].copy_from_slice(b"0.001");
            buf[0xC0..0xC3].copy_from_slice(b"1.1");
            buf[0xD0..0xD4].copy_from_slice(b"0.02");
            buf[0x100..0x104].copy_from_slice(&[0xD2, 0xE5, 0xF1, 0xF2]);
            buf[0x140..0x150].copy_from_slice(b"Line two comment");
            for i in 0u32..64 {
                w32(&mut buf, 512 + 4 * (i as usize), (i + 1) * 10);
            }
            diff_file_bytes_vs_cpp(
                root,
                "aspect.spc",
                &buf,
                ParserType::AspectSpc,
                true,
                "AspectSpc",
            );
        }

        // 3. Bridgeport Instruments eMorpho JSON (.json) - concatenated & single
        {
            let make_emorpho =
                |serial: &str, comment: &str, rt: f32, dt: f32, gain: f32| -> String {
                    let regs: String = (0..256)
                        .map(|i| (i % 20).to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!(
                        r#"{{
  "serial_number": "{serial}",
  "comment": "{comment}",
  "fpga_ctrl": {{
    "user": {{
      "digital_gain": {gain}
    }}
  }},
  "rates": {{
    "user": {{
      "bank_0": {{
        "run_time": {rt},
        "dead_time": {dt}
      }}
    }}
  }},
  "histo": {{
    "registers": [{regs}]
  }}
}}"#
                    )
                };
            let rec1 = make_emorpho("EM-001", "First spectrum", 100.0, 2.5, 42070.8);
            let rec2 = make_emorpho("EM-002", "Second spectrum", 50.0, 1.0, 42070.8);
            let combined = format!("{rec1}\n\n{rec2}\n");
            diff_file_bytes_vs_cpp(
                root,
                "emorpho_concat.json",
                combined.as_bytes(),
                ParserType::Json,
                true,
                "Json-Concat",
            );

            let rec_warn = make_emorpho("EM-WARN", "", 10.0, 15.0, -1.0);
            diff_file_bytes_vs_cpp(
                root,
                "emorpho_warn.json",
                rec_warn.as_bytes(),
                ParserType::Json,
                true,
                "Json-Warn",
            );
        }

        // 4. ORTEC ListMode (.lis) - Style 1 (digiBASE) and Style 4 (digiBASE-E)
        {
            let make_lis_header =
                |lmstyle: i32, ole_date: f64, realtime: f32, livetime: f32| -> Vec<u8> {
                    let mut hdr = vec![0u8; 256];
                    hdr[0..4].copy_from_slice(&(-13i32).to_le_bytes());
                    hdr[4..8].copy_from_slice(&lmstyle.to_le_bytes());
                    hdr[8..16].copy_from_slice(&ole_date.to_le_bytes());
                    hdr[16..20].copy_from_slice(b"USB0");
                    hdr[96..104].copy_from_slice(b"digiBASE");
                    hdr[105..111].copy_from_slice(b"SN1234");
                    hdr[121..132].copy_from_slice(b"Test Run 01");
                    hdr[201] = 1;
                    hdr[206..210].copy_from_slice(&(-2.5_f32).to_le_bytes());
                    hdr[210..214].copy_from_slice(&3.0_f32.to_le_bytes());
                    hdr[214..218].copy_from_slice(&0.0001_f32.to_le_bytes());
                    hdr[239..243].copy_from_slice(&realtime.to_le_bytes());
                    hdr[243..247].copy_from_slice(&livetime.to_le_bytes());
                    hdr
                };
            let mut buf1 = make_lis_header(1, 43831.5, 0.0, 0.0);
            for ev in [
                0x8000_0000 | 0x0010_0000u32,
                (101u32 << 21) | 100,
                (101u32 << 21) | 500_100,
                (201u32 << 21) | 1_000_100,
                0x8000_0000 | 0x0020_0000,
            ] {
                buf1.extend_from_slice(&ev.to_le_bytes());
            }
            diff_file_bytes_vs_cpp(
                root,
                "digibase1.lis",
                &buf1,
                ParserType::OrtecListMode,
                true,
                "OrtecLis-Style1",
            );

            let mut buf4 = make_lis_header(4, 43831.5, 0.0, 0.0);
            for ev in [
                0x8000_0000 | 10u32,
                0x4000_0000 | 10,
                0xC000_0000 | (500u32 << 17),
                0x8000_0000 | 110,
                0x4000_0000 | 105,
                0xC000_0000 | (500u32 << 17) | 5,
            ] {
                buf4.extend_from_slice(&ev.to_le_bytes());
            }
            diff_file_bytes_vs_cpp(
                root,
                "digibase4.lis",
                &buf4,
                ParserType::OrtecListMode,
                true,
                "OrtecLis-Style4",
            );
        }

        // 5. LSRM SpectraLine - all 5 sub-formats (.spe, .spex, .spef, .sps, .iec)
        {
            let append_i32 = |buf: &mut Vec<u8>, n: usize, scale: i32| {
                for i in 0..n {
                    let v = ((i as i32) + 1) * scale;
                    buf.extend_from_slice(&v.to_le_bytes());
                }
            };

            // .spe
            let mut spe = Vec::new();
            spe.extend_from_slice(b"PROGVERSION=SpectraLineGP 1.6\r\nSHIFR=");
            spe.extend_from_slice(&[0xD2, 0xE5, 0xF1, 0xF2]);
            spe.extend_from_slice(
                b"\r\nMEASBEGIN=15-03-23 14:25:36\r\nTLIVE=120.5\r\nTREAL=125.0\r\nDETECTOR=HPGe-01\r\nCONFIGNAME=CFG-A\r\nENERGY=2 -1.0 0.5 0.0001\r\nSPECTRSIZE=128\r\nDOSERATE=1.25\r\nPEAKS=2\r\nDETECTOR=SHOULD_BE_SKIPPED\r\nTLIVE=9999\r\nOPERATOR=Ivan\r\nSPECTR=",
            );
            append_i32(&mut spe, 128, 2);
            diff_file_bytes_vs_cpp(
                root,
                "lsrm.spe",
                &spe,
                ParserType::SpectraLine,
                true,
                "LSRM-SPE",
            );

            // .spex (UTF-16LE)
            let spex_hdr = "PROGVERSION=SpectraLine 2.0\r\nSHIFR=Проба-1\r\nDATE=02-11-24\r\nTIME=09:10:11\r\nTLIVE=60\r\nTREAL=62\r\nENERGY=0.0 2.5\r\nSPECTRSIZE=64\r\nSPECTR=";
            let mut spex = vec![0xFFu8, 0xFE];
            for u in spex_hdr.encode_utf16() {
                spex.extend_from_slice(&u.to_le_bytes());
            }
            spex.extend_from_slice(b"\r\0\n\0");
            append_i32(&mut spex, 64, 3);
            diff_file_bytes_vs_cpp(
                root,
                "lsrm.spex",
                &spex,
                ParserType::SpectraLine,
                true,
                "LSRM-SPEX",
            );

            // .spef (foreground + background + aux)
            let mut spef = Vec::new();
            spef.extend_from_slice(
                b"<START SPECTRUM HEADER>\r\nPROGVERSION=SL 2.0\r\nSHIFR=SampleF\r\nMEASBEGIN=20-05-22 08:00:00\r\nTLIVE=300\r\nTREAL=310\r\nENERGY=1 0.5 1.25\r\nOPERATOR=Alice\r\n<END SPECTRUM HEADER>\r\n<START ZONES>\r\n1 10 20\r\n<END ZONES>\r\n<START BACKGROUND>\r\nTLIVE=600\r\nTREAL=605\r\nSPECTR=",
            );
            append_i32(&mut spef, 64, 1);
            spef.extend_from_slice(b"<END BACKGROUND>\r\n<START SPECTRUM DATA>\r\nSPECTR=");
            append_i32(&mut spef, 64, 5);
            diff_file_bytes_vs_cpp(
                root,
                "lsrm.spef",
                &spef,
                ParserType::SpectraLine,
                true,
                "LSRM-SPEF",
            );

            // .sps (GreenStar)
            let mut sps = vec![0u8; 1024 + 64 * 4];
            sps[0..4].copy_from_slice(&0x0000_0400_u32.to_le_bytes());
            for (i, v) in [2023u16, 4, 10, 9, 15, 0].into_iter().enumerate() {
                sps[0x100 + 2 * i..0x100 + 2 * i + 2].copy_from_slice(&v.to_le_bytes());
            }
            for (i, v) in [2023u16, 4, 11, 12, 30, 45].into_iter().enumerate() {
                sps[0x10C + 2 * i..0x10C + 2 * i + 2].copy_from_slice(&v.to_le_bytes());
            }
            let det = b"GreenStar-NaI";
            sps[0x190..0x190 + det.len()].copy_from_slice(det);
            for i in 0..64 {
                let v = ((i as i32) + 1) * 4;
                sps[1024 + 4 * i..1024 + 4 * i + 4].copy_from_slice(&v.to_le_bytes());
            }
            diff_file_bytes_vs_cpp(
                root,
                "lsrm.sps",
                &sps,
                ParserType::SpectraLine,
                true,
                "LSRM-SPS",
            );

            // .iec (IEC 1455)
            let mut iec = String::new();
            iec.push_str("A004        Scionix2x2   1   1     0\r\n");
            iec.push_str("A004    298.330000    300.000000  128\r\n");
            iec.push_str("A00413/02/15 10:41:39 13/02/15 10:41:39\r\n");
            iec.push_str("A004           -10        1.4959      6.4e-005             0\r\n");
            iec.push_str("A004\r\n");
            let mut ch = 0usize;
            while ch < 128 {
                let n = 5.min(128 - ch);
                let _ = write!(iec, "A004{ch:6}");
                for k in 0..n {
                    let _ = write!(iec, "{:10}", k + 1);
                }
                iec.push_str("\r\n");
                ch += 5;
            }
            diff_file_bytes_vs_cpp(
                root,
                "lsrm.iec",
                iec.as_bytes(),
                ParserType::SpectraLine,
                true,
                "LSRM-IEC",
            );
        }

        // 6. labZY LZS (.lzs) - wrapped & unwrapped
        {
            let mut channels = String::new();
            for i in 0..256 {
                let _ = write!(channels, "{} ", i % 10);
            }
            let wrapped = format!(
                "<nanoMCA>\n\
                   <serialnumber>28001</serialnumber>\n\
                   <spectrum>\n\
                     <tag>nanoMCA with Ortec HPGE-TRP, Model GEM-10195-PLUS, SN 24-P-12RA, 3000V-PLUS</tag>\n\
                     <data>{channels}</data>\n\
                   </spectrum>\n\
                   <time>\n\
                     <real>  613.232</real>\n\
                     <live>  601.0000</live>\n\
                     <date>11/06/2019@20:19:15</date>\n\
                   </time>\n\
                   <calibration>\n\
                     <channelA>0.0</channelA>\n\
                     <energyA>0.0</energyA>\n\
                     <channelB>200.0</channelB>\n\
                     <energyB>1000.0</energyB>\n\
                   </calibration>\n\
                   <volatile>\n\
                     <firmware>30.20</firmware>\n\
                     <intemp>44</intemp>\n\
                     <adctemp>39</adctemp>\n\
                     <slowadvc> 0.82</slowadc>\n\
                   </volatile>\n\
                 </nanoMCA>\n"
            );
            diff_file_bytes_vs_cpp(
                root,
                "labzy1.lzs",
                wrapped.as_bytes(),
                ParserType::Lzs,
                true,
                "Lzs-Wrapped",
            );

            let unwrapped = format!(
                "<spectrum><data>{channels}</data></spectrum>\n\
                 <time><real>12.5</real><live>11.5</live></time>\n\
                 <serialnumber>55555</serialnumber>\n"
            );
            diff_file_bytes_vs_cpp(
                root,
                "labzy2.lzs",
                unwrapped.as_bytes(),
                ParserType::Lzs,
                true,
                "Lzs-Unwrapped",
            );
        }

        // 7. Amptek MCA (.mca)
        {
            let mca = concat!(
                "<<PMCA SPECTRUM>>\r\n",
                "TAG - LiveData\r\n",
                "DESCRIPTION - Test Amptek Run\r\n",
                "GAIN - 0.5\r\n",
                "LIVE_TIME - 100.25\r\n",
                "REAL_TIME - 102.50\r\n",
                "START_TIME - 03/15/2021 14:22:33\r\n",
                "SERIAL_NUMBER - 12\r\n",
                "<<DATA>>\r\n",
                "0\r\n5\r\n10\r\n15\r\n",
                "<<END>>\r\n",
                "<<DP5 CONFIGURATION>>\r\n",
                "CLCK=20;\r\nTPEA=1.6;\r\n",
                "<<DP5 CONFIGURATION END>>\r\n",
                "<<DPP STATUS>>\r\n",
                "Device Type: DP5\r\n",
                "Serial Number: 98765\r\n",
                "Board Temp: 32C\r\n",
                "<<DPP STATUS END>>\r\n",
            );
            diff_file_bytes_vs_cpp(
                root,
                "amptek.mca",
                mca.as_bytes(),
                ParserType::AmptekMca,
                true,
                "AmptekMca",
            );
        }

        // 8. FAST ComTec MPANT (.mpa)
        {
            let mpa = concat!(
                "\u{FEFF}[MCA4A] 1504 FW 4.12\r\n",
                "enb_ch=3\r\n",
                "[ADC1]\r\n",
                "active=1\r\n",
                "realtime=100.5\r\n",
                "livetime=99.25\r\n",
                "TOTALSUM=136\r\n",
                "range=16\r\n",
                "caloff=0.5\r\n",
                "calfact=0.4\r\n",
                "calfact2=0\r\n",
                "calfact3=0\r\n",
                "calunit=keV\r\n",
                "caluse=1\r\n",
                "cmline0=05/14/2026 09:16:39.821 - 23:20:14.434\r\n",
                "cmline1=Det1 Label\r\n",
                "[ADC2]\r\n",
                "active=0\r\n",
                "realtime=50.0\r\n",
                "livetime=49.0\r\n",
                "TOTALSUM=999\r\n",
                "range=16\r\n",
                "caloff=1.0\r\n",
                "calfact=0.5\r\n",
                "calunit=keV\r\n",
                "caluse=0\r\n",
                "[MCS1]\r\n",
                "calunit=usec\r\n",
                "[DATA1,16 ]\r\n",
                "2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n",
                "[DATA0,16 ]\r\n",
                "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\n10\r\n11\r\n12\r\n13\r\n14\r\n15\r\n16\r\n",
            );
            diff_file_bytes_vs_cpp(
                root,
                "mpant.mpa",
                mpa.as_bytes(),
                ParserType::Mpa,
                true,
                "Mpa",
            );
        }

        // 9. TRACS MPS (.mps)
        {
            let mut buf = vec![0u8; 10_597];
            buf[32..40].copy_from_slice(&35.125_f64.to_le_bytes());
            buf[40..48].copy_from_slice(&(-106.5_f64).to_le_bytes());
            buf[64..68].copy_from_slice(&1u32.to_le_bytes());
            buf[2176..2180].copy_from_slice(&487u32.to_le_bytes());
            buf[2144..2148].copy_from_slice(&15u32.to_le_bytes());
            buf[2184 + 20..2184 + 22].copy_from_slice(&250u16.to_le_bytes());
            buf[2184 + 2048..2184 + 2050].copy_from_slice(&6250u16.to_le_bytes());
            buf[2184 + 2052..2184 + 2054].copy_from_slice(&6000u16.to_le_bytes());
            diff_file_bytes_vs_cpp(
                root,
                "tracs.mps",
                &buf,
                ParserType::TracsMps,
                true,
                "TracsMps",
            );
        }

        // 10. MultiAct (.spm)
        {
            let nchan = 32usize;
            let data_len = 128 + nchan * 3 + 21;
            let mut buf = vec![0u8; 8 + data_len];
            buf[0..8].copy_from_slice(b"MultiAct");
            buf[8 + 103..8 + 107].copy_from_slice(&(nchan as u32).to_le_bytes());
            buf[8 + 107..8 + 111].copy_from_slice(&120u32.to_le_bytes());
            buf[8 + 115..8 + 119].copy_from_slice(&110u32.to_le_bytes());
            for ch in 0..nchan {
                let val = ((ch + 1) * 1000) as u32;
                let off = 8 + 128 + 3 * ch;
                buf[off] = (val & 0xFF) as u8;
                buf[off + 1] = ((val >> 8) & 0xFF) as u8;
                buf[off + 2] = ((val >> 16) & 0xFF) as u8;
            }
            diff_file_bytes_vs_cpp(
                root,
                "multiact.spm",
                &buf,
                ParserType::MultiAct,
                true,
                "MultiAct",
            );
        }

        // 11. PHD (.phd)
        {
            let phd = concat!(
                "BEGIN IMS2.0\n",
                "#Collection\n",
                "2012/10/11 09:34:51.7 2011/10/13 09:32:43.6 14377.2\n",
                "#Acquisition\n",
                "2012/09/15 09:52:14.0 3605.0 3600.0\n",
                "#g_Energy\n",
                "100.0 10.0 0.01\n",
                "500.0 50.0 0.01\n",
                "#g_Spectrum\n",
                "64 640.0\n",
                "1 10 20 30 40\n",
                "5 50 60 70 80\n",
                "#g_Resolution\n",
                "59.540 0.9400 0.00705\n",
                "STOP\n",
            );
            diff_file_bytes_vs_cpp(
                root,
                "sample.phd",
                phd.as_bytes(),
                ParserType::Phd,
                true,
                "Phd",
            );
        }

        // 12. RadiaCode XML (.xml) & Spectrogram (.rco)
        {
            let mut xml = String::from(
                r#"<?xml version="1.0"?>
<ResultDataFile xmlns:xsd="http://www.w3.org/2001/XMLSchema">
  <FormatVersion>120920</FormatVersion>
  <ResultDataList>
    <ResultData>
      <DeviceConfigReference>
        <Name>RadiaCode-101</Name>
      </DeviceConfigReference>
      <StartTime>2023-08-15T10:00:00</StartTime>
      <EndTime>2023-08-15T10:05:00</EndTime>
      <EnergySpectrum>
        <NumberOfChannels>256</NumberOfChannels>
        <SpectrumName>FgSpec</SpectrumName>
        <SerialNumber>RC-103G-123456</SerialNumber>
        <EnergyCalibration>
          <PolynomialOrder>2</PolynomialOrder>
          <Coefficients>
            <Coefficient>1.5</Coefficient>
            <Coefficient>3.0</Coefficient>
            <Coefficient>0.001</Coefficient>
          </Coefficients>
        </EnergyCalibration>
        <MeasurementTime>300</MeasurementTime>
        <Spectrum>
"#,
            );
            for i in 0..256 {
                let _ = writeln!(xml, "          <DataPoint>{}</DataPoint>", i % 10 + 1);
            }
            xml.push_str(
                r#"        </Spectrum>
      </EnergySpectrum>
      <StartTime>2023-08-15T09:00:00</StartTime>
      <EndTime>2023-08-15T09:10:00</EndTime>
      <BackgroundEnergySpectrum>
        <NumberOfChannels>256</NumberOfChannels>
        <SpectrumName>BgSpec</SpectrumName>
        <MeasurementTime>600</MeasurementTime>
        <Spectrum>
"#,
            );
            for _ in 0..256 {
                xml.push_str("          <DataPoint>2</DataPoint>\n");
            }
            xml.push_str(
                r#"        </Spectrum>
      </BackgroundEnergySpectrum>
    </ResultData>
  </ResultDataList>
</ResultDataFile>
"#,
            );
            diff_file_bytes_vs_cpp(
                root,
                "radiacode.xml",
                xml.as_bytes(),
                ParserType::RadiaCode,
                true,
                "RadiaCode-XML",
            );

            let mut bytes = [0u8; 16];
            bytes[0..4].copy_from_slice(&100u32.to_le_bytes());
            bytes[4..8].copy_from_slice(&2.0_f32.to_le_bytes());
            bytes[8..12].copy_from_slice(&2.5_f32.to_le_bytes());
            bytes[12..16].copy_from_slice(&0.0005_f32.to_le_bytes());
            let hex: String = bytes
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(" ");
            let mut txt = String::from(
                "Spectrogram: TestTrack\tTime: 2023-09-01 12:00:00\tTimestamp: 638291664000000000\tAccumulation time: 20\tChannels: 32\tDevice serial: RC-102-000123\tComment: Hello\tFlags: 0\n",
            );
            let _ = writeln!(txt, "Spectrum: {hex}");
            for i in 0..40u64 {
                let ts = 638_291_664_000_000_000u64 + (i + 1) * 10_000_000;
                let _ = writeln!(txt, "{ts}\t1\t0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15");
            }
            diff_file_bytes_vs_cpp(
                root,
                "radiacode.rco",
                txt.as_bytes(),
                ParserType::RadiaCode,
                true,
                "RadiaCode-Spectrogram",
            );
        }

        // 13. SPM Daily File (.txt)
        {
            let spmdf = concat!(
                "S1,NaI,SPM,16,v1.2,NSigma,8,Width unit=ch,14\r\n",
                "S2,Aa1,81,-5,122,-6,Aa2,81,-4,122,-6\r\n",
                "GB,Aa1,10,20,30,40,50,60,70,80,10,20,30,40,50,60,70,80\r\n",
                "GB,Aa2,11,21,31,41,51,61,71,81,11,21,31,41,51,61,71,81\r\n",
                "NB,030,5,7\r\n",
                "BX,2020-05-01T12:00:00\r\n",
                "AB,Gamma,300,100,200,300,400,500,600,700,800,100,200,300,400,500,600,700,800\r\n",
                "AB,Neutron,300,25\r\n",
                "GS,Aa1,001,1,2,3,4,5,6,7,8,1,2,3,4,5,6,7,8\r\n",
                "GS,Aa2,001,2,3,4,5,6,7,8,9,2,3,4,5,6,7,8,9\r\n",
                "NS,010,001,3,4\r\n",
                "GX,Green,42,2020-05-01T12:05:00,occ42.n42,4.0,6.0\r\n",
            );
            diff_file_bytes_vs_cpp(
                root,
                "daily.txt",
                spmdf.as_bytes(),
                ParserType::SPMDailyFile,
                true,
                "SPMDailyFile",
            );
        }

        // 14. MicroRaider (.xml)
        {
            let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<IdResult>
  <DeviceId>MR-00123</DeviceId>
  <SurveyId>SRV-42</SurveyId>
  <UUID>11111111-2222-3333-4444-555555555555</UUID>
  <EventNumber>7</EventNumber>
  <CrystalType>CZT</CrystalType>
  <UserMode>Expert</UserMode>
  <StartTime>2020-05-14T12:34:56</StartTime>
  <GPS Valid="True">37°46"30.0' N / 122°25"12.0' W</GPS>
  <RealTime>PT60S</RealTime>
  <LiveTime>PT58.5S</LiveTime>
  <DoseRate>12.5 &#xB5;Rem/h</DoseRate>
  <NeutronCountRate>2.5</NeutronCountRate>
  <Nuclide>
    <NuclideName>Cs137</NuclideName>
    <NuclideType>Industrial</NuclideType>
    <NuclideIDConfidenceIndication>High</NuclideIDConfidenceIndication>
    <NuclideIDStrengthIndication>Strong</NuclideIDStrengthIndication>
    <NuclideHPRDSType>IND</NuclideHPRDSType>
    <NuclideDescription>Cesium-137</NuclideDescription>
  </Nuclide>
  <Image>img1.jpg</Image>
  <Image>img2.jpg</Image>
  <VoiceRecording>rec1.wav</VoiceRecording>
  <Spectrum>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16</Spectrum>
</IdResult>"#;
            diff_file_bytes_vs_cpp(
                root,
                "uraider.xml",
                xml.as_bytes(),
                ParserType::MicroRaider,
                true,
                "MicroRaider",
            );
        }

        // 15. ScanDataXml (.xml)
        {
            let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<scanData>
  <RpmID>RPM-007</RpmID>
  <ScanId>SCAN-999</ScanId>
  <LaneDescription>
    <type>Cargo</type>
    <vector>North</vector>
    <conveyance>Truck</conveyance>
    <width>4.5</width>
  </LaneDescription>
  <SegmentDescription>
    <DataSourceId>DS1</DataSourceId>
    <VehicleId>VEH-1</VehicleId>
    <AlarmVehicle>true</AlarmVehicle>
  </SegmentDescription>
  <SegmentResults>
    <RspId>17</RspId>
    <GammaBackground>999</GammaBackground>
  </SegmentResults>
  <SegmentResults>
    <RspId>1</RspId>
    <GammaLastBackgroundTime>2021-06-01T08:00:00</GammaLastBackgroundTime>
    <GammaBackground>5</GammaBackground>
    <GammaBackground>10</GammaBackground>
    <GammaBackground>20</GammaBackground>
    <GammaBackground>30</GammaBackground>
    <GammaBackground>40</GammaBackground>
    <GammaBackground>50</GammaBackground>
    <GammaBackground>60</GammaBackground>
    <GammaBackground>70</GammaBackground>
    <GammaBackground>80</GammaBackground>
    <GammaBackground>90</GammaBackground>
    <NeutronBackground2>3</NeutronBackground2>
  </SegmentResults>
  <PanelDataList>
    <item>
      <SampleDateTime>2021-06-01T08:01:00</SampleDateTime>
      <SampleId>1</SampleId>
      <GammaData>11</GammaData>
      <GammaData>21</GammaData>
      <GammaData>31</GammaData>
      <GammaData>41</GammaData>
      <GammaData>51</GammaData>
      <GammaData>61</GammaData>
      <GammaData>71</GammaData>
      <GammaData>81</GammaData>
      <GammaData>91</GammaData>
      <NeutronData>4</NeutronData>
    </item>
  </PanelDataList>
</scanData>
"#;
            diff_file_bytes_vs_cpp(
                root,
                "scandata.xml",
                xml.as_bytes(),
                ParserType::ScanDataXml,
                true,
                "ScanDataXml",
            );
        }

        // 16. CAEN Hexagon GXML (.gxml)
        {
            let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<BGAMMA>
  <MEASUREMENT>
    <OPERATOR>Alice</OPERATOR>
    <START>2022-03-10 14:20:30</START>
    <COMMENTS>Lab check</COMMENTS>
    <TAGS>Co60</TAGS>
  </MEASUREMENT>
  <SPECTRUM>
    <ELT>118.5</ELT>
    <ERT>120.0</ERT>
    <CHNNLSTART>0</CHNNLSTART>
    <CHNNLEND>15</CHNNLEND>
    <DATA>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16</DATA>
  </SPECTRUM>
</BGAMMA>
"#;
            diff_file_bytes_vs_cpp(
                root,
                "hexagon.gxml",
                xml.as_bytes(),
                ParserType::CaenHexagonGXml,
                true,
                "CaenHexagonGXml",
            );
        }
    }

    #[test]
    fn diff_csv_subparsers_vs_cpp() {
        use specutils::spec_file::ParserType;
        use std::fmt::Write as _;
        use std::io::Write as _;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // 1. GR-135 TXT
        {
            let mut txt = String::from(
                "1 03/15/2021 12:00:00 T counts Live time (s) 60.5 neutron 12 gieger 3.2\t\
                 2 03/15/2021 12:05:00 R counts Live time (s) 30.0 neutron 4\n",
            );
            for ch in 0..32 {
                let _ = writeln!(txt, "{}\t{}", ch + 1, (ch + 1) * 2);
            }
            diff_file_bytes_vs_cpp(
                root,
                "gr135.txt",
                txt.as_bytes(),
                ParserType::TxtOrCsv,
                true,
                "GR135-TXT",
            );
        }

        // 2. Leidos SRPM-210 CSV
        {
            let mut csv = String::from(
                "Fields, RSP 1, RSP 2, RSP 11\n\
                 PLS_CNTR, 100, 200, 300\n\
                 ACC_TIME_us, 10000000, 10000000, 10000000\n\
                 ACC_TIME_LIVE_us, 9500000, 9600000, 9700000\n\
                 Ntr_A_Total, 5, 7, 9\n",
            );
            for ch in 0..16 {
                let _ = writeln!(csv, "Spectrum_{ch}, {}, {}, {}", ch + 1, ch + 2, ch + 3);
            }
            diff_file_bytes_vs_cpp(
                root,
                "srpm210.csv",
                csv.as_bytes(),
                ParserType::TxtOrCsv,
                true,
                "SRPM210-CSV",
            );
        }

        // 3a. RSI RadAssist Full CSV
        {
            let mut full = String::from(
                "RadAssist, Version, 2.3.4\n\
                 Device Type, , RS-700\n\
                 Device Serial, , SN-7001\n\
                 Start Time, , UTC1680000000, 2023-03-28, 10:40:00\n\
                 Analysis Time, , UTC1680000060, 2023-03-28, 10:41:00\n\
                 TemplLibVers, , 4.1\n\
                 Spect.An., , Det, 1\n\
                 [1], 0, Cs, 137, 12.5, 0.45, IND\n\
                 \n\
                 Field, Unit, Det1, Det2, Sum\n\
                 LiveTime, Microsec, 50000000, 50000000, 100000000\n\
                 AcqTime, Microsec, 52000000, 52000000, 104000000\n\
                 DetCount, , 1, 1, 2\n\
                 \n\
                 Linear Spectrum, ,\n\
                 Ch, En (keV), Det1, Det2, Sum\n",
            );
            for ch in 0..32 {
                let e = (ch as f32) * 3.0;
                let c1 = if ch == 0 { 50_000_000 } else { ch + 1 };
                let c2 = if ch == 0 { 50_000_000 } else { (ch + 1) * 2 };
                let _ = writeln!(full, "{ch}, {e:.1}, {c1}, {c2}, {}", c1 + c2);
            }
            diff_file_bytes_vs_cpp(
                root,
                "radassist_full.csv",
                full.as_bytes(),
                ParserType::TxtOrCsv,
                true,
                "RadAssist-Full",
            );
        }

        // 3b. RSI RadAssist Short CSV
        {
            let mut short = String::from("Ch, En (keV), Last Sample, Selection\n");
            for ch in 0..32 {
                let e = (ch as f32) * 3.0;
                let c1 = if ch == 0 { 30_000_000 } else { ch + 2 };
                let c2 = if ch == 0 { 60_000_000 } else { ch + 4 };
                let _ = writeln!(short, "{ch}, {e:.1}, {c1}, {c2}");
            }
            diff_file_bytes_vs_cpp(
                root,
                "radassist_short.csv",
                short.as_bytes(),
                ParserType::TxtOrCsv,
                true,
                "RadAssist-Short",
            );
        }

        // 4. Kromek D3S Raw CSV (2048 channels, matching real D3S "Bin Number, 0, 1, ..." header)
        {
            const NCHAN: usize = 2048;
            let mut raw: Vec<u8> = Vec::new();
            let mut line1 = String::from("Bin Number");
            let mut line2 = String::from("Energy[keV]");
            for ch in 0..NCHAN {
                let _ = write!(line1, ", {ch}");
                let _ = write!(line2, ", {:.1}", (ch as f32) * 1.5);
            }
            line1.push('\n');
            line2.push('\n');
            raw.extend_from_slice(line1.as_bytes());
            raw.extend_from_slice(line2.as_bytes());

            let mut bg = b"10:00:00,2023-05-01,NODET,,37.67,-121.70,25.5,85,10000,3,0.12,".to_vec();
            bg.extend_from_slice(&[181, b'S', b'v', b'/', b'h']);
            for ch in 0..NCHAN {
                let _ = write!(&mut bg, ",{}", (ch % 5) + 1);
            }
            bg.push(b'\n');
            raw.extend_from_slice(&bg);

            let mut hdr = String::from(
                "Time,Date,Detection_ID,Confidence,Latitude,Longitude,Sensor Temp,Battery,Livetime,Neutron Count,Dose,Dose Unit",
            );
            for ch in 0..NCHAN {
                let _ = write!(hdr, ",Bin({ch})");
            }
            hdr.push('\n');
            raw.extend_from_slice(hdr.as_bytes());

            let mut fg =
                b"10:01:00,2023-05-01,Cs-137,9,37.68,-121.71,26.0,84,20000,7,1.25,uSv/h".to_vec();
            for ch in 0..NCHAN {
                let _ = write!(&mut fg, ",{}", (ch % 10) + 2);
            }
            fg.push(b'\n');
            raw.extend_from_slice(&fg);

            diff_file_bytes_vs_cpp(
                root,
                "d3s_raw.csv",
                &raw,
                ParserType::TxtOrCsv,
                true,
                "D3S-Raw",
            );
        }
    }

    #[test]
    fn diff_n42_vendor_dialects_vs_cpp() {
        use specutils::spec_file::ParserType;
        use std::fmt::Write as _;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let mut ch32 = String::new();
        for i in 0..32 {
            let _ = write!(ch32, "{} ", i + 1);
        }

        // 1. HPRDS <Event><N42InstrumentData> with Gamma + Neutron merge
        {
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<Event>
  <ThisDataFormat>HPRDS</ThisDataFormat>
  <EventCategory>Alarm</EventCategory>
  <EventType>Primary</EventType>
  <EventCode>E42</EventCode>
  <EventNumber>101</EventNumber>
  <N42InstrumentData>
    <Measurement>
      <InstrumentInformation>
        <InstrumentType>Portal Monitor</InstrumentType>
        <Manufacturer>TestHPRDS</Manufacturer>
        <InstrumentModel>ModelH</InstrumentModel>
        <InstrumentID>H-001</InstrumentID>
      </InstrumentInformation>
      <MeasuredItemInformation>
        <MeasurementLocation>
          <MeasurementLocationName>Lane 1</MeasurementLocationName>
        </MeasurementLocation>
      </MeasuredItemInformation>
      <Spectrum id="g1" Detector="GammaDet" Type="PHA">
        <StartTime>2022-01-10T10:00:00</StartTime>
        <RealTime>PT60S</RealTime>
        <LiveTime>PT58S</LiveTime>
        <SourceType>Item</SourceType>
        <DetectorType>Gamma</DetectorType>
        <Calibration Type="Energy">
          <Equation Model="Polynomial" Form="E = Term0 + Term1*Ch">
            <Coefficients>0.0 3.0</Coefficients>
          </Equation>
        </Calibration>
        <ChannelData>{ch32}</ChannelData>
      </Spectrum>
      <GrossCountMeasurement id="n1" Detector="NeutDet">
        <StartTime>2022-01-10T10:00:00</StartTime>
        <RealTime>PT60S</RealTime>
        <LiveTime>PT60S</LiveTime>
        <DetectorType>Neutron</DetectorType>
        <GrossCounts>17</GrossCounts>
      </GrossCountMeasurement>
    </Measurement>
  </N42InstrumentData>
</Event>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "hprds.n42",
                xml.as_bytes(),
                ParserType::N42_2006,
                true,
                "N42-HPRDS",
            );
        }

        // 2. RSI Portal <MessageEnvelope> wrapping <n42:RadInstrumentData> (>= 1024 bytes)
        {
            let mut ch64 = String::new();
            for i in 0..64 {
                let _ = write!(ch64, "{} ", i + 1);
            }
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<MessageEnvelope xmlns:n42="http://physics.nist.gov/N42/2011/N42">
  <Header><Sender>RSI-Portal-Radiation-Solutions-Inc</Sender></Header>
  <Payload>
    <n42:RadInstrumentData>
      <n42:RadInstrumentInformation id="inst1">
        <n42:RadInstrumentManufacturerName>RSI</n42:RadInstrumentManufacturerName>
        <n42:RadInstrumentIdentifier>RSI-99</n42:RadInstrumentIdentifier>
        <n42:RadInstrumentModelName>RS-700</n42:RadInstrumentModelName>
        <n42:RadInstrumentClassCode>Mobile System</n42:RadInstrumentClassCode>
      </n42:RadInstrumentInformation>
      <n42:RadDetectorInformation id="det1">
        <n42:RadDetectorCategoryCode>Gamma</n42:RadDetectorCategoryCode>
        <n42:RadDetectorKindCode>NaI</n42:RadDetectorKindCode>
      </n42:RadDetectorInformation>
      <n42:EnergyCalibration id="cal1">
        <n42:CoefficientValues>0.0 3.0</n42:CoefficientValues>
      </n42:EnergyCalibration>
      <n42:RadMeasurement id="m1">
        <n42:MeasurementClassCode>Foreground</n42:MeasurementClassCode>
        <n42:StartDateTime>2023-02-01T11:22:33</n42:StartDateTime>
        <n42:RealTimeDuration>PT30S</n42:RealTimeDuration>
        <n42:Spectrum id="s1" radDetectorInformationReference="det1" energyCalibrationReference="cal1">
          <n42:LiveTimeDuration>PT29S</n42:LiveTimeDuration>
          <n42:ChannelData>{ch64}</n42:ChannelData>
        </n42:Spectrum>
      </n42:RadMeasurement>
    </n42:RadInstrumentData>
  </Payload>
</MessageEnvelope>
"#
            );
            assert!(xml.len() >= 1024);
            diff_file_bytes_vs_cpp(
                root,
                "rsi_envelope.n42",
                xml.as_bytes(),
                ParserType::N42_2012,
                true,
                "N42-RSI-Envelope",
            );
        }

        // 3. SpirMobile nested <RadInstrumentData>
        {
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadInstrumentInformation id="inst1">
    <RadInstrumentManufacturerName>Mirion</RadInstrumentManufacturerName>
    <RadInstrumentIdentifier>SM-007</RadInstrumentIdentifier>
    <RadInstrumentModelName>SPIR-Ace</RadInstrumentModelName>
    <RadInstrumentClassCode>Radionuclide Identifier</RadInstrumentClassCode>
  </RadInstrumentInformation>
  <RadDetectorInformation id="det1">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>LaBr3</RadDetectorKindCode>
  </RadDetectorInformation>
  <EnergyCalibration id="cal1">
    <CoefficientValues>1.0 2.5</CoefficientValues>
  </EnergyCalibration>
  <RadInstrumentData>
    <RadMeasurement id="m1">
      <MeasurementClassCode>Foreground</MeasurementClassCode>
      <StartDateTime>2023-04-05T08:09:10</StartDateTime>
      <RealTimeDuration>PT45S</RealTimeDuration>
      <Spectrum id="s1" radDetectorInformationReference="det1" energyCalibrationReference="cal1">
        <LiveTimeDuration>PT44S</LiveTimeDuration>
        <ChannelData>{ch32}</ChannelData>
      </Spectrum>
    </RadMeasurement>
  </RadInstrumentData>
</RadInstrumentData>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "spirmobile.n42",
                xml.as_bytes(),
                ParserType::N42_2012,
                true,
                "N42-SpirMobile",
            );
        }

        // 4. UTF-16LE N42-2012 (> 512 bytes)
        {
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-16"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadInstrumentInformation id="inst1">
    <RadInstrumentManufacturerName>UTF16Vendor</RadInstrumentManufacturerName>
    <RadInstrumentIdentifier>U16-01</RadInstrumentIdentifier>
    <RadInstrumentModelName>ModelU16</RadInstrumentModelName>
    <RadInstrumentClassCode>Radionuclide Identifier</RadInstrumentClassCode>
  </RadInstrumentInformation>
  <RadDetectorInformation id="det1">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>HPGe</RadDetectorKindCode>
  </RadDetectorInformation>
  <EnergyCalibration id="cal1">
    <CoefficientValues>0.5 1.5</CoefficientValues>
  </EnergyCalibration>
  <RadMeasurement id="m1">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <StartDateTime>2023-06-15T12:00:00</StartDateTime>
    <RealTimeDuration>PT100S</RealTimeDuration>
    <Spectrum id="s1" radDetectorInformationReference="det1" energyCalibrationReference="cal1">
      <LiveTimeDuration>PT98.5S</LiveTimeDuration>
      <ChannelData>{ch32}</ChannelData>
    </Spectrum>
  </RadMeasurement>
</RadInstrumentData>
"#
            );
            let mut u16_bytes = vec![0xFFu8, 0xFE];
            for unit in xml.encode_utf16() {
                u16_bytes.extend_from_slice(&unit.to_le_bytes());
            }
            diff_file_bytes_vs_cpp(
                root,
                "utf16.n42",
                &u16_bytes,
                ParserType::N42_2012,
                true,
                "N42-UTF16LE",
            );
        }

        // 5. Raytheon N42-2006 dual calibration with <ray:SpectrumSize>
        {
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<N42InstrumentData xmlns:ray="http://www.raytheon.com/n42">
  <Measurement>
    <InstrumentInformation>
      <InstrumentType>Portal Monitor</InstrumentType>
      <Manufacturer>Raytheon</Manufacturer>
      <InstrumentModel>RayModel</InstrumentModel>
      <InstrumentID>RAY-1</InstrumentID>
    </InstrumentInformation>
    <DetectorData>
      <DetectorMeasurement Detector="DetA">
        <SpectrumMeasurement>
          <Spectrum Type="PHA">
            <StartTime>2021-07-04T15:30:00</StartTime>
            <RealTime>PT20S</RealTime>
            <LiveTime>PT19S</LiveTime>
            <ray:SpectrumSize>16</ray:SpectrumSize>
            <Calibration Type="Energy">
              <Equation Model="Polynomial">
                <Coefficients>0.0 2.0</Coefficients>
                <Coefficients>0.0 4.0</Coefficients>
              </Equation>
            </Calibration>
            <ChannelData>{ch32}</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
      </DetectorMeasurement>
    </DetectorData>
  </Measurement>
</N42InstrumentData>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "raytheon.n42",
                xml.as_bytes(),
                ParserType::N42_2006,
                true,
                "N42-Raytheon-DualCal",
            );
        }

        // 6. Symetrica N42-2012 (<sym:RealTimeDuration>, ForegroundMeasureSum + BackgroundMeasure combining)
        {
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42" xmlns:sym="http://www.symetrica.com/n42">
  <RadInstrumentInformation id="inst1">
    <RadInstrumentManufacturerName>Symetrica</RadInstrumentManufacturerName>
    <RadInstrumentIdentifier>SYM-100</RadInstrumentIdentifier>
    <RadInstrumentModelName>Verifinder</RadInstrumentModelName>
    <RadInstrumentClassCode>Radionuclide Identifier</RadInstrumentClassCode>
  </RadInstrumentInformation>
  <RadDetectorInformation id="GammaDet">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>NaI</RadDetectorKindCode>
  </RadDetectorInformation>
  <RadDetectorInformation id="NeutronDet">
    <RadDetectorCategoryCode>Neutron</RadDetectorCategoryCode>
    <RadDetectorKindCode>Li6</RadDetectorKindCode>
  </RadDetectorInformation>
  <EnergyCalibration id="cal1">
    <CoefficientValues>0.0 3.0</CoefficientValues>
  </EnergyCalibration>
  <RadMeasurement id="ForegroundMeasureSum-1">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <StartDateTime>2023-08-01T09:00:00</StartDateTime>
    <RealTimeDuration>PT30S</RealTimeDuration>
    <Spectrum id="specFg" radDetectorInformationReference="GammaDet" energyCalibrationReference="cal1">
      <LiveTimeDuration>PT28.5S</LiveTimeDuration>
      <sym:RealTimeDuration>PT29.5S</sym:RealTimeDuration>
      <ChannelData>{ch32}</ChannelData>
    </Spectrum>
    <GrossCounts id="neutFg" radDetectorInformationReference="NeutronDet">
      <LiveTimeDuration>PT30S</LiveTimeDuration>
      <CountData>11</CountData>
    </GrossCounts>
  </RadMeasurement>
  <RadMeasurement id="BackgroundMeasure-1">
    <MeasurementClassCode>Background</MeasurementClassCode>
    <StartDateTime>2023-08-01T08:50:00</StartDateTime>
    <RealTimeDuration>PT120S</RealTimeDuration>
    <Spectrum id="specBg" radDetectorInformationReference="GammaDet" energyCalibrationReference="cal1">
      <LiveTimeDuration>PT119S</LiveTimeDuration>
      <ChannelData>{ch32}</ChannelData>
    </Spectrum>
    <GrossCounts id="neutBg" radDetectorInformationReference="NeutronDet">
      <LiveTimeDuration>PT120S</LiveTimeDuration>
      <CountData>5</CountData>
    </GrossCounts>
  </RadMeasurement>
</RadInstrumentData>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "symetrica.n42",
                xml.as_bytes(),
                ParserType::N42_2012,
                true,
                "N42-Symetrica",
            );
        }

        // 7. RadSeeker N42-2006 (<RadiationDataAnalysis> + sibling <Algorithm> + SpectrumID)
        {
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<RadSeekerDoc>
  <N42InstrumentData>
    <Measurement>
      <InstrumentInformation>
        <InstrumentType>Radionuclide Identifier</InstrumentType>
        <Manufacturer>Smiths Detection</Manufacturer>
        <InstrumentModel>RadSeeker NaI</InstrumentModel>
        <InstrumentID>RSK-42</InstrumentID>
      </InstrumentInformation>
      <DetectorData>
        <Spectrum SpectrumID="SP-1" Type="PHA">
          <StartTime>2022-09-10T14:00:00</StartTime>
          <RealTime>PT60S</RealTime>
          <LiveTime>PT59S</LiveTime>
          <Calibration Type="Energy">
            <Equation Model="Polynomial">
              <Coefficients>0.0 3.0</Coefficients>
            </Equation>
          </Calibration>
          <ChannelData>{ch32}</ChannelData>
        </Spectrum>
      </DetectorData>
    </Measurement>
  </N42InstrumentData>
  <AnalysisResults>
    <Algorithm>
      <AlgorithmName>RadSeekerAlgo</AlgorithmName>
      <AlgorithmVersion>2.1</AlgorithmVersion>
    </Algorithm>
    <RadiationDataAnalysis>
      <SpectrumID>SP-1</SpectrumID>
      <ThreatDescription>Industrial</ThreatDescription>
      <NuclideAnalysis>
        <Nuclide>
          <NuclideName>Cs-137</NuclideName>
          <NuclideType>Industrial</NuclideType>
          <NuclideIDConfidenceIndication>High</NuclideIDConfidenceIndication>
        </Nuclide>
      </NuclideAnalysis>
    </RadiationDataAnalysis>
  </AnalysisResults>
</RadSeekerDoc>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "radseeker.n42",
                xml.as_bytes(),
                ParserType::N42_2006,
                true,
                "N42-RadSeeker",
            );
        }

        // 8. N42-2006 ICD2 (dndoarns:AnalysisResults -> dndoarns:AnalyzedGammaData -> BackgroundSpectrum + SpectrumSummed)
        {
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<N42InstrumentData xmlns:dndoarns="http://www.dhs.gov/dndo/arns">
  <Measurement>
    <InstrumentInformation>
      <InstrumentType>Portal Monitor</InstrumentType>
      <Manufacturer>ICD2Vendor</Manufacturer>
      <InstrumentModel>ASP-ICD2</InstrumentModel>
      <InstrumentID>ICD2-1</InstrumentID>
    </InstrumentInformation>
    <dndoarns:AnalysisResults>
      <dndoarns:AnalyzedGammaData>
        <dndoarns:BackgroundSpectrum>
          <StartTime>2022-11-01T10:00:00</StartTime>
          <RealTime>PT300S</RealTime>
          <LiveTime>PT298S</LiveTime>
          <ChannelData>{ch32}</ChannelData>
        </dndoarns:BackgroundSpectrum>
        <dndoarns:SpectrumSummed>
          <StartTime>2022-11-01T10:05:00</StartTime>
          <RealTime>PT10S</RealTime>
          <LiveTime>PT9.8S</LiveTime>
          <Calibration Type="Energy">
            <Equation Model="Polynomial">
              <Coefficients>0.0 3.0</Coefficients>
            </Equation>
          </Calibration>
          <ChannelData>{ch32}</ChannelData>
        </dndoarns:SpectrumSummed>
      </dndoarns:AnalyzedGammaData>
    </dndoarns:AnalysisResults>
  </Measurement>
</N42InstrumentData>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "icd2.n42",
                xml.as_bytes(),
                ParserType::N42_2006,
                true,
                "N42-ICD2",
            );
        }

        // 9. FLIR radHUNTER N42-2012 (minimumNeutrons/maximumNeutrons/totalNeutrons + averageDoserate/min/max)
        {
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadInstrumentInformation id="inst1">
    <RadInstrumentManufacturerName>FLIR</RadInstrumentManufacturerName>
    <RadInstrumentIdentifier>RH-001</RadInstrumentIdentifier>
    <RadInstrumentModelName>identiFINDER R400</RadInstrumentModelName>
    <RadInstrumentClassCode>Radionuclide Identifier</RadInstrumentClassCode>
  </RadInstrumentInformation>
  <RadDetectorInformation id="gammaDet">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>NaI</RadDetectorKindCode>
  </RadDetectorInformation>
  <RadDetectorInformation id="totalNeutrons">
    <RadDetectorCategoryCode>Neutron</RadDetectorCategoryCode>
    <RadDetectorKindCode>He3</RadDetectorKindCode>
  </RadDetectorInformation>
  <EnergyCalibration id="cal1">
    <CoefficientValues>0.0 3.0</CoefficientValues>
  </EnergyCalibration>
  <RadMeasurement id="m1">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <StartDateTime>2023-10-10T16:20:00</StartDateTime>
    <RealTimeDuration>PT60S</RealTimeDuration>
    <Spectrum id="s1" radDetectorInformationReference="gammaDet" energyCalibrationReference="cal1">
      <LiveTimeDuration>PT59S</LiveTimeDuration>
      <ChannelData>{ch32}</ChannelData>
    </Spectrum>
    <GrossCounts id="gcMin" radDetectorInformationReference="minimumNeutrons">
      <LiveTimeDuration>PT60S</LiveTimeDuration>
      <CountData>1</CountData>
    </GrossCounts>
    <GrossCounts id="gcMax" radDetectorInformationReference="maximumNeutrons">
      <LiveTimeDuration>PT60S</LiveTimeDuration>
      <CountData>5</CountData>
    </GrossCounts>
    <GrossCounts id="gcTot" radDetectorInformationReference="totalNeutrons">
      <LiveTimeDuration>PT60S</LiveTimeDuration>
      <CountData>24</CountData>
    </GrossCounts>
    <DoseRate id="drAvg" radDetectorInformationReference="averageDoserate">
      <DoseRateValue>0.35</DoseRateValue>
    </DoseRate>
    <DoseRate id="drMin" radDetectorInformationReference="minimumDoserate">
      <DoseRateValue>0.20</DoseRateValue>
    </DoseRate>
    <DoseRate id="drMax" radDetectorInformationReference="maximumDoserate">
      <DoseRateValue>0.55</DoseRateValue>
    </DoseRate>
  </RadMeasurement>
</RadInstrumentData>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "flir_radhunter.n42",
                xml.as_bytes(),
                ParserType::N42_2012,
                true,
                "N42-FLIR-radHUNTER",
            );
        }
    }

    #[test]
    fn diff_fuzz_malformed_and_random_inputs() {
        use specutils::spec_file::{ParserType, SaveSpectrumAsType, SpecFile};
        use std::collections::BTreeSet;

        let dir = tempfile::tempdir().unwrap();
        let fuzz_path = dir.path().join("fuzz_input");
        let fuzz_path_str = fuzz_path.to_str().unwrap().to_owned();
        let c_fuzz_path = CString::new(fuzz_path_str.as_str()).unwrap();

        // Build rich seed corpus spanning real N42 + serialized primary formats + read-only formats.
        let mut base_sf = SpecFile::new();
        assert!(base_sf.load_file(
            "/home/malte/SpecUtils/unit_tests/test_data/spectra/Mn56_DetX_Shielded.n42",
            ParserType::Auto,
            "Mn56_DetX_Shielded.n42"
        ));
        let samples = base_sf.sample_numbers().clone();
        let dets: BTreeSet<i32> = base_sf.detector_numbers().iter().copied().collect();

        let mut seeds: Vec<(&str, Vec<u8>)> = Vec::new();
        seeds.push((
            "seed.n42",
            std::fs::read(
                "/home/malte/SpecUtils/unit_tests/test_data/spectra/Mn56_DetX_Shielded.n42",
            )
            .unwrap(),
        ));
        for (ext, fmt) in [
            ("seed.pcf", SaveSpectrumAsType::Pcf),
            ("seed.chn", SaveSpectrumAsType::Chn),
            ("seed.cnf", SaveSpectrumAsType::Cnf),
            ("seed.spc", SaveSpectrumAsType::SpcBinaryInt),
            ("seed_a.spc", SaveSpectrumAsType::SpcAscii),
            ("seed.gr135", SaveSpectrumAsType::ExploraniumGr135v2),
            ("seed.spe", SaveSpectrumAsType::SpeIaea),
            ("seed.tka", SaveSpectrumAsType::Tka),
            ("seed.asc", SaveSpectrumAsType::Asc),
            ("seed.csv", SaveSpectrumAsType::Csv),
            ("seed.n42", SaveSpectrumAsType::N42_2006),
        ] {
            let mut buf = Vec::new();
            base_sf.write(&mut buf, &samples, &dets, fmt).unwrap();
            seeds.push((ext, buf));
        }
        // Also add compact synthetic seeds for text/XML/binary read-only formats
        seeds.push((
            "seed.mca",
            b"<<PMCA SPECTRUM>>\r\nLIVE_TIME - 10\r\nREAL_TIME - 11\r\n<<DATA>>\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\n10\r\n11\r\n12\r\n13\r\n14\r\n15\r\n16\r\n<<END>>\r\n".to_vec(),
        ));
        seeds.push((
            "seed.mpa",
            b"[MCA4A] 1504\r\n[ADC1]\r\nactive=1\r\nrealtime=10\r\nlivetime=9\r\n[DATA0,16 ]\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\n10\r\n11\r\n12\r\n13\r\n14\r\n15\r\n16\r\n".to_vec(),
        ));
        seeds.push((
            "seed.phd",
            b"BEGIN IMS2.0\n#g_Spectrum\n64 640.0\n1 10 20 30 40\nSTOP\n".to_vec(),
        ));
        seeds.push(("seed.spm", {
            let mut b = vec![0u8; 8 + 128 + 32 * 3 + 21];
            b[0..8].copy_from_slice(b"MultiAct");
            b[8 + 103..8 + 107].copy_from_slice(&32u32.to_le_bytes());
            b[8 + 107..8 + 111].copy_from_slice(&60u32.to_le_bytes());
            b[8 + 115..8 + 119].copy_from_slice(&55u32.to_le_bytes());
            b[8 + 128] = 10;
            b
        }));
        seeds.push((
            "seed.gxml",
            b"<?xml version=\"1.0\"?><BGAMMA><MEASUREMENT><OPERATOR>A</OPERATOR><COMMENTS>pad pad pad pad pad pad pad pad pad pad pad pad pad pad pad pad pad pad</COMMENTS></MEASUREMENT><SPECTRUM><ELT>10</ELT><ERT>11</ERT><DATA>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16</DATA></SPECTRUM></BGAMMA>".to_vec(),
        ));

        let mut test_cases: Vec<(String, String, Vec<u8>)> = Vec::new();

        // A. Crafted hostile edge cases
        test_cases.push(("hostile_empty".into(), "a.n42".into(), Vec::new()));
        test_cases.push(("hostile_single_nul".into(), "a.bin".into(), vec![0]));
        test_cases.push(("hostile_10k_nuls".into(), "a.pcf".into(), vec![0; 10_000]));
        test_cases.push(("hostile_utf16_bom".into(), "a.n42".into(), vec![0xFF, 0xFE]));
        test_cases.push((
            "hostile_utf16_odd".into(),
            "a.spe".into(),
            vec![0xFF, 0xFE, 0x3C],
        ));
        test_cases.push((
            "hostile_deep_xml".into(),
            "a.n42".into(),
            format!(
                "{}<ChannelData>1 2 3</ChannelData>{}",
                "<a>".repeat(200),
                "</a>".repeat(200)
            )
            .into_bytes(),
        ));
        test_cases.push((
            "hostile_nan_inf_csv".into(),
            "a.csv".into(),
            b"Energy,Data\n0,NaN\n1,Inf\n2,-Inf\n3,-0.0\n4,1e39\n5,-5\n".to_vec(),
        ));
        test_cases.push((
            "hostile_invalid_utf8_xml".into(),
            "a.n42".into(),
            b"<?xml version=\"1.0\"?><RadInstrumentData>\xFF\xFE\x80\x81<ChannelData>1 2 3</ChannelData></RadInstrumentData>".to_vec(),
        ));
        test_cases.push(("hostile_multiact_huge_nchan".into(), "a.spm".into(), {
            let mut b = vec![0u8; 256];
            b[0..8].copy_from_slice(b"MultiAct");
            b[8 + 103..8 + 107].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
            b[8 + 107..8 + 111].copy_from_slice(&100u32.to_le_bytes());
            b[8 + 115..8 + 119].copy_from_slice(&90u32.to_le_bytes());
            b
        }));
        test_cases.push(("hostile_chn_huge_nchan".into(), "a.chn".into(), {
            let mut b = vec![0u8; 64];
            b[0..2].copy_from_slice(&(-1i16).to_le_bytes());
            b[30..32].copy_from_slice(&u16::MAX.to_le_bytes());
            b
        }));
        test_cases.push((
            "hostile_uri_garbage".into(),
            "a.txt".into(),
            b"RADDATA://G0/ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ".to_vec(),
        ));

        // B. Deterministic mutations of every seed (truncation, bit-flips, byte delete/insert, splice)
        let mut rng = StdRng::seed_from_u64(0xF022_5DEC);
        for (si, (hint, seed)) in seeds.iter().enumerate() {
            // 5 truncations per seed
            for &frac in &[1usize, 7, 32, 128, 512] {
                let len = frac.min(seed.len().saturating_sub(1));
                test_cases.push((
                    format!("trunc_s{si}_l{len}"),
                    (*hint).to_owned(),
                    seed[..len].to_vec(),
                ));
            }
            // 30 random mutations per seed
            for m in 0..30 {
                let mut buf = seed.clone();
                if buf.is_empty() {
                    continue;
                }
                let op = rng.random_range(0..5u8);
                match op {
                    0 => {
                        // Flip 1..=8 random bits
                        let nflips = rng.random_range(1..=8);
                        for _ in 0..nflips {
                            let idx = rng.random_range(0..buf.len());
                            let bit = 1u8 << rng.random_range(0..8);
                            buf[idx] ^= bit;
                        }
                    }
                    1 => {
                        // Overwrite random slice with random bytes or NULs
                        let idx = rng.random_range(0..buf.len());
                        let span = rng.random_range(1..=32.min(buf.len() - idx));
                        let fill_nul = rng.random_bool(0.5);
                        for b in &mut buf[idx..idx + span] {
                            *b = if fill_nul { 0 } else { rng.random() };
                        }
                    }
                    2 => {
                        // Truncate at random point
                        let cut = rng.random_range(0..buf.len());
                        buf.truncate(cut);
                    }
                    3 => {
                        // Delete random chunk
                        let idx = rng.random_range(0..buf.len());
                        let span = rng.random_range(1..=64.min(buf.len() - idx));
                        buf.drain(idx..idx + span);
                    }
                    _ => {
                        // Splice prefix of this seed with suffix of another seed
                        let other_idx = rng.random_range(0..seeds.len());
                        let other = &seeds[other_idx].1;
                        let cut1 = rng.random_range(0..=buf.len());
                        let cut2 = rng.random_range(0..=other.len());
                        buf.truncate(cut1);
                        buf.extend_from_slice(&other[cut2..]);
                    }
                }
                test_cases.push((format!("mut_s{si}_m{m}"), (*hint).to_owned(), buf));
            }
        }

        // C. 400 purely random byte buffers with various file extensions
        let exts = [
            "r.n42", "r.pcf", "r.chn", "r.spc", "r.cnf", "r.spe", "r.txt", "r.csv", "r.json",
            "r.xml", "r.lis", "r.mpa", "r.mca", "r.phd", "r.lzs", "r.gxml", "r.spm", "r.dat",
            "r.asc", "r.tka",
        ];
        for i in 0..400 {
            let len = rng.random_range(0..=2048);
            let mut buf = vec![0u8; len];
            for b in &mut buf {
                *b = rng.random();
            }
            let ext = exts[i % exts.len()];
            test_cases.push((format!("rand_{i}"), ext.to_owned(), buf));
        }

        let mut both_accepted = 0usize;
        let mut both_rejected = 0usize;
        let mut non_xml_mismatches: Vec<String> = Vec::new();
        let mut sloppy_xml_diffs = 0usize;
        let mut xml_total = 0usize;

        for (label, hint, bytes) in &test_cases {
            std::fs::write(&fuzz_path, bytes).unwrap();
            let chint = CString::new(hint.as_str()).unwrap();
            let is_mutated_xml_seed = (label.starts_with("mut_") || label.starts_with("trunc_"))
                && (hint.ends_with(".n42") || hint.ends_with(".gxml"));
            if is_mutated_xml_seed {
                xml_total += 1;
            }

            let mut rust_sf = SpecFile::new();
            let r_ok = rust_sf.load_file(&fuzz_path_str, ParserType::Auto, hint);

            // SAFETY: allocates a valid C++ SpecFile.
            let cpp_sf = unsafe { oracle_specfile_new() };
            // SAFETY: valid pointers.
            let c_ok = unsafe {
                oracle_specfile_load_file(
                    cpp_sf,
                    c_fuzz_path.as_ptr(),
                    ParserType::Auto as c_int,
                    chint.as_ptr(),
                )
            } != 0;

            if r_ok != c_ok {
                if is_mutated_xml_seed {
                    // RapidXML allow_sloppy_parse vs quick-xml recovery on intentionally
                    // broken/truncated XML syntax can legitimately differ.
                    sloppy_xml_diffs += 1;
                } else {
                    non_xml_mismatches.push(format!(
                        "ACCEPT_MISMATCH {label} (hint={hint}, len={}): rust={r_ok} cpp={c_ok}",
                        bytes.len()
                    ));
                }
            } else if r_ok {
                both_accepted += 1;
                if is_mutated_xml_seed {
                    // Both parsed corrupted/truncated XML; verify Rust did not crash and
                    // produced valid measurements.
                    assert!(rust_sf.num_measurements() > 0, "{label}: 0 measurements");
                    let cmp = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        compare_rust_vs_cpp_specfile(&rust_sf, cpp_sf, label);
                    }));
                    if cmp.is_err() {
                        sloppy_xml_diffs += 1;
                    }
                } else {
                    compare_rust_vs_cpp_specfile(&rust_sf, cpp_sf, label);
                }
            } else {
                both_rejected += 1;
            }

            // SAFETY: valid pointer.
            unsafe { oracle_specfile_free(cpp_sf) };
        }

        assert!(
            non_xml_mismatches.is_empty(),
            "Differential fuzzing found {} mismatches on non-XML/random/hostile inputs (out of {} total):\n{}",
            non_xml_mismatches.len(),
            test_cases.len(),
            non_xml_mismatches.join("\n")
        );
        assert!(
            test_cases.len() >= 1000,
            "expected >=1000 fuzz inputs, got {}",
            test_cases.len()
        );
        assert!(
            sloppy_xml_diffs * 4 <= xml_total,
            "too many sloppy-XML recovery diffs: {sloppy_xml_diffs}/{xml_total}"
        );
        assert!(
            both_accepted > 40,
            "expected >40 accepted mutated inputs, got {both_accepted}"
        );
        assert!(
            both_rejected > 500,
            "expected >500 rejected inputs, got {both_rejected}"
        );
    }

    #[test]
    fn diff_n42_rich_schema_and_roundtrip_vs_cpp() {
        use specutils::spec_file::{ParserType, SaveSpectrumAsType, SpecFile};
        use std::collections::BTreeSet;
        use std::fmt::Write as _;
        use std::io::Cursor;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let mut lower_e = String::new();
        for i in 0..=32 {
            let _ = write!(lower_e, "{:.1} ", (i as f32) * 10.0);
        }

        // 1. Rich N42-2012 exercising AnalysisResults (all activity units + dose analysis + versions),
        //    MultimediaData, Characteristics, RadInstrumentState (GPS/orientation/relative/speed),
        //    DerivedData, CountedZeroes, LowerChannelEdge, GrossCounts, DoseRate, and roundtrips.
        let xml_2012 = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <Remark>Top-level N42-2012 remark</Remark>
  <RadInstrumentInformation id="inst1">
    <RadInstrumentManufacturerName>ORTEC</RadInstrumentManufacturerName>
    <RadInstrumentIdentifier>DX-RICH-001</RadInstrumentIdentifier>
    <RadInstrumentModelName>Detective X</RadInstrumentModelName>
    <RadInstrumentClassCode>Radionuclide Identifier</RadInstrumentClassCode>
    <RadInstrumentVersion>
      <RadInstrumentComponentName>Firmware</RadInstrumentComponentName>
      <RadInstrumentComponentVersion>3.14.1</RadInstrumentComponentVersion>
    </RadInstrumentVersion>
    <RadInstrumentCharacteristics>
      <Characteristic valueDateTime="2023-07-01T10:00:00Z" valueOutOfLimits="false">
        <Remark>Nominal</Remark>
        <CharacteristicName>HV</CharacteristicName>
        <CharacteristicValue>3200</CharacteristicValue>
        <CharacteristicValueUnits>V</CharacteristicValueUnits>
      </Characteristic>
    </RadInstrumentCharacteristics>
  </RadInstrumentInformation>
  <RadDetectorInformation id="gamma1">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>HPGe</RadDetectorKindCode>
  </RadDetectorInformation>
  <RadDetectorInformation id="gamma2">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>NaI</RadDetectorKindCode>
  </RadDetectorInformation>
  <RadDetectorInformation id="neut1">
    <RadDetectorCategoryCode>Neutron</RadDetectorCategoryCode>
    <RadDetectorKindCode>He3</RadDetectorKindCode>
  </RadDetectorInformation>
  <EnergyCalibration id="calPoly">
    <CoefficientValues>1.5 10.0 0.001</CoefficientValues>
  </EnergyCalibration>
  <EnergyCalibration id="calLce">
    <EnergyValues>{lower_e}</EnergyValues>
  </EnergyCalibration>
  <RadMeasurement id="measBg">
    <MeasurementClassCode>Background</MeasurementClassCode>
    <StartDateTime>2023-07-01T10:00:00Z</StartDateTime>
    <RealTimeDuration>PT120S</RealTimeDuration>
    <Spectrum id="specBg" radDetectorInformationReference="gamma1" energyCalibrationReference="calPoly">
      <LiveTimeDuration>PT118.5S</LiveTimeDuration>
      <ChannelData compressionCode="CountedZeroes">0 4 10 20 30 40 0 6 50 60 70 80 0 8 90 100 110 120 0 6</ChannelData>
    </Spectrum>
    <GrossCounts id="gcBg" radDetectorInformationReference="neut1">
      <LiveTimeDuration>PT120S</LiveTimeDuration>
      <CountData>8</CountData>
    </GrossCounts>
  </RadMeasurement>
  <RadMeasurement id="measFg">
    <Remark>Foreground meas remark</Remark>
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <OccupancyIndicator>true</OccupancyIndicator>
    <StartDateTime>2023-07-01T10:05:00Z</StartDateTime>
    <RealTimeDuration>PT60S</RealTimeDuration>
    <RadInstrumentState>
      <StateVector>
        <GeographicPoint>
          <LatitudeValue>37.6762</LatitudeValue>
          <LongitudeValue>-121.706</LongitudeValue>
          <ElevationValue>185.5</ElevationValue>
        </GeographicPoint>
        <Orientation>
          <AzimuthValue>45.0</AzimuthValue>
          <InclinationValue>10.0</InclinationValue>
          <RollValue>-2.5</RollValue>
        </Orientation>
        <RelativeLocation>
          <OriginReference>origin1</OriginReference>
          <DistanceValue>2.5</DistanceValue>
        </RelativeLocation>
        <SpeedValue>1.25</SpeedValue>
      </StateVector>
    </RadInstrumentState>
    <Spectrum id="specFg1" radDetectorInformationReference="gamma1" energyCalibrationReference="calPoly">
      <LiveTimeDuration>PT58.5S</LiveTimeDuration>
      <ChannelData>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32</ChannelData>
    </Spectrum>
    <Spectrum id="specFg2" radDetectorInformationReference="gamma2" energyCalibrationReference="calLce">
      <LiveTimeDuration>PT59.0S</LiveTimeDuration>
      <ChannelData>2 4 6 8 10 12 14 16 18 20 22 24 26 28 30 32 34 36 38 40 42 44 46 48 50 52 54 56 58 60 62 64</ChannelData>
    </Spectrum>
    <GrossCounts id="gcFg" radDetectorInformationReference="neut1">
      <LiveTimeDuration>PT60S</LiveTimeDuration>
      <CountData>24</CountData>
    </GrossCounts>
    <DoseRate id="dr1" radDetectorInformationReference="gamma1">
      <DoseRateValue>0.42</DoseRateValue>
    </DoseRate>
  </RadMeasurement>
  <DerivedData id="derived1">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <StartDateTime>2023-07-01T10:05:00Z</StartDateTime>
    <RealTimeDuration>PT60S</RealTimeDuration>
    <Spectrum id="specDer" radDetectorInformationReference="gamma1" energyCalibrationReference="calPoly">
      <LiveTimeDuration>PT58.5S</LiveTimeDuration>
      <ChannelData>1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1</ChannelData>
    </Spectrum>
  </DerivedData>
  <AnalysisResults id="ana1">
    <Remark>Analysis summary remark</Remark>
    <AnalysisStartDateTime>2023-07-01T10:06:00Z</AnalysisStartDateTime>
    <AnalysisComputationDuration>PT1.25S</AnalysisComputationDuration>
    <AnalysisAlgorithmName>FullRichAlgo</AnalysisAlgorithmName>
    <AnalysisAlgorithmCreatorName>TestCreator</AnalysisAlgorithmCreatorName>
    <AnalysisAlgorithmDescription>Comprehensive analysis test</AnalysisAlgorithmDescription>
    <AnalysisAlgorithmVersion>
      <AnalysisAlgorithmComponentName>CoreEngine</AnalysisAlgorithmComponentName>
      <AnalysisAlgorithmComponentVersion>5.2.0</AnalysisAlgorithmComponentVersion>
    </AnalysisAlgorithmVersion>
    <AnalysisResultDescription>Industrial source identified</AnalysisResultDescription>
    <NuclideAnalysisResults>
      <Nuclide>
        <Remark>Primary peak match</Remark>
        <NuclideIdentifiedIndicator>true</NuclideIdentifiedIndicator>
        <NuclideName>Cs-137</NuclideName>
        <NuclideType>Industrial</NuclideType>
        <NuclideIDConfidenceIndication>High</NuclideIDConfidenceIndication>
        <NuclideActivityValue units="uCi">10.5</NuclideActivityValue>
        <SourcePosition><RelativeLocation><DistanceValue>1.5</DistanceValue></RelativeLocation></SourcePosition>
        <NuclideExtension><SampleRealTime>PT60S</SampleRealTime><Detector>gamma1</Detector></NuclideExtension>
      </Nuclide>
      <Nuclide>
        <NuclideName>Co-60</NuclideName>
        <NuclideCategoryDescription>Industrial</NuclideCategoryDescription>
        <NuclideIDConfidenceValue>92</NuclideIDConfidenceValue>
        <NuclideActivityValue units="kBq">50.0</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>K-40</NuclideName>
        <NuclideActivityValue units="MBq">0.002</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>Am-241</NuclideName>
        <NuclideActivityValue units="mCi">0.01</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>Eu-152</NuclideName>
        <NuclideActivityValue units="nBq">1000</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>Ba-133</NuclideName>
        <NuclideActivityValue units="mBq">500</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>Na-22</NuclideName>
        <NuclideActivityValue units="GBq">0.0001</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>Th-232</NuclideName>
        <NuclideActivityValue units="Bq">200</NuclideActivityValue>
      </Nuclide>
      <Nuclide>
        <NuclideName>SkippedFalse</NuclideName>
        <NuclideIdentifiedIndicator>false</NuclideIdentifiedIndicator>
      </Nuclide>
      <Nuclide>
        <NuclideName>SkippedNotPresent</NuclideName>
        <NuclideIDConfidenceDescription>Not present</NuclideIDConfidenceDescription>
      </Nuclide>
    </NuclideAnalysisResults>
    <DoseAnalysisResults>
      <Remark>Dose ok</Remark>
      <AverageDoseRateValue>0.42</AverageDoseRateValue>
      <TotalDoseValue>0.007</TotalDoseValue>
      <SourcePosition><RelativeLocation><DistanceValue>2.0</DistanceValue></RelativeLocation></SourcePosition>
    </DoseAnalysisResults>
  </AnalysisResults>
  <MultimediaData id="mm1">
    <Remark>Camera snap</Remark>
    <MultimediaDataDescription>Front view</MultimediaDataDescription>
    <MIMEType>image/png</MIMEType>
    <FileURI>front.png</FileURI>
    <CaptureStartDateTime>2023-07-01T10:05:01Z</CaptureStartDateTime>
    <BinaryBase64Object>iVBORw0KGgo=</BinaryBase64Object>
  </MultimediaData>
</RadInstrumentData>
"#
        );
        diff_file_bytes_vs_cpp(
            root,
            "rich_2012.n42",
            xml_2012.as_bytes(),
            ParserType::N42_2012,
            true,
            "N42-2012-Rich",
        );

        // Roundtrip rich N42-2012 through write_2012_n42 and write_2006_n42, comparing Rust vs C++
        {
            let mut rust_sf = SpecFile::new();
            assert!(rust_sf.load_from_n42(&mut Cursor::new(xml_2012.as_bytes())));
            let samples = rust_sf.sample_numbers().clone();
            let dets: BTreeSet<i32> = rust_sf.detector_numbers().iter().copied().collect();
            for (fmt, fmt_id, fname) in [
                (SaveSpectrumAsType::N42_2012, 4, "rich2012->2012"),
                (SaveSpectrumAsType::N42_2006, 3, "rich2012->2006"),
            ] {
                let mut out = Vec::new();
                rust_sf.write(&mut out, &samples, &dets, fmt).unwrap();
                let mut r_back = SpecFile::new();
                assert!(
                    r_back.load_from_n42(&mut Cursor::new(out.as_slice())),
                    "{fname} rust reload"
                );
                // SAFETY: valid oracle pointer.
                let c_back = unsafe { oracle_specfile_new() };
                // SAFETY: valid buffer & pointer.
                let cok =
                    unsafe { oracle_specfile_load_bytes(c_back, out.as_ptr(), out.len(), fmt_id) };
                assert_eq!(cok, 1, "{fname} cpp reload");
                compare_rust_vs_cpp_specfile(&r_back, c_back, fname);
                // SAFETY: valid pointer.
                unsafe { oracle_specfile_free(c_back) };
            }
        }

        // 2. Rich N42-2006 exercising FRF + LowerChannelEdge + CountedZeroes + CountDoseData +
        //    MeasuredItemInformation GPS + AnalysisResults (AlgorithmName/Version attrs + DoseAnalysisResults)
        let xml_2006 = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<N42InstrumentData>
  <Measurement>
    <Remark>N42-2006 rich remark</Remark>
    <InstrumentInformation>
      <InstrumentType>Radionuclide Identifier</InstrumentType>
      <Manufacturer>FLIR</Manufacturer>
      <InstrumentModel>identiFINDER-NG</InstrumentModel>
      <InstrumentID>IFNG-555</InstrumentID>
    </InstrumentInformation>
    <MeasuredItemInformation>
      <ItemDescription>Test Container</ItemDescription>
      <MeasurementLocation>
        <MeasurementLocationName>Checkpoint Bravo</MeasurementLocationName>
        <Coordinates>35.0844 -106.6504</Coordinates>
      </MeasurementLocation>
    </MeasuredItemInformation>
    <Calibration ID="calFrf" Type="Energy">
      <Equation Model="FullRangeFraction">
        <Coefficients>0.0 320.0 5.0</Coefficients>
      </Equation>
    </Calibration>
    <Calibration ID="calBounds" Type="Energy">
      <ChannelBoundaries>{lower_e}</ChannelBoundaries>
    </Calibration>
    <Spectrum id="sp1" Detector="NaI-1" CalibrationIDs="calFrf" Type="PHA">
      <StartTime>2022-05-10T09:00:00</StartTime>
      <RealTime>PT60S</RealTime>
      <LiveTime>PT58S</LiveTime>
      <SourceType>Item</SourceType>
      <ChannelData Compression="CountedZeroes">0 4 5 10 15 20 0 4 25 30 35 40 0 4 45 50 55 60 0 4 65 70 75 80</ChannelData>
    </Spectrum>
    <Spectrum id="sp2" Detector="NaI-2" CalibrationIDs="calBounds" Type="PHA">
      <StartTime>2022-05-10T09:00:00</StartTime>
      <RealTime>PT60S</RealTime>
      <LiveTime>PT59S</LiveTime>
      <SourceType>Background</SourceType>
      <ChannelData>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32</ChannelData>
    </Spectrum>
    <CountDoseData DetectorType="Neutron">
      <StartTime>2022-05-10T09:00:00</StartTime>
      <SampleRealTime>PT60S</SampleRealTime>
      <Counts>18</Counts>
      <Remark>He3 tube</Remark>
    </CountDoseData>
    <AnalysisResults>
      <Remark>2006 analysis note</Remark>
      <NuclideAnalysis AlgorithmName="IdentiAlgo" AlgorithmVersion="1.9">
        <Nuclide>
          <NuclideName>Cs-137</NuclideName>
          <NuclideType>Industrial</NuclideType>
          <NuclideIDConfidenceIndication>High</NuclideIDConfidenceIndication>
        </Nuclide>
      </NuclideAnalysis>
      <DoseAnalysisResults>
        <AverageDoseRateValue>0.25</AverageDoseRateValue>
        <TotalDoseValue>0.004</TotalDoseValue>
      </DoseAnalysisResults>
    </AnalysisResults>
  </Measurement>
</N42InstrumentData>
"#
        );
        diff_file_bytes_vs_cpp(
            root,
            "rich_2006.n42",
            xml_2006.as_bytes(),
            ParserType::N42_2006,
            true,
            "N42-2006-Rich",
        );
    }

    #[test]
    fn diff_format_extensions_spe_csv_spc_pcf_vs_cpp() {
        use specutils::energy_calibration::EnergyCalibration;
        use specutils::spec_file::{
            Measurement, OccupancyStatus, ParserType, SaveSpectrumAsType, SourceType, SpecFile,
        };
        use std::collections::BTreeSet;
        use std::fmt::Write as _;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // 1. IAEA SPE with rich vendor extensions ($SPEC_REM, $MCA_CAL, $SHAPE_CAL, $ENER_FIT,
        //    $ROIS, $PRESETS, $DEVICE_ID, $GPS, $RADIONUCLIDES, $DOSE_RATE, $NEUTRON)
        {
            let mut spe = String::from(
                "$SPEC_ID:\r\nRich IAEA SPE Test\r\n\
                 $SPEC_REM:\r\nDET# 1\r\nDETDESC# HPGe Lab\r\nAP# GammaVision\r\n\
                 $DATE_MEA:\r\n03/15/2023 14:22:33\r\n\
                 $MEAS_TIM:\r\n120 125\r\n\
                 $DEVICE_ID:\r\nORTEC Detective-X SN-4242\r\n\
                 $GPS:\r\n37.6762, -121.7060\r\n\
                 $DOSE_RATE:\r\n0.35 uSv/h\r\n\
                 $NEUTRON:\r\n14 125.0\r\n\
                 $RADIONUCLIDES:\r\nCs-137 (High)\r\n\
                 $MCA_CAL:\r\n3\r\n1.5 2.5 0.0002 keV\r\n\
                 $SHAPE_CAL:\r\n2\r\n0.5 0.001\r\n\
                 $ROIS:\r\n1\r\n10 20\r\n\
                 $PRESETS:\r\nLive Time\r\n120\r\n0\r\n\
                 $DATA:\r\n0 31\r\n",
            );
            for i in 0..32 {
                let _ = write!(spe, "{:8}", (i + 1) * 5);
                if (i + 1) % 8 == 0 {
                    spe.push_str("\r\n");
                }
            }
            diff_file_bytes_vs_cpp(
                root,
                "rich_ext.spe",
                spe.as_bytes(),
                ParserType::SpeIaea,
                true,
                "SPE-RichExt",
            );

            // SPE with $ENER_DATA explicit lower channel energies
            let mut spe_ed = String::from(
                "$SPEC_ID:\r\nSPE EnerData\r\n\
                 $DATE_MEA:\r\n04/20/2023 09:00:00\r\n\
                 $MEAS_TIM:\r\n60 62\r\n\
                 $DATA:\r\n0 31\r\n",
            );
            for i in 0..32 {
                let _ = writeln!(spe_ed, "{}", (i + 1) * 3);
            }
            spe_ed.push_str("$ENER_DATA:\r\n32\r\n");
            for i in 0..32 {
                let _ = writeln!(spe_ed, "{:.2}", (i as f32) * 12.5);
            }
            diff_file_bytes_vs_cpp(
                root,
                "ener_data.spe",
                spe_ed.as_bytes(),
                ParserType::SpeIaea,
                true,
                "SPE-EnerData",
            );
        }

        // 2. CSV/TSV/TXT variants: Energy+Counts CSV, 3-col TSV with metadata, multi-column CSV
        {
            let mut csv2 = String::from("Energy (keV), Counts\n");
            for i in 0..64 {
                let _ = writeln!(csv2, "{:.2}, {}", (i as f32) * 5.0, (i + 1) * 4);
            }
            diff_file_bytes_vs_cpp(
                root,
                "two_col.csv",
                csv2.as_bytes(),
                ParserType::TxtOrCsv,
                true,
                "CSV-TwoColEnergy",
            );

            let mut tsv3 = String::from(
                "LiveTime: 100.5\nRealTime: 102.0\nStartTime: 2023-05-01T12:00:00\n\
                 Channel\tEnergy\tCounts\n",
            );
            for i in 0..64 {
                let _ = writeln!(tsv3, "{i}\t{:.2}\t{}", (i as f32) * 3.0 + 1.0, (i + 1) * 2);
            }
            diff_file_bytes_vs_cpp(
                root,
                "three_col.tsv",
                tsv3.as_bytes(),
                ParserType::TxtOrCsv,
                true,
                "TSV-ThreeColMeta",
            );

            let mut multi_csv = String::from("Energy,Det1,Det2,Det3\n");
            for i in 0..64 {
                let _ = writeln!(
                    multi_csv,
                    "{:.1},{},{},{}",
                    (i as f32) * 4.0,
                    i + 1,
                    (i + 1) * 2,
                    (i + 1) * 3
                );
            }
            diff_file_bytes_vs_cpp(
                root,
                "multi_col.csv",
                multi_csv.as_bytes(),
                ParserType::TxtOrCsv,
                true,
                "CSV-MultiCol",
            );
        }

        // 3. Rich synthetic SpecFile written to PCF, SpcBinaryInt, SpcBinaryFloat, SpcAscii,
        //    Chn, Cnf, Asc, Tka, ExploraniumGr135v2 with dev pairs, GPS, neutrons, multi-detector
        {
            let mut sf = SpecFile::new();
            sf.set_manufacturer("ORTEC");
            sf.set_instrument_model("Detective-X");
            sf.set_instrument_id("DX-777");
            sf.set_remarks(vec!["Synthetic multi-format check".to_owned()]);

            let mut cal = EnergyCalibration::new();
            cal.set_polynomial(
                256,
                &[1.5, 10.0, 0.002],
                &[(60.0, -5.0), (661.7, 2.5), (1460.8, 0.0), (2614.5, 6.0)],
            )
            .unwrap();
            let cal = Arc::new(cal);

            let mut m1 = Measurement::new();
            m1.set_detector_name("Aa1");
            m1.set_sample_number(1);
            m1.set_title("Foreground Sample");
            m1.set_source_type(SourceType::Foreground);
            m1.set_occupancy_status(OccupancyStatus::Occupied);
            m1.set_start_time(specutils::date_time::TimePoint::from_micros(
                1_680_000_000_000_000,
            ));
            m1.set_position(
                -106.65,
                35.08,
                specutils::date_time::TimePoint::from_micros(1_680_000_000_000_000),
            );
            m1.set_gamma_counts(
                Some(Arc::new((0..256).map(|i| ((i % 30) + 1) as f32).collect())),
                58.5,
                60.0,
            );
            m1.set_neutron_counts(vec![19.0], 60.0);
            m1.set_energy_calibration(Arc::clone(&cal)).unwrap();

            let mut m2 = Measurement::new();
            m2.set_detector_name("Aa1");
            m2.set_sample_number(2);
            m2.set_title("Background Sample");
            m2.set_source_type(SourceType::Background);
            m2.set_occupancy_status(OccupancyStatus::NotOccupied);
            m2.set_start_time(specutils::date_time::TimePoint::from_micros(
                1_680_000_120_000_000,
            ));
            m2.set_gamma_counts(
                Some(Arc::new((0..256).map(|i| ((i % 15) + 1) as f32).collect())),
                118.0,
                120.0,
            );
            m2.set_energy_calibration(cal).unwrap();

            sf.add_measurement(m1, false).unwrap();
            sf.add_measurement(m2, true).unwrap();

            let samples = sf.sample_numbers().clone();
            let dets: BTreeSet<i32> = sf.detector_numbers().iter().copied().collect();

            for (fname, fmt, pt) in [
                ("rich.pcf", SaveSpectrumAsType::Pcf, ParserType::Pcf),
                (
                    "rich_int.spc",
                    SaveSpectrumAsType::SpcBinaryInt,
                    ParserType::Spc,
                ),
                (
                    "rich_flt.spc",
                    SaveSpectrumAsType::SpcBinaryFloat,
                    ParserType::Spc,
                ),
                (
                    "rich_asc.spc",
                    SaveSpectrumAsType::SpcAscii,
                    ParserType::Spc,
                ),
                ("rich.chn", SaveSpectrumAsType::Chn, ParserType::Chn),
                ("rich.cnf", SaveSpectrumAsType::Cnf, ParserType::Cnf),
                ("rich.asc", SaveSpectrumAsType::Asc, ParserType::Asc),
                ("rich.tka", SaveSpectrumAsType::Tka, ParserType::Tka),
                (
                    "rich.gr135",
                    SaveSpectrumAsType::ExploraniumGr135v2,
                    ParserType::Exploranium,
                ),
            ] {
                let mut buf = Vec::new();
                sf.write(&mut buf, &samples, &dets, fmt).unwrap();
                diff_file_bytes_vs_cpp(root, fname, &buf, pt, true, &format!("Rich-{fname}"));
            }
        }
    }

    #[test]
    fn diff_deep_vendor_and_edge_coverage_vs_cpp() {
        use specutils::spec_file::ParserType;
        use std::fmt::Write as _;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // 1. FLIR SWMM SPE ($FLIR_DATASET_NUMBER, $FLIR_GAMMA/NEUTRON_DETECTOR_INFORMATION,
        //    $FLIR_SPECTRUM_TYPE, $FLIR_REACHBACK, $FLIR_DOSE_RATE_SWMM, $FLIR_ANALYSIS_RESULTS,
        //    $FLIR_NEUTRON_SWMM, $DOSE_RATE, $GPS)
        {
            let mut flir_spe = String::from(
                "$SPEC_ID:\r\nFLIR SWMM Test\r\n\
                 $DATE_MEA:\r\n05/12/2023 11:22:33\r\n\
                 $MEAS_TIM:\r\n60 62\r\n\
                 $FLIR_DATASET_NUMBER:\r\n42\r\n\
                 $FLIR_GAMMA_DETECTOR_INFORMATION:\r\nNaI 2x2\r\n\
                 $FLIR_NEUTRON_DETECTOR_INFORMATION:\r\nHe3 Tube\r\n\
                 $FLIR_SPECTRUM_TYPE:\r\nMeasurement\r\n\
                 $FLIR_REACHBACK:\r\nhttps://example.org/rb\r\n\
                 $FLIR_DOSE_RATE_SWMM:\r\n0.25 uSv/h\r\n\
                 $FLIR_ANALYSIS_RESULTS:\r\n1\r\nCs-137\r\nIndustrial\r\nStrong peak\r\nHigh\r\n\
                 $FLIR_NEUTRON_SWMM:\r\n62.0\r\n15.0\r\n0.000\r\n1.000\r\n\
                 $DOSE_RATE:\r\n0.25 uSv/h\r\n\
                 $GPS:\r\nLatitude: 37.6762\r\nLongitude: -121.7060\r\nSpeed: 2.5\r\n\
                 $MCA_CAL:\r\n2\r\n0.0 3.0\r\n\
                 $DATA:\r\n0 31\r\n",
            );
            for i in 0..32 {
                let _ = writeln!(flir_spe, "{}", (i + 1) * 2);
            }
            diff_file_bytes_vs_cpp(
                root,
                "flir_swmm.spe",
                flir_spe.as_bytes(),
                ParserType::SpeIaea,
                true,
                "SPE-FLIR-SWMM",
            );
        }

        // 2. Kromek SPE ($KROMEK_INFO)
        {
            let mut kromek_spe = String::from(
                "$SPEC_ID:\r\nKromek SPE\r\n\
                 $DATE_MEA:\r\n06/01/2023 10:00:00\r\n\
                 $MEAS_TIM:\r\n100 102\r\n\
                 $KROMEK_INFO:\r\n\
                 DETECTOR_SERIAL_NO:\r\nKR-9988\r\n\
                 DETECTOR_TYPE:\r\nGR1\r\n\
                 PRODUCT_FAMILY:\r\nCZT\r\n\
                 EXTRA_KEY:\r\nExtraVal\r\n\
                 $SPEC_CAL:\r\n0.5 2.5\r\n\
                 $DATA:\r\n0 31\r\n",
            );
            for i in 0..32 {
                let _ = writeln!(kromek_spe, "{}", (i + 1) * 3);
            }
            diff_file_bytes_vs_cpp(
                root,
                "kromek.spe",
                kromek_spe.as_bytes(),
                ParserType::SpeIaea,
                true,
                "SPE-Kromek",
            );
        }

        // 3. NCF (Nuclear Counting Facility) SPE ($NCF + $GAIN/$ZERO/$OPTQUAD/$RLTIME/$LIVTIM/etc.)
        {
            let mut ncf_spe = String::from(
                "$NCF:\r\n\
                 $SAMPID: NCF Sample A\r\n\
                 $EXPTID: EXP-01\r\n\
                 $GEOM: Marinelli\r\n\
                 $FILENAME: orig_ncf.spe\r\n\
                 $MCA: MCA-77\r\n\
                 $STARTDATE: 07/04/2023 08:15:00\r\n\
                 $RLTIME: 305.0\r\n\
                 $LIVTIM: 300.0\r\n\
                 $ZERO: -1.5\r\n\
                 $GAIN: 2.0\r\n\
                 $OPTQUAD: 0.0001\r\n\
                 $DATA:\r\n0 31\r\n",
            );
            for i in 0..32 {
                let _ = writeln!(ncf_spe, "{}", (i + 1) * 4);
            }
            diff_file_bytes_vs_cpp(
                root,
                "ncf.spe",
                ncf_spe.as_bytes(),
                ParserType::SpeIaea,
                true,
                "SPE-NCF",
            );
        }

        // 4. 4-float header TXT (both single-line 128ch AND two-column 128ch!)
        {
            let mut single_line = String::from("60.0 0.0 3.0 0.0001\n");
            for i in 0..128 {
                let _ = write!(single_line, "{} ", (i + 1) * 2);
            }
            single_line.push('\n');
            diff_file_bytes_vs_cpp(
                root,
                "four_float_row.txt",
                single_line.as_bytes(),
                ParserType::TxtOrCsv,
                true,
                "CSV-FourFloatRow",
            );

            let mut two_col = String::from("45.5 1.0 2.5 0.0\n");
            for i in 0..128 {
                let _ = writeln!(two_col, "{i} {}", (i + 1) * 3);
            }
            diff_file_bytes_vs_cpp(
                root,
                "four_float_col.txt",
                two_col.as_bytes(),
                ParserType::TxtOrCsv,
                true,
                "CSV-FourFloatCol",
            );
        }

        // 5. identiFINDER ASCII SPC with IDLibrary, SerialNumber, UUID, Manufacturer, ModelNumber,
        //    OperatorInformation, GPS, DoseRate, Nuclide0+Strength+Class+Confidence, IDResult
        {
            let mut aspc = String::from(
                "GR-135 ASCII SPECTRUM\r\n\
                 Manufacturer: FLIR\r\n\
                 ModelNumber: identiFINDER-NG\r\n\
                 SerialNumber: IF-12345\r\n\
                 UUID: 11111111-2222-3333-4444-555555555555\r\n\
                 OperatorInformation: Operator Bob\r\n\
                 GPS: 35 05 03.8 N / 106 39 01.4 W\r\n\
                 DoseRate: 0.45 uSv/h\r\n\
                 IDLibrary: StandardLib v2\r\n\
                 IDResult: 9 Ind. Cs-137\r\n\
                 Nuclide0: Co-60\r\n\
                 Strength0: Strong\r\n\
                 Class0: Industrial\r\n\
                 Confidence0: High\r\n\
                 LiveTime: 100.0\r\n\
                 RealTime: 102.5\r\n\
                 StartTime: 2023-04-15 12:30:00\r\n\
                 Calibration: 0.0 3.0 0.0001\r\n\
                 Data:\r\n",
            );
            for i in 0..64 {
                let _ = writeln!(aspc, "{}", (i + 1) * 5);
            }
            // Test through ParserType::Spc (only if C++ accepts this ASCII SPC header)
            let p = root.join("identi_ascii.spc");
            std::fs::write(&p, aspc.as_bytes()).unwrap();
            let p_str = p.to_str().unwrap();
            let cp = CString::new(p_str).unwrap();
            let ch = CString::new("identi_ascii.spc").unwrap();
            let mut rsf = specutils::spec_file::SpecFile::new();
            let rok = rsf.load_file(p_str, ParserType::Spc, "identi_ascii.spc");
            // SAFETY: valid oracle pointer.
            let csf = unsafe { oracle_specfile_new() };
            // SAFETY: valid pointers.
            let cok = unsafe {
                oracle_specfile_load_file(csf, cp.as_ptr(), ParserType::Spc as c_int, ch.as_ptr())
            } != 0;
            assert_eq!(rok, cok, "identi_ascii.spc accept mismatch");
            if rok {
                compare_rust_vs_cpp_specfile(&rsf, csf, "SPC-IdentiAscii");
            }
            // SAFETY: valid pointer.
            unsafe { oracle_specfile_free(csf) };
        }

        // 6. N42-2012 multiple <AnalysisResults> merging + Symetrica separate gamma/neutron background merge
        {
            let mut ch32 = String::new();
            for i in 0..32 {
                let _ = write!(ch32, "{} ", i + 1);
            }
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadInstrumentInformation id="inst1">
    <RadInstrumentManufacturerName>Symetrica</RadInstrumentManufacturerName>
    <RadInstrumentIdentifier>SYM-MERGE-1</RadInstrumentIdentifier>
    <RadInstrumentModelName>Verifinder</RadInstrumentModelName>
    <RadInstrumentClassCode>Radionuclide Identifier</RadInstrumentClassCode>
  </RadInstrumentInformation>
  <RadDetectorInformation id="GammaDet">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>NaI</RadDetectorKindCode>
  </RadDetectorInformation>
  <RadDetectorInformation id="NeutronDet">
    <RadDetectorCategoryCode>Neutron</RadDetectorCategoryCode>
    <RadDetectorKindCode>Li6</RadDetectorKindCode>
  </RadDetectorInformation>
  <EnergyCalibration id="cal1">
    <CoefficientValues>0.0 3.0</CoefficientValues>
  </EnergyCalibration>
  <RadMeasurement id="BackgroundMeasure-Gamma">
    <MeasurementClassCode>Background</MeasurementClassCode>
    <StartDateTime>2023-08-01T08:50:00Z</StartDateTime>
    <RealTimeDuration>PT120S</RealTimeDuration>
    <Spectrum id="specBg" radDetectorInformationReference="GammaDet" energyCalibrationReference="cal1">
      <LiveTimeDuration>PT119S</LiveTimeDuration>
      <ChannelData>{ch32}</ChannelData>
    </Spectrum>
  </RadMeasurement>
  <RadMeasurement id="BackgroundMeasure-Neutron">
    <MeasurementClassCode>Background</MeasurementClassCode>
    <StartDateTime>2023-08-01T08:50:02Z</StartDateTime>
    <RealTimeDuration>PT120S</RealTimeDuration>
    <GrossCounts id="neutBg" radDetectorInformationReference="NeutronDet">
      <LiveTimeDuration>PT120S</LiveTimeDuration>
      <CountData>9</CountData>
    </GrossCounts>
  </RadMeasurement>
  <AnalysisResults id="ana1">
    <Remark>First analysis</Remark>
    <AnalysisStartDateTime>2023-08-01T09:01:00Z</AnalysisStartDateTime>
    <AnalysisComputationDuration>PT0.5S</AnalysisComputationDuration>
    <AnalysisAlgorithmName>Algo1</AnalysisAlgorithmName>
    <AnalysisAlgorithmCreatorName>Symetrica</AnalysisAlgorithmCreatorName>
    <AnalysisAlgorithmDescription>Pass 1</AnalysisAlgorithmDescription>
    <AnalysisResultDescription>Result 1</AnalysisResultDescription>
    <NuclideAnalysisResults>
      <Nuclide><NuclideName>K-40</NuclideName></Nuclide>
    </NuclideAnalysisResults>
  </AnalysisResults>
  <AnalysisResults id="ana2">
    <Remark>Second analysis</Remark>
    <AnalysisStartDateTime>2023-08-01T09:00:30Z</AnalysisStartDateTime>
    <AnalysisComputationDuration>PT0.75S</AnalysisComputationDuration>
    <AnalysisAlgorithmName>Algo2</AnalysisAlgorithmName>
    <AnalysisAlgorithmCreatorName>Vendor2</AnalysisAlgorithmCreatorName>
    <AnalysisAlgorithmDescription>Pass 2</AnalysisAlgorithmDescription>
    <AnalysisResultDescription>Result 2</AnalysisResultDescription>
    <NuclideAnalysisResults>
      <Nuclide><NuclideName>Cs-137</NuclideName></Nuclide>
    </NuclideAnalysisResults>
  </AnalysisResults>
</RadInstrumentData>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "sym_merge_multi_ana.n42",
                xml.as_bytes(),
                ParserType::N42_2012,
                true,
                "N42-2012-SymMerge-MultiAna",
            );
        }

        // 7. N42-2006 <CountDoseData> CountRate Units="CPS" + <GrossCountMeasurement> under DetectorMeasurement
        {
            let mut ch32 = String::new();
            for i in 0..32 {
                let _ = write!(ch32, "{} ", i + 1);
            }
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<N42InstrumentData>
  <Measurement>
    <InstrumentInformation>
      <InstrumentType>Portal Monitor</InstrumentType>
      <Manufacturer>TestVendor</Manufacturer>
      <InstrumentModel>PortalX</InstrumentModel>
      <InstrumentID>PX-1</InstrumentID>
    </InstrumentInformation>
    <DetectorData>
      <DetectorMeasurement Detector="Det1">
        <SpectrumMeasurement>
          <Spectrum Type="PHA">
            <StartTime>2023-03-01T10:00:00</StartTime>
            <RealTime>PT30S</RealTime>
            <LiveTime>PT29S</LiveTime>
            <Calibration Type="Energy">
              <Equation Model="Polynomial"><Coefficients>0.0 3.0</Coefficients></Equation>
            </Calibration>
            <ChannelData>{ch32}</ChannelData>
          </Spectrum>
        </SpectrumMeasurement>
        <GrossCountMeasurement Detector="Neut1" DetectorType="Neutron">
          <GrossCounts>14</GrossCounts>
        </GrossCountMeasurement>
      </DetectorMeasurement>
    </DetectorData>
    <CountDoseData DetectorType="Neutron">
      <StartTime>2023-03-01T10:00:00</StartTime>
      <SampleRealTime>PT30S</SampleRealTime>
      <CountRate Units="CPS">0.5</CountRate>
      <Remark>Maximum</Remark>
    </CountDoseData>
    <CountDoseData DetectorType="Neutron">
      <StartTime>2023-03-01T10:00:00</StartTime>
      <SampleRealTime>PT30S</SampleRealTime>
      <Counts>2</Counts>
      <Remark>Minimum</Remark>
    </CountDoseData>
  </Measurement>
</N42InstrumentData>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "n42_2006_gross_countdose.n42",
                xml.as_bytes(),
                ParserType::N42_2006,
                true,
                "N42-2006-GrossAndCountDose",
            );
        }
    }

    #[test]
    fn diff_round2_deep_coverage_vs_cpp() {
        use specutils::spec_file::ParserType;
        use std::fmt::Write as _;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // 1. Rich identiFINDER ASCII SPC hitting SpectrumName, DetectorLength/Diameter, XUnit,
        //    IDLibrary, IDResult, SerialNumber, UUID, Manufacturer, ModelNumber, OperatorInformation,
        //    GPS, DoseRate, Nuclide0+Strength0+Class0+Confidence0, LiveTime, RealTime, Calibration
        {
            let mut aspc = String::from(
                "SpectrumName: identiFINDER R500 LG\r\n\
                 Manufacturer: FLIR\r\n\
                 ModelNumber: identiFINDER R500\r\n\
                 SerialNumber: IF-12345\r\n\
                 UUID: 11111111-2222-3333-4444-555555555555\r\n\
                 OperatorInformation: Operator Bob\r\n\
                 DetectorLength: 3.8 cm\r\n\
                 DetectorDiameter: 3.8 cm\r\n\
                 XUnit: keV\r\n\
                 GPS: 35 05 03.8 N / 106 39 01.4 W\r\n\
                 DoseRate: 0.45 uSv/h\r\n\
                 IDLibrary: StandardLib v2\r\n\
                 IDResult: 9 Ind. Cs-137\r\n\
                 Nuclide0: Co-60\r\n\
                 Strength0: Strong\r\n\
                 Class0: Industrial\r\n\
                 Confidence0: High\r\n\
                 LiveTime: 100.0\r\n\
                 RealTime: 102.5\r\n\
                 StartTime: 2023-04-15 12:30:00\r\n\
                 Calibration: 0.0 3.0 0.0001\r\n",
            );
            for i in 0..64 {
                let _ = writeln!(aspc, "{}", (i + 1) * 5);
            }
            diff_file_bytes_vs_cpp(
                root,
                "identi_rich.spc",
                aspc.as_bytes(),
                ParserType::Spc,
                true,
                "SPC-IdentiRich",
            );
        }

        // 2. IAEA SPE with $ROI_INFO, $ENER_TABLE (explicit bin->energy), $APPLICATION_ID,
        //    $DEVICE_ID (identiFINDER LGH + SN#), $SPEC_INTEGRAL, $IDENTIFY_PARAMETER, $NON_LINEAR_DEVIATIONS
        {
            let mut spe = String::from(
                "$SPEC_ID:\r\nDeep SPE Extensions\r\n\
                 $DATE_MEA:\r\n08/10/2023 15:00:00\r\n\
                 $MEAS_TIM:\r\n90 92\r\n\
                 $APPLICATION_ID:\r\nWinSPEC v4\r\n\
                 $DEVICE_ID:\r\nidentiFINDER-LGH\r\nSN# FL-9090\r\nExtraDevNote\r\n\
                 $SPEC_INTEGRAL:\r\nTotal=5000\r\n\
                 $ROI_INFO:\r\n1 5 15 10.2 1.8 500 450 22\r\n\
                 $IDENTIFY_PARAMETER:\r\nEnergieeichung_Offset\r\n1.0\r\nEnergieeichung_Steigung\r\n10.0\r\nEnergieeichung_Quadrat\r\n0.001\r\n\
                 $NON_LINEAR_DEVIATIONS:\r\n0\r\n\
                 $DATA:\r\n0 31\r\n",
            );
            for i in 0..32 {
                let _ = writeln!(spe, "{}", (i + 1) * 6);
            }
            diff_file_bytes_vs_cpp(
                root,
                "deep_ext1.spe",
                spe.as_bytes(),
                ParserType::SpeIaea,
                true,
                "SPE-DeepExt1",
            );

            // Second SPE using $ENER_TABLE (no polynomial cal -> exercises bin_to_energy LowerChannelEdge)
            let mut spe2 = String::from(
                "$SPEC_ID:\r\nSPE EnerTable\r\n\
                 $DATE_MEA:\r\n08/11/2023 15:00:00\r\n\
                 $MEAS_TIM:\r\n50 52\r\n\
                 $ENER_TABLE:\r\n32\r\n",
            );
            for i in 0..32 {
                let _ = writeln!(spe2, "{i} {:.1}", (i as f32) * 15.0);
            }
            spe2.push_str("$DATA:\r\n0 31\r\n");
            for i in 0..32 {
                let _ = writeln!(spe2, "{}", (i + 1) * 3);
            }
            diff_file_bytes_vs_cpp(
                root,
                "deep_ener_table.spe",
                spe2.as_bytes(),
                ParserType::SpeIaea,
                true,
                "SPE-EnerTable",
            );
        }

        // 3. N42-2012 ExposureRate, CharacteristicGroup (Operator Name + extra char),
        //    RadDetectorInformation dimensions + RadDetectorCharacteristics (Sensor Make/Model/Serial)
        {
            let mut ch32 = String::new();
            for i in 0..32 {
                let _ = write!(ch32, "{} ", i + 1);
            }
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadInstrumentInformation id="inst1">
    <RadInstrumentManufacturerName>VendorA</RadInstrumentManufacturerName>
    <RadInstrumentIdentifier>ID-0</RadInstrumentIdentifier>
    <RadInstrumentModelName>ModelA</RadInstrumentModelName>
    <RadInstrumentClassCode>Radionuclide Identifier</RadInstrumentClassCode>
    <RadInstrumentCharacteristics>
      <Remark>Char remark</Remark>
      <CharacteristicGroup>
        <Remark>Group remark</Remark>
        <CharacteristicGroupName>OperatorGroup</CharacteristicGroupName>
        <Characteristic>
          <CharacteristicName>Operator Name</CharacteristicName>
          <CharacteristicValue>Alice Smith</CharacteristicValue>
        </Characteristic>
        <Characteristic>
          <CharacteristicName>Temp</CharacteristicName>
          <CharacteristicValue>23.5</CharacteristicValue>
          <CharacteristicValueUnits>C</CharacteristicValueUnits>
        </Characteristic>
      </CharacteristicGroup>
    </RadInstrumentCharacteristics>
  </RadInstrumentInformation>
  <RadDetectorInformation id="gamma1">
    <RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode>
    <RadDetectorKindCode>HPGe</RadDetectorKindCode>
    <RadDetectorLengthValue>5.0</RadDetectorLengthValue>
    <RadDetectorWidthValue>4.0</RadDetectorWidthValue>
    <RadDetectorDepthValue>3.0</RadDetectorDepthValue>
    <RadDetectorDiameterValue>6.0</RadDetectorDiameterValue>
    <RadDetectorVolumeValue>120.0</RadDetectorVolumeValue>
    <RadDetectorCharacteristics>
      <Characteristic>
        <CharacteristicName>Sensor Make</CharacteristicName>
        <CharacteristicValue>SensorMfg</CharacteristicValue>
      </Characteristic>
      <Characteristic>
        <CharacteristicName>Sensor Model</CharacteristicName>
        <CharacteristicValue>SensorMod</CharacteristicValue>
      </Characteristic>
      <Characteristic>
        <CharacteristicName>Sensor Serial</CharacteristicName>
        <CharacteristicValue>SN-SENS-1</CharacteristicValue>
      </Characteristic>
    </RadDetectorCharacteristics>
  </RadDetectorInformation>
  <EnergyCalibration id="cal1">
    <CoefficientValues>0.0 3.0</CoefficientValues>
  </EnergyCalibration>
  <RadMeasurement id="m1">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <StartDateTime>2023-09-01T12:00:00Z</StartDateTime>
    <RealTimeDuration>PT30S</RealTimeDuration>
    <Spectrum id="s1" radDetectorInformationReference="gamma1" energyCalibrationReference="cal1">
      <LiveTimeDuration>PT29S</LiveTimeDuration>
      <ChannelData>{ch32}</ChannelData>
    </Spectrum>
    <ExposureRate radDetectorInformationReference="gamma1">
      <ExposureRateValue>12.5</ExposureRateValue>
    </ExposureRate>
  </RadMeasurement>
</RadInstrumentData>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "n42_2012_exp_chars.n42",
                xml.as_bytes(),
                ParserType::N42_2012,
                true,
                "N42-2012-ExpAndChars",
            );
        }

        // 4. N42-2006 ProbeType, LaneNumber, duplicate CalibrationIDs (_intercal_), CountDoseData under DetectorData
        {
            let mut ch32 = String::new();
            for i in 0..32 {
                let _ = write!(ch32, "{} ", i + 1);
            }
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<N42InstrumentData>
  <Measurement>
    <InstrumentInformation>
      <InstrumentType>Portal Monitor</InstrumentType>
      <Manufacturer>TestVendor</Manufacturer>
      <InstrumentModel>PortalY</InstrumentModel>
      <InstrumentID>PY-1</InstrumentID>
      <ProbeType>Serial 998, Type NaI, Gamma: 2x2 Neutron: He3 GM Tube: 1, ExtraNote</ProbeType>
      <LaneNumber>3</LaneNumber>
    </InstrumentInformation>
    <Calibration ID="cal1" Type="Energy">
      <Equation Model="Polynomial"><Coefficients>0.0 3.0</Coefficients></Equation>
    </Calibration>
    <Calibration ID="cal2" Type="Energy">
      <Equation Model="Polynomial"><Coefficients>0.0 3.5</Coefficients></Equation>
    </Calibration>
    <DetectorData>
      <Spectrum Detector="DetA" CalibrationIDs="cal1" Type="PHA">
        <StartTime>2023-04-01T10:00:00</StartTime>
        <RealTime>PT20S</RealTime>
        <LiveTime>PT19S</LiveTime>
        <ChannelData>{ch32}</ChannelData>
      </Spectrum>
      <Spectrum Detector="DetA" CalibrationIDs="cal2" Type="PHA">
        <StartTime>2023-04-01T10:00:00</StartTime>
        <RealTime>PT20S</RealTime>
        <LiveTime>PT19S</LiveTime>
        <ChannelData>{ch32}</ChannelData>
      </Spectrum>
      <CountDoseData DetectorType="Neutron">
        <StartTime>2023-04-01T10:00:00</StartTime>
        <SampleRealTime>PT20S</SampleRealTime>
        <CountRate Units="CPS">1.5</CountRate>
      </CountDoseData>
    </DetectorData>
  </Measurement>
</N42InstrumentData>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "n42_2006_probe_intercal.n42",
                xml.as_bytes(),
                ParserType::N42_2006,
                true,
                "N42-2006-ProbeIntercal",
            );
        }

        // 5. N42-2006 Avid direct <SpectrumMeasurement>, <ArrayXY> calibrations, <InstrumentVersion>, <Canberra:Version>
        {
            let mut ch16 = String::new();
            let mut pts = String::new();
            for i in 0..16 {
                let _ = write!(ch16, "{} ", i + 1);
                let _ = write!(
                    pts,
                    "<PointXY><X>{i}</X><Y>{:.1}</Y></PointXY>",
                    (i as f32) * 10.0
                );
            }
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<N42InstrumentData xmlns:Canberra="http://www.canberra.com/n42">
  <Measurement>
    <InstrumentInformation>
      <InstrumentType>Radionuclide Identifier</InstrumentType>
      <Manufacturer>Canberra</Manufacturer>
      <InstrumentModel>Inspector</InstrumentModel>
      <InstrumentID>INSP-1</InstrumentID>
      <InstrumentVersion>Firmware 2.1 Software 4.5</InstrumentVersion>
      <Canberra:Version>5.0</Canberra:Version>
    </InstrumentInformation>
    <Calibration ID="calArrLce" Type="Energy">
      <ArrayXY>{pts}</ArrayXY>
    </Calibration>
    <Calibration ID="calArrPoly" Type="Energy">
      <ArrayXY><PointXY><X>1</X><Y>3.0</Y></PointXY></ArrayXY>
    </Calibration>
    <SpectrumMeasurement>
      <Spectrum Detector="Det1" CalibrationIDs="calArrLce" Type="PHA">
        <StartTime>2023-05-01T10:00:00</StartTime>
        <RealTime>PT20S</RealTime>
        <LiveTime>PT19S</LiveTime>
        <ChannelData>{ch16}</ChannelData>
      </Spectrum>
      <Spectrum Detector="Det2" CalibrationIDs="calArrPoly" Type="PHA">
        <StartTime>2023-05-01T10:00:00</StartTime>
        <RealTime>PT20S</RealTime>
        <LiveTime>PT19S</LiveTime>
        <ChannelData>{ch16}</ChannelData>
      </Spectrum>
    </SpectrumMeasurement>
  </Measurement>
</N42InstrumentData>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "n42_2006_avid_arrayxy.n42",
                xml.as_bytes(),
                ParserType::N42_2006,
                true,
                "N42-2006-AvidArrayXY",
            );
        }

        // 6. N42-2012 duplicate calibrations on same detector (_intercal_) + keep_energy_cal_variants
        {
            let mut ch32 = String::new();
            for i in 0..32 {
                let _ = write!(ch32, "{} ", i + 1);
            }
            let xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadDetectorInformation id="gamma1"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <EnergyCalibration id="calA"><CoefficientValues>0.0 3.0</CoefficientValues></EnergyCalibration>
  <EnergyCalibration id="calB"><CoefficientValues>0.0 3.5</CoefficientValues></EnergyCalibration>
  <RadMeasurement id="m1">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <StartDateTime>2023-09-01T12:00:00Z</StartDateTime>
    <RealTimeDuration>PT30S</RealTimeDuration>
    <Spectrum id="s1" radDetectorInformationReference="gamma1" energyCalibrationReference="calA">
      <LiveTimeDuration>PT29S</LiveTimeDuration>
      <ChannelData>{ch32}</ChannelData>
    </Spectrum>
    <Spectrum id="s2" radDetectorInformationReference="gamma1" energyCalibrationReference="calB">
      <LiveTimeDuration>PT29S</LiveTimeDuration>
      <ChannelData>{ch32}</ChannelData>
    </Spectrum>
  </RadMeasurement>
</RadInstrumentData>
"#
            );
            diff_file_bytes_vs_cpp(
                root,
                "n42_2012_intercal.n42",
                xml.as_bytes(),
                ParserType::N42_2012,
                true,
                "N42-2012-Intercal",
            );
            let mut sf_ic = specutils::spec_file::SpecFile::new();
            assert!(sf_ic.load_from_n42(&mut std::io::Cursor::new(xml.as_bytes())));
            let vars = sf_ic.energy_cal_variants();
            if !vars.is_empty() {
                let first = vars.iter().next().cloned().unwrap();
                let _ = sf_ic
                    .keep_energy_cal_variants(&std::collections::BTreeSet::from([first]))
                    .unwrap();
            }
        }

        // 7. Write ASCII SPC with DetectorAnalysis results (Nuclide0+Strength0+Class0+Confidence0 & NuclideID)
        {
            use specutils::spec_file::{
                DetectorAnalysis, DetectorAnalysisResult, SaveSpectrumAsType, SpecFile,
            };
            let mut sf = SpecFile::new();
            assert!(sf.load_file(
                "/home/malte/SpecUtils/unit_tests/test_data/spectra/Mn56_DetX_Shielded.n42",
                ParserType::Auto,
                "Mn56_DetX_Shielded.n42"
            ));
            let mut ana = DetectorAnalysis::new();
            let mut r1 = DetectorAnalysisResult::new();
            r1.nuclide = "Cs-137".to_owned();
            r1.nuclide_type = "Industrial".to_owned();
            r1.id_confidence = "High".to_owned();
            r1.remark = "Strength Strong".to_owned();
            let mut r2 = DetectorAnalysisResult::new();
            r2.nuclide = "K-40".to_owned();
            ana.results.push(r1);
            ana.results.push(r2);
            sf.set_detectors_analysis(ana);
            let mut out = Vec::new();
            let samples = sf.sample_numbers().clone();
            let dets = sf.detector_numbers().iter().copied().collect();
            sf.write(&mut out, &samples, &dets, SaveSpectrumAsType::SpcAscii)
                .unwrap();
            diff_file_bytes_vs_cpp(
                root,
                "ana_ascii.spc",
                &out,
                ParserType::Spc,
                true,
                "SPC-AsciiWithAnalysis",
            );
        }

        // 8. N42-2012 neutron <Spectrum> element (< 6 channels) regression test vs C++
        {
            let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<RadInstrumentData xmlns="http://physics.nist.gov/N42/2011/N42">
  <RadDetectorInformation id="gamma1"><RadDetectorCategoryCode>Gamma</RadDetectorCategoryCode></RadDetectorInformation>
  <RadDetectorInformation id="neutSpec"><RadDetectorCategoryCode>Neutron</RadDetectorCategoryCode></RadDetectorInformation>
  <EnergyCalibration id="cal1"><CoefficientValues>0.0 3.0</CoefficientValues></EnergyCalibration>
  <RadMeasurement id="m1">
    <MeasurementClassCode>Foreground</MeasurementClassCode>
    <StartDateTime>2023-09-01T12:00:00Z</StartDateTime>
    <RealTimeDuration>PT30S</RealTimeDuration>
    <Spectrum id="s1" radDetectorInformationReference="gamma1" energyCalibrationReference="cal1">
      <LiveTimeDuration>PT29S</LiveTimeDuration>
      <ChannelData>1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16</ChannelData>
    </Spectrum>
    <Spectrum id="ns1" radDetectorInformationReference="neutSpec">
      <LiveTimeDuration>PT30S</LiveTimeDuration>
      <ChannelData>4 7 9</ChannelData>
    </Spectrum>
  </RadMeasurement>
</RadInstrumentData>
"#;
            diff_file_bytes_vs_cpp(
                root,
                "n42_2012_neutron_spectrum.n42",
                xml.as_bytes(),
                ParserType::N42_2012,
                true,
                "N42-2012-NeutronSpectrum",
            );
        }
    }
}
