# Windows Launcher Templates (KB+M, Xbox, PlayStation)

Ready-to-use, pure-ASCII `.bat` launchers for the root of a `Larp\` runtime folder (next to `bin\`, `controls.ini`, `cache\`, and `data\`).

Each launcher pairs the right input mode (`LARP_CONTROLS`) with matching on-screen button prompts (`LARP_PROMPTS`) and writes timestamped logs under `logs\`.

## Quick Usage

Copy the `.bat` files from this folder into the root of your `Larp\` folder, then:

1. **`1-Select-Game-Folder.bat`** — opens a folder picker for the directory containing `game_scarlett_master.exe` and writes `game-dir.txt`.
2. **`2-Fix-NVIDIA-ShaderHeap-RunAsAdmin.bat`** *(NVIDIA GPUs only, run once as Administrator)* — sets the NVIDIA driver shader heap (`2048 MiB` for 12 GB+ VRAM or `1024 MiB` for 8–10 GB VRAM) via `larp.exe nv-profile`.
3. **Launch normally (NOT as Administrator)** using the file that matches your console profile and controller:

| Launcher | Profile | Input Mode | On-Screen Prompts | Notes |
|---|---|---|---|---|
| `3-Play-SeriesS-KBM.bat` / `3-Play-SeriesX-KBM.bat` | Series S / X | `LARP_CONTROLS=mnk` | PC key caps (`LARP_PROMPTS=keys`) | Direct 1:1 mouse (`LARP_MOUSE_CAMERA=direct`), `LARP_KEYBOARD_DRIVING=1`, `LARP_VEHICLE_AUTO_CENTER=0`, uses `controls.ini` |
| `4-Play-SeriesS-Gamepad-Xbox.bat` / `4-Play-SeriesX-Gamepad-Xbox.bat` | Series S / X | `LARP_CONTROLS=pad` | Xbox (`A/B/X/Y`, `LARP_PROMPTS=xbox`) | Pure gamepad mode, mouse cursor stays free |
| `5-Play-SeriesS-Gamepad-PS.bat` / `5-Play-SeriesX-Gamepad-PS.bat` | Series S / X | `LARP_CONTROLS=pad` | PlayStation (`LARP_PROMPTS=playstation`) | Native DualSense / DualShock 4 over USB & Bluetooth (no DS4Windows needed) + `LARP_DS_TRIGGERS=1` adaptive triggers |
| `6-Play-SeriesS-NVIDIA-6GB.bat` | Series S | `LARP_CONTROLS=mnk` | PC key caps (`LARP_PROMPTS=keys`) | NVIDIA 6GB laptop profile: borderless mode, DLSS Performance, frame generation off, texture detail -2, 1300 MB stream budget, compatibility buffer views |

The NVIDIA 6GB launcher is an opt-in compatibility profile for RTX 3060 Laptop, RTX 2060 6GB, and similar 6GB NVIDIA laptop GPUs. Set `stream_budget = 1300` in `options.ini` as well when using the standard `series-s.cmd`, or use the launcher's explicit `--stream-budget 1300` argument. 8GB and 12GB cards should follow the VRAM table in the setup guide instead of using this profile.
