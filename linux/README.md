# larp-common on Linux (Proton): step-by-step guide

`larp-common` is the **larp** layer (the "CNF" build) with features taken from **Darner**:

- 1:1 mouse camera (a hook on `look_pull`);
- keyboard driving (WASD);
- F8 to turn the vehicle camera's automatic re-centering on or off;
- `bindings.ini` to change the keys;
- frame generation through NVIDIA Streamline;
- Linux/Proton fixes.

Tested on CachyOS with an RTX 5070 Ti (proprietary driver) and Proton-CachyOS: almost no stutter, about 30 fps held steady with frame generation.

This repository does **not** contain the game. You need **your own copy of the Xbox Series dump**, build **1.0.2.1**: the folder that holds `game_scarlett_master.exe` and `MicrosoftGame.config`.

## 1. Requirements

| What | Why | Arch / CachyOS |
|---|---|---|
| Recent **NVIDIA** card + proprietary driver ≥ 580 | DLSS, frame generation, vkd3d-proton | `nvidia-open` or `nvidia` |
| **umu-launcher** (`umu-run`) | runs the Windows exe with Proton outside Steam | `umu-launcher` |
| **Proton**: Proton-CachyOS recommended | Wine + DXVK-NVAPI for DLSS | `proton-cachyos-slr`. Without it, umu downloads UMU-Proton by itself. |
| `curl`, `unzip` | used by the install script | `curl unzip` |
| ~30 GB RAM recommended, ~10 GB free disk space | the game uses ~23 GB of RAM; the pipeline cache takes several GB | |

