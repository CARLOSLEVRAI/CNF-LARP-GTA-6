# Validation tools

- Keep the default validation path noninteractive and independent of supplied
  content, administrator privileges, a GPU, Wine, or vendor SDKs. Expose
  optional checks explicitly and say which dependency is missing.
- Prefer explicit paths, fixed workload inputs, and machine-readable reports.
  Keep exit codes useful for automation. Do not overwrite reports or create
  private runtime state anywhere under a source checkout.
- Add generated fixtures for changes in report structure, capture alignment, or
  path policy. Run `python scripts/agent.py check tooling` and document
  invocation or schema changes in `docs/agent-workflows.md`.
