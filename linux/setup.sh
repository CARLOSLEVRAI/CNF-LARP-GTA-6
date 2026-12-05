#!/usr/bin/env bash
# Installs larp-common for Linux (Proton) in a folder of its own (default ~/Games/larp-common).
# Usage: ./setup.sh [FOLDER] [--game /path/to/game] [--save /path/to/7952987A]
set -euo pipefail
DEST=$HOME/Games/larp-common; GAME=""; SAVE=""
while [ $# -gt 0 ]; do
    case "$1" in
        --game) GAME=$2; shift 2 ;;
        --save) SAVE=$2; shift 2 ;;
        *) DEST=$1; shift ;;
    esac
done
REL=${LARP_COMMON_RELEASE:-https://github.com/r32601366/larp-common/releases/download/v0.2}
SL_TAG=${SL_TAG:-v2.14.16}
# A Forgejo server that requires sign-in: FORGEJO_TOKEN=<access token> ./setup.sh ...
AUTH=(); [ -n "${FORGEJO_TOKEN:-}" ] && AUTH=(-H "Authorization: token $FORGEJO_TOKEN")
for t in curl unzip umu-run; do command -v $t > /dev/null || { echo "missing: $t (see README)"; exit 1; }; done

mkdir -p "$DEST"/{bin/streamline,cache,data,logs}
cd "$DEST"
echo "== larp-common, patched vkd3d-proton, replacement shaders"
for f in larp-common.exe libc++.dll libunwind.dll d3d12.dll d3d12core.dll shader-replace.zip; do
    curl -fL --progress-bar "${AUTH[@]}" -o "bin/$f" "$REL/$f"
    if head -c 512 "bin/$f" | grep -qi '<html'; then
        echo "download refused ($f): the server requires sign-in; run again with FORGEJO_TOKEN=<token>"; exit 1
    fi
done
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
cp "$(dirname "$(readlink -f "$0")")/run.sh" "$DEST/run.sh" 2>/dev/null || curl -fsSL -o run.sh "${REL%/releases/*}/raw/branch/main/linux/run.sh"
chmod +x run.sh
echo "Installed in $DEST. Start: $DEST/run.sh   (read the README: the first start is long)"
