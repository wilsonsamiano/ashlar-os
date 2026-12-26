"""Give every app the theme's title bar instead of one of its own.

Most apps follow the theme by themselves, and `ashlar-decoration` puts its frame around those that don't.
Some of those would then show two rows of window buttons. The ones with a setting for it are told here to
leave theirs out. A choice someone made in the app itself is never changed.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

HOME = Path.home()

# What apps from Flathub need to look and behave like the others
FLATPAK_DEFAULTS = [
    "--filesystem=xdg-config/gtk-3.0:ro",
    "--filesystem=xdg-config/gtk-4.0:ro",
    "--socket=wayland",
    "--env=MOZ_ENABLE_WAYLAND=1",
    "--env=MOZ_USE_XINPUT2=1",
    # Firefox, LibreWolf, Zen, Thunderbird and the like: a normal title bar above the tabs
    "--env=MOZ_GTK_TITLEBAR_DECORATION=none",
    "--env=ELECTRON_OZONE_PLATFORM_HINT=auto",
    "--env=QT_QPA_PLATFORM=wayland;xcb",
    "--env=QT_WAYLAND_DISABLE_WINDOWDECORATION=1",
    # The Craft apps from ArtCraft Launcher: no window buttons of their own. GridCraft has a switch of its own.
    "--env=CRAFT_TITLEBAR=system",
    "--env=GRIDCRAFT_SYSTEM_TITLEBAR=1",
]

FLATPAK_APPS = HOME / ".local/share/flatpak/app"
OPT = HOME / ".local/opt"

# Browsers: the program, the folder with its profiles, and its setting for "Use system title bar and borders"
CHROMIUM = [
    (Path("/usr/bin/chromium"), HOME / ".config/chromium", ("browser", "custom_chrome_frame"), False),
    (Path("/opt/brave-bin"), HOME / ".config/BraveSoftware/Brave-Browser", ("browser", "custom_chrome_frame"), False),
    (FLATPAK_APPS / "com.vivaldi.Vivaldi", HOME / ".var/app/com.vivaldi.Vivaldi/config/vivaldi",
     ("vivaldi", "windows", "use_native_decoration"), True),
]

# Browsers that can take their colors from the GTK theme ("Use GTK" in their appearance settings)
GTK_COLORS = [root for program, root, *_ in CHROMIUM if program in (Path("/usr/bin/chromium"), Path("/opt/brave-bin"))]

# Brave's new tab page shows the wallpaper: the theme's tinted one, or the original Aurora
BRAVE = HOME / ".config/BraveSoftware/Brave-Browser"
WALLPAPERS = [HOME / ".config/ashlar/wallpaper.png", Path("/usr/share/ashlar/aurora.png")]
AURORA = "ashlar-aurora.png"

# VS Code and the editors made from it, and Obsidian: the program, its settings file, and the setting
NATIVE_FRAME = [
    (Path("/usr/bin/code"), HOME / ".config/Code - OSS/User/settings.json", "window.titleBarStyle"),
    (OPT / "cursor", HOME / ".config/Cursor/User/settings.json", "window.titleBarStyle"),
    (OPT / "kiro", HOME / ".config/Kiro/User/settings.json", "window.titleBarStyle"),
    (OPT / "antigravity-ide", HOME / ".config/Antigravity IDE/User/settings.json", "window.titleBarStyle"),
    (OPT / "devin-desktop", HOME / ".config/Devin/User/settings.json", "window.titleBarStyle"),
    (FLATPAK_APPS / "com.vscodium.codium", HOME / ".var/app/com.vscodium.codium/config/VSCodium/User/settings.json",
     "window.titleBarStyle"),
    (FLATPAK_APPS / "md.obsidian.Obsidian", HOME / ".var/app/md.obsidian.Obsidian/config/obsidian/obsidian.json", "frame"),
]

NOTECRAFT = "com.alientechsoftware.notecraft"  # keeps the choice in a TOML file


def _set_toml_default(path: Path, key: str, value: str) -> bool:
    """Add one text setting at the top of a TOML file, unless it is there already or the file can't be read."""
    try:
        text = path.read_text() if path.exists() else ""
        if key in tomllib.loads(text):
            return False
    except (OSError, ValueError):
        return False
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".ashlar")
    tmp.write_text(f"{key} = {json.dumps(value)}\n{text}")
    if path.exists():
        shutil.copymode(path, tmp)
    else:
        tmp.chmod(0o600)
    tmp.replace(path)
    return True


