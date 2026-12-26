"""Privilege helpers for Ashlar GUI tools.

Live ISO keeps passwordless sudo. Installed systems require a password, so
GUI actions fall back to pkexec and a graphical polkit prompt.
"""

from __future__ import annotations

import subprocess


def privileged_cmd(args: list[str]) -> list[str]:
    probe = subprocess.run(
        ["sudo", "-n", "true"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=False,
    )
    if probe.returncode == 0:
        return ["sudo", "-n", *args]
    return ["pkexec", *args]
