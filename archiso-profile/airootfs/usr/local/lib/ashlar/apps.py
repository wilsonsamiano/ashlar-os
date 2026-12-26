"""Installed applications & unified icon resolution across all Ashlar OS surfaces.

Provides one canonical icon per app across Start Menu, Tile Home, All Apps,
Prism Bar (Quick Launch & open window pills), Charms Side Rail, Switcher, and Cascade 3D:
- Publicly made apps use their own official icons (Papirus / hicolor / .desktop Icon=).
- Ashlar OS native apps use one consistent full-color Ashlar app icon everywhere.
"""

from __future__ import annotations

import glob
import shlex
import time
from pathlib import Path

import builtin_apps

APP_DIRS = (
    "/usr/share/applications",
    "/var/lib/flatpak/exports/share/applications",
    str(Path.home() / ".local/share/flatpak/exports/share/applications"),
    str(Path.home() / ".local/share/applications"),
)

ASHLAR_ICONS_DIR = Path("/usr/share/ashlar/icons")

# Canonical one-icon-per-app map (public apps -> official theme icon; Ashlar native apps -> Ashlar app icon)
CANONICAL_ICONS: dict[str, str] = {
    # Publicly made apps
    "brave": "brave",
    "ashlar-brave": "brave",
    "brave-browser": "brave",
    "files": "org.xfce.thunar",
    "thunar": "org.xfce.thunar",
    "org.xfce.thunar": "org.xfce.thunar",
    "terminal": "foot",
    "foot": "foot",
    "footclient": "foot",
    "foot-server": "foot",
    "localsend": "localsend",
    "localsend_app": "localsend",
    "org.localsend.localsend_app": "localsend",
    "youtube": "youtube",
    # Ashlar OS native apps & system tools
    "airborne": str(ASHLAR_ICONS_DIR / "app-airborne.svg"),
    "ashlar-airborne": str(ASHLAR_ICONS_DIR / "app-airborne.svg"),
    "airborne-voice": str(ASHLAR_ICONS_DIR / "app-airborne.svg"),
    "com.ashlar.airborne": str(ASHLAR_ICONS_DIR / "app-airborne.svg"),
    "settings": str(ASHLAR_ICONS_DIR / "app-settings.svg"),
    "ashlar-settings": str(ASHLAR_ICONS_DIR / "app-settings.svg"),
    "com.ashlar.settings": str(ASHLAR_ICONS_DIR / "app-settings.svg"),
    "store": str(ASHLAR_ICONS_DIR / "app-store.svg"),
    "ashlar-store": str(ASHLAR_ICONS_DIR / "app-store.svg"),
    "com.ashlar.store": str(ASHLAR_ICONS_DIR / "app-store.svg"),
    "brightguard": str(ASHLAR_ICONS_DIR / "brightguard-icon.png"),
    "ashlar-brightguard": str(ASHLAR_ICONS_DIR / "brightguard-icon.png"),
    "ember": str(ASHLAR_ICONS_DIR / "app-ember.svg"),
    "emberos": str(ASHLAR_ICONS_DIR / "app-ember.svg"),
    "ashlar-emberos": str(ASHLAR_ICONS_DIR / "app-ember.svg"),
    "ashlar-pkg-install": str(ASHLAR_ICONS_DIR / "app-pkg-install.svg"),
    "com.ashlar.pkginstall": str(ASHLAR_ICONS_DIR / "app-pkg-install.svg"),
    "desktop": str(ASHLAR_ICONS_DIR / "app-desktop.svg"),
    "__desktop__": str(ASHLAR_ICONS_DIR / "app-desktop.svg"),
    "blackout": str(ASHLAR_ICONS_DIR / "app-blackout.svg"),
    "ashlar-blackout": str(ASHLAR_ICONS_DIR / "app-blackout.svg"),
    "cascade": str(ASHLAR_ICONS_DIR / "app-cascade.svg"),
    "ashlar-cascade": str(ASHLAR_ICONS_DIR / "app-cascade.svg"),
    "com.ashlar.cascade": str(ASHLAR_ICONS_DIR / "app-cascade.svg"),
    "keyboard": str(ASHLAR_ICONS_DIR / "app-keyboard.svg"),
    "keyboardpop": str(ASHLAR_ICONS_DIR / "app-keyboard.svg"),
    "home": str(ASHLAR_ICONS_DIR / "ashlar-logo.svg"),
    "ashlar-home": str(ASHLAR_ICONS_DIR / "ashlar-logo.svg"),
    "ashlar": str(ASHLAR_ICONS_DIR / "ashlar-logo.svg"),
}

