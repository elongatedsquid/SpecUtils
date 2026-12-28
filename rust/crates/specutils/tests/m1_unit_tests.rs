#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Ported unit tests for Milestone 1 foundation modules:
//! `test_safe_get_line.cpp`, `test_utf8_str_len.cpp`, `test_utf8_limit_str_size.cpp`,
//! `test_string_functions.cpp`, `test_split_to_floats_and_ints.cpp`,
//! `test_time_from_string.cpp`, `test_iso_time_string.cpp`, `test_filesystem_functions.cpp`.

use std::io::Cursor;
use std::path::PathBuf;

use specutils::{date_time, filesystem, parse_utils, serial_to_detector_model, string_algo};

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
fn safe_get_line_cases() {
    let cases = [
        ("1 Hello", 1usize),
        ("1 Hello\n", 2),
        ("2 Hello\r", 2),
        ("3 Hello\n\r", 3),
        ("3.5 Hello\r\n", 2),
        ("4 Hello\ra", 2),
        ("5 Hello\ra\n", 3),
        ("6 Hello\ra\na", 3),
        ("7 Hello\r\n", 2),
        ("8 Hello\r\na", 2),
        ("9 Hello\n\n", 3),
        ("10 Hello\naaa\n", 3),
        ("11 Hello\naaa\na", 3),
    ];
    for (input, expected) in cases {
        let mut reader = parse_utils::SafeLineReader::new(Cursor::new(input.as_bytes()));
        let mut line = String::new();
        let mut count = 0usize;
        while reader.next_line_str(&mut line, 0).unwrap() {
            count += 1;
        }
        assert_eq!(count, expected, "input={input:?}");
    }
}

#[test]
fn safe_get_line_len_limited_cases() {
    let cases = [
        ("1 Hello", 100usize, 1usize, "1 Hello"),
        ("1 Hello", 5, 2, "lo"),
        ("1 Hello", 1, 7, "o"),
        ("1.1 Hello\n", 1, 10, ""),
        ("2\nHello\r", 1, 7, ""),
        ("3 Hello\n\r", 3, 5, ""),
        ("3.5 Hello\r\n", 3, 4, ""),
        ("4 Hello\ra", 4, 3, "a"),
        ("5 Hello\ra\n", 4, 4, ""),
        ("6 Hello\ra\na", 100, 3, "a"),
        ("7 Hello\r\n", 100, 2, ""),
        ("\n7.5 Hello\r\n", 100, 3, ""),
        ("7.6 Hello", 6, 2, "llo"),
        ("\r\n8 Hello\r\na", 3, 5, "a"),
        ("9 Hello\n\n", 10, 3, ""),
        ("10 Hello\naaa\n", 100, 3, ""),
        ("11 Hello\naaa\na", 100, 3, "a"),
    ];
    for (input, limit, expected_lines, expected_last) in cases {
        let mut reader = parse_utils::SafeLineReader::new(Cursor::new(input.as_bytes()));
        let mut line = String::new();
        let mut lines = Vec::new();
        while reader.next_line_str(&mut line, limit).unwrap() {
            lines.push(line.clone());
        }
        assert_eq!(
            lines.len(),
            expected_lines,
            "input={input:?} limit={limit} lines={lines:?}"
        );
        assert_eq!(
            lines.last().map(String::as_str),
            Some(expected_last),
            "input={input:?}"
        );
    }
}

#[test]
fn utf8_str_len_and_limit_ported() {
    let len_cases = [
        ("", 0usize),
        ("A", 1),
        ("AAA", 3),
        ("÷aõa", 4),
        ("ⓧⓧaaa", 5),
        ("aⓧⓧaaa", 6),
        ("aⓧaⓧaaa", 7),
        ("aⓧ\nⓧaaa", 7),
        ("aⓧ\nⓧaaa÷", 8),
        ("aⓧ\nⓧaaa÷\n", 9),
    ];
    for (s, expected) in len_cases {
        assert_eq!(string_algo::utf8_str_len(s.as_bytes()), expected);
    }

    let limit_cases = [
        ("", 0usize, ""),
        ("", 5, ""),
        ("AAAA", 0, ""),
        ("AAAA", 1, "A"),
        ("AAAA", 4, "AAAA"),
        ("ⓧ", 0, ""),
        ("ⓧ", 1, ""),
        ("ⓧ", 2, ""),
        ("ⓧ", 3, "ⓧ"),
        ("aⓧ", 1, "a"),
        ("ⓧⓧ", 3, "ⓧ"),
        ("ⓧⓧaaa", 6, "ⓧⓧ"),
        ("ⓧⓧaaa", 7, "ⓧⓧa"),
        ("aaⓧⓧaaa", 5, "aaⓧ"),
        ("aaⓧⓧaaa", 6, "aaⓧ"),
        ("aaⓧⓧaaa", 7, "aaⓧ"),
        ("÷aõa", 5, "÷aõ"),
        ("÷aõa", 3, "÷a"),
        ("÷aõa", 2, "÷"),
        ("÷aõa", 1, ""),
        ("a÷aõa", 1, "a"),
    ];
    for (input, max_b, expected) in limit_cases {
        let mut s = input.to_owned();
        string_algo::utf8_limit_str_size(&mut s, max_b);
        assert_eq!(s, expected, "input={input:?} max_b={max_b}");
    }
}

