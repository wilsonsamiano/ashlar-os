"""The apps AshlarOS comes with that are not Arch packages, so that the App Store can remove them and get them back.

An AshlarOS update brings the launchers of these apps back, so a removed app is also written down in a list.
Home, the taskbar, Start and search leave out what is on it.

    python3 builtin_apps.py install|remove <id>
"""

from __future__ import annotations

import os
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

HOME = Path(os.environ.get("HOME") or Path.home())
REMOVED_FILE = Path("/var/lib/ashlar/removed-apps")  # one id per line, written by ashlar-updater
UPDATER = ("sudo", "/usr/local/sbin/ashlar-updater")
LOCALSEND = "org.localsend.localsend_app"

# "launchers": .desktop files. "programs": what a tile or a taskbar button of the app starts.
APPS = {
    "localsend": {"launchers": ("localsend",), "programs": ("localsend",)},
    "brave": {"launchers": ("ashlar-brave",), "programs": ("ashlar-browser",)},
    "airborne": {"launchers": ("ashlar-airborne",), "programs": ("airborne-voice",)},
    "brightguard": {"launchers": ("ashlar-brightguard",), "programs": ("ashlar-games launch brightguard",)},
    "ember": {"launchers": ("ashlar-emberos",), "programs": ("ashlar-games launch ember",)},
}

STORE_ITEMS = [
    {"id": "localsend", "name": "LocalSend", "category": "Essentials", "backend": "builtin", "pkg": "localsend",
     "desc": "Share files over Wi-Fi with iPhone, Android and PC", "cmd": "/usr/local/bin/localsend",
     "glyph": "📡", "color": "#00697a", "icon_name": "localsend"},
    {"id": "brave", "name": "Brave", "category": "Essentials", "backend": "builtin", "pkg": "brave",
     "desc": "Web browser with ad blocking and a password manager", "cmd": "/usr/local/bin/ashlar-browser",
     "glyph": "🌐", "color": "#1f2937", "icon_name": "brave"},
    {"id": "files", "name": "Files", "category": "Essentials", "backend": "pacman", "pkg": "thunar",
     "desc": "File manager (Thunar)", "cmd": "thunar",
     "glyph": "📁", "color": "#1e6091", "icon_name": "org.xfce.thunar"},
    {"id": "terminal", "name": "Terminal", "category": "Essentials", "backend": "pacman", "pkg": "foot",
     "desc": "Light terminal (Foot)", "cmd": "foot",
     "glyph": "❯_", "color": "#1d1d1d", "icon_name": "foot"},
    {"id": "airborne", "name": "Airborne", "category": "AI Apps", "backend": "builtin", "pkg": "airborne",
     "desc": "Voice assistant that uses your own AI subscriptions", "cmd": "/usr/local/bin/airborne-voice open",
     "glyph": "🎙", "color": "#603cba", "icon_name": "/usr/share/ashlar/icons/app-airborne.svg"},
    {"id": "brightguard", "name": "Brightguard", "category": "Gaming", "backend": "builtin", "pkg": "brightguard",
     "desc": "2D role-playing game, in portrait", "cmd": "/usr/local/bin/ashlar-games launch brightguard --portrait",
     "glyph": "⚔", "color": "#1a2232", "icon_name": "/usr/share/ashlar/icons/brightguard-icon.png"},
    {"id": "emberos", "name": "Ember OS", "category": "Gaming", "backend": "builtin", "pkg": "ember",
     "desc": "Launcher for retro games, in portrait", "cmd": "/usr/local/bin/ashlar-games launch ember --portrait",
     "glyph": "🎮", "color": "#c84020", "icon_name": "/usr/share/ashlar/icons/app-ember.svg"},
    {"id": "mpv", "name": "mpv", "category": "Media", "backend": "pacman", "pkg": "mpv",
     "desc": "Light video and music player", "cmd": "mpv --player-operation-mode=pseudo-gui",
     "glyph": "🎬", "color": "#4a154b", "icon_name": "mpv"},
    {"id": "imv", "name": "imv", "category": "Media", "backend": "pacman", "pkg": "imv",
     "desc": "Light picture viewer", "cmd": "imv",
     "glyph": "🖼", "color": "#0f766e", "icon_name": "image-viewer"},
]


