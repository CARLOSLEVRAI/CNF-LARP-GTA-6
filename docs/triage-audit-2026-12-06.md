# LARP: issue triage and pull-request review notes

**Snapshot date:** 2026-12-06  
**Repository:** https://github.com/gamingwithhomie/larp  
**Purpose:** Consolidated maintainer-facing triage notes and review observations.

> These notes summarize source/discussion inspection. They are not claims of locally reproduced bugs, hardware validation, or completed formal GitHub reviews. Confirm each item against the current issue/PR state before acting; discussions and code may have changed since this snapshot. Do not treat a suggested diagnostic as a confirmed root cause.

## Issue triage

1. **#1412 — CMP 40HX / headless adapter identity.** The reporter clarified that the RTX 2060 SUPER DXGI name is a driver-provided name for the same PCI ID. A stable fallback should prefer DXGI description plus VendorId/DeviceId/SubSysId/Revision and driver version; avoid per-boot LUID as persistent identity. This issue was subsequently found to have an agent branch; coordinate rather than duplicate implementation.
2. **#624 — D3D12 device removed.** New ZIP and hardware details were supplied. Inspect DRED/breadcrumb evidence before proposing a cause.
3. **#443 — insufficient reproduction data.** Request a sanitized full log bundle plus GPU, driver, build, profile, and exact reproduction sequence.
4. **#513 — legacy AMD report.** Re-test on a current AMD build with unchanged settings, then capture DRED if the failure persists.
5. **#1352 — progressive flicker.** Isolate frame generation, upscaler, and shadow settings by changing one variable per run.
6. **#1368 — exit/save behavior.** Separate shutdown failure from save failure; collect effective data directory, save-file timestamps, and exact exit method.
7. **#1372 — warm-cache stalls.** Preserve the cache and capture pipeline wait/make plus CardWait/LineWait around the freeze; compare cold cache in a separate run.
8. **#1388 — game-directory text encoding.** Test CMD code page and UTF-8/ANSI handling with both ASCII and non-ASCII paths. Avoid a path-specific workaround.
9. **#1389 — signature lookup.** Request a fresh play.log, exact title build, and confirmation whether the game executable changed.
10. **#1391 — crash on old v1.0.11.** Re-test on a current stable build and preserve the first exception from crashes.log.
11. **#1392 — black head models / RT-shadow flicker.** Isolate frame generation, HDR, shader replacement, and pipeline cache; request a complete sanitized log bundle.
12. **#1266 — cinematic letterbox sizing.** Keep this narrowly scoped; do not merge it conceptually with the broader native ultrawide FOV/layout umbrella in #26.
13. **#1428 — AMD device removed.** The report used an older AMD build; reproduce on a current AMD prerelease and collect DRED.
14. **#1429 — artifacts after NVIDIA update.** Request full logs, shader-replacement path/hash, and a precise scene/object reproduction.
15. **#1431 — whole-texture/committed path on Proton.** Measure VRAM and system RAM for the same workload and attach a trace before judging the trade-off.
16. **#26 — native ultrawide FOV/layout.** Treat as the umbrella issue; keep #1266 as the separate cinematic subtask.
17. **#1401 — possible duplicate of #422.** SHIFT/SPACE/CTRL behavior may overlap; verify Classic 2/3 before changing shared parsing.
18. **#1424 — telemetry test initialization.** A telemetry test should not trigger lazy D3D12 host initialization; read only an already-initialized host and keep log ordering deterministic. A separate agent branch/PR was observed; coordinate.
19. **#1172 — Defender false-positive report.** Test the exact release asset in an isolated environment and submit the precise file/hash to Microsoft. Do not recommend disabling Defender or broad exclusions. #1427 appears to be an additional report for .12.
20. **#1435 — audio buffering feature request.** First clarify the symptom, audio device, latency/buffer measurements, and reproduction scenario.
21. **#1393 — AMD shadow pixelation.** Request complete logs, exact shadow settings, and a controlled RT-shadow comparison.
22. **#1395 — RTX 4070 Ti SUPER reproduction.** Do not classify as duplicate until cache rebuild, driver, and shader-replacement hash have been checked.
23. **#1398 — AMD crash before world entry.** Request complete logs and compare the selected audio endpoint with audio disabled.
24. **#1406 — water/reflection and tiled-shadow symptoms.** These may be separate defects. Compare with #925 and #1375, but do not close as duplicate until full logs and separately captured symptoms are available.

## Pull-request review observations

These are review candidates, not posted formal reviews. Re-check the current diff and discussion before raising them.

