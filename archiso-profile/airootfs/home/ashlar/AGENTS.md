# Ashlar OS (Surface Go 2) — Agent Context

You are running on **Ashlar OS**, a lightweight (<512 MB idle RAM) Windows 8 touch-first Arch Linux OS for the **Microsoft Surface Go 2** (8 GB RAM, 128 GB SSD, `1920x1280` @ 1.5x scale, Intel UHD 615, `linux-surface` kernel + `iptsd`).

## Critical Hardware Rules
- **NO AVX / AVX2 binaries**: Surface Go 2 Pentium Gold 4425Y models lack AVX/AVX2. Never add CachyOS v3/v4 repos or compile with `-march=native` unless targeting baseline `x86-64`.
- **Idle RAM target**: Keep background services minimal (<512 MB idle). Prefer on-demand tools.

## Full OS Control (`ashlar-ctl`)
- `ashlar-ctl status` / `ashlar-ctl ram`
- `ashlar-ctl start [open|close|toggle|search]` (Static square tile Start Screen)
- `ashlar-ctl charms [open|close|toggle|devices]` (Windows 8 Right-Edge Charms)
- `ashlar-ctl switcher [open|close|toggle]` (Windows 8 Left-Edge App Switcher & Snap)
- `ashlar-ctl browser url <https://...>` (Policy-stripped Brave — ads/Rewards/Leo/Wallet/News disabled; passwords & sync intact)
- `ashlar-ctl youtube search "<query>"`
- `ashlar-ctl games launch brightguard --portrait` / `ashlar-ctl games launch ember --portrait`
- `ashlar-ctl gamemode enter|exit`
- `ashlar-ctl rotate [lock|unlock|rotate|set normal|90|180|270]`
- `ashlar-ctl blackout [on|off|toggle]` (Screen Off while audio continues)
- `ashlar-ctl lock` (Touch lock screen + Surface Go 2 IR Face Unlock)
- `ashlar-ctl volume set <0-100>` / `ashlar-ctl brightness set <5-100>`
- `ashlar-ctl screenshot /tmp/screen.png` / `click x y` / `type "..."` / `key alt+Tab`
- `ashlar-ctl update` (Unified Arch + Ashlar + Brave + Brightguard + Ember OS updater)
