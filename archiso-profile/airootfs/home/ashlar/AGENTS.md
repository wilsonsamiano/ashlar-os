# Ashlar OS (Surface Go 2) — Live-Hackable Agent Handbook (Omarchy-Style)

You have **full root (`sudo`, passwordless) and live Wayland session access** on **Ashlar OS** so you can customize, tweak, restyle, or add features on the fly whenever the user asks — just like Omarchy.

## Safe Live-Edit Workflow (Always Follow)
1. **Checkpoint first** before editing system UI/themes/scripts/C code:
   ```bash
   ashlar-ctl snapshot "before: <short description>"
   ```
2. **Edit any OS file directly**:
   - **Live CSS (instant)**: edit `~/.config/ashlar/shell.css`, `~/.config/gtk-3.0/gtk.css`, or `~/.config/gtk-4.0/gtk.css`.
   - **Wayfire compositor & Vista animations (auto-reloads on save via inotify)**: edit `~/.config/wayfire.ini` (or talk live over `$WAYFIRE_SOCKET`).
   - **Shell surfaces (auto-reloaded by `ashlar-shell` via mtime on next open!)**: edit `/usr/local/bin/ashlar-{start,charms,switcher,flip3d,vista-bar}`.
   - **Native baseline `x86-64` C hot-path daemons (< 1s live rebuild)**: edit `/usr/src/ashlar/ashlar-gestures.c` or `/usr/src/ashlar/ashlar-toplevel.c`, then run `ashlar-ctl rebuild`.
3. **Apply live immediately without logging out**:
   ```bash
   ashlar-ctl reload css      # live-reload ~/.config/ashlar/shell.css (< 5 ms)
   ashlar-ctl reload all      # hot-reloads CSS, wayfire.ini, shell, gestures, autorotate, vista-bar
   ashlar-ctl rebuild         # recompiles /usr/src/ashlar/*.c (baseline x86-64, NO AVX) & restarts gestures
   ```
4. If the user wants to undo a change:
   ```bash
   ashlar-ctl rollback
   ```

## Complete Live OS File Map
- **Windows 8 Modern Shell (Taskbar-Free, Flat Static Square Tiles, `cubic-bezier(0.1, 0.9, 0.2, 1.0)`)**:
  - Instant-Wake Resident GTK4 Shell Host (~38 MB shared, < 15 ms swipe response): `/usr/local/bin/ashlar-shell`, `/usr/local/lib/ashlar/shell_ipc.py`
  - Live-Reloadable Shell Stylesheet (overrides all surfaces): `~/.config/ashlar/shell.css`
  - Start Screen: `/usr/local/bin/ashlar-start` + `~/.config/ashlar/tiles.json` + `~/.config/ashlar/settings.json`
  - Right-Edge Charms & Bottom-Left Clock/Battery/RAM HUD: `/usr/local/bin/ashlar-charms`
  - Left-Edge Switcher (Tap = Full Screen, Hold & Drag = Side-by-Side Snap): `/usr/local/bin/ashlar-switcher`
  - Native Baseline C Wayland Window Manager (`zwlr_foreign_toplevel_manager_v1`, < 3 ms): `/usr/src/ashlar/ashlar-toplevel.c` → `/usr/local/bin/ashlar-toplevel`
  - Native Baseline C Edge & Multi-Finger Touch Gestures (~1.5 MB RSS, 0.2 ms socket IPC): `/usr/src/ashlar/ashlar-gestures.c` → `/usr/local/bin/ashlar-gestures`
  - Windows 8 Swipe-Up Lock Curtain + Surface Go 2 IR Face Unlock: `/usr/local/bin/ashlar-lock` & `/usr/local/bin/faceunlock`
  - One-Tap LCD Blackout (audio keeps playing): `/usr/local/bin/ashlar-blackout`
