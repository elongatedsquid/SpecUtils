# Migration Plan: SpecUtils → Rust

> Status: COMPLETED (2026-12-28) — All 22 in-scope core library modules ported (`crates/specutils`, `#![forbid(unsafe_code)]`, 0 C dependencies) with 0 diffs against C++ `build_cpp/libSpecUtils.a` oracle (`crates/specutils-diff`). No C ABI crate per user scope.

## 1. Summary
- **Source language(s):** C++11/17 (`SpecUtils/` + `src/`: 56 files, ~56.7k non-blank LOC / 70.8k total lines; `bindings/c/`: 2 files, ~3.6k non-blank LOC / 4.45k total lines). Vendored 3rd-party C++ headers (`3rdparty/`: RapidXML, Howard Hinnant `date`, `nlohmann/json`, `inja`, Boost hash) are replaced by Rust crates rather than translated.
- **Target:** Rust Edition 2024, `rustc 1.98.1` (stable), MSRV `1.85`, license `LGPL-2.1-or-later`.
- **Host/Oracle environment:** Linux x86_64 (little-endian), GCC 16.2.1 (`-O3` Release, `SpecUtils_FLT_PARSE_METHOD=FromChars`).
- **Strategy:** **Incremental, module-by-module port (leaves first)** into a new Cargo workspace under `rust/`, keeping the entire C++ codebase untouched as a live differential-testing oracle. A dev-only crate (`crates/specutils-diff`) links `build_cpp/libSpecUtils.a` via `cc`/`build.rs` to run in-process differential tests directly against the original C++ implementation for every ported module.
- **Scope:**
  - `crates/specutils`: Pure-Rust core library (`#![forbid(unsafe_code)]`, zero C dependencies) covering all 15 headers and 41 C++ source files in `SpecUtils/` + `src/`, with Cargo features mirroring CMake options:
    - `d3-chart` (default on) + `d3-static` (default on — embeds `d3_resources/{d3.v3.min.js,SpectrumChartD3.js,SpectrumChartD3.css}`)
    - `uri-spectra` (default off; tested via `--all-features`) — `UriSpectrum`, `UriLossySpectrum`, `SpecFile_uri`, CNF embedded background files, using pure-Rust `flate2` (`miniz_oxide`)
    - `templates` (default off; tested via `--all-features`) — `SpecFile_template` via `minijinja`
    - `equality-checks` (default off; tested via `--all-features`) — `equal_enough` functions
    - `no-threading` (default off) — disables parallelism in `SpecUtilsAsync`
  - `crates/specutils-diff`: Dev-only differential harness linking C++ `libSpecUtils.a` for side-by-side testing and high-volume randomized differential verification.
  - `d3_resources/*.js/.css`: Kept as static assets embedded into `crates/specutils` (not rewritten in Rust).
- **Out of scope (for this migration):**
  - C ABI (`bindings/c`), Python (`bindings/python`), Node (`bindings/node`), Java JNI/SWIG (`bindings/java`, `bindings/swig`), C# (`bindings/csharp`), and WASM (`bindings/wasm`) bindings.
  - New features, API redesigns, or algorithmic refactors before equivalence is proven.
  - Deleting or modifying any original C++ source files.

