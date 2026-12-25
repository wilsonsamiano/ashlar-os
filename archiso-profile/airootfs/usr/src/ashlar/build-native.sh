#!/usr/bin/env bash
# Compiles Ashlar OS hot-path C/C++ utilities and Wayfire Glass DWM animation plugin
# for strict baseline x86-64 (NO AVX/AVX2 — safe for Surface Go 2 Pentium Gold 4425Y & m3-8100Y).
# Runs in < 3 seconds both during ISO build (inside Arch container) and live on the tablet
# via `ashlar-ctl rebuild` when AI agents tweak native code on the fly!
set -euo pipefail

SRC_DIR="${1:-/usr/src/ashlar}"
OUT_DIR="${2:-/usr/local/bin}"
PLUGIN_DIR="${3:-/usr/lib/wayfire}"

BASE_FLAGS=(
    -O2 -Wall -Wextra -Werror
    -march=x86-64 -mtune=generic
    -mno-avx -mno-avx2 -mno-fma -mno-bmi -mno-bmi2 -mno-lzcnt
)

verify_baseline_isa() {
    local bin="$1"
    if objdump -d "$bin" | grep -qE '\b(vmov|vadd|vsub|vmul|vpxor|vpcmpeq|vzeroupper|vfmadd|andn|bzhi|pext|pdep|shlx|shrx|sarx|tzcnt|lzcnt)\b'; then
        echo "ERROR: Non-baseline AVX/BMI instructions emitted in $bin!" >&2
        rm -f "$bin"
        exit 1
    fi
    if readelf -n "$bin" 2>/dev/null | grep -qE 'x86-64-v[234]'; then
        echo "ERROR: $bin requires x86-64-v2/v3/v4 ISA level!" >&2
        rm -f "$bin"
        exit 1
    fi
}

mkdir -p "$OUT_DIR"

for name in ashlar-gestures ashlar-toplevel ashlar-autobrightness; do
    src="$SRC_DIR/${name}.c"
    dst="$OUT_DIR/${name}"
    [[ -f "$src" ]] || { echo "ERROR: Missing $src" >&2; exit 1; }
    echo "==> Compiling $name (baseline x86-64)..."
    gcc "${BASE_FLAGS[@]}" -o "$dst.tmp" "$src" -lm
    verify_baseline_isa "$dst.tmp"
    chmod 755 "$dst.tmp"
    mv -f "$dst.tmp" "$dst"
done

# Compile bespoke Wayfire Glass DWM animation plugin when Wayfire C++ headers are installed
PLUGIN_SRC="$SRC_DIR/ashlar-glass-anim.cpp"
if [[ -f "$PLUGIN_SRC" && -f /usr/include/wayfire/plugin.hpp && -d /usr/include/glm ]]; then
    mkdir -p "$PLUGIN_DIR"
    PLUGIN_DST="$PLUGIN_DIR/libashlar-glass-anim.so"
    WF_CFLAGS=()
    if command -v pkg-config >/dev/null 2>&1 && pkg-config --exists wayfire; then
        read -ra WF_CFLAGS <<< "$(pkg-config --cflags wayfire)"
    else
        WF_CFLAGS=(-I/usr/include -I/usr/include/pixman-1 -I/usr/include/wlroots-0.20)
    fi
    echo "==> Compiling libashlar-glass-anim.so (Wayfire Glass DWM animations, baseline x86-64)..."
    g++ -std=c++20 -shared -fPIC "${BASE_FLAGS[@]}" -Wno-unused-parameter \
        "${WF_CFLAGS[@]}" \
        -o "$PLUGIN_DST.tmp" "$PLUGIN_SRC"
    verify_baseline_isa "$PLUGIN_DST.tmp"
    chmod 755 "$PLUGIN_DST.tmp"
    mv -f "$PLUGIN_DST.tmp" "$PLUGIN_DST"
    echo "==> Installed $PLUGIN_DST!"
fi

echo "==> Baseline x86-64 native utilities ready in $OUT_DIR!"
