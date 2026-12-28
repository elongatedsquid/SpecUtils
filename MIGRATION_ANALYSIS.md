# Migration Analysis

Project root: `/home/malte/SpecUtils`

Total production LOC (approx.): **110671**  
Suggested strategy: **incremental (strangler fig via FFI/bindings)**  

## Languages

| Language | Files | LOC | Test files | Test LOC | Non-production files | Non-production LOC |
|---|---:|---:|---:|---:|---:|---:|
| cpp | 83 | 101347 | 127 | 20728 | 8 | 1349 |
| javascript | 13 | 7468 | 12 | 1580 | 0 | 0 |
| java | 18 | 1850 | 2 | 844 | 0 | 0 |
| c | 1 | 4 | 0 | 0 | 1 | 141 |
| python | 1 | 2 | 3 | 460 | 3 | 180 |

Also present, counted but not parsed (no import graph or risk markers): c# (8 files, 1948 lines), objective-c++ (1 files, 273 lines). Decide in the plan whether they stay, are ported, or sit behind FFI.

Non-source test files: **3** (for example `3rdparty/date/test/testit`, `d3_resources/PlaywrightTests/.gitignore`, `d3_resources/PlaywrightTests/harness/harness.html`). These are existing tests too (SQL regression, TAP, shell, expected output); use them in Phase 1.

## Build systems / manifests

- **cmake**: `3rdparty/date/CMakeLists.txt`, `CMakeLists.txt`, `bindings/java/CMakeLists.txt`, `bindings/node/CMakeLists.txt`, `bindings/python/CMakeLists.txt`, `bindings/swig/CMakeLists.txt`, `bindings/wasm/CMakeLists.txt`, `examples/CMakeLists.txt`, `fuzz_test/CMakeLists.txt`, `regression_test/CMakeLists.txt` …
- **msbuild**: `bindings/csharp/SpecUtils.Example/SpecUtils.Example.csproj`, `bindings/csharp/SpecUtils.Tests/SpecUtils.Tests.csproj`, `bindings/csharp/SpecUtils.sln`, `bindings/csharp/SpecUtils/SpecUtils.csproj`
- **npm**: `bindings/node/package.json`, `d3_resources/d3-slim-build/package.json`
- **pyproject**: `pyproject.toml`

## Declared dependencies

### `bindings/node/package.json`

- `cmake-js` — ^6.3.2 (devDependencies)
- `node-addon-api` — ^2.0.2 (devDependencies)

### `d3_resources/d3-slim-build/package.json`

- `smash` — 0.0.15 (dependencies)
- `uglify-js` — 2.6.2 (dependencies)

### `pyproject.toml`


### `CMakeLists.txt`

- `Boost` — find_package/pkg_check_modules
- `Threads` — find_package/pkg_check_modules
- `ZLIB` — find_package/pkg_check_modules
- `wt` — find_package/pkg_check_modules

### `3rdparty/date/CMakeLists.txt`

- `CURL` — find_package/pkg_check_modules
- `Threads` — find_package/pkg_check_modules

### `bindings/java/CMakeLists.txt`

- `JNI` — find_package/pkg_check_modules
- `Java` — find_package/pkg_check_modules

### `bindings/python/CMakeLists.txt`

- `Python` — find_package/pkg_check_modules
- `nanobind` — find_package/pkg_check_modules

### `bindings/swig/CMakeLists.txt`

- `JNI` — find_package/pkg_check_modules
- `Java` — find_package/pkg_check_modules
- `SWIG` — find_package/pkg_check_modules

### `bindings/wasm/CMakeLists.txt`

- `Python3` — find_package/pkg_check_modules

### `unit_tests/CMakeLists.txt`

- `Boost` — find_package/pkg_check_modules
- `doctest` — find_package/pkg_check_modules

## Externally imported modules (by usage count)

