"""Installed applications, as listed by Tile Home and the Start menu."""

from __future__ import annotations

import glob
import shlex
from pathlib import Path

APP_DIRS = (
    "/usr/share/applications",
    "/var/lib/flatpak/exports/share/applications",
    str(Path.home() / ".local/share/flatpak/exports/share/applications"),
    str(Path.home() / ".local/share/applications"),
)


def scan_desktop_apps() -> list[dict]:
    seen: dict[str, dict] = {}
    for d in APP_DIRS:
        for path in sorted(glob.glob(f"{d}/*.desktop")):
            name = exec_cmd = icon = ""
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
            seen[app_id] = {"id": app_id, "title": name, "icon": icon, "cmd": " ".join(shlex.quote(p) for p in parts)}
    return sorted(seen.values(), key=lambda x: x["title"].lower())
