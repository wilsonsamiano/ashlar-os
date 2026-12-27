"""Shared lightweight IPC & live-CSS helper for Ashlar OS GTK4 shell surfaces.

Intentionally imports ZERO GTK/GI modules at module load time so CLI invocations
can talk to the warm `ashlar-shell` daemon in < 5 ms without paying Python/GTK4
cold-start cost.
"""

from __future__ import annotations

import json
import os
import socket
import time
from pathlib import Path

RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
SHELL_SOCK = RUNTIME / "ashlar-shell.sock"
THEME_CSS_PATH = Path.home() / ".config/ashlar/theme.css"
USER_CSS_PATH = Path.home() / ".config/ashlar/shell.css"

_USER_CSS_PROVIDER = None
_USER_CSS_MTIME: float = -1.0


def screen_locked() -> bool:
    """True while ashlar-lock is running (stale pid files do not count)."""
    return _pid_alive("ashlar-lock.pid")


def _pid_alive(name: str) -> bool:
    try:
        os.kill(int((RUNTIME / name).read_text().strip()), 0)
        return True
    except (ValueError, OSError):
        return False


def _wait_for_shell(sock_path: str, limit: float = 20.0) -> bool:
    """The shell takes several seconds to start from a USB stick. Wait for it while its process
    is alive: opening the surface standalone instead left a second taskbar or Tile Home behind."""
    deadline = time.monotonic() + limit
    while not os.path.exists(sock_path):
        if not _pid_alive("ashlar-shell.pid") or time.monotonic() > deadline:
            return False
        time.sleep(0.1)
    return True


def send_shell_cmd(surface: str, action: str, *args: str, timeout: float = 0.5) -> bool:
    """Send a command to the warm ashlar-shell daemon. Returns True if handled."""
    sock_path = os.environ.get("ASHLAR_SHELL_SOCK") or str(SHELL_SOCK)
    if not _wait_for_shell(sock_path):
        return False
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(timeout)
    sent = False
    try:
        s.connect(sock_path)
        payload = json.dumps({"surface": surface, "action": action, "args": list(args)}) + "\n"
        s.sendall(payload.encode("utf-8"))
        sent = True
        resp = b""
        while b"\n" not in resp and len(resp) < 256:
            chunk = s.recv(128)
            if not chunk:
                break
            resp += chunk
        return resp.strip().startswith(b"ok")
    except TimeoutError:
        # The daemon has the command and is only slow. Falling back to a second
        # standalone process here would open the same surface twice.
        return sent
    except OSError:
        return False
    finally:
        s.close()


# Only for the old lock screen in Python (ashlar-lock-old), on tablets that could not build the one in Rust.
# Without this function it would not start there, and nobody could get in.
def apply_user_css(force: bool = False) -> bool:
    """Load or live-reload theme.css (written by ashlar-theme) and shell.css (yours) at STYLE_PROVIDER_PRIORITY_USER."""
    global _USER_CSS_PROVIDER, _USER_CSS_MTIME
    css_path = Path(os.environ.get("ASHLAR_USER_CSS") or str(USER_CSS_PATH))
    sources = [p for p in (THEME_CSS_PATH, css_path) if p.exists()]
    if not sources:
        return False
    try:
        mtime = max(p.stat().st_mtime for p in sources)
    except OSError:
        return False
    if not force and _USER_CSS_PROVIDER is not None and mtime == _USER_CSS_MTIME:
        return True

    from gi.repository import Gdk, Gtk

    display = Gdk.Display.get_default()
    if display is None:
        return False

    try:
        data = b"\n".join(p.read_bytes() for p in sources)
    except OSError:
        return False

    if _USER_CSS_PROVIDER is None:
        _USER_CSS_PROVIDER = Gtk.CssProvider()
        Gtk.StyleContext.add_provider_for_display(
            display,
            _USER_CSS_PROVIDER,
            Gtk.STYLE_PROVIDER_PRIORITY_USER,
        )
    try:
        _USER_CSS_PROVIDER.load_from_data(data)
        _USER_CSS_MTIME = mtime
        return True
    except Exception:
        return False