- **cpp**: `string` (79), `vector` (71), `sstream` (71), `cassert` (63), `iostream` (62), `type_traits` (57), `fstream` (52), `algorithm` (41), `cstring` (41), `stdexcept` (38), `memory` (33), `cmath` (32), `cstdint` (31), `numeric` (25), `limits` (24)
- **java**: `java.util` (3), `java.io` (3), `gov.sandia.specutils` (3), `java.nio` (1), `org.jfree.chart` (1), `org.joda.time` (1), `org.jfree.data` (1), `javax.swing` (1), `java.awt` (1)
- **javascript**: `fs` (3), `@playwright/test` (3), `path` (2), `behavior` (2), `scale` (2), `svg` (2), `http` (1), `compat` (1), `arrays` (1), `format` (1), `core` (1), `transition` (1), `math` (1), `color` (1), `interpolate` (1)
- **python**: `SpecUtils` (4), `datetime` (3), `os` (2), `sys` (1), `unittest` (1), `pathlib` (1), `io` (1), `errno` (1), `tempfile` (1), `argparse` (1)
- **c**: `stdlib.h` (1), `time.h` (1), `stdio.h` (1)

## Risk markers (production code)

Each marker points to a section of `references/semantic-pitfalls.md` or a language guide.

- **cpp**: operator-overload ×2502, exceptions ×1524, templates ×1391, preprocessor-conditional ×1381, shared_ptr ×706, manual-memory ×254, threads ×112, goto ×89, virtual ×62, multiple-inheritance ×4, dynamic_cast ×1
- **c**: preprocessor-conditional ×1
- **java**: concurrency ×172, native/jni ×162, null-checks ×31, checked-exceptions ×13, inheritance ×4, number-formatting ×3
- **javascript**: loose-equality ×157, event-emitter ×118, number-formatting ×58, number-parsing ×43, regex ×25, bitwise-int-coercion ×15, timers ×13, decorators ×5, async ×1, json ×1

## Suggested porting order (leaves first)

Cycles must be ported together as one unit.