#[test]
fn string_functions_golden_txt_files() {
    let root = repo_root();
    let in_bytes =
        std::fs::read(root.join("unit_tests/test_data/txt/test_string_functions_input.txt"))
            .unwrap();
    let out_bytes =
        std::fs::read(root.join("unit_tests/test_data/txt/test_string_functions_output.txt"))
            .unwrap();

    let read_lines = |data: &[u8]| -> Vec<String> {
        let mut r = parse_utils::SafeLineReader::new(Cursor::new(data));
        let mut line = String::new();
        let mut lines = Vec::new();
        while r.next_line_str(&mut line, 0).unwrap() {
            lines.push(line.clone());
        }
        lines
    };

    let tests = read_lines(&in_bytes);
    let expected = read_lines(&out_bytes);
    assert!(!tests.is_empty());
    assert!(!expected.is_empty());

    let mut i1 = 0usize;
    let mut i2 = 0usize;
    // Section 1: trim
    while i1 < tests.len() && i2 < expected.len() && tests[i1].starts_with('1') {
        assert!(expected[i2].starts_with('1'));
        let mut t = tests[i1][2..].to_owned();
        string_algo::trim(&mut t);
        assert_eq!(t, &expected[i2][2..]);
        i1 += 1;
        i2 += 1;
    }
    // Section 2: to_lower_ascii (ASCII lines only, matching C++ test)
    while i1 < tests.len() && i2 < expected.len() && tests[i1].starts_with('2') {
        assert!(expected[i2].starts_with('2'));
        let mut t = tests[i1][2..].to_owned();
        if string_algo::utf8_str_len(t.as_bytes()) == t.len() {
            string_algo::to_lower_ascii(&mut t);
            assert_eq!(t, &expected[i2][2..]);
        }
        i1 += 1;
        i2 += 1;
    }
}

#[test]
fn filesystem_temp_dir_operations_and_symlink_cycle() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().to_str().unwrap();

    let sub = filesystem::append_path(base, "sub");
    assert_eq!(filesystem::create_directory(&sub), 1);
    assert_eq!(filesystem::create_directory(&sub), -1);
    assert!(filesystem::is_directory(&sub));
    assert!(filesystem::can_rw_in_directory(&sub));

    let f1 = filesystem::append_path(&sub, "a.n42");
    let f2 = filesystem::append_path(&sub, "b.txt");
    std::fs::write(&f1, vec![b'x'; 200]).unwrap();
    assert!(filesystem::is_file(&f1));
    assert_eq!(filesystem::file_size(&f1), 200);
    assert!(!filesystem::likely_not_spec_file(&f1));
    assert!(filesystem::likely_not_spec_file(&filesystem::append_path(
        &sub, "pic.jpg"
    )));

    assert!(filesystem::rename_file(&f1, &f2));
    assert!(!filesystem::is_file(&f1));
    assert!(filesystem::is_file(&f2));
    assert_eq!(filesystem::load_file_data(&f2).unwrap().len(), 200);

    // Create a symlink cycle pointing back to `base` and ensure `recursive_ls` terminates.
    #[cfg(unix)]
    {
        let loop_link = filesystem::append_path(&sub, "loop_parent");
        std::os::unix::fs::symlink(base, &loop_link).unwrap();
        let all = filesystem::recursive_ls(base, "");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0], f2);
        let filtered = filesystem::recursive_ls(base, ".TXT");
        assert_eq!(filtered.len(), 1);
        let dirs = filesystem::ls_directories_in_directory(base);
        assert_eq!(dirs.len(), 1);
        let files_top = filesystem::ls_files_in_directory(base, "");
        assert!(files_top.is_empty());
    }

    let mut canon = filesystem::append_path(&sub, "./b.txt");
    assert!(filesystem::make_canonical_path(&mut canon, ""));
    assert!(canon.ends_with("/sub/b.txt"));

    let tmpname = filesystem::temp_file_name("spec", base);
    assert!(tmpname.starts_with(base));
    assert!(!tmpname.contains('%'));

    assert!(filesystem::remove_file(&f2));
    assert!(!filesystem::is_file(&f2));
}

#[test]
fn date_time_iso_roundtrip_and_serial_csv() {
    let tp = date_time::TimePoint::from_ymd_hms_micro(2014, 4, 14, 14, 12, 1, 621_543).unwrap();
    let iso = date_time::to_iso_string(tp);
    let ext = date_time::to_extended_iso_string(tp);
    assert_eq!(iso, "20140414T141201.621543");
    assert_eq!(ext, "2014-04-14T14:12:01.621543");
    assert_eq!(
        date_time::time_from_string(iso, date_time::DateParseEndianType::MiddleEndianFirst),
        tp
    );
    assert_eq!(
        date_time::time_from_string(ext, date_time::DateParseEndianType::MiddleEndianFirst),
        tp
    );

    // SerialToDetectorModel CSV lookup
    let tmp = tempfile::tempdir().unwrap();
    let csv_path = tmp.path().join("serials.csv");
    std::fs::write(
        &csv_path,
        "SerialToDetectorModelVersion,0,0\n# comment\n1924,DetectiveEx\n4501,DetectiveEx100\n",
    )
    .unwrap();
    serial_to_detector_model::set_detector_model_input_csv(csv_path.to_str().unwrap());
    assert_eq!(
        serial_to_detector_model::detective_model_from_serial("Detective EX S06143438 1924"),
        serial_to_detector_model::DetectorModel::DetectiveEx
    );
    assert_eq!(
        serial_to_detector_model::detective_model_from_serial("4501"),
        serial_to_detector_model::DetectorModel::DetectiveEx100
    );
    assert_eq!(
        serial_to_detector_model::detective_model_from_serial("99999"),
        serial_to_detector_model::DetectorModel::UnknownSerialNumber
    );
}
