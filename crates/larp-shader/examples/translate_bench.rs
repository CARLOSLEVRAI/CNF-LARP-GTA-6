//! Release-mode timings for deterministic, source-generated shader inputs.

use std::hint::black_box;
use std::time::Instant;

use larp_shader::emit::translate;

#[path = "../tests/page_boundaries/page_boundary_input.rs"]
mod fixture;
use fixture::{Operation, boundary_shader};

const SAMPLES: usize = 30;
const ITERATIONS: usize = 32;
const WARMUP_BATCHES: usize = 3;

fn batch(input: &[u8]) -> u128 {
    let started = Instant::now();
    for _ in 0..ITERATIONS {
        black_box(translate(black_box(input)).expect("translate synthetic shader"));
    }
    started.elapsed().as_nanos() / ITERATIONS as u128
}

fn main() {
    // Use the same inputs as the page-boundary GPU and DXIL correctness tests.
    let cases = [
        ("vector_load_4", Operation::GlobalLoad, 4, true),
        ("masked_vector_load_2", Operation::GlobalLoad, 2, false),
        ("vector_store_3", Operation::GlobalStore, 3, true),
        ("scalar_load_16", Operation::ScalarLoad, 16, true),
    ];

    println!(
        "{{\"schema\":1,\"workload\":\"shader-translation\",\"samples_per_case\":{SAMPLES},\
         \"iterations_per_sample\":{ITERATIONS},\"warmup_batches\":{WARMUP_BATCHES},\"cases\":["
    );
    for (index, (name, operation, width, active)) in cases.into_iter().enumerate() {
        let input = boundary_shader(operation, width, active);
        let output = translate(&input).expect("translate synthetic shader").dxil;
        for _ in 0..WARMUP_BATCHES {
            batch(&input);
        }
        let samples: Vec<_> = (0..SAMPLES).map(|_| batch(&input)).collect();
        let mut sorted = samples.clone();
        sorted.sort_unstable();
        let median = (sorted[SAMPLES / 2 - 1] + sorted[SAMPLES / 2]) / 2;
        let p95 = sorted[(SAMPLES * 95).div_ceil(100) - 1];
        let input_hash = blake3::hash(&input);
        let output_hash = blake3::hash(&output);
        let output_bytes = output.len();
        let separator = if index == 0 { "" } else { "," };
        println!(
            "{separator}{{\"name\":\"{name}\",\"input_blake3\":\"{input_hash}\",\
             \"output_blake3\":\"{output_hash}\",\"output_bytes\":{output_bytes},\
             \"median_ns\":{median},\"p95_ns\":{p95},\"sample_ns\":{samples:?}}}"
        );
    }
    println!("]}}");
}