| # | Unit(s) | LOC | Risk markers | Fan-in | Depends on |
|---:|---|---:|---:|---:|---|
| 1 | `3rdparty/code_from_boost/hash/hash.hpp` | 272 | 17 | 1 | — |
| 2 | `3rdparty/date/include/date/date.h` | 7374 | 859 | 16 | — |
| 3 | `3rdparty/date/include/date/chrono_io.h` | 4 | 1 | 0 | `3rdparty/date/include/date/date` |
| 4 | `3rdparty/date/include/date/ios.h` | 19 | 3 | 1 | — |
| 5 | `3rdparty/date/include/date/islamic.h` | 2484 | 468 | 0 | `3rdparty/date/include/date/date` |
| 6 | `3rdparty/date/include/date/iso_week.h` | 1430 | 278 | 0 | `3rdparty/date/include/date/date` |
| 7 | `3rdparty/date/include/date/julian.h` | 2490 | 468 | 0 | `3rdparty/date/include/date/date` |
| 8 | **cycle:** `3rdparty/date/include/date/tz.h`<br>`3rdparty/date/include/date/tz_private.h` | 2578 | 485 | 4 | `3rdparty/date/include/date/date` |
| 9 | `3rdparty/date/include/date/ptz.h` | 822 | 29 | 0 | `3rdparty/date/include/date/tz` |
| 10 | `3rdparty/date/include/date/solar_hijri.h` | 2584 | 468 | 0 | `3rdparty/date/include/date/date` |
| 11 | `3rdparty/date/src/tz.cpp` | 3785 | 208 | 0 | `3rdparty/date/include/date/ios`, `3rdparty/date/include/date/tz_private` |
| 12 | `3rdparty/nlohmann/json.hpp` | 17976 | 1439 | 2 | — |
| 13 | `3rdparty/inja/inja.hpp` | 2570 | 72 | 1 | `3rdparty/nlohmann/json` |
| 14 | `3rdparty/nlohmann/json_fwd.hpp` | 111 | 23 | 0 | — |
| 15 | `3rdparty/rapidxml/rapidxml.hpp` | 2787 | 145 | 16 | — |
| 16 | `3rdparty/rapidxml/rapidxml_iterators.hpp` | 131 | 19 | 0 | `3rdparty/rapidxml/rapidxml` |
| 17 | `3rdparty/rapidxml/rapidxml_print.hpp` | 300 | 22 | 2 | `3rdparty/rapidxml/rapidxml` |
| 18 | `3rdparty/rapidxml/rapidxml_utils.hpp` | 88 | 7 | 5 | `3rdparty/rapidxml/rapidxml` |
| 19 | `SpecUtils/DateTime.h` | 29 | 2 | 35 | — |
| 20 | `SpecUtils/CAMIO.h` | 417 | 2 | 2 | `SpecUtils/DateTime` |
| 21 | `SpecUtils/CubicSpline.h` | 32 | 2 | 3 | — |
| 22 | `SpecUtils/D3SpectrumExport.h` | 124 | 7 | 3 | — |
| 23 | `SpecUtils/EnergyCalibration.h` | 140 | 26 | 34 | `SpecUtils/CubicSpline` |
| 24 | `SpecUtils/Filesystem.h` | 43 | 5 | 11 | — |
| 25 | `SpecUtils/ParseUtils.h` | 81 | 7 | 29 | — |
| 26 | `SpecUtils/RapidXmlUtils.hpp` | 118 | 11 | 8 | `3rdparty/rapidxml/rapidxml` |
| 27 | `SpecUtils/SerialToDetectorModel.h` | 46 | 8 | 3 | — |
| 28 | `SpecUtils/SpecFile.h` | 763 | 143 | 36 | — |
| 29 | `SpecUtils/SpecFile_location.h` | 75 | 11 | 12 | — |
| 30 | `SpecUtils/SpecUtilsAsync.h` | 132 | 29 | 4 | — |
| 31 | `SpecUtils/StringAlgo.h` | 66 | 2 | 38 | — |
| 32 | `SpecUtils/UriLossySpectrum.h` | 63 | 1 | 2 | — |
| 33 | `SpecUtils/UriSpectrum.h` | 98 | 3 | 5 | — |
| 34 | `bindings/c/SpecUtils_c.cpp`<br>`bindings/c/SpecUtils_c.h` | 2903 | 198 | 2 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/Filesystem`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 35 | `bindings/java/src/main/cpp/SpecUtilsJni.cpp` | 1770 | 26 | 0 | `bindings/c/SpecUtils_c` |
| 36 | `bindings/java/src/main/java/gov/sandia/specutils/DetectorType.java` | 61 | 0 | 1 | — |
| 37 | `bindings/java/src/main/java/gov/sandia/specutils/EnergyCalType.java` | 15 | 0 | 2 | — |
| 38 | `bindings/java/src/main/java/gov/sandia/specutils/internal/NativeLibraryLoader.java` | 35 | 3 | 1 | — |
| 39 | `bindings/java/src/main/java/gov/sandia/specutils/internal/Native.java` | 209 | 162 | 4 | `bindings/java/src/main/java/gov/sandia/specutils/internal/NativeLibraryLoader.java` |
| 40 | `bindings/java/src/main/java/gov/sandia/specutils/internal/HandleCleaner.java` | 82 | 8 | 3 | — |
| 41 | `bindings/java/src/main/java/gov/sandia/specutils/SpecUtilsException.java` | 10 | 1 | 4 | — |
| 42 | `bindings/java/src/main/java/gov/sandia/specutils/NativeEnums.java` | 41 | 5 | 3 | `bindings/java/src/main/java/gov/sandia/specutils/SpecUtilsException.java`, `bindings/java/src/main/java/gov/sandia/specutils/internal/Native.java` |
| 43 | `bindings/java/src/main/java/gov/sandia/specutils/EnergyCalibration.java` | 180 | 22 | 3 | `bindings/java/src/main/java/gov/sandia/specutils/EnergyCalType.java`, `bindings/java/src/main/java/gov/sandia/specutils/NativeEnums.java`, `bindings/java/src/main/java/gov/sandia/specutils/SpecUtilsException.java`, `bindings/java/src/main/java/gov/sandia/specutils/internal/HandleCleaner.java`, `bindings/java/src/main/java/gov/sandia/specutils/internal/Native.java` |
| 44 | `bindings/java/src/main/java/gov/sandia/specutils/QualityStatus.java` | 14 | 0 | 1 | — |
| 45 | `bindings/java/src/main/java/gov/sandia/specutils/SourceType.java` | 15 | 0 | 2 | — |
| 46 | `bindings/java/src/main/java/gov/sandia/specutils/OccupancyStatus.java` | 13 | 0 | 1 | — |
| 47 | `bindings/java/src/main/java/gov/sandia/specutils/ParserType.java` | 39 | 0 | 4 | — |
| 48 | `bindings/java/src/main/java/gov/sandia/specutils/SaveSpectrumAsType.java` | 30 | 0 | 4 | — |
| 49 | **cycle:** `bindings/java/src/main/java/gov/sandia/specutils/Measurement.java`<br>`bindings/java/src/main/java/gov/sandia/specutils/SpecFile.java` | 609 | 171 | 8 | `bindings/java/src/main/java/gov/sandia/specutils/DetectorType.java`, `bindings/java/src/main/java/gov/sandia/specutils/EnergyCalibration.java`, `bindings/java/src/main/java/gov/sandia/specutils/NativeEnums.java`, `bindings/java/src/main/java/gov/sandia/specutils/OccupancyStatus.java`, `bindings/java/src/main/java/gov/sandia/specutils/ParserType.java`, `bindings/java/src/main/java/gov/sandia/specutils/QualityStatus.java` … |
| 50 | `bindings/node/SpecUtilsJS.cpp`<br>`bindings/node/SpecUtilsJS.h` | 1150 | 25 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/Filesystem`, `SpecUtils/SpecFile` |
| 51 | `bindings/node/example.js` | 160 | 1 | 0 | — |
| 52 | `bindings/python/SpecFile_py.cpp` | 2247 | 109 | 0 | `3rdparty/date/include/date/date`, `SpecUtils/D3SpectrumExport`, `SpecUtils/EnergyCalibration`, `SpecUtils/SpecFile` |
| 53 | `bindings/python/__init__.py` | 2 | 0 | 0 | — |
| 54 | `bindings/swig/java_example/Main.java` | 272 | 1 | 0 | `bindings/java/src/main/java/gov/sandia/specutils/EnergyCalType.java`, `bindings/java/src/main/java/gov/sandia/specutils/EnergyCalibration.java`, `bindings/java/src/main/java/gov/sandia/specutils/Measurement.java`, `bindings/java/src/main/java/gov/sandia/specutils/ParserType.java`, `bindings/java/src/main/java/gov/sandia/specutils/SaveSpectrumAsType.java`, `bindings/java/src/main/java/gov/sandia/specutils/SpecFile.java` |
| 55 | `bindings/swig/java_test/SpecUtilsCli.java` | 109 | 6 | 0 | `bindings/java/src/main/java/gov/sandia/specutils/Measurement.java`, `bindings/java/src/main/java/gov/sandia/specutils/ParserType.java`, `bindings/java/src/main/java/gov/sandia/specutils/SaveSpectrumAsType.java`, `bindings/java/src/main/java/gov/sandia/specutils/SpecFile.java` |
| 56 | `bindings/swig/java_test/TestSpecUtils.java` | 116 | 6 | 0 | `bindings/java/src/main/java/gov/sandia/specutils/Measurement.java`, `bindings/java/src/main/java/gov/sandia/specutils/ParserType.java`, `bindings/java/src/main/java/gov/sandia/specutils/SaveSpectrumAsType.java`, `bindings/java/src/main/java/gov/sandia/specutils/SpecFile.java` |
| 57 | `bindings/wasm/SpecUtilsWasm.cpp` | 101 | 1 | 0 | `SpecUtils/SpecFile`, `bindings/c/SpecUtils_c` |
| 58 | `bindings/wasm/specutils_web.js` | 334 | 7 | 0 | — |
| 59 | `d3_resources/SpectrumChartD3.js` | 6813 | 303 | 0 | — |
| 60 | `d3_resources/d3-slim-build/d3-slim.js` | 15 | 0 | 0 | — |
| 61 | `d3_resources/d3-slim-build/license-header.js` | 0 | 0 | 0 | — |
| 62 | `d3_resources/d3-slim-build/patches/behavior-index.js` | 3 | 0 | 0 | — |
| 63 | `d3_resources/d3-slim-build/patches/en-US.js` | 7 | 0 | 0 | — |
| 64 | `d3_resources/d3-slim-build/patches/locale.js` | 6 | 0 | 0 | — |
| 65 | `d3_resources/d3-slim-build/patches/math-index.js` | 1 | 0 | 0 | — |
| 66 | `d3_resources/d3-slim-build/patches/scale-index.js` | 6 | 0 | 0 | — |
| 67 | `d3_resources/d3-slim-build/patches/svg-index.js` | 5 | 0 | 0 | — |
| 68 | `d3_resources/d3-slim-build/verify_api.js` | 115 | 0 | 0 | — |
| 69 | `d3_resources/d3.v3.min.js` | 3 | 125 | 0 | — |
| 70 | `fuzz_test/fuzz_interface.h` | 11 | 1 | 1 | — |
| 71 | `fuzz_test/run_one_file_parse.cpp` | 31 | 1 | 0 | `SpecUtils/Filesystem`, `SpecUtils/SpecFile`, `fuzz_test/fuzz_interface` |
| 72 | `src/CAMIO.cpp` | 2548 | 145 | 0 | `3rdparty/date/include/date/date`, `SpecUtils/CAMIO`, `SpecUtils/DateTime`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile` |
| 73 | `src/CubicSpline.cpp` | 187 | 3 | 0 | `SpecUtils/CubicSpline` |
| 74 | `src/D3SpectrumExport.cpp` | 852 | 15 | 0 | `3rdparty/rapidxml/rapidxml`, `3rdparty/rapidxml/rapidxml_print`, `3rdparty/rapidxml/rapidxml_utils`, `SpecUtils/D3SpectrumExport`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration` … |
| 75 | `src/DateTime.cpp` | 544 | 27 | 0 | `3rdparty/date/include/date/date`, `SpecUtils/DateTime`, `SpecUtils/StringAlgo` |
| 76 | `src/EnergyCalibration.cpp` | 1922 | 151 | 0 | `SpecUtils/CubicSpline`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/StringAlgo` |
| 77 | `src/Filesystem.cpp` | 1024 | 73 | 0 | `SpecUtils/Filesystem`, `SpecUtils/StringAlgo` |
| 78 | `src/ParseUtils.cpp` | 457 | 19 | 0 | `SpecUtils/ParseUtils`, `SpecUtils/StringAlgo` |
| 79 | `src/SerialToDetectorModel.cpp` | 303 | 23 | 0 | `SpecUtils/ParseUtils`, `SpecUtils/SerialToDetectorModel`, `SpecUtils/StringAlgo` |
| 80 | `src/SpecFile.cpp` | 6898 | 440 | 0 | `3rdparty/code_from_boost/hash/hash`, `3rdparty/rapidxml/rapidxml`, `3rdparty/rapidxml/rapidxml_utils`, `SpecUtils/D3SpectrumExport`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration` … |
| 81 | `src/SpecFile_aram.cpp` | 262 | 12 | 0 | `3rdparty/rapidxml/rapidxml`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/Filesystem`, `SpecUtils/ParseUtils`, `SpecUtils/RapidXmlUtils` … |
| 82 | `src/SpecFile_asc.cpp` | 857 | 43 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 83 | `src/SpecFile_aspect.cpp` | 237 | 15 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 84 | `src/SpecFile_chn.cpp` | 402 | 20 | 0 | `3rdparty/date/include/date/date`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 85 | `src/SpecFile_cnf.cpp` | 438 | 32 | 0 | `3rdparty/date/include/date/date`, `SpecUtils/CAMIO`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile` … |
| 86 | `src/SpecFile_csv.cpp` | 1833 | 108 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/SpecFile_location`, `SpecUtils/StringAlgo` |
| 87 | `src/SpecFile_gr135.cpp` | 854 | 41 | 0 | `3rdparty/date/include/date/date`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 88 | `src/SpecFile_json.cpp` | 314 | 38 | 0 | `3rdparty/nlohmann/json`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/Filesystem`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile` … |
| 89 | `src/SpecFile_lis.cpp` | 308 | 31 | 0 | `3rdparty/date/include/date/date`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 90 | `src/SpecFile_location.cpp` | 611 | 26 | 0 | `3rdparty/rapidxml/rapidxml`, `SpecUtils/DateTime`, `SpecUtils/ParseUtils`, `SpecUtils/RapidXmlUtils`, `SpecUtils/SpecFile_location`, `SpecUtils/StringAlgo` |
| 91 | `src/SpecFile_lsrm.cpp` | 1223 | 44 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 92 | `src/SpecFile_lzs.cpp` | 166 | 6 | 0 | `3rdparty/rapidxml/rapidxml`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/RapidXmlUtils`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 93 | `src/SpecFile_mca.cpp` | 173 | 9 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 94 | `src/SpecFile_mpa.cpp` | 362 | 21 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 95 | `src/SpecFile_mps.cpp` | 218 | 34 | 0 | `3rdparty/rapidxml/rapidxml`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/SpecFile_location` … |
| 96 | `src/SpecFile_multiact.cpp` | 94 | 9 | 0 | `3rdparty/rapidxml/rapidxml`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 97 | `src/SpecFile_n42.cpp` | 7010 | 329 | 0 | `3rdparty/rapidxml/rapidxml`, `3rdparty/rapidxml/rapidxml_print`, `3rdparty/rapidxml/rapidxml_utils`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/Filesystem` … |
| 98 | `src/SpecFile_pcf.cpp` | 1393 | 62 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/Filesystem`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/SpecFile_location` … |
| 99 | `src/SpecFile_phd.cpp` | 253 | 23 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 100 | `src/SpecFile_radiacode.cpp` | 494 | 26 | 0 | `3rdparty/rapidxml/rapidxml`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/RapidXmlUtils`, `SpecUtils/SpecFile` … |
| 101 | `src/SpecFile_spc.cpp` | 2098 | 53 | 0 | `3rdparty/date/include/date/date`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SerialToDetectorModel`, `SpecUtils/SpecFile` … |
| 102 | `src/SpecFile_spe.cpp` | 1445 | 52 | 0 | `3rdparty/date/include/date/date`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/SpecFile_location` … |
| 103 | `src/SpecFile_spmdf.cpp` | 1142 | 107 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/SpecFile_location`, `SpecUtils/StringAlgo` |
| 104 | `src/SpecFile_template.cpp` | 391 | 9 | 0 | `3rdparty/inja/inja`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 105 | `src/SpecFile_tka.cpp` | 233 | 22 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` |
| 106 | `src/SpecFile_uraider.cpp` | 208 | 11 | 0 | `3rdparty/rapidxml/rapidxml`, `3rdparty/rapidxml/rapidxml_utils`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/RapidXmlUtils` … |
| 107 | `src/SpecFile_uri.cpp` | 191 | 18 | 0 | `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo`, `SpecUtils/UriSpectrum` |
| 108 | `src/SpecFile_xml_other.cpp` | 455 | 26 | 0 | `3rdparty/rapidxml/rapidxml`, `3rdparty/rapidxml/rapidxml_utils`, `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/ParseUtils`, `SpecUtils/RapidXmlUtils` … |
| 109 | `src/SpecUtilsAsync.cpp` | 271 | 39 | 0 | `SpecUtils/SpecUtilsAsync` |
| 110 | `src/StringAlgo.cpp` | 1588 | 64 | 0 | `3rdparty/rapidxml/rapidxml`, `SpecUtils/StringAlgo` |
| 111 | `src/UriLossySpectrum.cpp` | 947 | 44 | 0 | `SpecUtils/EnergyCalibration`, `SpecUtils/UriLossySpectrum`, `SpecUtils/UriSpectrum` |
| 112 | `src/UriSpectrum.cpp` | 1900 | 126 | 0 | `SpecUtils/DateTime`, `SpecUtils/EnergyCalibration`, `SpecUtils/Filesystem`, `SpecUtils/ParseUtils`, `SpecUtils/SpecFile`, `SpecUtils/StringAlgo` … |

