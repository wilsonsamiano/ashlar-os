# Ashlar OS (Surface Go 2 Edition)

A lightweight (**< 512 MB RAM on idle**), multipurpose, **Windows 8 touch-first** Arch Linux OS built specifically for the **Microsoft Surface Go 2** (`8 GB RAM`, `128 GB SSD`, `1920×1280` 10.5" touch display, Intel UHD 615, Intel AX200 Wi-Fi 6, OV7251 IR camera).

Forked from [SleepyTube OS](https://github.com/wilsonsamiano/sleepytube-os) and combining your entire touch & gaming ecosystem:
- **[Ashlar](https://github.com/wilsonsamiano/ashlar)** — Static square tile Start Screen (**no live/flipping tiles**), with Flat Metro, Glass Frame, and Liquid Glass finishes + A–Z All Apps drawer.
- **[omarchy-touch-setup](https://github.com/wilsonsamiano/omarchy-touch-setup)** — Windows 8 right-edge **Charms Bar** + bottom-left Clock/Battery/RAM HUD, left-edge **App Switcher & Snap**, top-edge **drag-to-close**, and multi-finger touch gestures ported to ultra-light `labwc` (~250–300 MB idle RAM).
- **[Omarchy-KeyboardPOP](https://github.com/wilsonsamiano/Omarchy-KeyboardPOP)** — Sole Wayland touch keyboard (key popups, swipe typing, smart suggestions, auto-hide for Type Cover), accelerometer **Auto-Rotate**, and **Surface Go 2 IR Face Unlock** (Windows Hello style via OV7251 + `tps68470-irled` DKMS).
- **Upgraded On-Device SleepyDive AI** — Talk directly on the Surface Go 2 using local `whisper.cpp` (baseline `x86-64`) + `piper` neural TTS wired to your own **Claude Code**, **Antigravity (`agy`)**, **Grok**, **Gemini CLI**, **Codex**, or **OpenCode** subscriptions, with persistent chat context, Computer-Use MCP (`sleepydive-mcp`), and the `:8765` phone companion dashboard.
- **Policy-Stripped Brave Browser** — Enterprise policy (`/etc/brave/policies/managed/ashlar-clean.json`) permanently removes Brave Ads, Rewards, Crypto Wallet, VPN, Leo AI, Brave News, Brave Talk, and promotional popups while keeping **Brave Sync**, **Brave Password Manager**, **Brave Shields**, Wayland touch gestures, KeyboardPOP IME, and Intel UHD 615 VA-API video decoding intact.
- **[Brightguard & Ember OS](https://github.com/wilsonsamiano/emberos) — Portrait Game Mode** — Pre-staged native Linux `x86_64` Brightguard & Ember OS with one-tap Portrait rotation lock (`90°` or `270°`), Game Mode edge-gesture guard (so telescoping controller thumbs never misfire), USB-C/Bluetooth telescoping controller udev rules, and automatic restoration on exit.

---

## Idle RAM Budget (< 512 MB)

| Component | Idle RAM |
|---|---|
| `linux-surface` + systemd + NM + PipeWire + `iptsd` + `tailscaled` | ~130 MB |
| `labwc` + `swaybg` + `mako` + `ydotoold` | ~50 MB |
| `keyboardpop hide` (resident Wayland IME) | ~45 MB |
| `ashlar-bar` (slim 32px top bar, auto-hides in Game Mode) | ~35 MB |
| `ashlar-gestures` + `ashlar-autorotate` | ~20 MB |
| **Total OS Idle** | **~280 MB** |

Start Screen, Charms, App Switcher, Lock Screen, SleepyDive Voice AI, Whisper, Piper, Brave, Brightguard, and Ember OS all run **on demand** and free RAM completely when closed.

---

## Touch Gestures Quick Reference

| Gesture | Action |
|---|---|
| **Right edge → swipe in** | Windows 8 **Charms Bar** + bottom-left Clock/Battery/RAM HUD |
| **Left edge → swipe in** | **App Switcher & Snap** (Snap Left / Right / Maximize / Close) |
| **Top edge → drag down** (>38%) | **Close active app** (Windows 8 drag-to-close) |
| **Bottom edge → quick swipe up** | Toggle **KeyboardPOP** |
| **Bottom edge → swipe up & hold** | Open **Start Screen** (static square tiles) |
| **3 fingers swipe left / right** | Switch open windows (`Alt+Tab` / `Alt+Shift+Tab`) |
| **In Portrait Game Mode** | 1-finger edge swipes guarded; **2-finger right-edge swipe** opens Charms |
| **Short Power press / `🌙`** | **Screen Off / Blackout** (audio keeps playing; double-tap to wake) |

---

## 1. Build the ISO

### Option A: Automated Build via GitHub Actions (Recommended)
Push a tag (e.g. `git tag v0.1.0-alpha.1 && git push --tags`) or trigger **Actions → Build & Release Ashlar OS ISO → Run workflow**. It builds the bootable UEFI ISO inside an official `archlinux:latest` container and uploads `ashlar-os-*.iso` + `SHA256SUMS.txt`.

### Option B: Local Build on Arch Linux
```bash
sudo ./build.sh
# Optional: pre-bundle Whisper tiny.en + Piper voice models inside the ISO:
sudo ./build.sh --with-voice-models
```

`build.sh` automatically runs `fetch-assets.sh` (staging official Brave Linux amd64, Brightguard Linux x86_64, Ember OS Desktop Linux x86_64, Surface Go 2 IR Face Unlock ONNX models, and the `linux-surface` PGP key), enforces the baseline `x86-64` no-AVX/AVX2 guard (safe for Pentium Gold 4425Y and Core m3-8100Y), and builds `out/ashlar-os-*.iso`.

---

## 2. Flash to USB & Install to Surface Go 2 (128 GB SSD)

1. Flash `out/ashlar-os-*.iso` to a USB drive:
   ```bash
   sudo dd bs=4M if=out/ashlar-os-*.iso of=/dev/sdX conv=fsync oflag=direct status=progress
   ```
2. On your Surface Go 2, hold **Volume Up** + press **Power** to enter UEFI:
   - **Security → Change configuration → None** (disables Secure Boot for `linux-surface`).
   - **Boot configuration** → drag **USB Storage** above Internal Storage (or swipe left on USB Storage to boot).
3. Test Live first:
   - Connect to Wi-Fi in **Settings → Wi-Fi & BT**.
   - Open **Brave**, sign into **Brave Sync** to pull your passwords, and verify zero Rewards/Leo/News popups (`brave://policy`).
4. Tap **`⬇ Install`** in the top bar (or Start Screen) to install onto your 128 GB SSD (`/dev/nvme0n1` or `/dev/mmcblk0`), keeping your Wi-Fi and Brave Sync profile.

---

## 3. First-Time Setup After Install

- **Surface Go 2 IR Face Unlock**: Open **Settings → Face Unlock** → tap **1. Build IR LED Driver**, then **2. Enroll My Face** while looking at the top IR camera. Optionally set a numeric backup PIN.
- **On-Device SleepyDive Voice AI**: Open **SleepyDive** (Start tile, top bar `🎙`, or Charms) → tap **Install On-Device Voice Engine** (builds baseline `x86-64` `whisper.cpp` + downloads ~95 MB Whisper/Piper models), then install & sign into your AI subscription (**Claude**, **Antigravity**, **Grok**, **Gemini**, **Codex**, or **OpenCode**) in **Settings → SleepyDive AI**.
- **Brightguard & Ember OS in Portrait**: Snap your Surface Go 2 into your telescoping controller (USB-C or pair via **Settings → Wi-Fi & BT**) and tap the **Brightguard** or **Ember OS** static square tile on Start. Switch between `90°` and `270°` portrait orientation anytime in **Settings → Tiles & Display**.