## 2. Public surface to preserve
| Kind | Item | Notes |
|------|------|-------|
| Library API | `SpecUtils::StringAlgo` (`trim`, `split`, `parse_float`/`double`/`int`, `split_to_floats`/`ints`/`long_longs`, UTF-8/UTF-16/CP1251/CP1252, `printCompact`, `sequencesToBriefString`, `levenshtein_distance`) | Exact whitespace (`\f\n\r\t\v `), ASCII case folding, invalid UTF-8 handling, `cambio_zero_compress_fix`, banker's rounding in `printCompact` |
| Library API | `SpecUtils::CubicSpline` (`create_cubic_spline`, `eval_cubic_spline`, `create_cubic_spline_for_dev_pairs`, `create_inverse_dev_pairs_cubic_spline`) | Non-standard clamping outside bounds; duplicate-x min-y filtering |
| Library API | `SpecUtils::DateTime` (`time_point_t` µs epoch, `is_special`, `to_iso_string`, `to_extended_iso_string`, `to_common_string`, `to_vax_string`, `time_from_string`, `time_duration_string_to_seconds`, `delimited_duration_string_to_seconds`, `get_cpu_time`, `get_wall_time`) | Timezones discarded; 4 `DateParseEndianType` modes; partial-parse behavior on ISO durations |
| Library API | `SpecUtils::ParseUtils` (`safe_get_line`, `expand_counted_zeros`, `compress_to_counted_zeros`, lat/lon DMS parsers, remark extractors, `dose_units_usvPerH`, `convert_n42_instrument_type_from_2006_to_2012`, `float_to_integral`, binary POD I/O) | `float_to_integral` NaN/Inf→0, round-half-away-from-zero, clamping |
| Library API | `SpecUtils::Filesystem` (`remove_file`, `is_file`, `rename_file`, `is_directory`, `create_directory`, `can_rw_in_directory`, `append_path`, `filename`, `parent_path`, `file_extension`, `file_size`, `temp_dir`, `is_absolute_path`, `get_working_path`, `temp_file_name`, `make_canonical_path`, `recursive_ls`, `ls_files_in_directory`, `ls_directories_in_directory`, `fs_relative`, `lexically_normalize_path`, `load_file_data`, `likely_not_spec_file`) | Exact path normalization/parent_path quirks, symlink cycle detection, `sm_recursive_ls_max_depth=25`, `sm_ls_max_results=100000` |
| Library API | `SpecUtilsAsync` (`num_logical_cpu_cores`, `num_physical_cpu_cores`, `ThreadPool`, `do_asyncronous_work`) | Supports `no-threading` feature |
| Library API | `SerialToDetectorModel` (`set_detector_model_input_csv`, `DetectorModel`, `detective_model_from_serial`, `guess_detective_model_from_serial`) | Lazy thread-safe CSV loading |
| Library API | `SpecUtils::EnergyCalibration` (`EnergyCalType`, `EnergyCalibration`, binning/channel/energy solvers, deviation pair splines, `rebin_by_lower_edge`, `CALp` read/write, `fit_poly_energy_cal_from_points`) | Strong exception safety; up to 9 equal leading lower energies nudged down; `sm_max_channels = 131072` |
| Library API | `SpecUtils::Location` (`GeographicPoint`, `RelativeLocation`, `Orientation`, `LocationState` + N42-2012 XML read/write) | NaN sentinels; swapped y/z cartesian/polar convention |
| Library API | `CAMInputOutput::CAMIO` | Canberra Genie 2000 binary CAM/CNF block reader/writer, VAX/IEEE floats, peaks, nuclides, efficiency curves, embedded files |
| Library API | `SpecUtils::SpecFile`, `Measurement`, `DetectorAnalysis`, `DetectorAnalysisResult`, `MultimediaData` | 27 `ParserType` inputs (~100+ format variants), 18 `SaveSpectrumAsType` writers, `cleanup_after_load`, `mark_summed_detectors_as_derived`, `sum_measurements`, `rebin`, `generate_psuedo_uuid`, `equal_enough` |
| Feature API | `D3SpectrumExport` | Self-contained HTML/JS/JSON chart export + `escape_json_text` |
| Feature API | `SpecUtils::UriSpectrum` & `UriLossySpectrum` | `RADDATA://` QR/URI encoding/decoding (Base45, Base64url, StreamVByte, CRC-16/ARC, DEFLATE, sym8 wavelet + Anscombe lossy compression) |
| Feature API | `SpecFile::write_template` | Inja-compatible template rendering via `minijinja` |
| C ABI | `bindings/c/SpecUtils_c.h` (`SpecUtils_*` functions) | Opaque handles, counted refs, ownership tracking, no panics across FFI |

