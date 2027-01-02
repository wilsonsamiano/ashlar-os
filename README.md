# AshlarOS

**Current release: AshlarOS 2027 Release Candidate 1** ([release notes](RELEASE.md))

**Website: https://wilsonsamiano.github.io/ashlar-os/**

A multipurpose, **touch-first** Arch Linux OS, made on and for the **Surface Go 2** (8 GB RAM, 128 GB SSD), with one luminous **glass look** for Home, the desktop and every window, a graphical **App Store + Download Installer**, studio-tuned speakers, and **full AI agent live hackability**. After a start it uses **about 1 GB of memory** on a real Surface Go 2, everything included. It also runs on the **HP EliteBook x360 1030 G2**, and since the **2026 Beta Edition** the same ISO is for most 64-bit Intel and AMD PCs with UEFI ([what was tried](RELEASE.md)).

---

## Highlights

- **Home, side rail and lock screen (`ashlar-home` + `ashlar-rail`)**
  - **Zero top taskbar**: the top edge is 100% clear for **drag down from top edge to close** (straight down) or **split-snap** (drag down and veer left/right via native Wayfire `$WAYFIRE_SOCKET` IPC).
  - **Glass tiles (`ashlar-home`)**: each in its own color over the softened wallpaper, moved and sized with a finger, with an A–Z list of all apps one swipe away.
  - **Clear or frosted**: one slider in Settings → Appearance decides how much shows through all the glass, from the title bars to the on-screen keyboard.
  - **Bottom-edge navigation, with the keyboard cover off**: swipe left or right along the bottom edge to move to the next or previous window, do a short swipe up to go Home, or swipe up and hold to open Cascade 3D and pick a window. With the cover on, a quick swipe up still opens the on-screen keyboard and a held swipe up opens Home.
  - **Right-Edge Side Rail (`ashlar-rail`)**: glass rail (Search, Airborne, Home, Desktop, Controls, Settings) + simultaneous bottom-left Clock / Date / Wi-Fi / Battery / live RAM HUD.
  - **Swipe-Up Lock Curtain + Auto-Lock on Boot + IR Face Unlock (`ashlar-lock` + `faceunlock`)**: hands-free IR facial recognition via OV7251 + `tps68470-irled` DKMS (Surface Go 2) or the built-in USB infrared camera (HP EliteBook x360 1030 G2) plus a built-in touch PIN keypad.
- **Luminous Glass Desktop Mode (`ashlar-desktop` + `wayfire` + `libashlar-glass-anim.so`)**
  - **Bespoke C++ GPU Window Animations (`ashlar-glass-anim.cpp`)**:
    - **Open & Close (`glass-pop`)**: subtle gentle scale (`0.90 ↔ 1.00`) + soft alpha dissolve (`210–240ms`).
    - **Minimize & Restore (`glass-dock`)**: smooth glide & shrink down into the bottom Prism Bar and rise back up on restore (`260ms`).
    - **Side-by-side windows like iPadOS (`ashlar-snap`)**: flick a window left or right to fill that half, flick it up to fill the screen. It keeps the speed of the finger and settles like a spring. The window behind takes the other half, flicking across swaps the two, and a handle between them shares the width.
    - **Drag from the top edge**: picks up a full-screen window and floats it. Drop it on the taskbar to close it.
  - **See-Through Frosted Top Bezels + Luminous Window Trim**: live Kawase GPU blur shining behind translucent top bezels, glowing glass outer borders, and **1:1 square glossy candy Minimize, Maximize & Ruby-Red Close buttons** (`ashlar-theme`).
  - **Prism Bar (`ashlar-prism-bar`)**: glossy bottom bar with the **3D glowing Ashlar Jewel**, **Cascade 3D** Quick Launch button, live window pills, 2-line clock, and Show Desktop sliver over the **Aurora** wallpaper.
  - **Cascade 3D (`ashlar-cascade`)**: cascading diagonal 3D glass window stack over the clean Aurora backdrop (zero ghost windows behind cards).
- **Graphical App Store (375 Apps, Agent-Editable), Download Installer & Baked-In LocalSend**
  - **Ashlar App Store (`ashlar-store`)**: ships pre-populated with **375 apps** in 10 categories, including 70 AI apps (official desktop apps, `agy`, Claude Code and other terminal agents), in `~/.config/ashlar/store-catalog.json` (AI agents can add/edit/remove apps anytime via `ashlar-store --add '<json>'`), live Arch + `[multilib]` (Steam) + Flathub search, and a dedicated touch-friendly **Updates tab** with graphical check + one-tap Update All (zero terminal commands).
  - **Calculator and Notepad (`ashlar-tools`)**: sums, functions, up to four graphs and a table of values; and a plain text editor that never loses a file.
  - **Ashlar Files (`ashlar-files`)**: a file manager of our own: copy, move, rename and search, a trash that gives everything back, Undo, USB drives, and pictures of your photos.
  - **Ashlar Terminal (`ashlar-terminal`)**: a terminal of our own in frosted glass: tabs, hold a finger on a word to choose and copy it, two fingers for larger letters, links, and Day and Night Mode.
  - **Player (`ashlar-player`)**: music, videos and internet radio in one app, after the players of Ember OS: album covers, playlists, no gap between songs, sleep timer; videos go on where you stopped, with chapters and subtitles.
  - **Pictures (`ashlar-pictures`)**: a picture viewer made for fingers: swipe for the next one, pinch or tap twice to come closer, turn, full screen, copy, use as the background, and a trash with Undo.
  - **Ashlar App Installer (`ashlar-pkg-install`)**: tap any downloaded `.AppImage`, `.flatpakref`, `.pkg.tar.zst`, or `.tar.gz` from Brave Downloads or Files to install it in one tap, with a tile on Home if you like.
  - **LocalSend (`localsend`)**: baked directly into the OS for offline Wi-Fi file sharing with iPhone, Android, macOS, and Linux.
