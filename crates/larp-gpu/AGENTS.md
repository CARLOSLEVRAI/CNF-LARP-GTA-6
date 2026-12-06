# D3D12 backend

- Trace resource lifetime through `device.rs`, `list.rs`, `queue.rs`, and
  fences before changing descriptor reuse, memory residency, or barriers.
  Distinguish guest addresses and descriptors from host allocations.
- `pipeline/` creates and caches host pipelines. Separate cold compilation
  measurements from steady-state presents. Keep active heap sizes and cache
  identity consistent between timed and visual runs.
- `host.rs` presents and logs timings. `capture.rs` saves images and optional
  diagnostics. Keep inputs and captures outside the checkout. Capture readbacks
  change timing, so make separate timing and visual runs.
- Use `check windows` plus the smallest relevant GPU test. For changes to
  drawing, compare matched external frames and inspect the original candidate
  and difference images. Match scene state, output size, camera, upscaling,
  generated frames, and shader replacements.