## 3. Baseline (Phase 1)
- **Existing tests:** 14/14 CTest suites passing (run twice consecutively: 18.90s and 19.13s, 0 failures, 0 flaky tests).
  - Suites: `TestEnergyCalibration`, `TestIsoTimeString`, `TestSafeGetLine`, `TestTimeFromString`, `TestUtilityStringFunctions`, `TestSplitToFloats`, `TestUtf8LimitStrSize`, `TestUtf8StrLen`, `TestCubicSpline`, `testUtilityFilesystemFunctions`, `TestRebinByLowerEnergy`, `TestSpecFileRoundtrip`, `test_uri_spectrum`, `test_c_interface`.
  - Command: `ctest --test-dir build_cpp --output-on-failure`
- **Existing test data:** `unit_tests/test_data/{datetimes.txt, spectra/Mn56_DetX_Shielded.n42, txt/test_string_functions_*.txt}` and `bindings/python/examples/passthrough.n42`.
- **Characterization/golden tests to generate per module:** Because unit test coverage is thin for many format parsers (e.g. `pcf`, `spc`, `chn`, `spe`, `csv`, `gr135`, `aram`, `lis`, `lzs`, `phd`, `tka`, `asc`, `lsrm`, `mca`, `spmdf`, `mps`, `multiact`, `mpa`, `uraider`, `radiacode`, `xml_other`, `json`, `aspect`), Phase 1/5 will pair every module with synthetic + real spectrum golden fixtures produced by the C++ oracle and in-process differential tests via `crates/specutils-diff`.
- **Flaky/excluded tests:** None.

## 4. Module mapping (in porting order, leaves first)