## Highest-risk files (top 15)

- `3rdparty/nlohmann/json.hpp` (17976 LOC): manual-memory ×55, virtual ×18, templates ×576, exceptions ×50, shared_ptr ×3, operator-overload ×249, preprocessor-conditional ×463, goto ×25
- `3rdparty/date/include/date/date.h` (7374 LOC): manual-memory ×5, templates ×266, exceptions ×1, multiple-inheritance ×1, operator-overload ×461, preprocessor-conditional ×100, goto ×25
- `3rdparty/date/include/date/islamic.h` (2484 LOC): manual-memory ×1, templates ×30, operator-overload ×433, preprocessor-conditional ×4
- `3rdparty/date/include/date/julian.h` (2490 LOC): manual-memory ×1, templates ×30, operator-overload ×433, preprocessor-conditional ×4
- `3rdparty/date/include/date/solar_hijri.h` (2584 LOC): manual-memory ×1, templates ×30, operator-overload ×433, preprocessor-conditional ×4
- `src/SpecFile.cpp` (6898 LOC): manual-memory ×14, exceptions ×115, shared_ptr ×209, operator-overload ×8, threads ×1, preprocessor-conditional ×93
- `3rdparty/date/include/date/tz.h` (2354 LOC): templates ×269, exceptions ×3, operator-overload ×65, threads ×1, preprocessor-conditional ×84
- `src/SpecFile_n42.cpp` (7010 LOC): manual-memory ×7, templates ×1, exceptions ×62, shared_ptr ×154, operator-overload ×9, threads ×59, preprocessor-conditional ×37
- `d3_resources/SpectrumChartD3.js` (6813 LOC): timers ×8, event-emitter ×112, decorators ×5, loose-equality ×65, number-parsing ×34, bitwise-int-coercion ×8, json ×1, regex ×15, number-formatting ×55
- `3rdparty/date/include/date/iso_week.h` (1430 LOC): manual-memory ×1, templates ×18, operator-overload ×256, preprocessor-conditional ×3
- `3rdparty/date/src/tz.cpp` (3785 LOC): manual-memory ×20, virtual ×1, templates ×6, exceptions ×52, operator-overload ×30, preprocessor-conditional ×99
- `bindings/c/SpecUtils_c.cpp` (2326 LOC): manual-memory ×18, templates ×2, exceptions ×88, shared_ptr ×59, operator-overload ×2, threads ×8, preprocessor-conditional ×5
- `bindings/java/src/main/java/gov/sandia/specutils/internal/Native.java` (209 LOC): native/jni ×162
- `src/EnergyCalibration.cpp` (1922 LOC): manual-memory ×9, exceptions ×109, shared_ptr ×12, operator-overload ×9, threads ×2, preprocessor-conditional ×10
- `3rdparty/rapidxml/rapidxml.hpp` (2787 LOC): manual-memory ×39, virtual ×1, templates ×55, exceptions ×8, multiple-inheritance ×1, operator-overload ×14, preprocessor-conditional ×23, goto ×4

