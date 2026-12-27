#!/usr/bin/env bash
# Compiles AshlarOS's small Rust programs and its C++ Wayfire plugins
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

# The Rust programs, in rust/src/bin. They use nothing but Rust's own library, so this needs no internet.
RUST_PROGRAMS=(ashlar-gestures ashlar-toplevel ashlar-autobrightness ashlar-shell-host ashlar-lock-screen)

build_rust() {
    local target name bin
    # Kept between builds on the tablet, so that only what was edited is compiled again
    target=/var/cache/ashlar/rust
    if [[ "$SRC_DIR" != /usr/src/ashlar ]] || ! mkdir -p "$target" 2>/dev/null || [[ ! -w "$target" ]]; then
        target="$(mktemp -d)"
        # shellcheck disable=SC2064
        trap "rm -rf '$target'" EXIT
    fi
    echo "==> Compiling ${RUST_PROGRAMS[*]} (Rust, baseline x86-64)..."
    # The tests refuse warnings. Here they must not: a newer Rust finds new ones, and that would stop every update.
    RUSTFLAGS="-C target-cpu=x86-64" CARGO_TARGET_DIR="$target" \
        cargo build --release --offline --locked --quiet --manifest-path "$SRC_DIR/rust/Cargo.toml"
    for name in "${RUST_PROGRAMS[@]}"; do
        bin="$target/release/$name"
        # `tzcnt` is fine here: Rust only uses it where processors without it do the same with the older `bsf`.
        if objdump -d "$bin" | grep -qE '\b(v(mov|add|sub|mul|pxor|pcmpeq|zeroupper|fmadd)[a-z0-9]*|andn|bzhi|pext|pdep|shlx|shrx|sarx|lzcnt)\b' \
            || readelf -n "$bin" 2>/dev/null | grep -qE 'x86-64-v[234]'; then
            echo "ERROR: $name has instructions that not every Surface Go 2 can run!" >&2
            exit 1
        fi
        install -m 755 "$bin" "$OUT_DIR/$name.tmp"
        mv -f "$OUT_DIR/$name.tmp" "$OUT_DIR/$name"
    done
}

# Tablets installed before AshlarOS used Rust get it here, but only when that adds packages and replaces none:
# a newer llvm-libs without the rest of the system can stop the desktop from starting. Update All brings Rust too.
if ! command -v cargo >/dev/null 2>&1 && [[ "$EUID" == 0 ]] && command -v pacman >/dev/null 2>&1; then
    packages="$(pacman -Sp --needed --noconfirm --print-format '%n' rust 2>/dev/null </dev/null)" || packages=""
    # shellcheck disable=SC2086
    if [[ -n "$packages" ]] && ! pacman -Qq $packages 2>/dev/null | grep -q .; then
        echo "==> Installing Rust..."
        pacman -S --needed --noconfirm rust </dev/null || true
    fi
fi
if command -v cargo >/dev/null 2>&1; then
    build_rust
elif [[ -x /usr/local/bin/ashlar-gestures ]]; then
    echo "Gestures, the window list and auto-brightness stay as they are for now, and so does the shell. Update All brings their new version." >&2
else
    echo "ERROR: Rust is needed to build AshlarOS (package: rust)." >&2
    exit 1
fi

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
