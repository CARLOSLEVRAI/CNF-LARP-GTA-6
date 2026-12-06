# Working in LARP

LARP is an Xbox Series to D3D12 translation layer. Keep new workflows
independent of specific titles. Generate fixtures in source and keep supplied
executables, assets, shader dumps, cache files, captures, and derived reports
outside any checkout marked with `.larp-root`.

## Start here

Run commands from the repository root. Use the Rust toolchain in
[`rust-toolchain.toml`](rust-toolchain.toml) and Python 3.10 or newer.

| Task | Command |
| --- | --- |
| Locate toolchain and runtime prerequisites | `python scripts/agent.py doctor` |
| Run the portable Rust suite | `python scripts/agent.py check` |
| Test the validation scripts | `python scripts/agent.py check tooling` |
| Build the launcher on Windows | `python scripts/agent.py build` |
| Cross-build with an existing cargo-xwin setup | `python scripts/agent.py build --xwin` |
| Run native Windows workspace tests | `python scripts/agent.py check windows` |
| Disassemble a synthetic translated shader | `python scripts/agent.py check dxil` |
| Dispatch synthetic shaders on a D3D12 device | `python scripts/agent.py check gpu` |
| Measure synthetic translation throughput | `python scripts/agent.py bench PATH.json` |

See [Agent workflows](docs/agent-workflows.md) for smoke tests, paired
benchmarks, and visual captures. Record the command, compiler and relevant
backend settings, and the checks that ran. A CPU measurement or a matching
DXIL digest alone cannot establish correct rendering.

## Code map

- `apps/larp` owns CLI routing, build helpers, and startup orchestration.
- `crates/larp-pe` parses PE images. `crates/larp-loader` maps them.
- `crates/larp-hle` implements console services and marshals calls. Build
  identification and compatibility adapters live in `crates/larp-game`.
- `crates/larp-shader` translates shaders. `crates/larp-pipeline` parses
  pipeline descriptors. `crates/larp-gpu` implements D3D12 device, memory,
  command recording, and frame presentation.
- `crates/larp-formats` handles assets and codecs. `crates/larp-core` holds
  shared policy, logging, input types, and localization.
- `shaders/replace` contains source for replacement shaders and their binding
  metadata. Build products belong under Cargo's target directory.
