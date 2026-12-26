# Ashlar OS security on Microsoft Surface Go 2

This guide covers the installed-system security model and the Surface-specific UEFI steps that cannot be automated from Linux. Surface firmware does **not** support custom Platform Key / Setup Mode, so the usual `sbctl` enrollment path does not work.

## What the installed system changes

| Area | Live USB | Installed system |
|---|---|---|
| Login | `greetd` auto-login as `ashlar` | Password greeter (`ashlar-greet` + `cage`) once an account password exists |
| sudo | Passwordless, so the touch installer works | Password required, plus a few scoped helpers (`ashlar-power`, `faceunlock verify`, lock-screen password check) |
| Disk | N/A | Fresh installs default to LUKS2; `--upgrade` leaves an existing unencrypted disk unencrypted |
| Firewall | `nftables` default-deny inbound | Same |
| SSH | `sshd` disabled; drop-in forbids root/password login | Same |
| Lock | Lock curtain if face/PIN enrolled | Always lock on boot, suspend, lid close, and 5-minute idle |

SleepyDive phone dashboard binds to `127.0.0.1` by default. Set `SLEEPYDIVE_BIND=tailscale` if you want it on the Tailscale address.

## Fresh install

1. Boot the Live USB (Volume Down + Power, or the Surface boot menu).
2. Open **Install Ashlar**.
3. Set an account password and a LUKS2 passphrase (both at least 8 characters).
4. After install, copy the recovery key shown by the installer (also stored root-only at `/root/ashlar-luks-recovery-key.txt`).
5. First boot asks for the LUKS passphrase, then the account password.

`--upgrade` never reformats the disk. Encrypted upgrades need the LUKS passphrase in the installer. Unencrypted upgrades stay unencrypted.

## TPM2 + boot PIN

Intel PTT on Surface Go 2 is TPM 2.0. Enroll **after** Secure Boot is in its final state, because PCR 7 measures Secure Boot:

```bash
sudo ashlar-cryptenroll
```

That runs:

```bash
systemd-cryptenroll --tpm2-device=auto --tpm2-pcrs=7 --tpm2-with-pin=yes /dev/nvme0n1p2
```

(or `/dev/mmcblk0p2` on the 64 GB eMMC model). Keep the recovery key. If PCR 7 changes later (Secure Boot toggled), unlock with the passphrase or recovery key and enroll again.

## Surface UEFI admin password and boot lock

1. Shut down. Hold **Volume Up** and press **Power** to open Surface UEFI.
2. Set a **UEFI administrator password**. Without it, anyone can change boot order or re-enable USB boot.
3. Disable **USB boot** after Ashlar is installed, unless you still need Live USB recovery.
4. Enable **Boot Configuration Lock** if the firmware build exposes it, so boot entries cannot be rewritten from the OS.
5. Leave **Secure Boot** off until shim + MOK are installed (next section). The Live USB currently boots with Secure Boot disabled.

## Secure Boot with shim + MOK

Surface Go 2 firmware trusts Microsoft-signed `shim`. Custom keys cannot replace the Microsoft PK.

1. Install `shim-signed` and `mokutil` (and `sbsigntools` for signing).
2. Create and import a Machine Owner Key:

   ```bash
   sudo ashlar-secureboot prepare
   ```

3. Reboot, enroll the MOK when the blue MokManager screen appears.
4. Install shim onto the EFI fallback paths Surface firmware actually searches (`\EFI\BOOT\BOOTX64.EFI` and, on this firmware, `\EFI\Microsoft\Boot\bootmgfw.efi`), with shim chain-loading systemd-boot or the signed kernel.
5. Sign `linux-surface` and the out-of-tree IR LED module:

   ```bash
   sudo ashlar-irled-setup
   sudo ashlar-secureboot sign-dkms
   ```

   `tps68470-irled` is a DKMS module and is **not** signed by Microsoft. Secure Boot will refuse to load it until it is MOK-signed. Face unlock needs that module for the IR illuminator.

6. Re-enable Secure Boot in Surface UEFI.
7. Enroll TPM2 + PIN (`sudo ashlar-cryptenroll`) so PCR 7 matches the Secure Boot-on state.

## Daily unlock

- IR face unlock uses the OV7251 camera. Templates stay root-only in `/etc/keyboardpop/face`.
- A 4–12 digit PIN is stored as PBKDF2. Older unsalted SHA-256 PINs still verify.
- If no PIN is set, the lock curtain asks for the account password. Swipe-up alone does not unlock an installed system.

## Recovery

- LUKS passphrase or recovery key at the initramfs prompt.
- Surface UEFI: Volume Up + Power.
- Live USB remains bootable for `--upgrade` and rescue. Re-enable USB boot (UEFI password required) if you disabled it.