| # | Original | Rust location (`crates/specutils/src/`) | Types / ownership | Errors | Concurrency | Crates | Risks (pitfalls §) | Tests / Diff |
|---|----------|-----------------------------------------|-------------------|--------|-------------|--------|--------------------|--------------|
| 1 | `SpecUtils/CubicSpline.h`, `src/CubicSpline.cpp` | `cubic_spline.rs` | `DerivativeType`, `CubicSplineNode`, slices `&[(f32, f32)]` | `SpecUtilsError::CubicSpline` | none | — | §2 float rounding, non-standard clamping | `test_cubic_spline` + proptest diff |
| 2 | `SpecUtils/StringAlgo.h`, `src/StringAlgo.cpp` | `string_algo.rs` | `&str`/`&[u8]` in, `String`/`Vec<T>` out | `bool`/Option (matches C++) | none | — | §2 `printCompact` ties-to-even, §3 C `isspace` (`\v`/`\f`), invalid UTF-8, `cambio_zero_compress_fix`, CP1251/CP1252 | `test_string_functions`, `test_split_to_floats_and_ints`, `test_utf8_*` + millions-case diff |
| 3 | `SpecUtils/SpecUtilsAsync.h`, `src/SpecUtilsAsync.cpp` | `async_pool.rs` | `ThreadPool`, `do_asynchronous_work` | `Result<(), SpecUtilsError>` | `std::thread` / `rayon` (or serial under `no-threading`) | `rayon` (opt) | §11 exception capture & join semantics | Unit + concurrency tests |
| 4 | `SpecUtils/DateTime.h`, `src/DateTime.cpp` | `date_time.rs` | `TimePoint(i64)` (µs since Unix epoch), `DateParseEndianType` | `Result<f64, SpecUtilsError>` / special sentinel `0` | none | `chrono` | §7 naive UTC µs, `is_special` min/max/0, 50+ date formats, partial ISO duration parse | `test_iso_time_string`, `test_time_from_string`, `datetimes.txt` + diff |
| 5 | `SpecUtils/ParseUtils.h`, `src/ParseUtils.cpp` | `parse_utils.rs` | Stream/slice helpers, `float_to_integral` trait | `Result` / `Option` / `-999.9` | none | — | §1 float→int UB/clamping, §3 `\r\n`/`\r`/`\n` in `safe_get_line`, §2 `10*FLT_MIN` threshold | `test_safe_get_line` + diff |
| 6 | `SpecUtils/Filesystem.h`, `src/Filesystem.cpp` | `filesystem.rs` | UTF-8 `&str`/`String` paths + `Path` internally | `bool`/`i32`/`Result` | none | `rand` (for `temp_file_name`) | §10 `parent_path`/`lexically_normalize_path`/`fs_relative` string rules, symlink cycle guard, max depth/results | `test_filesystem_functions` + diff |
| 7 | `SpecUtils/SerialToDetectorModel.h`, `src/SerialToDetectorModel.cpp` | `serial_to_detector_model.rs` | `DetectorModel`, `DetectorModelInfo`, `LazyLock`/`Mutex` cache | `DetectorModel::NotInitialized` | `Mutex` | — | §13 lazy init, serial number hash | Unit + diff |
| 8 | `SpecUtils/EnergyCalibration.h`, `src/EnergyCalibration.cpp` | `energy_calibration.rs` | `EnergyCalType`, `EnergyCalibration`, `Arc<Vec<f32>>` energies, cached splines | `SpecUtilsError::EnergyCalibration` | none (`Send+Sync`) | — | §2 algebraic vs binary search, rebin conservation, leading-equal-energy nudging, strong exception safety | `test_energy_calibration`, `test_rebin_by_lower_energy` + diff |
| 9 | `SpecUtils/RapidXmlUtils.hpp` | `xml_dom.rs` | Permissive byte-oriented XML DOM & writer helpers (`XmlDoc`, `XmlNode`) | `SpecUtilsError::Xml` | none | `quick-xml` | §3 non-UTF-8 bytes, case-insensitive lookup, optional namespaces (`_nso`), entity decoding | Unit + N42 XML diff |
| 10 | `SpecUtils/SpecFile_location.h`, `src/SpecFile_location.cpp` | `location.rs` | `GeographicPoint`, `RelativeLocation`, `Orientation`, `LocationState` | `SpecUtilsError` | none | — | §2 NaN sentinels, swapped y/z polar/cartesian | Unit + N42 roundtrip diff |
| 11 | `SpecUtils/SpecFile.h`, `src/SpecFile.cpp` | `spec_file/mod.rs`, `measurement.rs`, `analysis.rs`, `multimedia.rs` | `SpecFile`, `Measurement`, `DetectorAnalysis`, `MultimediaData`, `Arc<Vec<f32>>` counts | `SpecUtilsError` | `Send+Sync` (no recursive mutex in Rust core) | — | §4 sort order (`sample_number`, `detector_number`, `start_time`), `generate_psuedo_uuid` exact Boost-compatible hash, `cleanup_after_load`, `mark_summed_detectors_as_derived` | Core unit tests + roundtrip diff |
| 12 | `src/SpecFile_n42.cpp` | `spec_file/n42.rs` | N42-2006 & N42-2012 reader/writer | `SpecUtilsError` | parallel decode via `async_pool` | `quick-xml` | §2 float formatting, §3 UTF-16 hack, RSI envelope hack, derived data, analysis results | `Mn56_DetX_Shielded.n42`, `passthrough.n42`, roundtrip + diff |
| 13 | `src/SpecFile_pcf.cpp`, `src/SpecFile_asc.cpp` | `spec_file/pcf.rs`, `spec_file/asc.rs` | Binary PCF & GADRAS ASCII parsers/writers | `SpecUtilsError` | none | — | §1 little-endian binary structs, 64-channel padding, PCF tags, DNDO metadata | Roundtrip + diff |
| 14 | `src/SpecFile_chn.cpp`, `src/SpecFile_spc.cpp`, `src/SpecFile_aspect.cpp` | `spec_file/chn.rs`, `spec_file/spc.rs`, `spec_file/aspect.rs` | ORTEC CHN, binary/ASCII SPC, ASPECT SPC | `SpecUtilsError` | none | — | §1 binary record alignment, CP1251 text, date encoding | Roundtrip + diff |
| 15 | `src/SpecFile_spe.cpp`, `src/SpecFile_csv.cpp`, `src/SpecFile_tka.cpp` | `spec_file/spe.rs`, `spec_file/csv.rs`, `spec_file/tka.rs` | IAEA SPE, CSV/TXT/GR135-txt/SRPM210/RadAssist/D3S, TKA | `SpecUtilsError` | none | — | §3 `\r\n` vs `\n\r` line endings, heuristic format detection | Roundtrip + diff |
| 16 | `SpecUtils/CAMIO.h`, `src/CAMIO.cpp`, `src/SpecFile_cnf.cpp` | `camio.rs`, `spec_file/cnf.rs` | Canberra CAM/CNF reader/writer (`CAMIO`, `CnfGenieExtras`) | `SpecUtilsError` | none | `flate2` (for embedded ZIP) | §1 PDP-11/VAX float decoding, block directory >28 entries, CP1252, nested embedded files | Roundtrip + CAM unit tests + diff |
| 17 | `src/SpecFile_gr135.cpp`, `src/SpecFile_mps.cpp`, `src/SpecFile_spmdf.cpp`, `src/SpecFile_lis.cpp`, `src/SpecFile_multiact.cpp` | `spec_file/{gr135,mps,spmdf,lis,multiact}.rs` | Exploranium GR-130/135, TRACS MPS, SPM daily, ORTEC listmode, MultiAct | `SpecUtilsError` | none | — | §1 binary framing, 16-bit count wrapping/clamping | Roundtrip + synthetic golden diff |
| 18 | `src/SpecFile_lsrm.cpp`, `src/SpecFile_mca.cpp`, `src/SpecFile_mpa.cpp`, `src/SpecFile_phd.cpp`, `src/SpecFile_aram.cpp` | `spec_file/{lsrm,mca,mpa,phd,aram}.rs` | SpectraLine (`.spe`/`.spex`/`.spef`/`.sps`/`.iec`), Amptek MCA, FastComTec MPA, PHD, ARAM | `SpecUtilsError` | none | — | §3 UTF-16LE, CP1251, multi-ADC calibration | Roundtrip + synthetic golden diff |
| 19 | `src/SpecFile_lzs.cpp`, `src/SpecFile_uraider.cpp`, `src/SpecFile_radiacode.cpp`, `src/SpecFile_xml_other.cpp`, `src/SpecFile_json.cpp` | `spec_file/{lzs,uraider,radiacode,xml_other,json}.rs` | LabZY, MicroRaider, RadiaCode/BecqMoni, ScanData/CAEN gxml, Bridgeport JSON | `SpecUtilsError` | none | `quick-xml`, `serde_json` | §12 JSON key/type handling, XML variants | Synthetic golden + diff |
| 20 | `SpecUtils/D3SpectrumExport.h`, `src/D3SpectrumExport.cpp` | `d3_export.rs` (feature `d3-chart`) | `D3SpectrumOptions`, `D3SpectrumChartOptions`, HTML/JS/JSON exporters | `SpecUtilsError` | none | — | §3 `escape_json_text` HTML/JSON escaping + UTF-8 sanitization | Golden HTML/JSON + diff |
| 21 | `SpecUtils/UriSpectrum.h`, `src/UriSpectrum.cpp`, `SpecUtils/UriLossySpectrum.h`, `src/UriLossySpectrum.cpp`, `src/SpecFile_uri.cpp` | `uri_spectrum.rs`, `uri_lossy_spectrum.rs`, `spec_file/uri.rs` (feature `uri-spectra`) | `UrlSpectrum`, `EncodedSpectraInfo`, `WaveletDecomp`, `CompressedSpectrum`, `LossyEncodeResult` | `SpecUtilsError` | none | `flate2` | §2 sym8 DWT & Anscombe rounding, binary search budget, Base45/Base64url/StreamVByte/CRC-16/ARC | `test_uri_spectrum` + roundtrip + diff |
| 22 | `src/SpecFile_template.cpp` | `spec_file/template.rs` (feature `templates`) | Inja-compatible template rendering | `SpecUtilsError` | none | `minijinja`, `serde_json` | Template syntax / number formatting diffs vs Inja | Golden template + diff |
| 23 | `bindings/c/SpecUtils_c.h`, `bindings/c/SpecUtils_c.cpp` | `crates/specutils-ffi/src/lib.rs` | `extern "C"` opaque handles, counted refs, ownership registry | C return codes + stderr | `Mutex` on ownership maps | `libc` | §8 no panics across FFI, null/invalid-handle guards, double-free prevention | Run original `test_c_interface.cpp` against Rust `libspecutils_ffi.a` |

