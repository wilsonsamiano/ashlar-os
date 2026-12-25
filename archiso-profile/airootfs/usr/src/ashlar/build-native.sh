#!/usr/bin/env bash
# Compiles Ashlar OS hot-path C utilities (ashlar-gestures, ashlar-toplevel) for strict
# baseline x86-64 (NO AVX/AVX2 — safe for Surface Go 2 Pentium Gold 4425Y & m3-8100Y).
# Runs in < 1 second both during ISO build (inside Arch container) and live on the tablet
# via `ashlar-ctl rebuild` when AI agents tweak C code on the fly!
set -euo pipefail

SRC_DIR="${1:-/usr/src/ashlar}"
OUT_DIR="${2:-/usr/local/bin}"

CFLAGS=(
    -O2 -Wall -Wextra -Werror
    -march=x86-64 -mtune=generic
    -mno-avx -mno-avx2 -mno-fma -mno-bmi -mno-bmi2 -mno-lzcnt
)

mkdir -p "$OUT_DIR"

for name in ashlar-gestures ashlar-toplevel; do
    src="$SRC_DIR/${name}.c"
    dst="$OUT_DIR/${name}"
    [[ -f "$src" ]] || { echo "ERROR: Missing $src" >&2; exit 1; }
    echo "==> Compiling $name (baseline x86-64)..."
    gcc "${CFLAGS[@]}" -o "$dst.tmp" "$src" -lm
    if objdump -d "$dst.tmp" | grep -qE '\b(vmov|vadd|vsub|vmul|vpxor|vpcmpeq|vzeroupper|vfmadd|andn|bzhi|pext|pdep|shlx|shrx|sarx|tzcnt|lzcnt)\b'; then
        echo "ERROR: Non-baseline AVX/BMI instructions emitted in $name!" >&2
        rm -f "$dst.tmp"
        exit 1
    fi
    if readelf -n "$dst.tmp" 2>/dev/null | grep -qE 'x86-64-v[234]'; then
        echo "ERROR: $name requires x86-64-v2/v3/v4 ISA level!" >&2
        rm -f "$dst.tmp"
        exit 1
    fi
    chmod 755 "$dst.tmp"
    mv -f "$dst.tmp" "$dst"
done

echo "==> Baseline x86-64 native utilities ready in $OUT_DIR!"
