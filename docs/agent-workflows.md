# Agent workflows

The portable suite and synthetic benchmark need Python 3.10+, Git, and the
repository's Rust toolchain. They use generated fixtures and can run on a machine
without a graphics device or supplied title.

```sh
python scripts/agent.py doctor
python scripts/agent.py check
python scripts/agent.py check tooling
```

`check` covers the portable crates. `check tooling` exercises the report and
capture tools with generated fixtures. Install [Pillow](https://pillow.readthedocs.io/)
to include PNG comparison tests and open PNG captures. Cargo's summary reports
passed, failed, and ignored Rust tests. In a report, name the suite and any
opt-in checks you ran.

## Launcher and host checks

On Windows, install the MSVC C++ toolchain and Windows SDK. Put the
[DirectX Shader Compiler](https://github.com/microsoft/DirectXShaderCompiler/releases)
on PATH or set `DXC` for the replacement shader build.

```sh
python scripts/agent.py build
python scripts/agent.py smoke --binary target/release/larp.exe
python scripts/agent.py check windows
python scripts/agent.py check gpu
```

Use `build --profile diag` for diagnostic captures. On Linux with a configured
[cargo-xwin](https://github.com/rust-cross/cargo-xwin) and LLVM toolchain, use
`build --xwin`. The cross build puts the executable in
`target/x86_64-pc-windows-msvc/<profile>/larp.exe`. Add
`--runner /path/to/wine` to `smoke` and `run` for an already configured Wine
runtime using the standard `Z:` host mapping. Repeat `--runner` for additional
runner arguments. The tools inherit the caller's environment and leave runtime
installation and driver selection to the caller.

`smoke` checks CLI startup. Pass `--title /path/to/input.exe` to also inspect the
imports of an external PE. `check dxil` uses `dxc` on PATH to disassemble a
source-generated shader and runs on Linux or Windows. `check gpu` dispatches
and checks the generated cases on a native Windows D3D12 device with shader
model 6.6. It has no title input.

## Translation benchmark

Run this in separate baseline and candidate checkouts with the same compiler,
machine, harness, and translation options. Create the output directory first. Use a
quiet machine and repeat measurements when the difference is close to normal
run-to-run variance.

```sh
python scripts/agent.py bench /outside/results/baseline.json
python scripts/agent.py bench /outside/results/candidate.json
python scripts/agent.py compare-bench /outside/results/baseline.json /outside/results/candidate.json
```

Each report records release-mode translation time per shader, median and p95
across 30 timed batches after warmup, emitted byte count, input and output
digests, and revision and environment. Cargo build time is excluded. The
comparison refuses different inputs, workload parameters, and recorded
environment. DXIL changes are reported for inspection. They can be legitimate,
so use the shader checks and a visual comparison for correctness. This
microbenchmark measures CPU translation, and provides no in-application FPS.

## Private frame validation

To launch against a supplied executable and also save frames, use explicit
external paths. Use a fresh capture directory for each run and separate
baseline and candidate state directories. On cross builds specify the
compiled replacement folder explicitly if it is outside a discoverable
runtime layout.

```sh
python scripts/agent.py run --binary /outside/runtime/larp.exe --title /outside/input/title.exe --state /outside/state/candidate --capture-dir /outside/captures/candidate
python scripts/compare_frames.py /outside/captures/baseline /outside/captures/candidate /outside/results/frames
```

The launcher sets `LARP_CAPTURE` when a capture directory is supplied. For
specific frame numbers, a diagnostics build accepts `LARP_CAPTURE_FRAMES`
as a comma-separated list. See
[`capture.rs`](../crates/larp-gpu/src/capture.rs) for the capture triggers and
output naming. Use the same scene, camera, presentation settings, and capture
trigger. Frame numbers are insufficient by themselves when the scene is
interactive. Select matching views and give them the same relative filenames
before comparison.

The tool pairs PNGs by relative filename. It reports missing or differently
sized frames and differences above the threshold. The default is an exact
RGBA comparison. An optional `--channel-tolerance` (0–255) and
`--max-changed-fraction` (0–1) allow explicitly reviewed variation. The output
contains `frames.json` and side-by-side baseline, candidate and amplified
difference images for equal-size pairs. Exit status 1 signals a failed
comparison, and status 2 signals an input or tool error. Inspect the strips
even when using a tolerance.

## Private present timing

Run the same scene and settings separately with captures off. Warm both
shader caches, control frame generation and caps, and measure the same window
after loading has finished. For Linux use a per-frame MangoHud CSV
(`log_interval=0`). Point the logger and reports outside the checkout.

```sh
python scripts/agent.py frame-times /outside/results/run.csv /outside/results/timing.json --start 10 --duration 30
```

The window is relative to the CSV's logging start, in seconds. Let logging
continue past the end of the requested window so the script can verify coverage. It reports the frame count, mean FPS
(`1000 / mean frame time in ms`), 1% low (`1000 / mean of the slowest 1%`),
median, p95, p99, and maximum frame time. The CSV retains the per-frame trace.
Choose the window from a known matching scene and keep the original logs
private.