## 5. Dependency replacements
| Original dependency | Replacement crate | Behavior differences to test | License |
|---------------------|-------------------|------------------------------|---------|
| `3rdparty/rapidxml` | `quick-xml` + internal permissive `xml_dom` | Whitespace handling, entity decoding (`&amp;`, numeric refs), non-UTF-8 tolerance, case-insensitive tag/attr lookup, namespace-optional lookup | MIT |
| `3rdparty/date` | `chrono` (plus custom formatters/parsers) | Calendar arithmetic, leap years, `is_special` sentinel values, microsecond truncation | MIT / Apache-2.0 |
| `3rdparty/nlohmann/json` | `serde` + `serde_json` (`preserve_order`) | Duplicate keys, float formatting, integer/float coercion in Bridgeport JSON | MIT / Apache-2.0 |
| `3rdparty/inja` | `minijinja` (feature `templates`) | Inja vs Jinja2 filter/expression edge cases (`loop.index`, float formatting, whitespace stripping) | Apache-2.0 |
| `ZLIB` | `flate2` (feature `uri-spectra`) | Compressed byte stream may differ between `miniz_oxide` and system `zlib` (decoded payload identical; verify whether system `zlib` feature is desired) | MIT / Apache-2.0 |
| `3rdparty/code_from_boost/hash` | Hand-ported exact Boost `hash_combine` / `hash_value` | Must match C++ `generate_psuedo_uuid()` output bit-for-bit | Internal (LGPL-2.1) |
| `Threads` / `Wt` / `GCD` | `std::thread` / `rayon` (optional, disabled by `no-threading`) | Parallel N42 decode order independence | MIT / Apache-2.0 |
| `thiserror` | `thiserror` v2 | Typed library errors | MIT / Apache-2.0 |