def removed() -> set[str]:
    try:
        return set(REMOVED_FILE.read_text().split())
    except OSError:
        return set()


def hidden_launchers() -> set[str]:
    return {launcher for app_id in removed() & APPS.keys() for launcher in APPS[app_id]["launchers"]}


def launchable(cmd: str) -> bool:
    """False if the app a tile or taskbar button starts has been removed. In doubt, True."""
    try:
        words = shlex.split(cmd)
    except ValueError:
        return True
    if len(words) > 2 and words[0].endswith("ashlar-desktop") and words[1] in ("enter", "tile"):
        words = words[2:]
    if not words:
        return True
    words[0] = os.path.basename(words[0])
    for app_id in removed() & APPS.keys():
        for program in APPS[app_id]["programs"]:
            start = program.split()
            # A website with its own tile, like YouTube, still opens in another browser.
            if words[:len(start)] == start and not any(w.startswith("--app=") for w in words):
                return False
    if words[0] in ("foot", "thunar"):  # /usr/local/bin has stand-ins with these names
        return Path("/usr/bin", words[0]).exists()
    return True


def _flatpak_installed(name: str) -> bool:
    return bool(shutil.which("flatpak")) and subprocess.run(["flatpak", "info", name], capture_output=True).returncode == 0


def installed(app_id: str) -> bool:
    if app_id not in APPS or app_id in removed():
        return False
    if app_id == "localsend":
        return Path("/opt/localsend/localsend_app").exists() or _flatpak_installed(LOCALSEND)
    if app_id == "brave":
        return any(Path(p).exists() for p in ("/opt/brave-bin/brave", "/usr/bin/brave", "/usr/bin/brave-browser"))
    return True  # the games download themselves when they are first opened


def install(app_id: str) -> None:
    if app_id == "localsend" and not Path("/opt/localsend/localsend_app").exists():
        subprocess.run(["flatpak", "install", "--user", "-y", "flathub", LOCALSEND], check=True)
    elif app_id == "brave":
        subprocess.run([*UPDATER, "brave"], check=True)
    elif app_id == "airborne":
        subprocess.run(["/usr/local/bin/ashlar-agents", "setup-voice"], check=True)
    elif app_id in ("brightguard", "ember"):
        subprocess.run(["/usr/local/bin/ashlar-games", "update", app_id], check=True)
    subprocess.run([*UPDATER, "restore-app", app_id], check=True)


def remove(app_id: str) -> None:
    """Saved games, Brave's profile and AI sign-ins stay, for when the app is installed again."""
    subprocess.run([*UPDATER, "remove-app", app_id], check=True)
    if app_id == "localsend" and _flatpak_installed(LOCALSEND):
        subprocess.run(["flatpak", "uninstall", "--user", "-y", LOCALSEND], check=True)
    elif app_id == "airborne":
        subprocess.run(["/usr/local/bin/airborne-voice", "close"], check=False)
        subprocess.run(["/usr/local/bin/ashlar-agents", "stop-web"], check=False)
        shutil.rmtree(HOME / ".local/share/airborne", ignore_errors=True)  # the voice engine, about 150 MB
    elif app_id == "brightguard":
        for name in ("brightguard", "brightguard.build"):
            (HOME / ".local/share/ashlar-games" / name).unlink(missing_ok=True)
    elif app_id == "ember":
        shutil.rmtree(HOME / ".local/share/ashlar-games/emberos", ignore_errors=True)


def main(argv: list[str]) -> int:
    if len(argv) != 2 or argv[0] not in ("install", "remove") or argv[1] not in APPS:
        print(f"Usage: builtin_apps.py install|remove <{'|'.join(APPS)}>", file=sys.stderr)
        return 1
    try:
        (install if argv[0] == "install" else remove)(argv[1])
    except subprocess.CalledProcessError:  # it has said why
        return 1
    except OSError as exc:
        print(exc, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
