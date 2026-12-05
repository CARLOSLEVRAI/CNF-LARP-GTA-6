#!/usr/bin/env bash
# Starts larp-common under Proton (umu-run). Usage: ./run.sh [s] [intro]
#   s = Xbox Series S (default Series X); intro = keep the intro video.
# Variables: PROTONPATH (default: proton-cachyos-slr if installed, else UMU-Proton downloaded by umu),
#   LARP_MOUSE_SENS (mouse sensitivity, 0.0015), LARP_FG_BACKEND=streamline|ngx, LARP_FRAME_RATE=30|40|60.
set -u
D="$(cd "$(dirname "$(readlink -f "$0")")" && pwd)"
w() { printf 'Z:%s' "$(printf '%s' "$1" | tr '/' '\\')"; }
GAME_DIR=$(cat "$D/game-dir.txt")
export WINEPREFIX=${WINEPREFIX:-$D/prefix} GAMEID=umu-default
if [ -z "${PROTONPATH:-}" ] && [ -d /usr/share/steam/compatibilitytools.d/proton-cachyos-slr ]; then
    export PROTONPATH=/usr/share/steam/compatibilitytools.d/proton-cachyos-slr
fi
export PROTON_ENABLE_NVAPI=1 PROTON_HIDE_NVIDIA_GPU=0 VKD3D_CONFIG=${VKD3D_CONFIG-dxr}
export WINEDEBUG=${WINEDEBUG:--all,err+vulkan}
export WINEDLLOVERRIDES="d3d12,d3d12core=n,b"          # our vkd3d-proton (bin/), not Proton's
export LARP_CACHE_DIR=$(w "$D/cache") LARP_DATA_DIR=$(w "$D/data") LARP_FRAME_RATE=${LARP_FRAME_RATE:-60}
export LARP_CONTROLS=${LARP_CONTROLS:-mnk}               # keyboard/mouse (otherwise a detected gamepad takes over)
export LARP_SDL_PATH=$(w "$D/bin/no-sdl")                # no SDL3: gamepads through XInput
export LARP_DLSS_PATH=$(w "$D/bin/streamline") LARP_STREAMLINE_DIR=$(w "$D/bin/streamline")
A=(run "$(w "$GAME_DIR/game_scarlett_master.exe")" --execute)
[[ " $* " == *" s "* ]] && A+=(--console series-s)
A+=(--)
[[ " $* " == *" intro "* ]] || A+=(-skipToIIS)
mkdir -p "$D/logs" "$D/bin/no-sdl"
cd "$D" || exit 1
# Under umu larp's output never reaches the terminal: cmd redirects it to logs/larp.log.
exec umu-run cmd /c "$(w "$D/bin/larp-common.exe") ${A[*]} > $(w "$D/logs/larp.log") 2>&1" > "$D/logs/proton.log" 2>&1
