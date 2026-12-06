# Shader translation

- Trace the path from `dxbc.rs` and `native.rs` through GFX10 decode,
  intermediate representation, and `emit/`. Check whether a change is to a
  general lowering rule or an existing rule keyed by a shader hash.
- Keep `src/lib.rs::sources()` and `SWITCHES` accurate when adding or moving
  translator sources or options that affect emitted code. The GPU cache uses
  them in its translation keys.
- Use source-generated inputs such as `tests/page_boundaries/`. The synthetic
  benchmark shares those fixtures and records their input digests.
- Run the portable suite and compare the benchmark against the base commit.
  Run `check dxil` for emitted control flow and `check gpu` for the synthetic
  readback checks on a Windows D3D12 device that supports shader model 6.6.
  Benchmark byte counts and output digests describe the output and do not
  establish semantic equivalence. Extend a fixture when it misses the changed
  shader behavior.
