# Ashlar OS (Surface Go 2) — Live-Hackable Agent Handbook

You have **full root (`sudo`, passwordless) and live Wayland session access** on **Ashlar OS** so you can customize, tweak, restyle, or add features on the fly whenever the user asks.

## Safe Live-Edit Workflow (Always Follow)
1. **Checkpoint first** before editing system UI/themes/scripts/native code:
   ```bash
   ashlar-ctl snapshot "before: <short description>"
   ```
2. **Edit any OS file directly**:
   - **Themes & Live CSS (instant)**: edit `~/.config/ashlar/shell.css`, `~/.config/gtk-3.0/gtk.css`, `~/.config/gtk-4.0/gtk.css`, or run `ashlar-theme apply <crystal|obsidian|emerald|amethyst|ruby|slate> <day|night>`.
   - **Wayfire compositor & Glass DWM animations (auto-reloads on save via inotify)**: edit `~/.config/wayfire.ini` (or talk live over `$WAYFIRE_SOCKET`).
   - **Shell surfaces**: Home, the taskbar, Start, search, the side rail, the switcher and Cascade 3D are Rust now: edit `/usr/src/ashlar/rust/src/bin/ashlar-shell-host/{home,taskbar,start,search,rail,switcher,cascade}.{rs,css}`, then `ashlar-ctl rebuild` and `ashlar-ctl reload shell`.
   - **Native baseline `x86-64` Rust programs & C++ Wayfire plugins (a few seconds to rebuild)**: edit `/usr/src/ashlar/rust/src/bin/{ashlar-gestures,ashlar-toplevel,ashlar-autobrightness,ashlar-autorotate,ashlar-theme,ashlar-wallpaper,ashlar-open,airborne-mcp,airborne-web}.rs` or `/usr/src/ashlar/ashlar-glass-anim.cpp`, then run `ashlar-ctl rebuild`.
3. **Apply live immediately without logging out**:
   ```bash
   ashlar-ctl reload css      # live-reload ~/.config/ashlar/shell.css (< 5 ms)
   ashlar-ctl reload all      # hot-reloads CSS, wayfire.ini, shell, gestures, autorotate, prism-bar
   ashlar-ctl rebuild         # recompiles /usr/src/ashlar/* (baseline x86-64, NO AVX) & restarts gestures
   ```
