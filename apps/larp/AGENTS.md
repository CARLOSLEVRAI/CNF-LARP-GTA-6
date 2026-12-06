# Launcher

- Start in `src/main.rs` for CLI behavior and `src/run.rs` for image mapping,
  import binding, and startup ordering. Keep parsing and mapping usable
  independently of execution. Only the explicit `--execute` path runs the
  title.
- Keep configured paths and the CLI precedence rules intact. Runtime caches,
  saves, and captures must pass `larp_core::policy::ensure_outside_repo`.
- `build.rs` compiles both descriptor-heap sizes of replacement shaders. Use
  `DXC` or put `dxc` on PATH. Check the actual output rather than assuming a
  source build is a packaged distribution.
- Validate a CLI change with a locked launcher build and
  `python scripts/agent.py smoke --binary PATH`. An external PE can be passed
  explicitly for an import-inspection smoke test.