## 6. Key design decisions
- **Workspace layout (`rust/`):** Keeps original C++ tree untouched; `rust/crates/specutils` has `#![forbid(unsafe_code)]`; `rust/crates/specutils-ffi` isolates all `unsafe` to the C ABI; `rust/crates/specutils-diff` links `build_cpp/libSpecUtils.a` for fast in-process differential tests.
- **Time representation:** `SpecUtils::time_point_t` is `std::chrono::time_point<system_clock, microseconds>` where default `{}` (0 µs = 1970-01-01T00:00:00Z), `min()`, and `max()` are "special" (invalid/unset). Represent in Rust as a newtype `TimePoint(pub i64)` (microseconds since Unix epoch) with exact `is_special()` matching C++ (`0`, `i64::MIN`, `i64::MAX`), and conversions to/from `chrono::DateTime<Utc>`.
- **Shared immutable arrays:** C++ `std::shared_ptr<const std::vector<float>>` (for `gamma_counts_` and `channel_energies_`) maps directly to `Arc<Vec<f32>>` so shallow clones and shared energy calibrations across thousands of passthrough measurements preserve memory efficiency.
- **Hash/UUID determinism:** `SpecFile::generate_psuedo_uuid()` uses `3rdparty/code_from_boost/hash` — we will port that exact hash function so generated UUIDs match C++ identically.
- **Zero-panic library invariant:** No `unwrap()`, `expect()`, `panic!()`, or unchecked indexing in `crates/specutils` non-test code; all fallible operations return `Result<T, SpecUtilsError>` or `Option`/`bool` matching C++ semantics.
- **Endianness & binary formats:** Explicit `from_le_bytes`/`to_le_bytes` (and VAX/PDP-11 float conversion in `CAMIO`), eliminating C++ host-endianness UB.