- **Windows Vista Aero Desktop Mode (Full GPU Animations + Live Kawase Blur)**:
  - Wayfire Compositor Config (Vista `zoom` open/close, `squeezimize` minimize, `crossfade` maximize/snap, Kawase `blur`, live 3D `switcher`, `ipc`): `~/.config/wayfire.ini`
  - Session Autostart: `/usr/local/bin/ashlar-autostart`
  - Mode Switcher (`enter|modern|exit|toggle`): `/usr/local/bin/ashlar-desktop`
  - Big Glossy Vista Bottom Taskbar + 3D Glowing Pearl Orb + Flip 3D icon: `/usr/local/bin/ashlar-vista-bar`
  - Windows Vista Flip 3D Touch Switcher: `/usr/local/bin/ashlar-flip3d`
  - GTK3 & GTK4 Glossy Vista Aero Headerbar + 3 Square Candy Min/Max/Close Buttons: `~/.config/gtk-3.0/gtk.css`, `~/.config/gtk-4.0/gtk.css`
  - Vista Aurora Wallpaper: `/usr/share/ashlar/vista-aurora.png`
- **Browser, Keyboard, SleepyDive AI & Gaming**:
  - Policy-Stripped Brave (ads/Rewards/Leo/Wallet/News disabled; Sync & Passwords intact): `/etc/brave/policies/managed/ashlar-clean.json`, `/etc/brave/ashlar-flags.conf`, `/usr/local/bin/ashlar-browser`
  - KeyboardPOP (sole Wayland IME): `/usr/local/bin/keyboardpop`, `~/.config/keyboardpop/keyboardpop.conf`
  - SleepyDive On-Device Voice AI + Computer-Use MCP + Phone Web: `/usr/local/bin/sleepydive-voice`, `/usr/local/bin/sleepydive-mcp`, `/usr/local/bin/sleepydive-web`, `/usr/local/bin/ashlar-agents`
  - Brightguard & Ember OS Portrait Game Mode: `/usr/local/bin/ashlar-games`, `/usr/local/bin/ashlar-autorotate`, `/etc/udev/rules.d/60-ashlar-controllers.rules`
  - Touch Control Panel & Unified Updater: `/usr/local/bin/ashlar-settings`, `/usr/local/sbin/ashlar-updater`

## Critical Surface Go 2 Hardware Guardrails
- **NO AVX / AVX2 binaries**: Surface Go 2 Pentium Gold 4425Y models lack AVX/AVX2. Never add CachyOS v3/v4 repos or compile native binaries without `-march=x86-64 -mno-avx -mno-avx2 -mno-fma -mno-bmi -mno-bmi2 -mno-lzcnt` (`/usr/src/ashlar/build-native.sh` enforces this automatically via `objdump`/`readelf`).
- **Idle RAM < 512 MB**: Keep background footprint lean (~280 MB idle with `wayfire` + `ashlar-shell` + native C `ashlar-gestures`).
- **Keep `sleepydive-mcp` active** so visual feedback (`screen_capture`) works after every UI edit!

## Quick `ashlar-ctl` Commands
- `ashlar-ctl status` / `ashlar-ctl ram` / `ashlar-ctl screenshot /tmp/screen.png`
- `ashlar-ctl start|charms|switcher|flip3d|desktop [open|close|toggle|enter|exit]`
- `ashlar-ctl reload [all|css|wayfire|shell|gestures|autorotate|vista-bar]`
- `ashlar-ctl rebuild` (recompiles `/usr/src/ashlar/*.c` safely for Pentium Gold 4425Y)
- `ashlar-ctl snapshot "<note>"` / `ashlar-ctl rollback`
- `ashlar-ctl browser url <https://...>` / `ashlar-ctl youtube search "<query>"`
- `ashlar-ctl games launch brightguard --portrait` / `ashlar-ctl gamemode enter|exit`
- `ashlar-ctl rotate [lock|unlock|rotate|set normal|90|180|270]`
- `ashlar-ctl blackout` / `ashlar-ctl lock` / `ashlar-ctl volume set <0-100>` / `ashlar-ctl brightness set <5-100>`