- **Full Touch Settings Center (`ashlar-settings`)**
  - **Day Mode / Night Mode** + **6 Glass Color Themes** (Crystal Blue, Midnight Obsidian, Emerald Aurora, Royal Amethyst, Ruby Sunset, Slate Frost).
  - **About & Support**: System & Updates includes a Buy Me a Coffee button (`https://buymeacoffee.com/wilsonsamiano`) that opens in Brave, with a copy-link fallback.
  - **Night Eye Protection (`ashlar-nightlight`) & Smooth Auto-Brightness (`ashlar-autobrightness`)**: blue-light filter (`2600K–5400K` + auto sunset) plus a small native Rust Surface Go 2 ambient-light-sensor daemon that follows the room in one continuous, eye-even 60 Hz movement, ignores passing shadows and remembers what the slider teaches it.
  - **Graphical OS & App Updater (`ashlar-settings --updates`)**: check and apply Ashlar OS, Arch, Flatpak, Brave, and Game updates right inside Settings with a live progress bar and activity log (zero terminal).
  - **Surface Go 2 Studio Speaker DSP (`20-surface-go2-audio.conf`)**: PipeWire multiband EQ (+5.5 dB warm bass, 92 Hz rattle filter, vocal clarity & sparkle) with zero extra daemon RAM.
  - **Zero-RAM AC/Battery Power Optimizer (`ashlar-power`)**: automatic `intel_pstate` EPP, PCIe ASPM, i915 FBC (panel self-refresh stays off: it makes the Go 2 screen flicker), audio codec power-save, and AX200 Wi-Fi power-save on battery.
- **Quiet Boot Splash (`plymouth` + Ashlar theme)**
  - The four stones of the emblem are laid one after the other, and then a light runs along below it, from initramfs through systemd until `greetd` / Wayfire takes over — so a long `quiet` boot never looks frozen. Debug boot stays verbose.
- **Native Baseline `x86-64` Rust Hot Path + Instant-Wake Shell**
  - `ashlar-gestures` (~1.5 MB RSS, 0.2 ms Unix socket IPC), `ashlar-toplevel` (~3 ms), and `libashlar-glass-anim.so` compiled strictly with `-march=x86-64 -mno-avx -mno-avx2` (safe for both Pentium Gold 4425Y and Core m3-8100Y) paired with the pre-warmed `ashlar-shell` GTK4 host (~12–18 ms swipe response).
- **Policy-Stripped Brave, Airborne Voice AI & Portrait Gaming**
  - Clean Brave (`/etc/brave/policies/managed/ashlar-clean.json` strips ads/Rewards/Wallet/VPN/Leo/News while keeping **Brave Sync & Password Manager**), on-device **Airborne Voice AI** + `airborne-mcp` for your AI subscriptions, and **Brightguard & Ember OS** in Portrait Game Mode (with `[multilib]` ready for Steam on demand).

---

## Memory

Measured on 2026-12-31 on a real Surface Go 2, four minutes after a start, with a terminal open: **988 MB** in use
(`free -m`, the same as `MemTotal - MemAvailable`).

| Part | About |
|---|---|
| Programs' own memory (`wayfire`, `ashlar-shell-host`, PipeWire, portals and so on) | 190 MB |
| Pictures of the screen and the windows | 195 MB |
| Blocks that drivers keep, which the kernel does not itemize. 64 MB of them were Wi-Fi buffers, now smaller | 350 MB |
| Everything else in the kernel, and what it keeps free | the rest |

`tailscaled` adds about 15 MB, and only runs once somebody has signed in to it.

## Build & Install

### Update an installed AshlarOS
Open **Settings → System & Updates → Update AshlarOS** (a few MB). On versions without that button, run once:
```bash
curl -fsSL https://raw.githubusercontent.com/wilsonsamiano/ashlar-os/main/update.sh | sudo bash
```
`sudo ashlar-self-update --undo` puts the previous version back.

AshlarOS files you edited on the tablet keep your edits: the update combines them with the new version, and changes nothing if both changed the same lines.

### Send changes made on the tablet
**Settings → System & Updates → Show my changes** lists the AshlarOS files that were edited on the tablet and saves the ones you pick in Downloads as one patch file. Passwords, Wi-Fi details, sign-ins and personal files are left out. To apply it here: `git apply --directory=archiso-profile/airootfs <file>`.

### Option A: Automated Build via GitHub Actions
Run **Actions → Build & Release Ashlar OS ISO → Run workflow** to download a one-off ISO artifact, or push a `v*` tag (for example `v2027-rc.1`) to publish a GitHub Release with the installable ISO and `SHA256SUMS.txt`. Alpha/beta/rc tags are marked as GitHub prereleases.

### Option B: Local Build on Arch Linux
```bash
sudo ./build.sh
# Leave out the Airborne voice engine (~120 MB); the tablet can download it later:
sudo ./build.sh --without-voice
# With the smart card reader of the HP EliteBook x360 1030 G2 (archiso-profile/devices/elitebook):
sudo ./build.sh --device elitebook
```

Flash `out/ashlar-os-*.iso` to USB (`dd`), disable Secure Boot in the firmware settings (Surface: **Volume Up + Power**), boot USB, connect Wi-Fi, tap **Brave** (it is downloaded on the first tap, as are Brightguard and Ember OS, to keep the ISO small) and sign into **Brave Sync** for your passwords, and tap **Install Ashlar** on Home (or Side Rail → Controls) to install it. On the EliteBook, F9 while it starts chooses the USB drive.