## 7. Risks and open questions (need user input)
1. **Bindings scope:** Should we port the C ABI (`crates/specutils-ffi` matching `bindings/c/SpecUtils_c.h`) as part of this migration, and leave Python/Node/Java/C#/WASM bindings out of scope for now? (Recommended: yes — porting `specutils-ffi` lets us run the existing C interface test suite directly against Rust and unblocks JNI/C# callers.)
2. **Optional features:** Confirm porting all CMake options (`d3-chart`, `d3-static`, `uri-spectra`, `templates`, `equality-checks`, `no-threading`) as Cargo features with matching defaults.
3. **DEFLATE backend for `uri-spectra`:** Pure-Rust `flate2` (`miniz_oxide`) guarantees identical round-trip decompression, while linking system `zlib` via `flate2`'s `zlib` feature produces byte-for-byte identical compressed URIs as C++. Which do you prefer? (Recommended: pure-Rust `miniz_oxide` by default for zero C deps, or `zlib` if byte-identical QR URI strings are required.)
4. **Float parsing overflow semantics:** C++ `parse_float` varies slightly across CMake's 4 backends (`FromChars` vs `strtod`). We plan to match `FromChars` (the default on this Linux/GCC 16 host). Any objection?
5. **Project size & checkpoint cadence:** At ~60k non-blank LOC across 23 module groups, would you like us to proceed continuously through milestones M1–M6 (reporting briefly after each milestone/module) or pause for review after specific milestones (e.g., after M1/M2 foundations)?

## 8. Verification plan
- **Ported unit tests:** Port all 14 C++ doctest suites 1:1 into Rust tests with matching assertion counts.
- **In-process differential testing (`specutils-diff`):** Link `build_cpp/libSpecUtils.a` and run high-volume generated + edge-case inputs (targeting `semantic-pitfalls.md`: Unicode/ASCII whitespace, invalid UTF-8, embedded NULs, float ties/NaN/Inf/subnormals, integer boundaries, malformed files) across every ported module. Gate: **0 diffs**.
- **Golden file suite (`tests/golden/`):** Real spectra (`Mn56_DetX_Shielded.n42`, `passthrough.n42`) plus synthetic spectra covering all 27 parsers and 18 writers, verified via roundtrip and C++ oracle comparison.
- **Property tests & fuzzing:** `proptest` on `StringAlgo`, `CubicSpline`, `DateTime`, `ParseUtils`, `EnergyCalibration`, `UriSpectrum`, `UriLossySpectrum`; fuzz harnesses for binary/XML/text parsers.
- **Hardening (Phase 6):** `bash .agents/skills/port-to-rust/scripts/verify.sh rust`, Miri on pure-Rust unsafe (if any) + ASan/UBSan on `specutils-ffi`, and mutation testing (injecting real semantic mutants and verifying the differential suite catches 100%).
- **Platform:** Linux x86_64 (with cross-platform path/endianness logic preserved in `filesystem.rs` and binary parsers).

## 9. Milestones
| Milestone | Modules | Gate |
|-----------|---------|------|
| **M1: Workspace & Foundations** | 1–7 (`cubic_spline`, `string_algo`, `async_pool`, `date_time`, `parse_utils`, `filesystem`, `serial_to_detector_model`) | All ported unit tests + high-volume differential tests against C++ oracle: 0 diffs; clippy clean |
| **M2: Calibration, XML & Location** | 8–10 (`energy_calibration`, `xml_dom`, `location`) | `test_energy_calibration`, `test_rebin_by_lower_energy` + differential tests: 0 diffs |
| **M3: Core `SpecFile` & Primary Formats** | 11–15 (`spec_file` core, `n42`, `pcf`, `asc`, `chn`, `spc`, `aspect`, `spe`, `csv`, `tka`) | `Mn56_DetX_Shielded.n42`, `passthrough.n42`, roundtrip + oracle differential tests: 0 diffs |
| **M4: CAMIO/CNF & Remaining Parsers** | 16–19 (`camio`, `cnf`, `gr135`, `mps`, `spmdf`, `lis`, `multiact`, `lsrm`, `mca`, `mpa`, `phd`, `aram`, `lzs`, `uraider`, `radiacode`, `xml_other`, `json`) | Full `test_spec_file_roundtrip` parity + synthetic corpus differential tests: 0 diffs |
| **M5: Optional Features** | 20–22 (`d3_export`, `uri_spectrum`, `uri_lossy_spectrum`, `uri`, `template`) | `test_uri_spectrum` + D3/template golden & differential tests: 0 diffs |
| **M6: Hardening, Mutation Check & Finalize** | Phase 6–7 (`verify.sh`, mutation check, `criterion` benchmarks, CI, final report) | All quality gates green, 0 diffs across all 22 modules, mutation check 100% caught |

