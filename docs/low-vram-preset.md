# Low-VRAM preset (GPUs with 8 GB of video memory or less)

Without a `resolution` chosen, the title renders at its default **4K** output. On a card with 8 GB of
video memory or less (for example an RTX 4050/3060/2060 laptop GPU) this fills VRAM and gives very
low frame rates. At start, `larp` logs an `[advisor]` line when it sees this; set `LARP_NO_ADVISOR=1`
to hide it.

Put these keys in `data/<title>/settings.ini` (or pick them in the F10 menu, which writes the same file),
then use `series-s` rather than `series-x`:

```ini
[picture]
resolution = 1920x1080
upscaler = dlss            ; fsr on non-NVIDIA cards
upscaler_mode = quality    ; balanced / performance if still too slow
frame_generation = 2x
reflex = on
texture_detail = 1 level down
motion_blur = off
```

Optional, in `[untested]`: lower `volumetrics_quality` and `volumetrics_lighting_quality`, and set the
shadow, reflection, water and particle qualities to `medium`.

If the VRAM row of the F9 panel is still full, use `texture_detail = 2 levels down` or lower
`stream_budget` in `options.ini`. For 1440p output use `upscaler_mode = performance`.

Pipeline loading: the "Loading cached pipelines" screen compiles with 3/4 of the logical processors by default. Setting `LARP_PRELOAD_THREADS=max` (or a number, 1 to 32) uses all of them while the title waits at its menu; gains shrink as the driver's compiles compete (see `worker_count` in `crates/larp-gpu/src/pipeline/make.rs`). Also make sure the NVIDIA driver's shader cache is large enough (NVIDIA Control Panel > Manage 3D settings > Shader Cache Size), or the driver recompiles evicted shaders at every start.