_DESKTOP_INDEX_CACHE: tuple[float, dict[str, str]] = (0.0, {})


def scan_desktop_apps() -> list[dict]:
    seen: dict[str, dict] = {}
    for d in APP_DIRS:
        for path in sorted(glob.glob(f"{d}/*.desktop")):
            name = exec_cmd = icon = wm_class = ""
            nodisplay = hidden = False
            try:
                in_entry = False
                for raw in Path(path).read_text(errors="replace").splitlines():
                    line = raw.strip()
                    if line.startswith("["):
                        in_entry = line == "[Desktop Entry]"
                        continue
                    if not in_entry or "=" not in line:
                        continue
                    k, v = line.split("=", 1)
                    if k == "Name" and not name:
                        name = v.strip()
                    elif k == "Exec" and not exec_cmd:
                        exec_cmd = v.strip()
                    elif k == "Icon" and not icon:
                        icon = v.strip()
                    elif k == "StartupWMClass" and not wm_class:
                        wm_class = v.strip()
                    elif k == "NoDisplay" and v.strip().lower() == "true":
                        nodisplay = True
                    elif k == "Hidden" and v.strip().lower() == "true":
                        hidden = True
            except OSError:
                continue
            if not name or not exec_cmd or nodisplay or hidden:
                continue
            try:
                # Drop %U-style field codes and Flatpak's @@u … @@ file-forwarding markers
                parts = [p for p in shlex.split(exec_cmd) if not p.startswith(("%", "@@"))]
            except ValueError:  # one malformed launcher must not empty the whole list
                continue
            if not parts:
                continue
            app_id = Path(path).stem.lower()
            resolved_icon = CANONICAL_ICONS.get(app_id, icon)
            seen[app_id] = {
                "id": app_id,
                "title": name,
                "icon": resolved_icon,
                "wm_class": wm_class,
                "cmd": " ".join(shlex.quote(p) for p in parts),
            }
    for app_id in builtin_apps.hidden_launchers():
        seen.pop(app_id, None)
    if "localsend" in seen:  # installed again from Flathub, which adds a launcher of its own
        seen.pop("org.localsend.localsend_app", None)
    return sorted(seen.values(), key=lambda x: x["title"].lower())


def _desktop_icon_index() -> dict[str, str]:
    global _DESKTOP_INDEX_CACHE
    now = time.monotonic()
    if now - _DESKTOP_INDEX_CACHE[0] < 10.0 and _DESKTOP_INDEX_CACHE[1]:
        return _DESKTOP_INDEX_CACHE[1]
    idx: dict[str, str] = {}
    for app in scan_desktop_apps():
        icon = app.get("icon") or ""
        if not icon:
            continue
        idx.setdefault(app["id"], icon)
        if app.get("wm_class"):
            idx.setdefault(app["wm_class"].lower(), icon)
        idx.setdefault(app["title"].lower(), icon)
        try:
            exe = Path(shlex.split(app["cmd"])[0]).name.lower()
            if exe and exe not in ("env", "flatpak", "sh", "bash", "python", "python3"):
                idx.setdefault(exe, icon)
        except (ValueError, IndexError):
            pass
    _DESKTOP_INDEX_CACHE = (now, idx)
    return idx