---

## Final Report (fill in at Phase 7)
- **Modules ported:** 22/22 in-scope core modules (60,074 lines across 47 Rust source files in `rust/crates/specutils/src/`, covering all 27 `ParserType` inputs, 15+ writable spectrum formats, `CAMIO`, `D3SpectrumExport`, lossless & lossy `UriSpectrum`, and `minijinja` templates). Module 23 (`specutils-ffi` C ABI) was explicitly excluded from scope by the user.
- **Tests:** 135/135 passing (`cargo test --workspace --all-features`): 112 crate unit tests + 6 M1 integration tests + 9 M2 integration tests + 8 high-volume in-process C++ differential test suites (`specutils-diff`) with **0 diffs** against untouched `build_cpp/libSpecUtils.a` across all 22 modules and bidirectional roundtrips for all 15 writable formats. Clippy `-D warnings` passes across all 5 feature combinations (`--all-features`, `--no-default-features`, default, `d3-chart` without `d3-static`, `no-threading`); `cargo doc` passes with `RUSTDOCFLAGS="-D warnings"`; `verify.sh` returns `RESULT: OK`.
- **Mutation check:** 4/4 injected semantic mutants caught (100%): `\v` whitespace removal in `string_algo.rs`, leading-equal-energy nudging skip in `energy_calibration.rs`, Boost `hash_combine` constant perturbation in `spec_file/boost_hash.rs`, and off-by-one in `expand_counted_zeros` (`parse_utils.rs`).
- **Unsafe inventory:** **0** `unsafe` blocks, **0** `unwrap()`, **0** `expect()`, **0** `panic!()`, **0** `todo!()`/`unimplemented!()` in `crates/specutils/src/` production code (enforced by `#![forbid(unsafe_code)]`). The dev-only `crates/specutils-diff` FFI oracle harness contains 98 `unsafe` blocks, every one with a `// SAFETY:` comment (`unsafe blocks: 98, SAFETY comments: 98`).
- **Preserved quirks:** Exact C++ `isspace` (`\v`/`\f`) and non-interleaved `trim`, empty-needle `false` predicates, `printCompact(-inf) == "inf"`, mixed `f32`/`f64` cubic spline clamping, `SafeLineReader` trailing empty line, up to 9 equal leading lower energies nudged downward, exact Boost 1.85 decimal `generate_psuedo_uuid`, `RadiaCodeCsI10` double passthrough check, `RadEagle` `2CG`/`3CG` detector mapping, D3 `copy_check_utf8` sanitization, and Inja `format(fmt, val)` + dot-index syntax.
- **Approved deviations:** Pure-Rust `flate2` (`miniz_oxide`) used for `uri-spectra` DEFLATE compression instead of system `zlib` (approved 2026-12-28); decoded payloads are 100% identical across Rust and C++.
- **Performance (median, same machine, GCC 16.2.1 `-O3` vs `rustc` `--release`):**
  - `load_n42_passthrough_3mb` (3.2 MB `passthrough.n42`): C++ `39.55 ms` vs Rust `11.17 ms` (**-71.8% / 3.54x faster**)
  - `load_n42_mn56` (`Mn56_DetX_Shielded.n42`): C++ `504.7 µs` vs Rust `249.3 µs` (**-50.6% / 2.02x faster**)
  - `split_to_floats` (16k floats): C++ `203.6 µs` vs Rust `113.7 µs` (**-44.2% / 1.79x faster**)
  - `rebin_by_lower_edge` (16k channels): C++ `28.8 µs` vs Rust `27.4 µs` (**-4.9% / 1.05x faster**)
- **Binary/artifact size:** C++ `build_cpp/libSpecUtils.a` = `8.9 MB`; Rust `rust/target/release/libspecutils.rlib` (`--all-features`, including embedded `d3_resources/` assets) = `9.6 MB`.
- **Remaining work / recommendations:**
  1. Run `cargo audit` and `cargo deny check` in online CI (already wired into `.github/workflows/rust.yml`).
  2. Once the C++ differential oracle is no longer needed, `build_cpp/` can be removed (or kept for ongoing cross-implementation verification).
