# Ashlar OS (Surface Go 2 Edition)

A lightweight (**~240 MB RAM on idle** — well under 512 MB), multipurpose, **Windows 8 touch-first** Arch Linux OS for the **Microsoft Surface Go 2** (`8 GB RAM`, `128 GB SSD`, `1920×1280` 10.5" touch display, Intel UHD 615, Intel AX200 Wi-Fi 6, OV7251 IR camera) — paired with a classic **Windows Vista Aero Desktop Mode** and **Omarchy-style full AI agent live hackability**.

---

## Highlights

- **Authentic Windows 8 Modern Mode (No Top Taskbar)**
  - **Zero top taskbar**: the top edge is 100% clear for Windows 8's **drag down from top edge to close** (straight down) or **snap** (drag down and veer left/right).
  - **Pure flat Windows 8 static square tiles ONLY** (`ashlar-start`): no live/flipping tiles, no transparent/glass themes — sharp Metro corners, authentic Windows 8 `cubic-bezier(0.1, 0.9, 0.2, 1.0)` staggered band entrance, tactile `80ms` press depression, and Windows 8.1 bottom-left `↓` All Apps A–Z slide.
  - **Windows 8 Left-Edge Open-Window Switcher (`ashlar-switcher` + `ashlar-toplevel`)**: swipe in from the left edge to see all live Wayland open windows. **Tap** a window to open it full screen; **touch-and-hold then drag** it across the screen to the Left or Right side of the Windows 8 black center snap divider to snap **two open apps side by side**.
  - **Windows 8 Right-Edge Charms (`ashlar-charms`)**: staggered slide-in Charms strip (Search, SleepyDive, Start, Desktop, Devices, Settings) + simultaneous bottom-left Clock / Date / Wi-Fi / Battery / live RAM HUD.
  - **Windows 8 Swipe-Up Lock Curtain + Surface Go 2 IR Face Unlock (`ashlar-lock` + `faceunlock`)**: Windows Hello style IR unlock via OV7251 + `tps68470-irled` DKMS, plus a swipe-up touch PIN keypad.
- **Authentic Windows Vista Aero Desktop Mode (`ashlar-desktop` + `wayfire`)**
  - Tap the **Desktop** tile on Start (or `Super+D` / Charms → Desktop) to enter Desktop Mode with full **GPU-accelerated Windows Vista DWM animations & live Aero glass**:
    - **Launch & Close Animations**: Smooth Vista scale + fade (`[animate]` `open_animation = zoom`, `close_animation = zoom`, `280ms circle`).
    - **Minimize & Restore Animations**: Smooth animated glide/squeeze into the bottom Vista taskbar (`[animate]` `minimize_animation = squeezimize`).
    - **Maximize, Restore & Side-by-Side Snap Animations**: Silky GPU crossfade-and-scale interpolation (`[grid]` `crossfade`, `260ms circle`).
    - **Real Live Frosted Aero Glass Blur**: Kawase GPU blur (`[blur]`) behind the big glossy Vista bottom taskbar, Flip 3D, and translucent Aero window frames.
    - **Big glossy Vista bottom taskbar (`ashlar-vista-bar`)**: **3D glowing Vista Pearl Orb**, **Flip 3D** Quick Launch button, live window pills, glassy tray, 2-line Vista clock, and far-right **Show Desktop** glass sliver over the **Windows Vista Aurora** wallpaper.
    - **Windows Vista Flip 3D (`ashlar-flip3d` + Wayfire 3D GPU `switcher`)**: Touch-driven cascading Aero Flip 3D stack (`Super+Tab` in Desktop Mode / Orb quick launch) plus real-time 3D angled live GPU window thumbnails on `Alt+Tab`.
    - **Three Square Candylike Minimize, Maximize & Ruby-Red Close Buttons**: Styled in `~/.config/gtk-3.0/gtk.css` & `~/.config/gtk-4.0/gtk.css` with 2-band Aero glass titlebars, plus Kawase-blurred Wayfire `[decoration]` frames.
- **Omarchy-Style Live-Hackable by Your AI Agents**
  - Passwordless `sudo`, pre-registered **Computer-Use MCP (`sleepydive-mcp`)** for Claude Code, Antigravity, and Gemini CLI, live-reloadable **`~/.config/ashlar/shell.css`**, auto-reloading `ashlar-shell` UI scripts, Wayfire automatic `wayfire.ini` hot-reload + live JSON IPC (`$WAYFIRE_SOCKET`), `< 1s` baseline `x86-64` C hot-path rebuilds (`ashlar-ctl rebuild`), complete OS map in `~/AGENTS.md`, **`ashlar-ctl reload`**, and **`ashlar-ctl snapshot` / `ashlar-ctl rollback`**.
- **Native Baseline `x86-64` C Hot Path + Instant-Wake Shell**
  - Touch gesture daemon (`/usr/src/ashlar/ashlar-gestures.c`, ~1.5 MB RSS) and zero-dependency Wayland window manager (`/usr/src/ashlar/ashlar-toplevel.c`, ~3 ms) compiled with strict baseline `-march=x86-64 -mno-avx -mno-avx2` (safe for both Pentium Gold 4425Y and Core m3-8100Y) talking over a 0.2 ms Unix socket directly to the pre-warmed `ashlar-shell` GTK4 host for **~12–18 ms** swipe-to-paint responsiveness.
- **Upgraded On-Device SleepyDive Voice AI (`sleepydive-voice`)**
  - Local `whisper.cpp` (baseline `x86-64`, no AVX2) + `piper` neural TTS (`espeak-ng` fallback) talking directly to your own **Claude Code**, **Antigravity (`agy`)**, **Grok**, **Gemini CLI**, **Codex**, or **OpenCode** subscriptions, plus the `:8765` phone companion dashboard.
- **Policy-Stripped Brave Browser (`ashlar-browser`)**
  - `/etc/brave/policies/managed/ashlar-clean.json` permanently disables Brave Ads, Rewards, Crypto Wallet, VPN, Leo AI, News, Talk, and popups while keeping **Brave Sync**, **Brave Password Manager**, **Brave Shields**, Wayland touch gestures, KeyboardPOP IME, and Intel VA-API decode intact.
- **Brightguard & Ember OS — Portrait Game Mode (`ashlar-games`)**
  - Pre-staged native Linux `x86_64` **Brightguard** & **Ember OS Desktop** with Portrait lock (`90°` or `270°`), Game Mode gesture guard (suppresses 1-finger edge swipes for telescoping controllers; 2-finger right-edge pull opens Charms), and USB-C/Bluetooth controller udev rules.

---

## Idle RAM Budget (< 512 MB)

| Component | Idle RAM |
|---|---|
| `linux-surface` + systemd + NM + PipeWire + `iptsd@` + `tailscaled` | ~130 MB |
| `wayfire` (Vista animations + Kawase blur) + `swaybg` + `mako` + `ydotoold` | ~70 MB |
| `ashlar-shell` (pre-warmed instant-wake GTK4 host + live CSS) | ~38 MB |
| `keyboardpop hide` (sole Wayland IME) | ~40 MB |
| `ashlar-gestures` (native C: ~1.5 MB) + `ashlar-autorotate` | ~10 MB |
| **Total OS Idle (Modern Mode)** | **~288 MB** |

Start, Charms, Switcher, Flip 3D, and Vista Taskbar surfaces are cleanly destroyed on dismiss; Lock Screen, SleepyDive Voice, Whisper, Piper, Brave, Brightguard, and Ember OS all run **on demand** and exit cleanly when closed.

---

## Touch Gestures & Shortcuts

| Gesture / Key | Action |
|---|---|
| **Left edge → swipe in** | Windows 8 **Open-Window Switcher** (**Tap** = Full Screen; **Touch-and-Hold then Drag Left/Right** = Snap two apps side by side) |
| **Right edge → swipe in** | Windows 8 **Charms Bar** + bottom-left Clock/Battery/RAM HUD |
| **Top edge → drag straight down** (>38%) | **Close active app** |
| **Top edge → drag down & veer Left / Right** | **Snap active app** Left or Right |
| **Bottom edge → quick swipe up** | Toggle **KeyboardPOP** |
| **Bottom edge → swipe up & hold** | Toggle **Start Screen** |
| **3 fingers swipe left / right** | Switch open windows (`Alt+Tab` / `Alt+Shift+Tab`) |
| **Vista Desktop Mode (`Super+D` / Desktop tile)** | Glowing **Vista Pearl Orb**, big glossy bottom bar, **Flip 3D** (`Super+Tab`), and **3 square candy window buttons** |
| **Portrait Game Mode** | 1-finger edge swipes guarded; **2-finger right-edge pull** opens Charms |
| **Short Power press** | **Screen Off / Blackout** (audio plays; double-tap to wake) |

---

## Build & Install

### Option A: Automated Build via GitHub Actions
Run **Actions → Build & Release Ashlar OS ISO → Run workflow** (or push a `v*` tag).

### Option B: Local Build on Arch Linux
```bash
sudo ./build.sh
# Optional: pre-bundle Whisper tiny.en + Piper voice models (~95 MB) into the ISO:
sudo ./build.sh --with-voice-models
```

Flash `out/ashlar-os-*.iso` to USB (`dd`), disable Secure Boot in Surface Go 2 UEFI (**Volume Up + Power**), boot USB, connect Wi-Fi, sign into **Brave Sync** for your passwords, and tap **Install Ashlar** on Start (or Charms → Devices) to install onto your 128 GB SSD.