def _set_default(path: Path, keys: tuple[str, ...], value) -> bool:
    """Add one setting to a JSON file, unless it is there already or the file can't be read."""
    try:
        data = json.loads(path.read_text()) if path.exists() and path.stat().st_size else {}
    except (OSError, ValueError):
        return False
    here = data
    for key in keys[:-1]:
        here = here.setdefault(key, {}) if isinstance(here, dict) else None
    if not isinstance(here, dict) or keys[-1] in here:
        return False
    here[keys[-1]] = value
    _write_json(path, data, indent=2 if len(keys) == 1 else None)
    return True


def _write_json(path: Path, data, indent: int | None = None) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".ashlar")
    tmp.write_text(json.dumps(data, indent=indent))
    if path.exists():
        shutil.copymode(path, tmp)
    else:
        tmp.chmod(0o600)
    tmp.replace(path)


def _has_own_theme(path: Path) -> bool:
    """Whether a theme or color was picked in the browser."""
    try:
        data = json.loads(path.read_text())
        return bool(data.get("extensions", {}).get("theme", {}).get("id")
                    or data.get("browser", {}).get("theme", {}).get("user_color2"))
    except (OSError, ValueError, AttributeError):
        return False


def _new_tab_wallpaper(profile: Path) -> None:
    """Show the wallpaper on Brave's new tab page, unless a background was picked there. Keep its copy current."""
    prefs = profile / "Preferences"
    try:
        data = json.loads(prefs.read_text())
        page = data.setdefault("brave", {}).setdefault("new_tab_page", {})
        images = list(page.get("custom_background_image_list", []))
        source = next((w for w in WALLPAPERS if w.is_file()), None)
        if source is None or ("background" in page and AURORA not in images):
            return
        copy = profile / "sanitized_background_images" / AURORA
        if not copy.is_file() or copy.read_bytes() != source.read_bytes():
            copy.parent.mkdir(mode=0o700, exist_ok=True)
            tmp = copy.with_name(copy.name + ".ashlar")
            shutil.copyfile(source, tmp)
            tmp.replace(copy)
        if "background" not in page:
            page["custom_background_image_list"] = images if AURORA in images else [*images, AURORA]
            page["background"] = {"type": "custom_image", "random": False, "selected_value": AURORA}
            _write_json(prefs, data)
    except (OSError, ValueError, AttributeError, TypeError):
        return


def _is_running(profiles: Path) -> bool:
    """A browser writes its settings when it closes, over anything changed in the meantime."""
    try:
        pid = int(os.readlink(profiles / "SingletonLock").rpartition("-")[2])
    except (OSError, ValueError):
        return False
    # Inside Flatpak the number belongs to the sandbox, so it says nothing here: assume it is open.
    return ".var" in profiles.parts or Path(f"/proc/{pid}").exists()


def set_app_defaults() -> None:
    for program, root, keys, value in CHROMIUM:
        if program.exists() and not _is_running(root):
            for profile in {p.parent for p in root.glob("*/Preferences")} | {root / "Default"}:
                _set_default(profile / "Preferences", keys, value)
                if root in GTK_COLORS and not _has_own_theme(profile / "Preferences"):
                    _set_default(profile / "Preferences", ("extensions", "theme", "system_theme"), 1)
                if root == BRAVE:
                    _new_tab_wallpaper(profile)
    for program, settings, key in NATIVE_FRAME:
        if program.exists():
            _set_default(settings, (key,), "native")
    if (FLATPAK_APPS / NOTECRAFT).exists():
        _set_toml_default(HOME / f".var/app/{NOTECRAFT}/config/notecraft/settings.toml", "window_frame", "system")


def set_flatpak_defaults() -> None:
    if not shutil.which("flatpak"):
        return
    subprocess.run(["flatpak", "override", "--user", *FLATPAK_DEFAULTS],
                   check=False, timeout=20, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def prepare() -> None:
    for step in (set_flatpak_defaults, set_app_defaults):
        try:
            step()
        except (OSError, subprocess.SubprocessError):
            pass


if __name__ == "__main__":
    set_app_defaults() if sys.argv[1:] == ["apps"] else prepare()
