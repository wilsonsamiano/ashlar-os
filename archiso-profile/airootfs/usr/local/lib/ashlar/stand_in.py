"""Opens the terminal, file manager or browser that is installed, when the one AshlarOS came with was removed.

    python3 stand_in.py foot|thunar|browser [arguments]
"""

import os
import shutil
import subprocess
import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio  # noqa: E402

TERMINALS = ("ghostty", "kitty", "alacritty", "wezterm", "konsole", "ptyxis", "xterm")
KINDS = {"foot": "terminal", "thunar": "file manager", "browser": "web browser"}
OWN = {"thunar": "thunar.desktop", "browser": "ashlar-brave.desktop"}
TYPES = {"thunar": "inode/directory", "browser": "x-scheme-handler/https"}


def main(kind: str, args: list[str]) -> int:
    if kind == "foot":
        for name in TERMINALS:
            if path := shutil.which(name):
                os.execv(path, [name, *args])
    else:
        places = [os.path.expanduser(a.removeprefix("--app=")) for a in args if not a.startswith("--") or a.startswith("--app=")]
        for app in Gio.AppInfo.get_all_for_type(TYPES[kind]):
            if app.get_id() != OWN[kind] and app.should_show():
                files = [Gio.File.new_for_commandline_arg(p).get_uri() for p in places]
                return 0 if app.launch_uris(files, None) else 1
    subprocess.run(["notify-send", "-t", "8000", f"No {KINDS[kind]} is installed",
                    "Pick one in the App Store."], check=False)
    os.execv("/usr/local/bin/ashlar-store", ["ashlar-store"])


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1], sys.argv[2:]))
