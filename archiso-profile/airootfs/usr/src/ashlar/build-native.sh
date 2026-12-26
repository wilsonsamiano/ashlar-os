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

# Compile the Wayfire plugins (window animations, glass blur, title bars and touch guard) when Wayfire's C++ headers are installed
build_plugin() {
    local name="$1" dst="$PLUGIN_DIR/lib$1.so"
    shift
    echo "==> Compiling lib$name.so (Wayfire plugin, baseline x86-64)..."
    g++ -std=c++20 -shared -fPIC "${BASE_FLAGS[@]}" -Wno-unused-parameter \
        "${WF_CFLAGS[@]}" -o "$dst.tmp" "$@"
    verify_baseline_isa "$dst.tmp"
    chmod 755 "$dst.tmp"
    mv -f "$dst.tmp" "$dst"
}

if [[ -f /usr/include/wayfire/plugin.hpp && -d /usr/include/glm ]]; then
    mkdir -p "$PLUGIN_DIR"
    WF_CFLAGS=()
    if command -v pkg-config >/dev/null 2>&1 && pkg-config --exists wayfire; then
        read -ra WF_CFLAGS <<< "$(pkg-config --cflags wayfire)"
    else
        WF_CFLAGS=(-I/usr/include -I/usr/include/pixman-1 -I/usr/include/wlroots-0.20)
    fi
    build_plugin ashlar-glass-anim "$SRC_DIR/ashlar-glass-anim.cpp"
    build_plugin ashlar-touch-guard "$SRC_DIR/ashlar-touch-guard.cpp"
    build_plugin ashlar-blur "$SRC_DIR"/ashlar-blur/*.cpp
    build_plugin ashlar-snap "$SRC_DIR"/ashlar-snap/*.cpp
    read -ra PANGO <<< "$(pkg-config --cflags --libs pangocairo)"
    build_plugin ashlar-decoration "$SRC_DIR"/ashlar-decoration/*.cpp "${PANGO[@]}"
fi

echo "==> Baseline x86-64 native utilities ready in $OUT_DIR!"
