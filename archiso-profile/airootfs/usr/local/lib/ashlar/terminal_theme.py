"""Day Mode for the terminal and the AI apps in it (agy, Claude Code, Grok).

`/usr/local/bin/foot` opens each window in the current mode. This brings the apps' own settings along, and switches
the windows that are open already.
"""

from __future__ import annotations

import json
import os
import signal
import sys
import tomllib
from pathlib import Path

sys.path.insert(0, "/usr/local/lib/ashlar")
from app_frames import _write_json  # noqa: E402

HOME = Path.home()
SETTINGS = HOME / ".config/ashlar/settings.json"
# The settings file, and the key with the name of a theme that has a light and a dark version
APPS = [
    (HOME / ".gemini/antigravity-cli/settings.json", "colorScheme"),
    (HOME / ".claude/settings.json", "theme"),
]
GROK = HOME / ".grok/config.toml"
FOLLOW = {"bash", "sh", "zsh", "fish", "dash", "grok", "grok-linux-x86_"}  # shells, and Grok, which follows day and night by itself
PAIRS = {"", "daltonized", "ansi", "colorblind-friendly", "solarized"}  # themes that have both versions


def twin(name: str, mode: str) -> str:
    """The same theme for the other mode ("dark-daltonized" and "light-daltonized"). Others stay as they are."""
    old, new = ("dark", "light") if mode == "day" else ("light", "dark")
    for theme in PAIRS:
        for form in ("{1}", "{1}-{0}", "{0} {1}"):
            if name == form.format(theme, old) and (theme or form == "{1}"):
                return form.format(theme, new)
    return name


def set_apps(mode: str) -> None:
    for path, key in APPS:
        try:
            data = json.loads(path.read_text())
            name = data.get(key)
            if isinstance(name, str) and twin(name, mode) != name:
                data[key] = twin(name, mode)
                _write_json(path.resolve(), data, indent=2)
        except (OSError, ValueError, AttributeError):
            pass
    try:  # Grok can follow the terminal by itself
        text = GROK.read_text()
        ui = tomllib.loads(text).get("ui")
        if ui is None:
            GROK.write_text(text.rstrip("\n") + '\n\n[ui]\ntheme = "auto"\n')
        elif "theme" not in ui and text.count("\n[ui]\n") == 1:
            GROK.write_text(text.replace("\n[ui]\n", '\n[ui]\ntheme = "auto"\n'))
    except (OSError, ValueError):
        pass


def _processes() -> dict[int, tuple[str, int]]:
    found = {}
    for stat in Path("/proc").glob("[0-9]*/stat"):
        try:
            head, _, rest = stat.read_text().rpartition(")")
            if stat.stat().st_uid == os.getuid():
                found[int(stat.parent.name)] = (head.partition("(")[2], int(rest.split()[1]))
        except (OSError, ValueError, IndexError):
            pass
    return found


def switchable(processes: dict[int, tuple[str, int]]) -> list[int]:
    """Terminals whose content can switch. Other apps keep the colors they started with, unreadable on the other background."""
    def inside(pid: int) -> list[int]:
        children = [p for p, (_, parent) in processes.items() if parent == pid]
        return children + [p for child in children for p in inside(child)]

    return [pid for pid, (name, _) in processes.items()
            if name == "foot" and all(processes[p][0] in FOLLOW for p in inside(pid))]


def switch(mode: str) -> None:
    set_apps(mode)
    if not os.environ.get("WAYLAND_DISPLAY"):
        return
    for pid in switchable(_processes()):
        try:
            os.kill(pid, signal.SIGUSR2 if mode == "day" else signal.SIGUSR1)
        except OSError:
            pass


if __name__ == "__main__":
    set_apps("day" if sys.argv[1:] == ["day"] else "night")
