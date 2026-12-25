#!/usr/bin/env bash
# Fetch external prebuilt assets for Ashlar OS ISO before running mkarchiso:
#   1. Official Brave Browser (Linux x86_64 release zip)
#   2. Brightguard (wilsonsamiano/emberos brightguard release, Linux x86_64)
#   3. Ember OS Desktop (wilsonsamiano/emberos latest Linux x86_64 tarball)
#   4. Surface Go 2 IR Face Unlock ONNX models (yunet.onnx, sface.onnx)
#   5. linux-surface Arch repository PGP signing key
#   6. Optional (--with-voice-models): whisper.cpp tiny.en-q5_1 + Piper voice
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
AIROOTFS="$SCRIPT_DIR/archiso-profile/airootfs"
CACHE_DIR="$SCRIPT_DIR/.cache"
WITH_VOICE_MODELS=0

for arg in "$@"; do
    case "$arg" in
        --with-voice-models) WITH_VOICE_MODELS=1 ;;
        *) echo "Unknown argument: $arg" >&2; exit 1 ;;
    esac
done

mkdir -p "$CACHE_DIR" \
    "$AIROOTFS/opt/brave-bin" \
    "$AIROOTFS/opt/emberos" \
    "$AIROOTFS/usr/share/keyboardpop/face" \
    "$AIROOTFS/usr/share/ashlar"

gh_curl() {
    if [[ -n "${GH_TOKEN:-}" ]]; then
        curl -fsSL -H "Authorization: Bearer $GH_TOKEN" "$@"
    else
        curl -fsSL "$@"
    fi
}

echo "==> [1/5] Fetching linux-surface PGP key..."
curl -fsSL "https://raw.githubusercontent.com/linux-surface/linux-surface/master/pkg/keys/surface.asc" \
    -o "$AIROOTFS/usr/share/ashlar/surface.asc"

echo "==> [2/5] Fetching Surface Go 2 IR Face Unlock models (yunet.onnx, sface.onnx)..."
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

echo "==> [3/5] Fetching Brave Browser (official Linux amd64 release)..."
if [[ ! -x "$AIROOTFS/opt/brave-bin/brave" ]]; then
    BRAVE_URL="$(gh_curl "https://api.github.com/repos/brave/brave-browser/releases/latest" \
        | python3 -c '
import json, sys
data = json.load(sys.stdin)
for a in data.get("assets", []):
    n = a.get("name", "")
    if n.startswith("brave-browser-") and n.endswith("-linux-amd64.zip"):
        print(a["browser_download_url"])
        break
')"
    if [[ -z "$BRAVE_URL" ]]; then
        echo "ERROR: Could not find Brave Linux amd64 zip in latest GitHub release!" >&2
        exit 1
    fi
    BRAVE_ZIP="$CACHE_DIR/$(basename "$BRAVE_URL")"
    if [[ ! -s "$BRAVE_ZIP" ]]; then
        echo "    Downloading $(basename "$BRAVE_URL")..."
        curl -fsSL "$BRAVE_URL" -o "$BRAVE_ZIP"
    fi
    rm -rf "$AIROOTFS/opt/brave-bin"
    mkdir -p "$AIROOTFS/opt/brave-bin"
    unzip -q -o "$BRAVE_ZIP" -d "$AIROOTFS/opt/brave-bin"
    chmod 755 "$AIROOTFS/opt/brave-bin/brave" "$AIROOTFS/opt/brave-bin/chrome-sandbox" 2>/dev/null || true
    echo "    Installed Brave into airootfs/opt/brave-bin/"
else
    echo "    Brave already staged in airootfs/opt/brave-bin/"
fi

echo "==> [4/5] Fetching Brightguard (Linux x86_64 from wilsonsamiano/emberos)..."
BG_JSON="$(gh_curl "https://api.github.com/repos/wilsonsamiano/emberos/releases/tags/brightguard" || true)"
if [[ -n "$BG_JSON" ]]; then
    BG_URL="$(printf '%s' "$BG_JSON" | python3 -c '
import json, re, sys
data = json.load(sys.stdin)
cands = []
for a in data.get("assets", []):
    m = re.match(r"^brightguard-(\d+)-linux-x86_64$", a.get("name", ""))
    if m:
        cands.append((int(m.group(1)), a["browser_download_url"]))
if cands:
    cands.sort(reverse=True)
    print(cands[0][1])
')"
    if [[ -n "$BG_URL" ]]; then
        echo "    Downloading $(basename "$BG_URL")..."
        curl -fsSL "$BG_URL" -o "$AIROOTFS/usr/local/bin/brightguard"
        chmod 755 "$AIROOTFS/usr/local/bin/brightguard"
    else
        echo "    WARNING: No brightguard-*-linux-x86_64 asset found; ashlar-games can install it on first launch."
    fi
fi

echo "==> [5/5] Fetching Ember OS Desktop (Linux x86_64 from wilsonsamiano/emberos)..."
EMBER_URL="$(gh_curl "https://api.github.com/repos/wilsonsamiano/emberos/releases?per_page=15" | python3 -c '
import json, sys
for rel in json.load(sys.stdin):
    for a in rel.get("assets", []):
        n = a.get("name", "")
        if n.startswith("ember-desktop-") and n.endswith("-linux-x86_64.tar.gz"):
            print(a["browser_download_url"])
            sys.exit(0)
' || true)"
if [[ -n "$EMBER_URL" ]]; then
    EMBER_TGZ="$CACHE_DIR/$(basename "$EMBER_URL")"
    if [[ ! -s "$EMBER_TGZ" ]]; then
        echo "    Downloading $(basename "$EMBER_URL")..."
        curl -fsSL "$EMBER_URL" -o "$EMBER_TGZ"
    fi
    rm -rf "$AIROOTFS/opt/emberos"
    mkdir -p "$AIROOTFS/opt/emberos"
    tar -xzf "$EMBER_TGZ" -C "$AIROOTFS/opt/emberos" --strip-components=1 2>/dev/null \
        || tar -xzf "$EMBER_TGZ" -C "$AIROOTFS/opt/emberos"
    echo "    Installed Ember OS Desktop into airootfs/opt/emberos/"
else
    echo "    WARNING: No Ember OS Desktop tarball found; ashlar-games can install it on first launch."
fi

echo "==> [6/6] Fetching LocalSend (official Linux x86_64 release)..."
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

if [[ "$WITH_VOICE_MODELS" -eq 1 ]]; then
    echo "==> [Bonus] Pre-staging local SleepyDive Voice models (Whisper tiny.en-q5_1 + Piper)..."
    VDIR="$AIROOTFS/usr/share/ashlar/voice-models"
    mkdir -p "$VDIR"
    curl -fsSL "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.en-q5_1.bin" \
        -o "$VDIR/ggml-tiny.en-q5_1.bin"
    curl -fsSL "https://huggingface.co/rhasspy/piper-voices/resolve/main/en/en_US/lessac/medium/en_US-lessac-medium.onnx" \
        -o "$VDIR/en_US-lessac-medium.onnx"
    curl -fsSL "https://huggingface.co/rhasspy/piper-voices/resolve/main/en/en_US/lessac/medium/en_US-lessac-medium.onnx.json" \
        -o "$VDIR/en_US-lessac-medium.onnx.json"
fi

echo "==> All assets staged!"