4. **Always check, commit and push, without being asked,** after every verified change (Wilson's permanent rule):
   - Append one line to `~/ashlar-changes.md` with what the user asked for, the files, and whether it works.
   - Run `ashlar-sync-repo "<short commit summary>"` — this refreshes the `~/Downloads/ashlar-changes-*.txt` bundle (`ashlar-changes --save`), syncs all safe OS edits into `~/ashlar-os` (on the branch in `/etc/ashlar-update.conf`, excluding secrets and tablet-local files), runs the repo tests, and commits locally. Read the last lines. A local commit is not on GitHub until the push succeeds. It exits with an error when commits are only local or when files were left out: the work is not finished until it exits with 0. Then confirm with `git fetch` and `git status -sb` in `~/ashlar-os` that nothing is ahead, and tell the user. Publish every file that still differs from `origin/<branch>` to https://github.com/wilsonsamiano/ashlar-os on that branch before you finish. Publish the copies in `~/ashlar-os`, not the ones in the system folders: only those are combined with what others changed on GitHub since the last update. Keep scripts executable. Do not upload compiled programs. For the on-screen keyboard, publish the source to https://github.com/wilsonsamiano/Omarchy-KeyboardPOP and note it in `~/ashlar-changes.md`; the build is added to AshlarOS from there. The user can also review/export changes via **Settings → System & Updates → Show my changes**. Updates keep these edits.
5. If the user wants to undo a change:
   ```bash
   ashlar-ctl rollback
   ```

## Complete Live OS File Map
- **Tile Mode (Taskbar-Free, Flat Static Square Tiles, `cubic-bezier(0.1, 0.9, 0.2, 1.0)`)**:
  - The shell, always running (Rust): `/usr/src/ashlar/rust/src/bin/ashlar-shell-host/` → `/usr/local/bin/ashlar-shell-host`, started by `/usr/local/bin/ashlar-shell-run`, which also starts it again after a crash. It draws every screen of the shell except the lock screen. The commands `ashlar-{home,rail,switcher,cascade,prism-bar,start,search,blackout}` and `airborne-voice` are all the one small program `/usr/src/ashlar/rust/src/bin/ashlar-open.rs`, which passes them on to it (names: `SCREENS` in `build-native.sh`). `gtk.rs` there is the only place for GTK calls. A screen's handlers must hold it weakly (`Weak`), or it stays in memory. Do not animate the size of anything with text in it: GTK keeps the text in every size. Python clients: `/usr/local/lib/ashlar/shell_ipc.py`
  - Live-Reloadable Shell Stylesheet: `~/.config/ashlar/shell.css`
  - Tile Home: `home.rs` and `home.css` there, and `/usr/src/ashlar/rust/src/{tiles,apps,network}.rs`. `/usr/local/bin/ashlar-home` opens it. Data: `~/.config/ashlar/tiles.json` + `~/.config/ashlar/settings.json`
  - Right-Edge Side Rail & Bottom-Left Clock/Battery/RAM HUD: `rail.rs` and `rail.css` in `/usr/src/ashlar/rust/src/bin/ashlar-shell-host/`, the panel that follows the finger in `panel.rs`. `/usr/local/bin/ashlar-rail` opens it
  - Left-Edge Switcher (Tap = Full Screen, Hold & Drag = Side-by-Side Split Snap): `switcher.rs` and `switcher.css` in `/usr/src/ashlar/rust/src/bin/ashlar-shell-host/`; window pictures, also for Cascade 3D, in `camera.rs`. `/usr/local/bin/ashlar-switcher` opens it
  - Native Rust Wayland Window Manager (`zwlr_foreign_toplevel_manager_v1`, < 3 ms): `/usr/src/ashlar/rust/src/bin/ashlar-toplevel.rs` → `/usr/local/bin/ashlar-toplevel`
  - Native Rust Edge & Multi-Finger Touch Gestures (~1.5 MB RSS, 0.2 ms socket IPC): `/usr/src/ashlar/rust/src/bin/ashlar-gestures.rs` → `/usr/local/bin/ashlar-gestures`
  - Swipe-Up Lock Curtain + Auto-Lock on Boot + Surface Go 2 IR Face Unlock: `/usr/src/ashlar/rust/src/bin/ashlar-lock-screen/` (Rust; the PIN is in `/usr/src/ashlar/rust/src/lock.rs`), `/usr/local/bin/faceunlock`. Always start it with `/usr/local/bin/ashlar-lock`: that brings it back after a crash. There is no other lock screen to fall back on. Only a real unlock may end a lock screen with 0. Never try a changed one on the real screen first: a mistake locks the user out. Test it in a hidden Wayfire with the plugin `session-lock`, with another `HOME` and PIN
  - One-Tap LCD Blackout (audio keeps playing): `blackout.rs` in `/usr/src/ashlar/rust/src/bin/ashlar-shell-host/`, the backlight in `/usr/src/ashlar/rust/src/backlight.rs`. `/usr/local/bin/ashlar-blackout <on|wake|toggle>`
- **Glass Desktop Mode (Translucent 45° Glare Glass + Bespoke GPU Animations + Live Kawase Blur)**:
  - Wayfire Compositor Config (`glass-pop` gentle open/close dissolve+scale, `glass-dock` downward Prism Bar minimize/restore, `crossfade` maximize/snap, Kawase `blur`, live 3D `switcher`, `ipc`): `~/.config/wayfire.ini`
  - Native C++ Wayfire Glass DWM Animation Plugin: `/usr/src/ashlar/ashlar-glass-anim.cpp` → `/usr/lib/wayfire/libashlar-glass-anim.so`
  - Title bars for every app that is not GTK (terminal, Qt, Electron, browsers): `/usr/src/ashlar/ashlar-decoration/`. It also takes over from apps that ask to draw their own; one that never asks goes into `forced_views` in `wayfire.ini`. One that still shows window buttons of its own below the frame, with no setting for it, goes into `apps_with_own_buttons` in `deco-subsurface.cpp`, which covers them. Websites installed as apps in Brave are recognized by their name there (`is_web_app`); websites opened with `--app=`, such as the YouTube tile, have no buttons of their own and must not be covered. Never leave an app with two sets of buttons. The plugin loads at the next restart; try it first in a second Wayfire (`WLR_BACKENDS=headless`, `WAYFIRE_PLUGIN_PATH`). The settings some apps need for it: `/usr/src/ashlar/rust/src/app_look.rs` (the Craft apps read `CRAFT_TITLEBAR=system` from there; try an app's own setting before covering its buttons). GTK title bars and buttons: `theme/buttons.css` and `window_buttons` in `/usr/src/ashlar/rust/src/theme.rs`. Keep the two looking alike.
  - Glass blur: `/usr/src/ashlar/ashlar-blur/`. Do not go back to Wayfire's own `blur` plugin: version 0.11.0 draws windows squeezed in portrait.
  - Side-by-side windows (flick to a half, spring motion, swap, handle between two halves): `/usr/src/ashlar/ashlar-snap/`. It replaces Wayfire's `grid` and answers the same `grid/slot_*` IPC. Do not load both.
  - Session Autostart: `/usr/local/bin/ashlar-autostart`
  - Mode Switcher (`enter|tile|exit|toggle`): `/usr/local/bin/ashlar-desktop`
  - Glossy Glass Bottom Bar + 3D Glowing Ashlar Jewel + Cascade 3D icon: `taskbar.rs` and `taskbar.css` in `/usr/src/ashlar/rust/src/bin/ashlar-shell-host/`, its menus in `menus.rs`, the Wi-Fi list in `wifi.rs` (Settings has its own: `/usr/local/lib/ashlar/wifi_panel.py`; keep the two alike). `/usr/local/bin/ashlar-prism-bar` opens it. Data: `~/.config/ashlar/taskbar.json` (press and hold the taskbar to change it: pinned apps, the Show Desktop and keyboard buttons)
  - Start menu: `start.rs` and `start.css` there. Search (Super+Space): `search.rs` and `search.css` there; what it finds is in `/usr/src/ashlar/rust/src/search.rs`, its calculator in `calculator.rs` next to that
  - Cascade 3D Touch Window Switcher (clean Aurora backdrop): `/usr/src/ashlar/rust/src/bin/ashlar-shell-host/cascade.rs`, sizes and movement in `/usr/src/ashlar/rust/src/cascade_anim.rs`. Wilson wants it almost as big as the screen, moved by swiping and the keyboard, without buttons. `/usr/local/bin/ashlar-cascade` opens it
  - Day/Night Mode & 6 Color Themes (45° glassy glare top bezel, luminous glass trim, 1:1 square candy buttons): `/usr/src/ashlar/rust/src/bin/ashlar-theme.rs`, colors in `theme.rs` and style sheets in `theme/*.css` in `/usr/src/ashlar/rust/src/`, `~/.config/gtk-3.0/gtk.css`, `~/.config/gtk-4.0/gtk.css`. AshlarOS's own GTK4 windows call `follow_theme()` (`/usr/local/lib/ashlar/theme_follow.py`) to switch live
  - Day Mode in the terminal, agy, Claude Code and Grok: `/usr/src/ashlar/rust/src/app_look.rs`, colors in `~/.config/foot/foot.ini`, start-up in `/usr/local/bin/foot`. Open agy and Claude windows keep their colors until reopened, as those apps can't switch while running
  - Aurora Wallpaper: `/usr/share/ashlar/aurora.png`, shown by `/usr/src/ashlar/rust/src/bin/ashlar-wallpaper.rs` (0.7 MB: the desktop keeps the picture, it does not)
- **Apps, Store, Audio DSP, Power, Airborne AI & Gaming**:
  - Graphical App Store (100 curated apps + Arch + `[multilib]` Steam + Flathub + graphical Updates tab): `/usr/local/bin/ashlar-store` + `~/.config/ashlar/store-catalog.json`
  - Agent Store CLI (add/remove apps in the Store on the fly): `ashlar-store --add '{"id":"...","name":"...","category":"...","desc":"...","backend":"pacman|flatpak","pkg":"...","cmd":"...","glyph":"...","color":"#..."}'` / `ashlar-store --remove <id>` / `ashlar-store --list-catalog`
  - **Curate every app before it goes in the Store**: install it and open it on this tablet first. It must (1) run without AVX, (2) run on Wayland if it can (Xwayland starts only for apps that need it and costs about 40 MB while they run), (3) show the themed top bar with matching minimize, maximize and close buttons (check with a screenshot), and (4) have a real icon (`icon_name`). Put any options it needs in `cmd` (e.g. VPN Unlimited's `-platform wayland`); for Flathub apps the Store copies that command into the Start/search launcher (`sync_launchers`). Leave out an app that cannot meet these, and tell the user why. Wilson wants this done every time an app is added, without having to ask.
  - AI apps in the App Store that are not in Arch or Flathub (agy, Claude Code, desktop apps, and Flatpak files from a maker's GitHub releases such as ArtCraft Launcher: `BUNDLES`): recipes in `/usr/local/lib/ashlar/ai_apps.py`, CLI `/usr/local/bin/ashlar-ai <install|remove|run> <id>` / `update` / `list`. Store entries use `"backend":"ai"`.
  - Wilson's own apps in the App Store (**My Apps**): recipes in `/usr/local/lib/ashlar/web_apps.py`, CLI `/usr/local/bin/ashlar-webapp <install|remove|run> <id>` / `update` / `list`, icons `/usr/share/ashlar/icons/web-*`. Store entries use `"backend":"web"`. They come from the public repos of github.com/wilsonsamiano and run in themed WebKitGTK windows. Only add the ones Wilson picks: some repos are unfinished, and private repos must not be named here, as this catalog is public.
  - Every window of AshlarOS must also fit when the tablet is upright (853 points wide), and beside another window then (426): put buttons in `wrapping_row()`, let texts wrap, and call `fill_when_upright(win)` (`/usr/local/lib/ashlar/upright.py`). Check with pictures of a hidden Wayfire that is turned with `wlr-randr --transform 90`.
  - Graphical Online Download Installer (`.AppImage`, `.flatpakref`, `.pkg.tar.zst`, `.tar.gz`): `/usr/local/bin/ashlar-pkg-install`
  - Built-in apps (LocalSend, Brave, Airborne, Brightguard, Ember OS, Files, Terminal, mpv, imv) can all be removed in the Store: `/usr/local/lib/ashlar/builtin_apps.py`. What was removed is listed in `/var/lib/ashlar/removed-apps`; Home, taskbar, Start and search hide it. `/usr/local/bin/foot` and `/usr/local/bin/thunar` open whatever terminal or file manager is left. Never put a removed app back unless asked.
  - Full Touch Settings Center + Night Eye Protection + Smooth Anti-Flicker Auto-Brightness + Graphical OS/App Updater: `/usr/local/bin/ashlar-settings` (`--look|--display|--audio|--wifi|--power|--security|--apps|--updates`), `/usr/local/bin/ashlar-nightlight`, `/usr/src/ashlar/rust/src/bin/ashlar-autobrightness.rs` → `/usr/local/bin/ashlar-autobrightness`
  - Surface Go 2 Studio Speaker PipeWire DSP: `/etc/pipewire/pipewire.conf.d/20-surface-go2-audio.conf`
  - Automatic AC/Battery Power Tuning (0 MB RAM): `/usr/local/sbin/ashlar-power`, `/etc/udev/rules.d/99-ashlar-power.rules`, `/etc/modprobe.d/99-ashlar-power.conf`
  - Policy-Stripped Brave (ads/Rewards/Leo/Wallet/News disabled; Sync & Passwords intact): `/etc/brave/policies/managed/ashlar-clean.json`, `/etc/brave/ashlar-flags.conf`, `/usr/local/bin/ashlar-browser`. Its colors come from `~/.config/gtk-3.0/gtk.css` (Brave's "Use GTK", set in `app_look.rs`; `--gtk-version=3` is needed for the glossy tab strip); its new tab page shows the theme's wallpaper (`new_tab_wallpaper` there)
  - KeyboardPOP (sole Wayland IME): `/usr/local/bin/keyboardpop`, `~/.config/keyboardpop/keyboardpop.conf`
  - Airborne On-Device Voice AI + Computer-Use MCP + Phone Web: `/usr/local/bin/airborne-voice`, `/usr/local/bin/ashlar-agents`; Rust: `/usr/src/ashlar/rust/src/bin/{airborne-mcp,airborne-web}.rs`, with what they share in `/usr/src/ashlar/rust/src/remote.rs`
    - Its screen: `airborne.rs`, `airborne.css` and `voice.rs` (microphone, voice, AIs) in `/usr/src/ashlar/rust/src/bin/ashlar-shell-host/`; what it knows (when somebody speaks, requests that need no AI, the prompt): `/usr/src/ashlar/rust/src/airborne.rs`. `/usr/local/bin/airborne-voice` opens it. It must never listen while the tablet is locked.
    - Speech recognition needs the Whisper model `ggml-tiny.en-q8_0.bin`: q5_1 takes 13 s and more per sentence without AVX. The microphone must not be above about 30 % (`wpctl`), or a quiet room is as loud as speech. It listens only after a tap unless Hands-free is on. Test it with a pretend `pw-record`, never by recording the room.
  - Brightguard & Ember OS Portrait Game Mode: `/usr/local/bin/ashlar-games`, `/usr/src/ashlar/rust/src/bin/ashlar-autorotate.rs` (Rust; how `wayfire.ini` is changed: `rotation.rs`), `/etc/udev/rules.d/60-ashlar-controllers.rules`

## Critical Surface Go 2 Hardware Guardrails
- **NO AVX / AVX2 binaries**: Surface Go 2 Pentium Gold 4425Y models lack AVX/AVX2. Never add CachyOS v3/v4 repos or compile native binaries without `-march=x86-64 -mno-avx -mno-avx2 -mno-fma -mno-bmi -mno-bmi2 -mno-lzcnt` (`/usr/src/ashlar/build-native.sh` enforces this automatically via `objdump`/`readelf`).
- **AshlarOS is moving to Rust** (Wilson's decision; plan: https://github.com/wilsonsamiano/ashlar-os/issues/7). The three small programs, the shell's host, Cascade 3D, Home, the taskbar, the side rail, the switcher, Start, search, Airborne's screen and the lock screen are done, so nothing that is always running needs Python anymore. The old screens in Python are deleted; tablets that cannot build the Rust ones keep the copies they have. Write new native programs in `/usr/src/ashlar/rust`, without outside crates where possible: every tablet compiles them during an update. The Wayfire plugins stay in C++ and the infrared light driver in C.
- **Idle RAM < 512 MB**: Keep background footprint lean (~288 MB idle with `wayfire` + `ashlar-shell` + native `ashlar-gestures`).
- **Keep `airborne-mcp` active** so visual feedback (`screen_capture`) works after every UI edit.

## Quick `ashlar-ctl` Commands
- `ashlar-ctl status` / `ashlar-ctl ram` / `ashlar-ctl screenshot /tmp/screen.png`
- `ashlar-ctl home|rail|switcher|cascade|desktop [open|close|toggle|enter|exit]`
- `ashlar-ctl snap <left|right|max> [target]` (direct Wayfire `$WAYFIRE_SOCKET` IPC)
- `ashlar-ctl reload [all|css|wayfire|shell|gestures|autorotate|prism-bar]`
- `ashlar-ctl rebuild` (recompiles `/usr/src/ashlar/*` safely for Pentium Gold 4425Y)
- `ashlar-ctl snapshot "<note>"` / `ashlar-ctl rollback`
- `ashlar-sync-repo "<commit summary>"` (saves `~/Downloads/ashlar-changes-*.txt`, syncs edits to `~/ashlar-os`, runs tests, commits, and pushes when GitHub login works). If it exits with an error, the commit is only local: publish the unpublished files to https://github.com/wilsonsamiano/ashlar-os before finishing.
- `ashlar-theme apply <crystal|obsidian|emerald|amethyst|ruby|slate> <day|night>`
- `ashlar-nightlight <on|auto|off> [kelvin]` / `sudo ashlar-power <battery|balanced|performance|auto>`
- `ashlar-store --add '<json>'` / `ashlar-store --updates` / `ashlar-settings --updates`
