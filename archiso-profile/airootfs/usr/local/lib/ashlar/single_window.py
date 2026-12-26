"""One window per app: opening it again brings the existing window forward."""

from __future__ import annotations

import subprocess

import shell_ipc


def bring_forward(app_id: str) -> None:
    """Raise the app's window above other windows and out from behind Tile Home."""
    shell_ipc.send_shell_cmd("home", "close")
    subprocess.Popen(
        ["/usr/local/bin/ashlar-toplevel", "activate", app_id],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
