"""Network state for the shell surfaces. nmcli can block for seconds, so it only runs on a thread."""

from __future__ import annotations

import subprocess
import threading

OFFLINE = ("offline", "Not connected")


def query() -> tuple[str, str]:
    """(kind, label): kind is wifi, wired or offline."""
    try:
        out = subprocess.check_output(
            ["nmcli", "-t", "-f", "TYPE,STATE,CONNECTION", "device"],
            text=True, stderr=subprocess.DEVNULL, timeout=4,
        )
    except (subprocess.SubprocessError, OSError):
        return OFFLINE
    wired = None
    for line in out.splitlines():
        parts = line.split(":", 2)
        if len(parts) != 3 or not parts[1].startswith("connected"):
            continue
        if parts[0] == "wifi":
            return "wifi", parts[2].replace("\\:", ":")
        if parts[0] == "ethernet":
            wired = ("wired", "Wired network")
    return wired or OFFLINE


def query_async(callback) -> None:
    """Call callback(kind, label) on the GTK thread once the answer is in."""
    from gi.repository import GLib

    def worker():
        state = query()
        GLib.idle_add(lambda: (callback(*state), False)[1])

    threading.Thread(target=worker, daemon=True).start()


def icon_for(kind: str) -> str:
    return {
        "wifi": "network-wireless-signal-excellent-symbolic",
        "wired": "network-wired-symbolic",
    }.get(kind, "network-wireless-offline-symbolic")
