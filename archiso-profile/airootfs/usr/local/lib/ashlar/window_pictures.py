"""Pictures of open windows for Cascade 3D and the left-edge switcher, and a small Wayfire IPC client.

The pictures come from the ashlar-glass-anim Wayfire plugin. Without it (or without a compositor)
every call returns None, and the callers show the app's icon and name instead.
"""

from __future__ import annotations

import json
import os
import socket
import struct
from pathlib import Path

TIMEOUT = 0.4  # seconds; the shell must never hang on the compositor


class Wayfire:
    def __init__(self):
        self.sock: socket.socket | None = None

    def call(self, method: str, **data) -> dict | None:
        """The reply to one IPC call, or None if it failed."""
        path = os.environ.get("WAYFIRE_SOCKET")
        if not path:
            return None
        try:
            if self.sock is None:
                self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                self.sock.settimeout(TIMEOUT)
                self.sock.connect(path)
            req = json.dumps({"method": method, "data": data}).encode()
            self.sock.sendall(struct.pack("<I", len(req)) + req)
            (size,) = struct.unpack("<I", self._read(4))
            reply = json.loads(self._read(size))
        except (OSError, ValueError, struct.error):
            self.close()  # a late reply must not be taken for the next one
            return None
        return None if isinstance(reply, dict) and "error" in reply else reply

    def _read(self, size: int) -> bytes:
        buf = b""
        while len(buf) < size:
            chunk = self.sock.recv(size - len(buf))
            if not chunk:
                raise OSError("Wayfire closed the connection")
            buf += chunk
        return buf

    def close(self):
        if self.sock is not None:
            self.sock.close()
            self.sock = None


def match_views(windows: list[dict], views: list[dict]) -> dict:
    """Map each window id from `ashlar-toplevel list` to the Wayfire view it stands for.

    The two lists number windows differently, so pair them by app and title. Windows that
    share both are paired in the order they were opened, which both lists follow.
    """
    pool: dict[tuple[str, str], list[int]] = {}
    for v in sorted(views, key=lambda v: v.get("id", 0)):
        if v.get("role") == "toplevel" and v.get("mapped", True):
            pool.setdefault((v.get("app-id", ""), v.get("title", "")), []).append(v["id"])
    out = {}
    for w in windows:
        ids = pool.get((w.get("app_id", ""), w.get("title", "")))
        if ids:
            out[w["id"]] = ids.pop(0)
    return out


def sized(picture, width: int, height: int):
    """The Gtk.Picture in a frame of exactly this size; on its own it asks for the size of its image."""
    from gi.repository import Gtk

    space = Gtk.Box()
    space.set_size_request(width, height)
    frame = Gtk.Overlay(child=space)
    frame.add_overlay(picture)
    frame.set_overflow(Gtk.Overflow.HIDDEN)
    return frame


class WindowPictures:
    """Takes pictures of a fixed set of windows, as often as the caller asks for them."""

    def __init__(self, windows: list[dict], width: int, height: int):
        self.wayfire = Wayfire()
        self.width, self.height = width, height
        runtime = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
        self.file = Path(runtime) / f"ashlar-window-picture-{os.getpid()}-{id(self)}"
        self.views = match_views(windows, self.wayfire.call("window-rules/list-views") or [])

    def take(self, window_id) -> tuple[int, int, bytes] | None:
        """(width, height, premultiplied RGBA pixels) of the window as it looks right now."""
        view = self.views.get(window_id)
        if view is None:
            return None
        reply = self.wayfire.call(
            "ashlar/window-picture", id=view, path=str(self.file), width=self.width, height=self.height)
        if not reply:
            return None
        try:
            pixels = self.file.read_bytes()
        except OSError:
            return None
        w, h = int(reply["width"]), int(reply["height"])
        return (w, h, pixels) if len(pixels) == w * h * 4 else None

    def texture(self, window_id):
        """The same picture as a Gdk.Texture, or None."""
        from gi.repository import Gdk, GLib

        pic = self.take(window_id)
        if pic is None:
            return None
        w, h, pixels = pic
        return Gdk.MemoryTexture.new(w, h, Gdk.MemoryFormat.R8G8B8A8_PREMULTIPLIED, GLib.Bytes.new(pixels), w * 4)

    def close(self):
        self.wayfire.close()
        self.file.unlink(missing_ok=True)