## Non-production code (not in the porting order)

Config, examples, fuzzing drivers, benchmarks and docs. Port them only if the plan says so; fuzzing drivers and benchmarks are often reused as harnesses. Use `--include-aux` to treat them as production.

- `bindings/python/examples/make_file_example.py` (example)
- `bindings/python/examples/make_html_plot.py` (example)
- `bindings/wasm/examples/cli/specutils_cli.cpp` (example)
- `bindings/wasm/examples/viewer/assemble_html.py` (example)
- `examples/c_interface_example.c` (example)
- `examples/convert_to_cnf.cpp` (example)
- `examples/convert_to_n42.cpp` (example)
- `fuzz_test/file_parse_fuzz.cpp` (fuzzing)
- `fuzz_test/fuzz_cam_io.cpp` (fuzzing)
- `fuzz_test/fuzz_interface.cpp` (fuzzing)
- `fuzz_test/fuzz_str_utils.cpp` (fuzzing)
- `fuzz_test/fuzz_uri_spectrum.cpp` (fuzzing)

## Existing tests

144 test files detected. Run them on the original to form the Phase 1 baseline.

## Next steps

1. Confirm the original builds and its tests pass (baseline).
2. Read the language guides and `semantic-pitfalls.md` for every risk marker above.
3. Write characterization/golden tests for the public surface.
4. Fill in `MIGRATION_PLAN.md` using the order above and get user approval.
