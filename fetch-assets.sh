#!/usr/bin/env bash
# Fetch external prebuilt assets for Ashlar OS ISO before running mkarchiso:
#   1. linux-surface Arch repository PGP signing key
#   2. Surface Go 2 IR Face Unlock ONNX models (yunet.onnx, sface.onnx)
#   3. LocalSend (official Linux x86_64 release)
# Brave, Brightguard and Ember OS are not in the ISO: their tiles download them when they are first opened.
# The Airborne voice engine comes later, in build.sh: ashlar-agents has to be compiled first.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
AIROOTFS="$SCRIPT_DIR/archiso-profile/airootfs"
CACHE_DIR="$SCRIPT_DIR/.cache"

for arg in "$@"; do
    case "$arg" in
        --without-voice) ;; # for build.sh
        *) echo "Unknown argument: $arg" >&2; exit 1 ;;
    esac
done

mkdir -p "$CACHE_DIR" \
    "$AIROOTFS/usr/share/keyboardpop/face" \
    "$AIROOTFS/usr/share/ashlar"

gh_curl() {
    if [[ -n "${GH_TOKEN:-}" ]]; then
        curl -fsSL -H "Authorization: Bearer $GH_TOKEN" "$@"
    else
        curl -fsSL "$@"
    fi
}

echo "==> [1/3] Fetching linux-surface PGP key..."
curl -fsSL "https://raw.githubusercontent.com/linux-surface/linux-surface/master/pkg/keys/surface.asc" \
    -o "$AIROOTFS/usr/share/ashlar/surface.asc"

echo "==> [2/3] Fetching Surface Go 2 IR Face Unlock models (yunet.onnx, sface.onnx)..."
LOCAL_FACE="$SCRIPT_DIR/../Omarchy-KeyboardPOP/tablet/face"
declare -A ZOO_URLS=(
    ["yunet.onnx"]="https://github.com/opencv/opencv_zoo/raw/main/models/face_detection_yunet/face_detection_yunet_2023mar.onnx"
    ["sface.onnx"]="https://github.com/opencv/opencv_zoo/raw/main/models/face_recognition_sface/face_recognition_sface_2021dec.onnx"
)
for model in yunet.onnx sface.onnx; do
    dst="$AIROOTFS/usr/share/keyboardpop/face/$model"
    if [[ -s "$dst" ]]; then
        echo "    Already present: $model"
    elif [[ -s "$LOCAL_FACE/$model" ]]; then
        cp "$LOCAL_FACE/$model" "$dst"
        echo "    Copied from local Omarchy-KeyboardPOP: $model"
    else
        curl -fsSL "https://raw.githubusercontent.com/wilsonsamiano/Omarchy-KeyboardPOP/master/tablet/face/$model" -o "$dst" \
            || curl -fsSL "${ZOO_URLS[$model]}" -o "$dst"
        echo "    Downloaded: $model"
    fi
done

echo "==> [3/3] Fetching LocalSend (official Linux x86_64 release)..."
if [[ ! -x "$AIROOTFS/opt/localsend/localsend_app" ]]; then
    LS_URL="$(gh_curl "https://api.github.com/repos/localsend/localsend/releases/latest" | python3 -c '
import json, sys
for a in json.load(sys.stdin).get("assets", []):
    n = a.get("name", "")
    if n.startswith("LocalSend-") and n.endswith("-linux-x86-64.tar.gz"):
        print(a["browser_download_url"]); break
' || true)"
    if [[ -n "$LS_URL" ]]; then
        LS_TGZ="$CACHE_DIR/$(basename "$LS_URL")"
        if [[ ! -s "$LS_TGZ" ]]; then
            echo "    Downloading $(basename "$LS_URL")..."
            curl -fsSL "$LS_URL" -o "$LS_TGZ"
        fi
        rm -rf "$AIROOTFS/opt/localsend"
        mkdir -p "$AIROOTFS/opt/localsend"
        tar -xzf "$LS_TGZ" -C "$AIROOTFS/opt/localsend"
        chmod 755 "$AIROOTFS/opt/localsend/localsend_app" 2>/dev/null || true
        echo "    Installed LocalSend into airootfs/opt/localsend/"
    else
        echo "    WARNING: LocalSend Linux tarball not found; Ashlar App Store can install it on first launch."
    fi
else
    echo "    LocalSend already staged in airootfs/opt/localsend/"
fi

echo "==> All assets staged!"
