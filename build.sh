#!/usr/bin/env bash
# Usage: sudo ./build.sh [--device elitebook] [--without-voice]
# The devices other than the Surface Go 2 are in archiso-profile/devices: a list of additional packages and files.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROFILE_DIR="$SCRIPT_DIR/archiso-profile"
WORK_DIR="$SCRIPT_DIR/work"
OUT_DIR="$SCRIPT_DIR/out"

DEVICE=""
REST=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --device) DEVICE="${2:?which device?}"; shift ;;
        *) REST+=("$1") ;;
    esac
    shift
done
set -- "${REST[@]}"
if [[ -n "$DEVICE" && ! -f "$PROFILE_DIR/devices/$DEVICE/packages" ]]; then
    echo "ERROR: There is no archiso-profile/devices/$DEVICE." >&2
    exit 1
fi

if [[ "$EUID" -ne 0 ]]; then
    echo "ERROR: build.sh must be run as root (e.g. sudo ./build.sh)." >&2
    exit 1
fi

for cmd in pacman gcc g++ cargo cmake python3 curl unzip tar file readelf objdump; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        echo "ERROR: required build tool '$cmd' is missing." >&2
        exit 1
    fi
done

# Safety guard: Surface Go 2 Pentium Gold 4425Y has NO AVX/AVX2.
# Ignore comments so the warning text itself cannot trip the check.
if grep -vE '^[[:space:]]*#' "$PROFILE_DIR/pacman.conf" | grep -qiE 'cachyos|x86-64-v[34]'; then
    echo "ERROR: CachyOS / x86-64-v3/v4 repo detected in archiso-profile/pacman.conf!" >&2
    echo "Ashlar OS requires baseline x86_64 Arch [core]/[extra] + [linux-surface] packages only." >&2
    exit 1
fi

# Fetch Brave, Brightguard, Ember OS, IR face models, and linux-surface key if missing
"$SCRIPT_DIR/fetch-assets.sh" "$@"

# Import & locally sign the linux-surface Arch repository key for mkarchiso
if [[ -s "$PROFILE_DIR/airootfs/usr/share/ashlar/surface.asc" ]]; then
    echo "==> Importing linux-surface PGP key into host pacman keyring..."
    pacman-key --add "$PROFILE_DIR/airootfs/usr/share/ashlar/surface.asc"
    KEY_FP="$(gpg --show-keys --with-colons "$PROFILE_DIR/airootfs/usr/share/ashlar/surface.asc" 2>/dev/null \
        | awk -F: '$1 == "fpr" { print $10; exit }')"
    if [[ -n "$KEY_FP" ]]; then
        pacman-key --lsign-key "$KEY_FP"
    fi
fi

# Compile the baseline x86-64 Rust programs and Wayfire plugins (needs the rust package)
bash "$PROFILE_DIR/airootfs/usr/src/ashlar/build-native.sh" \
    "$PROFILE_DIR/airootfs/usr/src/ashlar" \
    "$PROFILE_DIR/airootfs/usr/local/bin" \
    "$PROFILE_DIR/airootfs/usr/lib/wayfire"

if [[ " $* " != *" --without-voice "* ]]; then
    echo "==> Staging the Airborne voice engine (Whisper + Piper)..."
    "$PROFILE_DIR/airootfs/usr/local/bin/ashlar-agents" setup-voice "$PROFILE_DIR/airootfs/usr/share/ashlar/voice"
fi

# Safety guard: the Pentium Gold 4425Y has SSE4.2 (x86-64-v2) but no AVX, so nothing in airootfs may need x86-64-v3/v4.
for bin_dir in "$PROFILE_DIR/airootfs/usr/local/bin" "$PROFILE_DIR/airootfs/usr/local/sbin" "$PROFILE_DIR/airootfs/usr/share/ashlar/voice"; do
    [[ -d "$bin_dir" ]] || continue
    while IFS= read -r -d '' f; do
        if file -b "$f" | grep -q '^ELF '; then
            if readelf -n "$f" 2>/dev/null | grep -qE 'x86-64-v[34]'; then
                echo "ERROR: $f requires x86-64-v3/v4 ISA level (incompatible with Pentium Gold 4425Y)!" >&2
                readelf -n "$f" >&2
                exit 1
            fi
        fi
    done < <(find "$bin_dir" -type f -print0)
done

if ! command -v mkarchiso >/dev/null 2>&1; then
    echo "==> Installing archiso..."
    pacman -S --needed --noconfirm archiso
fi

# Ensure executables have 0755 permissions on disk before mkarchiso
chmod 755 \
    "$PROFILE_DIR/airootfs/usr/local/bin/"* \
    "$PROFILE_DIR/airootfs/usr/local/sbin/"*

# Record what this ISO was built from, so that the installed system knows when there is something newer.
COMMIT="${ASHLAR_COMMIT:-$(git -C "$SCRIPT_DIR" rev-parse HEAD 2>/dev/null || true)}"
if [[ -n "$COMMIT" ]]; then
    mkdir -p "$PROFILE_DIR/airootfs/var/lib/ashlar"
    echo "$COMMIT" > "$PROFILE_DIR/airootfs/var/lib/ashlar/commit"
fi
if [[ -n "${ASHLAR_BRANCH:-}" ]]; then
    # Two steps: sed does not add anything after a last line that it deletes, as when an ISO is built here again.
    UPDATE_CONF="$PROFILE_DIR/airootfs/etc/ashlar-update.conf"
    sed -i '/^BRANCH=/d' "$UPDATE_CONF"
    echo "BRANCH=$ASHLAR_BRANCH" >> "$UPDATE_CONF"
fi

# What a new account starts with
# shellcheck disable=SC1091
(source "$PROFILE_DIR/airootfs/usr/local/sbin/ashlar-install-backend"; fill_new_home "$PROFILE_DIR/airootfs")

echo "==> Cleaning previous work directory..."
rm -rf "$WORK_DIR"
mkdir -p "$OUT_DIR"

if [[ -n "$DEVICE" ]]; then
    # In a copy, so that the next ISO for the Surface gets nothing of it
    mkdir -p "$WORK_DIR"
    cp -a "$PROFILE_DIR" "$WORK_DIR/profile"
    PROFILE_DIR="$WORK_DIR/profile"
    cat "$PROFILE_DIR/devices/$DEVICE/packages" >> "$PROFILE_DIR/packages.x86_64"
    cp -a "$PROFILE_DIR/devices/$DEVICE/airootfs/." "$PROFILE_DIR/airootfs/"
    sed -i "s/^iso_name=.*/iso_name=\"ashlar-os-$DEVICE\"/" "$PROFILE_DIR/profiledef.sh"
fi

echo "==> Building the AshlarOS ISO${DEVICE:+ for $DEVICE}..."
mkarchiso -v -w "$WORK_DIR" -o "$OUT_DIR" "$PROFILE_DIR"

# An ISO for another branch must not get its updates from main.
if [[ -n "${ASHLAR_BRANCH:-}" ]] && ! grep -qxF "BRANCH=$ASHLAR_BRANCH" "$WORK_DIR/x86_64/airootfs/etc/ashlar-update.conf"; then
    echo "ERROR: The ISO would look for updates in another branch than $ASHLAR_BRANCH!" >&2
    exit 1
fi

if [[ -n "${SUDO_USER:-}" ]]; then
    chown -R "$SUDO_USER:$SUDO_USER" "$OUT_DIR"
fi

echo ""
echo "==> Build complete!"
ls -lh "$OUT_DIR"/ashlar-os-*.iso
echo "==> SHA256 checksums:"
sha256sum "$OUT_DIR"/ashlar-os-*.iso
