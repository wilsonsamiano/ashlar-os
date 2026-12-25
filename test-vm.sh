#!/usr/bin/env bash
# Boot the Ashlar OS ISO in QEMU/KVM with Surface Go 2-like specs (8GB RAM / 128GB sparse SSD).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ISO="$(ls -t "$SCRIPT_DIR"/out/ashlar-os-*.iso 2>/dev/null | head -n 1 || true)"
DISK="$SCRIPT_DIR/work/test-go2-ssd.qcow2"

if [[ -z "$ISO" ]]; then
    echo "ERROR: No Ashlar OS ISO found in $SCRIPT_DIR/out/. Run 'sudo ./build.sh' first." >&2
    exit 1
fi

mkdir -p "$SCRIPT_DIR/work"
if [[ ! -f "$DISK" ]]; then
    qemu-img create -f qcow2 "$DISK" 128G
fi

OVMF_CODE=""
for p in /usr/share/edk2/x64/OVMF_CODE.4m.fd /usr/share/edk2/x64/OVMF_CODE.fd /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_CODE.fd; do
    [[ -f "$p" ]] && OVMF_CODE="$p" && break
done
if [[ -z "$OVMF_CODE" ]]; then
    echo "ERROR: OVMF UEFI firmware not found. Install edk2-ovmf / ovmf." >&2
    exit 1
fi

KVM_ARGS=()
[[ -w /dev/kvm ]] && KVM_ARGS=(-enable-kvm -cpu host)

exec qemu-system-x86_64 \
    "${KVM_ARGS[@]}" \
    -m 4096 \
    -smp 4 \
    -drive "if=pflash,format=raw,readonly=on,file=$OVMF_CODE" \
    -drive "file=$DISK,if=none,id=nvme0,format=qcow2" \
    -device nvme,serial=ashlargo2,drive=nvme0 \
    -cdrom "$ISO" \
    -boot d \
    -device virtio-vga-gl -display gtk,gl=on \
    -device usb-ehci -device usb-tablet \
    -nic user,model=virtio-net-pci,hostfwd=tcp::8765-:8765
