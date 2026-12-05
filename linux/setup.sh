#!/usr/bin/env bash
# Installs larp-common for Linux (Proton) in a folder of its own (default ~/Games/larp-common).
# Usage: ./setup.sh [FOLDER] [--game /path/to/game] [--save /path/to/7952987A] [--build] [--no-d3dcompiler]
#   --build            build larp.exe from this source tree instead of downloading the release exe
#                      (needs cargo with the x86_64-pc-windows-gnullvm target and llvm-mingw on PATH)
#   LARP_COMMON_EXE=.. use an exe you built yourself (libc++.dll/libunwind.dll are taken from beside it
#                      when present, else from the release)
# Every downloaded file is checked against linux/assets-v0.2.sha256.
set -euo pipefail
DEST=$HOME/Games/larp-common; GAME=""; SAVE=""; BUILD=0; D3DCOMPILER=1
while [ $# -gt 0 ]; do
    case "$1" in
        --game) GAME=$2; shift 2 ;;
        --save) SAVE=$2; shift 2 ;;
        --build) BUILD=1; shift ;;
        --no-d3dcompiler) D3DCOMPILER=0; shift ;;
        *) DEST=$1; shift ;;
    esac
done
REL=${LARP_COMMON_RELEASE:-https://github.com/r32601366/larp-common/releases/download/v0.2}
SL_TAG=${SL_TAG:-v2.14.16}
# A Forgejo server that requires sign-in: FORGEJO_TOKEN=<access token> ./setup.sh ...
AUTH=(); [ -n "${FORGEJO_TOKEN:-}" ] && AUTH=(-H "Authorization: token $FORGEJO_TOKEN")
for t in curl unzip umu-run; do command -v $t > /dev/null || { echo "missing: $t (see README)"; exit 1; }; done

HERE="$(cd "$(dirname "$(readlink -f "$0")")" && pwd)"
SUMS="$HERE/assets-v0.2.sha256"
mkdir -p "$DEST"/{bin/streamline,cache,data,logs}
cd "$DEST"

fetch() {   # fetch NAME: download a release asset and check its pinned SHA-256
    curl -fL --progress-bar "${AUTH[@]}" -o "bin/$1" "$REL/$1"
    if head -c 512 "bin/$1" | grep -qi '<html'; then
        echo "download refused ($1): the server requires sign-in; run again with FORGEJO_TOKEN=<token>"; exit 1
    fi
    want=$(awk -v f="$1" '$2 == f || $2 == "*"f {print $1}' "$SUMS")
    have=$(sha256sum "bin/$1" | cut -d' ' -f1)
    [ -n "$want" ] && [ "$want" = "$have" ] || { echo "SHA-256 mismatch for $1 (expected ${want:-none}, got $have)"; exit 1; }
}

if [ "$BUILD" = 1 ] && [ -z "${LARP_COMMON_EXE:-}" ]; then
    echo "== building larp.exe from $(dirname "$HERE")"
    ( cd "$(dirname "$HERE")" && RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-luuid" \
        cargo build --release -p larp --target x86_64-pc-windows-gnullvm )
    LARP_COMMON_EXE="$(dirname "$HERE")/target/x86_64-pc-windows-gnullvm/release/larp.exe"
    MINGW_BIN="$(dirname "$(command -v x86_64-w64-mingw32-clang)")/../x86_64-w64-mingw32/bin"
    cp "$MINGW_BIN/libc++.dll" "$MINGW_BIN/libunwind.dll" bin/
fi
if [ -n "${LARP_COMMON_EXE:-}" ]; then
    echo "== larp.exe: $LARP_COMMON_EXE (not downloaded)"
    cp "$LARP_COMMON_EXE" bin/larp-common.exe
    for d in libc++.dll libunwind.dll; do
        [ -f bin/$d ] || { [ -f "$(dirname "$LARP_COMMON_EXE")/$d" ] && cp "$(dirname "$LARP_COMMON_EXE")/$d" bin/; } || fetch $d
    done
else
    echo "== larp-common.exe and its runtime DLLs (release v0.2, SHA-256 pinned)"
    for f in larp-common.exe libc++.dll libunwind.dll; do fetch $f; done
fi
echo "== patched vkd3d-proton (patches: vkd3d-proton-patches.diff in the release) and replacement shaders"
for f in d3d12.dll d3d12core.dll shader-replace.zip; do fetch $f; done
rm -rf bin/shader-replace
unzip -q -o bin/shader-replace.zip -d bin
rm bin/shader-replace.zip

echo "== NVIDIA Streamline $SL_TAG (DLSS, frame generation, Reflex) from github.com/NVIDIA-RTX/Streamline (~70 MB)"
tmp=$(mktemp -d)
curl -fL --progress-bar -o "$tmp/sl.zip" "https://github.com/NVIDIA-RTX/Streamline/releases/download/$SL_TAG/streamline-sdk-$SL_TAG.zip"
unzip -q "$tmp/sl.zip" -d "$tmp/sl"
x64=$(dirname "$(find "$tmp/sl" -path '*bin/x64/sl.interposer.dll' | head -1)")
for d in sl.interposer.dll sl.common.dll sl.dlss.dll sl.dlss_g.dll sl.reflex.dll sl.pcl.dll nvngx_dlss.dll nvngx_dlssg.dll; do
    cp "$x64/$d" bin/streamline/
done
rm -rf "$tmp"

if [ -z "$GAME" ]; then read -rp "Game folder (the one with game_scarlett_master.exe): " GAME; fi
[ -f "$GAME/game_scarlett_master.exe" ] || { echo "no game_scarlett_master.exe in $GAME"; exit 1; }
readlink -f "$GAME" > game-dir.txt
if [ -n "$SAVE" ]; then cp -a "$SAVE" data/; echo "save copied: $(basename "$SAVE")"; fi
cp "$HERE/run.sh" "$DEST/run.sh" 2>/dev/null || curl -fsSL -o run.sh "${REL%/releases/*}/raw/branch/main/linux/run.sh"
chmod +x run.sh

# d3dcompiler_47: Wine's builtin one (vkd3d-shader) lacks methods larp's host ray tracing shaders use
# (E5005: Method 'Load4' is not defined). Installed into this install's own prefix with winetricks.
if [ "$D3DCOMPILER" = 1 ]; then
    if command -v winetricks > /dev/null; then
        echo "== d3dcompiler_47 into $DEST/prefix (winetricks, through umu)"
        WINEPREFIX="$DEST/prefix" GAMEID=umu-default umu-run winetricks -q d3dcompiler_47 > logs/winetricks.log 2>&1 \
            || echo "d3dcompiler_47 not installed (see logs/winetricks.log); host ray tracing will stay off"
    else
        echo "winetricks not found: d3dcompiler_47 not installed (only needed for host ray tracing)"
    fi
fi
echo "Installed in $DEST. Start: $DEST/run.sh   (read the README: the first start is long)"