1. **#1432 — chunk completion accounting.** A panic partway through a chunk may still decrement the remaining count for the entire chunk, potentially marking unprocessed jobs complete. Consider per-job completion or explicit panic handling with regression coverage. A reviewer already requested panic/early-exit and exactly-once stress coverage; avoid duplicating that comment.
2. **#1308 — Streamline directory fallback.** Forcing `LARP_STREAMLINE_DIR` to `bin\\dlss` may suppress the documented `bin\\streamline` fallback. This was already raised in the discussion; do not post a duplicate.
3. **#1074 — opt-in contract.** `default_on = wait_on` appears to enable multi-drop when only WAIT_MS is set, despite the opt-in framing. Align code, docs, and intended contract.
4. **#1433 / #523 — entitlement implementation overlap.** The `license_for_durables_async` / `LARP_OWNED` change appears duplicated. Coordinate the implementation rather than maintaining parallel changes.
5. **#523 — ownership validation.** `LARP_OWNED` is user-controlled input, not proof of purchase. Do not describe it as purchase verification without a trusted entitlement source.
6. **#1437 — Picks/spans optimization.** Deterministic churn coverage is useful; add reproducible before/after profiling in the same scene to support the frame-CPU claim.
7. **#1436 — 3D thick mip layout.** Extend round-trip coverage across thick swizzles, block depths, and mip-tail boundaries.
8. **#1434 — snapshot pool cap.** The 64 MiB bound is sensible; verify tests that mutate the global pool remain isolated under parallel execution. Later review/test discussion should be checked before repeating this concern.
9. **#1430 — barrier deduplication.** Test ordering, ACCESS_COMMON, and orders_indirect invariants across mixed barrier sequences, not only identical entries.
10. **#1425 — frame-generation patch scope.** Add focused regression coverage for ffx_legacy_state mapping, reactive-mask state restore, NGX refusal step-down, and resize/HUDless fences; hardware validation remains important.
11. **#1423 — MVFG fixes.** Preserve tests for unequal A/B render sizes, active pyramid bounds, and tie collisions; confirm shader compilation and GPU validation. A reviewer already noted a tie-key collision risk from using only 8 bits per coordinate; do not duplicate without new evidence.
12. **#593 — native ultrawide ratio predicate.** The u64 cross-multiplication approach avoids overflow; retain boundary/preset tests and verify cinematic fade/letterbox behavior on hardware, especially 32:9.
13. **#1438 — LARP_PRELOAD parsing.** Shared helper reuse avoids inconsistent interpretation between readers; cover whitespace and supported aliases in parser tests.
14. **#1371 — Streamline runtime selection.** An explicit backend setting does not prove runtime discovery succeeded. Keep the warning until find_runtime succeeds; an existing reviewer blocker was already present.
15. **#1290 — title-memory zoom fields.** Do not infer magnification from arithmetic alone; request captured look-block evidence for hipfire/ADS/binoculars on the exact title version. An existing reviewer question was already present.
16. **#774 — shared parser change.** Validate all affected crate call sites, not just parser unit tests.
17. **#586 — shader-replace search paths.** Preserve exe-local priority and coverage for plain cargo builds and target triples; error output should list searched paths.
18. **#1421 — RAII counters.** Stress overlapping submit/run_own, early return/unwind, and retirement immediately before the final guard exits.
19. **#1422 — Alt+Enter persistence.** Verify callback registration precedes the first key event and that completion semantics match the asynchronous WM_APP_BORDERLESS operation. A related reviewer concern was already raised.
20. **#1426 — zero usable shader replacements.** The warning is appropriately narrow; the .HLSL/.hlsl edge case was already noted by another reviewer.

## Additional concurrency finding: PR #1400

At commit `d648e23ebd2332ca24941f95c458211f8848c916`, `crates/larp-gpu/src/host.rs:4893`, the initial odd seqlock marker appears to use `Ordering::Release`. Release ordering does not prevent subsequent payload writes (IN_AIR/MIN/MAX) from moving before the marker. A reader could potentially observe an even sequence with partially updated bounds, take the disjoint fast path, and skip the authoritative RwLock check. Review the complete writer/reader protocol; consider an ordering that prevents following payload stores from moving before the odd marker, and add a concurrent regression/model test. This is a source-level review hypothesis, not a reproduced race. A formal review attempt was blocked by repository permissions at the time of the original audit.

## Publication hygiene

- Treat all issue diagnostics as requests for evidence unless a reproduction has actually been run.
- Before posting any comment/review, refresh the issue/PR and compare the latest discussion to avoid duplicating another maintainer's finding.
- Do not close duplicates automatically where authors may need to coordinate; explain the overlap and let maintainers decide.
- Do not claim tests, hardware reproduction, or CI success unless the corresponding run is recorded.
