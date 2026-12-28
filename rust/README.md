# SpecUtils (Rust)

Pure-Rust port of [Sandia National Laboratories' SpecUtils](https://github.com/sandialabs/SpecUtils) library for opening, manipulating, and exporting gamma/neutron radiation spectrum files.

## Highlights

- **100% Safe Rust:** `#![forbid(unsafe_code)]` across the entire `specutils` library crate, with zero C dependencies.
- **Full Format Parity:** All 27 spectrum file parsers (N42-2006, N42-2012, PCF, ASC, SPC binary/ASCII, ASPECT SPC, CHN, IAEA SPE, CNF/CAMIO, Exploranium GR-130/GR-135, Tracs MPS, ARAM, SPM Daily File, Amptek MCA, FastComTec MPA, ORTEC ListMode `.lis`, TKA, MultiAct, PHD, LabZY LZS, MicroRaider, RadiaCode/BecqMoni, SpectraLine `.spe`/`.spex`/`.spef`/`.sps`/`.iec`, ScanData XML, CAEN Hexagon GXML, Bridgeport JSON, CSV/TXT/RadAssist/SRPM-210/Kromek D3S, and RADDATA URI) and all 15+ writers.
- **Proven Equivalence:** Verified with 0 diffs against the original C++ `libSpecUtils.a` oracle via the dev-only `specutils-diff` crate.

## Cargo Features

| Feature | Default | Description |
|---------|---------|-------------|
| `d3-chart` | Yes | D3.js HTML/JSON spectrum chart export (`specutils::d3_export`) |
| `d3-static` | Yes | Embeds `d3_resources/` assets statically via `include_str!` |
| `uri-spectra` | No | RADDATA QR-code/URI lossless & wavelet lossy encoding/decoding (pure-Rust `flate2`) and CNF embedded ZIP backgrounds |
| `templates` | No | Jinja/Inja template export via `minijinja` |
| `equality-checks` | No | Approximate `equal_enough` validation methods for testing |
| `no-threading` | No | Disables internal worker thread pool (single-threaded execution) |

## Quick Example

```rust
use specutils::spec_file::{ParserType, SaveSpectrumAsType, SpecFile};

let mut spec = SpecFile::new();
if spec.load_file("spectrum.n42", ParserType::Auto, "spectrum.n42") {
    println!(
        "Loaded {} measurements, {:.1} total gamma counts (UUID {})",
        spec.num_measurements(),
        spec.gamma_count_sum(),
        spec.uuid(),
    );
    spec.write_to_file_all("output.pcf", SaveSpectrumAsType::Pcf)?;
}
```

## Workspace Layout

- `crates/specutils` — Pure-Rust core library (`#![forbid(unsafe_code)]`).
- `crates/specutils-diff` — Dev-only C++ differential testing harness linking `../build_cpp/libSpecUtils.a`.

## Running Tests & Benchmarks

```bash
cd rust
cargo test -p specutils --all-features
cargo clippy -p specutils --all-targets --all-features -- -D warnings
cargo bench -p specutils --bench specutils_bench
```

## License

LGPL-2.1-or-later (matching upstream Sandia SpecUtils).