On other distributions, install umu-launcher (https://github.com/Open-Wine-Components/umu-launcher) and a recent Proton (GE-Proton or Proton-CachyOS).

## 2. Installation

```sh
git clone https://github.com/r32601366/larp-common.git   # mirror: https://dev.vps.mikoyan.men/r32601366/larp-common
cd larp-common/linux
./setup.sh ~/Games/larp-common --game /path/to/game
# with an existing save (the 7952987A folder of a VIctory/Darner/larp install):
./setup.sh ~/Games/larp-common --game /path/to/game --save /path/to/data/7952987A
```

If the Forgejo server asks you to sign in before downloading (you get a "Sign in" page), create an access token in Settings → Applications with read access to repositories, then run:
`FORGEJO_TOKEN=<token> ./setup.sh ...`. For `git clone`, use your username with the token as the password.

Options:

- `--build`: build `larp.exe` from this source tree instead of downloading the release exe. Needs cargo with the `x86_64-pc-windows-gnullvm` target and llvm-mingw on `PATH`. The replacement shaders are compiled by the build only if `dxc` is installed; otherwise the release's `shader-replace.zip` is used.
- `LARP_COMMON_EXE=/path/to/larp.exe ./setup.sh ...`: use an exe you built yourself. `libc++.dll` and `libunwind.dll` are taken from beside it when present.
- `--no-d3dcompiler`: skip installing `d3dcompiler_47` (only host ray tracing needs it).

Every file the script downloads from the release is checked against the SHA-256 sums pinned in `linux/assets-v0.2.sha256`; any mismatch stops the install.

What the script does:

1. It downloads from this repository's release:
   - `larp-common.exe`, `libc++.dll` and `libunwind.dll`;
   - our **patched vkd3d-proton** (`d3d12.dll`, `d3d12core.dll`);
   - the **replacement shaders** (`shader-replace/`).
2. It downloads **NVIDIA Streamline v2.14.16** from NVIDIA's official GitHub (DLSS, frame generation, Reflex). NVIDIA's DLLs are not redistributed here.
3. It writes the game's path to `game-dir.txt` and copies your save, if you gave one.
4. It installs `run.sh` in the install folder.
5. It installs `d3dcompiler_47` into the install's Wine prefix with winetricks (through umu). Without it, host ray tracing fails with `E5005: Method 'Load4' is not defined`.

⚠️ **No spaces in paths**, neither in the install folder nor in the game folder: `run.sh` hands the paths to `cmd /c`.

## 3. First start (long, this is expected)

```sh
~/Games/larp-common/run.sh        # Xbox Series X
~/Games/larp-common/run.sh s      # Xbox Series S (lighter)
```

- **On the first start, umu creates a Wine prefix** in `~/Games/larp-common/prefix` (1 to 2 min).
- **larp then translates the shaders and builds about 42,000 pipelines.**
  - During all that time, **larp deliberately ignores the keyboard, mouse and gamepad**. The profile selection screen shows, but **nothing responds**.
  - Wait for the compile to finish: 2 to 6 min depending on the CPU, which runs at full load meanwhile. After that, Enter or a click confirms.
- Later starts are fast: the cache is in `cache/`.
- Every new version of the exe compiles everything again.

## 4. Controls (as in Darner)

| Action | Key |
|---|---|
| Forward / back / left / right | W / S / A / D (keys are read by position, so Z/Q/S/D on AZERTY) |
| Camera | mouse (1:1, captured in the window) |
| Aim / shoot | right click / left click |
| A (sprint, confirm) | Shift / Enter |
| B (back) | R / Backspace |
| X (jump) | Space |
| Y (enter a vehicle, interact) | F |
| LB / RB | Tab / Q (or E) |
| Crouch (left stick click) | Ctrl |
| Pause / View | Esc / V |
| **In a vehicle** | W = accelerate, S = brake/reverse, A/D = steer, right/left click = LB/RB |
| Release / take back the mouse | **F7** (a left click also takes it back) |
| Vehicle camera auto re-centering | **F8** (off by default, as in Darner) |
| larp menu: upscaler, **frame generation**, Reflex | **F10** |
| Performance panel | **F9** (counts the game's frames, not the generated ones) |

Mouse sensitivity: `LARP_MOUSE_SENS=0.002 ./run.sh` (default 0.0015). To invert the vertical axis: `LARP_MOUSE_INVERT_Y=1`. Keys can be changed in `bindings.ini` (see `LARP_BINDINGS`).

## 5. Useful settings

- **Frame generation**: turn it on in F10 (DLSS 2x to 4x). On Linux it goes through Streamline (`LARP_FG_BACKEND=streamline`, the default under Wine).
- **Game frame-rate cap**: `LARP_FRAME_RATE=30|40|60` (60 by default).
- **The game's graphics settings** (shadows, motion blur…): `data/7952987A/settings.ini`.
- **Logs**: `logs/larp.log` (larp) and `logs/proton.log` (Proton/umu).

## 6. Troubleshooting

| Symptom | Cause / fix |
|---|---|
| Nothing responds on the profile screen | The pipeline compile is not finished (see §3). The log shows `(N being made)`: wait until N reaches 0. |
| White screen then the game closes, `libvkd3d-1.dll` in the log | Wine's own vkd3d was loaded instead of ours: start the game with `run.sh` (it sets `WINEDLLOVERRIDES`), not any other way. |
| No DLSS / no frame generation | Check `bin/streamline/` (run `setup.sh` again), that `PROTON_ENABLE_NVAPI=1` is set (`run.sh` sets it), and that the driver is recent. |
| PC freezes, `NVRM: Failed to insert new mapping node` in `journalctl -k` | The NVIDIA driver ran out of GPU address space. Lower the load (Series S, upscaler on Performance) and report it with the log. |
| A gamepad takes over from the keyboard | `run.sh` forces keyboard/mouse (`LARP_CONTROLS=mnk`). To play with a gamepad: `LARP_CONTROLS=pad ./run.sh`. |

## 7. Where the parts come from

| Part | Source |
|---|---|
| larp | https://github.com/gamingwithhomie/larp (GPL), "CNF" build |
| Darner features | Darner, the GPL layer by TrustNo1. Ported files: `crates/larp-hle/src/mousehook.rs` and the files around it (credits at the top of each file). |
| vkd3d-proton | master `71cae09` (LGPL-2.1) + our patches (an empty pipeline library is accepted, ReBAR lock). The patches are in the release: `vkd3d-proton-patches.diff`. |
| NVIDIA Streamline / DLSS | downloaded from NVIDIA by `setup.sh`, under NVIDIA's license |

Building it yourself (Windows cross-build from Linux with llvm-mingw):
`RUSTFLAGS="-C link-arg=-luuid" cargo build --release -p larp --target x86_64-pc-windows-gnullvm`. Then copy `libc++.dll` and `libunwind.dll` from llvm-mingw next to the exe. The replacement shaders need `dxc`, or the already-compiled `.dxil` files in `target/shader-replace/`.
