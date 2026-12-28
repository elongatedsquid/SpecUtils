#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use specutils::energy_calibration::rebin_by_lower_edge;
use specutils::spec_file::{ParserType, SpecFile};
use specutils::string_algo::split_to_floats;

fn bench_specutils(c: &mut Criterion) {
    let mn56_path = "/home/malte/SpecUtils/unit_tests/test_data/spectra/Mn56_DetX_Shielded.n42";
    let passthrough_path = "/home/malte/SpecUtils/bindings/python/examples/passthrough.n42";

    c.bench_function("load_n42_mn56", |b| {
        b.iter(|| {
            let mut sf = SpecFile::new();
            let ok = sf.load_file(black_box(mn56_path), ParserType::N42_2012, "n42");
            assert!(ok);
            black_box(sf.gamma_count_sum())
        });
    });

    c.bench_function("load_n42_passthrough_3mb", |b| {
        b.iter(|| {
            let mut sf = SpecFile::new();
            let ok = sf.load_file(black_box(passthrough_path), ParserType::N42_2012, "n42");
            assert!(ok);
            black_box(sf.num_measurements())
        });
    });

    let float_line: String = (0..16384)
        .map(|i| format!("{:.3}", i as f32 * 0.5))
        .collect::<Vec<_>>()
        .join(" ");
    c.bench_function("split_to_floats_16k", |b| {
        let mut out = Vec::with_capacity(16384);
        b.iter(|| {
            split_to_floats(black_box(&float_line), &mut out);
            black_box(out.len())
        });
    });

    let orig_e: Vec<f64> = (0..=16384).map(|i| i as f64 * 0.185).collect();
    let orig_c: Vec<f64> = (0..16384).map(|i| ((i * 37) % 1000) as f64).collect();
    let new_e: Vec<f64> = (0..=16384).map(|i| 0.05 + i as f64 * 0.184).collect();
    c.bench_function("rebin_by_lower_edge_16k", |b| {
        b.iter(|| {
            let res =
                rebin_by_lower_edge(black_box(&orig_e), black_box(&orig_c), black_box(&new_e))
                    .unwrap();
            black_box(res.len())
        });
    });
}

criterion_group!(benches, bench_specutils);
criterion_main!(benches);
