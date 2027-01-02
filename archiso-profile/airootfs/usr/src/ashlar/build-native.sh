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
RUST_PROGRAMS=(ashlar-gestures ashlar-palm ashlar-toplevel ashlar-autobrightness ashlar-nightlight ashlar-autorotate ashlar-shell-host ashlar-lock-screen ashlar-lock-first ashlar-approve ashlar-account ashlar-guard ashlar-sign ashlar-theme ashlar-wallpaper ashlar-wallpaper-video ashlar-open ashlar-settings ashlar-store ashlar-ai ashlar-webapp ashlar-games ashlar-ctl ashlar-agents ashlar-timesync ashlar-disk ashlar-changes ashlar-sync-repo faceunlock ashlar-finger ashlar-stand-in ashlar-installer ashlar-pkg-install ashlar-play ashlar-tools ashlar-files ashlar-terminal ashlar-pictures ashlar-player ashlar-tasks ashlar-link ashlar-link-window ashlar-backup ashlar-rest airborne-mcp airborne-web)
# The other names of ashlar-open. Each opens the screen that it is named after.
SCREENS=(ashlar-home ashlar-rail ashlar-switcher ashlar-cascade ashlar-prism-bar ashlar-start ashlar-search ashlar-clipboard ashlar-blackout airborne-voice)

build_rust() {
    local target name bin to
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
        to="$OUT_DIR"
        [[ "$name" != ashlar-timesync && "$name" != ashlar-disk ]] || to="$(dirname "$OUT_DIR")/sbin" # only for root
        install -Dm 755 "$bin" "$to/$name.tmp"
        mv -f "$to/$name.tmp" "$to/$name"
    done
    for name in "${SCREENS[@]}"; do
        ln -sfn ashlar-open "$OUT_DIR/$name"
    done
    # Touch controls & gesture translation shim for Ember OS Desktop
    local ember_lib_dir ember_so
    ember_lib_dir="$(dirname "$PLUGIN_DIR")/ashlar"
    mkdir -p "$ember_lib_dir"
    ember_so="$ember_lib_dir/libashlar-ember-touch.so"
    echo "==> Compiling libashlar-ember-touch.so (Rust cdylib, baseline x86-64)..."
    rustc --edition=2024 --crate-type=cdylib -C opt-level=s -C target-cpu=x86-64 -C strip=symbols \
        -o "$ember_so.tmp" "$SRC_DIR/rust/src/ember_touch_preload.rs"
    if objdump -d "$ember_so.tmp" | grep -qE '\b(v(mov|add|sub|mul|pxor|pcmpeq|zeroupper|fmadd)[a-z0-9]*|andn|bzhi|pext|pdep|shlx|shrx|sarx|lzcnt)\b' \
        || readelf -n "$ember_so.tmp" 2>/dev/null | grep -qE 'x86-64-v[234]'; then
        echo "ERROR: libashlar-ember-touch.so has instructions that not every Surface Go 2 can run!" >&2
        rm -f "$ember_so.tmp"
        exit 1
    fi
    chmod 755 "$ember_so.tmp" && mv -f "$ember_so.tmp" "$ember_so"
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
    # During an update: sudo must not ask a program that this tablet cannot build. Nobody could allow anything then.
    if [[ "$SRC_DIR" != /usr/src/ashlar && ! -x /usr/local/bin/ashlar-approve ]]; then
        rm -f "$SRC_DIR/../../../etc/sudoers.d/ashlar"
    fi
    echo "Gestures, the window list and auto-brightness stay as they are for now, and so does the shell. Update All brings their new version." >&2
else
    echo "ERROR: Rust is needed to build AshlarOS (package: rust)." >&2
    exit 1
fi

# Compile the Wayfire plugins (window animations, glass blur, title bars and touch guard) when Wayfire's C++ headers are installed

# What a plugin was made from: its source, how it is compiled, and what it is compiled with
plugin_inputs() {
    cat "$@" "$SRC_DIR/build-native.sh" | sha256sum
    pacman -Q wayfire wlroots0.20 gcc pango glm 2>&1 || true
}

# build_plugin <name> <file or folder with its source> [more options]. On the tablet, one that did not change is left as it is.
build_plugin() {
    local name="$1" src="$2" dst="$PLUGIN_DIR/lib$1.so" stamp="" made=""
    local files=("$src") sources=("$src")
    shift 2
    if [[ -d "$src" ]]; then
        files=("$src"/*)
        sources=("$src"/*.cpp)
    fi
    if [[ "$SRC_DIR" == /usr/src/ashlar && "$PLUGIN_DIR" == /usr/lib/wayfire ]] && mkdir -p /var/cache/ashlar/plugins 2>/dev/null; then
        stamp="/var/cache/ashlar/plugins/$name"
        made="$(plugin_inputs "${files[@]}")"
        if [[ -f "$dst" && -f "$stamp" && "$(<"$stamp")" == "$made"$'\n'"$(sha256sum <"$dst")" ]]; then
            return 0
        fi
    fi
    echo "==> Compiling lib$name.so (Wayfire plugin, baseline x86-64)..."
    g++ -std=c++20 -shared -fPIC "${BASE_FLAGS[@]}" -Wno-unused-parameter \
        "${WF_CFLAGS[@]}" -o "$dst.tmp" "${sources[@]}" "$@" || return 1
    verify_baseline_isa "$dst.tmp" || return 1
    chmod 755 "$dst.tmp" && mv -f "$dst.tmp" "$dst" || return 1
    if [[ -n "$stamp" ]]; then
        printf '%s\n%s\n' "$made" "$(sha256sum <"$dst")" >"$stamp" || true
    fi
}

if [[ -f /usr/include/wayfire/plugin.hpp && -d /usr/include/glm ]]; then
    mkdir -p "$PLUGIN_DIR"
    WF_CFLAGS=()
    if command -v pkg-config >/dev/null 2>&1 && pkg-config --exists wayfire; then
        read -ra WF_CFLAGS <<< "$(pkg-config --cflags wayfire)"
    else
        WF_CFLAGS=(-I/usr/include -I/usr/include/pixman-1 -I/usr/include/wlroots-0.20)
    fi
    read -ra PANGO <<< "$(pkg-config --cflags --libs pangocairo)"
    # Two at a time: each needs about half a GB of memory, and some of these tablets have 4 GB.
    { build_plugin ashlar-glass-anim "$SRC_DIR/ashlar-glass-anim.cpp" && build_plugin ashlar-touch-guard "$SRC_DIR/ashlar-touch-guard.cpp" \
        && build_plugin ashlar-blur "$SRC_DIR/ashlar-blur"; } &
    first=$!
    failed=0
    { build_plugin ashlar-snap "$SRC_DIR/ashlar-snap" && build_plugin ashlar-slide "$SRC_DIR/ashlar-slide.cpp" \
        && build_plugin ashlar-cursor "$SRC_DIR/ashlar-cursor.cpp" "${PANGO[@]}" \
        && build_plugin ashlar-decoration "$SRC_DIR/ashlar-decoration" "${PANGO[@]}"; } || failed=1
    wait "$first" || failed=1
    [[ "$failed" == 0 ]] || exit 1
fi

echo "==> Baseline x86-64 native utilities ready in $OUT_DIR!"
