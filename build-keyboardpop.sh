#!/usr/bin/env bash
set -euo pipefail

# Rebuilds KeyboardPOP (https://github.com/wilsonsamiano/Omarchy-KeyboardPOP)
# with strict baseline x86-64 flags (no AVX/AVX2) so it runs on both Pentium Gold 4425Y
# and Core m3-8100Y Microsoft Surface Go 2 models.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOTFS="$SCRIPT_DIR/archiso-profile/airootfs"
REPO_URL="${KEYBOARDPOP_REPO:-https://github.com/wilsonsamiano/Omarchy-KeyboardPOP.git}"
TMP_DIR="$(mktemp -d /tmp/keyboardpop-rebuild.XXXXXX)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "==> Cloning $REPO_URL..."
git clone --depth 1 "$REPO_URL" "$TMP_DIR/src"

echo "==> Building KeyboardPOP for baseline x86-64..."
export RUSTFLAGS="-C target-cpu=x86-64"
if readelf -n /usr/lib/Scrt1.o 2>/dev/null | grep -qE 'x86-64-v[234]'; then
    ARCH_CRT_DIR="$SCRIPT_DIR/work/x86_64/airootfs/usr/lib"
    if [[ -f "$ARCH_CRT_DIR/Scrt1.o" ]] && ! readelf -n "$ARCH_CRT_DIR/Scrt1.o" 2>/dev/null | grep -qE 'x86-64-v[234]'; then
        mkdir -p "$TMP_DIR/baseline-crt"
        cp "$ARCH_CRT_DIR"/{Scrt1,crt1,crti,crtn}.o "$TMP_DIR/baseline-crt/"
        RUSTFLAGS+=" -C link-arg=-B$TMP_DIR/baseline-crt/"
    else
        echo "ERROR: Host CRT objects require x86-64-v2/v3/v4 and no baseline CRT objects found." >&2
        exit 1
    fi
fi

(cd "$TMP_DIR/src" && CARGO_TARGET_DIR="$TMP_DIR/build" cargo build --release --locked --offline)
PROGRAM="$TMP_DIR/build/release/keyboardpop"

# `tzcnt` is fine here: Rust only uses it where processors without it do the same with the older `bsf`.
if objdump -d "$PROGRAM" | grep -E '\b(v(mov|add|sub|mul|pxor|pcmpeq|zeroupper|fmadd)[a-z0-9]*|andn|bzhi|pext|pdep|shlx|shrx|sarx|lzcnt)\b'; then
    echo "ERROR: Non-baseline instructions detected in binary!" >&2
    exit 1
fi
if readelf -n "$PROGRAM" | grep -qE 'x86-64-v[234]'; then
    echo "ERROR: Binary requires x86-64-v2/v3/v4 ISA level!" >&2
    exit 1
fi

install -Dm755 "$PROGRAM" "$ROOTFS/usr/local/bin/keyboardpop"
install -Dm644 "$TMP_DIR/src/pkgbuild/70-keyboardpop-touchscreen.rules" "$ROOTFS/etc/udev/rules.d/70-keyboardpop-touchscreen.rules"
install -Dm755 "$TMP_DIR/src/tablet/faceunlock" "$ROOTFS/usr/local/bin/faceunlock"
echo "==> Updated KeyboardPOP & faceunlock in $ROOTFS"
