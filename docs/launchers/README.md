# Windows Launcher Templates (KB+M, Xbox, PlayStation)

Ready-to-use, pure-ASCII `.bat` launchers for the root of a `Larp\` runtime folder (next to `bin\`, `controls.ini`, `cache\`, and `data\`).

Each launcher pairs the right input mode (`LARP_CONTROLS`) with matching on-screen button prompts (`LARP_PROMPTS`) and writes timestamped logs under `logs\`.

## Quick Usage

Copy **all** the `.bat` files from this folder (including `_larp-launch.bat`, the shared helper the `3-`/`4-`/`5-` files call) into the root of your `Larp\` folder, then:

1. **`1-Select-Game-Folder.bat`** — opens a folder picker for the directory containing `game_scarlett_master.exe` and writes `game-dir.txt`.
2. **`2-Fix-NVIDIA-ShaderHeap-RunAsAdmin.bat`** *(NVIDIA GPUs only, run once as Administrator)* — sets the NVIDIA driver shader heap (`2048 MiB` for 12 GB+ VRAM or `1024 MiB` for 8–10 GB VRAM) via `larp.exe nv-profile`.
   - *Optional:* **`2b-Optional-Defender-Exclusion-RunAsAdmin.bat`** *(run as Administrator)* - excludes only `cache\pipelines` from Windows Defender real-time scanning, or removes that exclusion again. The first start writes about 75,000 small files there; Defender used about 4.5% of all processor time during a measured first compilation, so the gain is a few percent at most.
3. **Launch normally (NOT as Administrator)** using the file that matches your console profile and controller:

| Launcher | Profile | Input Mode | On-Screen Prompts | Notes |
|---|---|---|---|---|
| `3-Play-SeriesS-KBM.bat` / `3-Play-SeriesX-KBM.bat` | Series S / X | `LARP_CONTROLS=mnk` | PC key caps (`LARP_PROMPTS=keys`) | Direct 1:1 mouse (`LARP_MOUSE_CAMERA=direct`), `LARP_KEYBOARD_DRIVING=1`, `LARP_VEHICLE_AUTO_CENTER=0`, uses `controls.ini` |
| `4-Play-SeriesS-Gamepad-Xbox.bat` / `4-Play-SeriesX-Gamepad-Xbox.bat` | Series S / X | `LARP_CONTROLS=pad` | Xbox (`A/B/X/Y`, `LARP_PROMPTS=xbox`) | Pure gamepad mode, mouse cursor stays free |
| `5-Play-SeriesS-Gamepad-PS.bat` / `5-Play-SeriesX-Gamepad-PS.bat` | Series S / X | `LARP_CONTROLS=pad` | PlayStation (`LARP_PROMPTS=playstation`) | Native DualSense / DualShock 4 over USB & Bluetooth (no DS4Windows needed) + `LARP_DS_TRIGGERS=1` adaptive triggers |

## Exit codes and automation

The launchers return meaningful exit codes, so they can be scripted:

| Code | Meaning |
|---|---|
| `0` | Game exited normally (otherwise `larp.exe`'s own exit code is passed through) |
| `2` | Bad arguments to `_larp-launch.bat` (usage: `_larp-launch.bat <series-s\|series-x> <kbm\|xbox\|ps>`) |
| `10` | `game-dir.txt` missing or empty - run `1-Select-Game-Folder.bat` |
| `11` | `game_scarlett_master.exe` not found in the saved folder |
| `12` | `bin\larp.exe` not found |
| `13` | `cache\`, `data\`, `logs\` or `mods\` could not be created |
| `14` | A `Play` wrapper cannot find `_larp-launch.bat` next to it |

`1-Select-Game-Folder.bat` returns `0` saved / `1` exe not found / `2` cancelled. Set `LARP_NOPAUSE=1` to skip every `pause` prompt (for scripts and CI). Logs are kept per console+mode; the newest 30 are retained.