def icon_for_app(app_id: str = "", title: str = "", cmd: str = "") -> str:
    """Resolve the single unified icon (file path or freedesktop icon name) for an app or window."""
    aid = (app_id or "").strip().lower()
    ttl = (title or "").strip().lower()
    cmd_l = (cmd or "").strip().lower()

    # Check YouTube web app / window before generic Brave browser match
    if "youtube" in ttl or "youtube.com" in cmd_l or aid == "youtube":
        return CANONICAL_ICONS["youtube"]

    # Direct canonical keys
    for key in (aid, ttl):
        if key in CANONICAL_ICONS:
            return CANONICAL_ICONS[key]

    # Match against installed .desktop launchers (covers all publicly installed apps, Flatpaks, PWAs)
    idx = _desktop_icon_index()
    for key in (aid, ttl):
        if key and key in idx:
            return idx[key]
    if aid and "." in aid:
        tail = aid.rsplit(".", 1)[-1]
        if tail in CANONICAL_ICONS:
            return CANONICAL_ICONS[tail]
        if tail in idx:
            return idx[tail]
    if cmd_l:
        try:
            for tok in reversed(shlex.split(cmd_l)):
                if tok.startswith("-"):
                    continue
                base = Path(tok).name
                if base in CANONICAL_ICONS:
                    return CANONICAL_ICONS[base]
                if base in idx:
                    return idx[base]
        except ValueError:
            pass

    # Substring fallback for known apps / windows
    hay = f"{aid} {ttl}"
    for needle, icon in (
        ("brightguard", CANONICAL_ICONS["brightguard"]),
        ("ember", CANONICAL_ICONS["ember"]),
        ("localsend", CANONICAL_ICONS["localsend"]),
        ("airborne", CANONICAL_ICONS["airborne"]),
        ("ashlar settings", CANONICAL_ICONS["settings"]),
        ("ashlar-settings", CANONICAL_ICONS["settings"]),
        ("ashlar store", CANONICAL_ICONS["store"]),
        ("ashlar-store", CANONICAL_ICONS["store"]),
        ("thunar", CANONICAL_ICONS["thunar"]),
        ("brave", CANONICAL_ICONS["brave"]),
        ("foot", CANONICAL_ICONS["foot"]),
        ("keyboardpop", CANONICAL_ICONS["keyboardpop"]),
        ("desktop", CANONICAL_ICONS["desktop"]),
    ):
        if needle in hay:
            return icon

    if aid:
        return aid
    return "application-x-executable"


def _find_icon_file(name: str) -> str | None:
    """Locate an icon file when GTK's active icon theme doesn't index it directly."""
    p = Path(name)
    if p.is_absolute() and p.is_file():
        return str(p)
    for base in (ASHLAR_ICONS_DIR, Path("/usr/share/pixmaps")):
        for cand in (base / name, base / f"{name}.svg", base / f"{name}.png"):
            if cand.is_file():
                return str(cand)
    hicolor = Path.home() / ".local/share/icons/hicolor"
    if hicolor.is_dir():
        for sz in ("256x256", "128x128", "64x64", "48x48", "scalable"):
            for ext in ("png", "svg"):
                cand = hicolor / sz / "apps" / f"{name}.{ext}"
                if cand.is_file():
                    return str(cand)
    return None


def make_icon_widget(icon_spec: str, px: int, fallback_glyph: str = ""):
    """Build a GTK4 widget showing the unified icon at `px` pixels."""
    from gi.repository import Gdk, Gtk

    spec = (icon_spec or "").strip()
    if spec:
        p = Path(spec)
        if p.is_absolute() and p.is_file():
            img = Gtk.Image.new_from_file(str(p))
            img.set_pixel_size(px)
            return img

        disp = Gdk.Display.get_default()
        theme = Gtk.IconTheme.get_for_display(disp) if disp else None
        if theme is not None:
            stem = Path(spec).stem if spec.endswith((".png", ".svg", ".xpm")) else spec
            for cand in dict.fromkeys((spec, spec.lower(), stem, stem.lower())):
                if cand and theme.has_icon(cand):
                    img = Gtk.Image.new_from_icon_name(cand)
                    img.set_pixel_size(px)
                    return img

        found = _find_icon_file(spec)
        if found:
            img = Gtk.Image.new_from_file(found)
            img.set_pixel_size(px)
            return img

    if fallback_glyph:
        lbl = Gtk.Label(label=fallback_glyph)
        return lbl
    img = Gtk.Image.new_from_icon_name("application-x-executable")
    img.set_pixel_size(px)
    return img
