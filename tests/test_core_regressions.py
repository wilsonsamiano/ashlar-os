#!/usr/bin/env python3
"""Guards for bugs that shipped in v0.1.0-alpha.1. Needs no display and no Arch system."""

from __future__ import annotations

import importlib.util
import os
import re
import socket
import subprocess
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
PROFILE = ROOT / "archiso-profile"
AIROOTFS = PROFILE / "airootfs"
BIN = AIROOTFS / "usr/local/bin"


def load_shell_ipc():
    spec = importlib.util.spec_from_file_location("shell_ipc", AIROOTFS / "usr/local/lib/ashlar/shell_ipc.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class IsoPermissions(unittest.TestCase):
    """mkarchiso drops every mode bit that file_permissions does not list."""

    def setUp(self):
        out = subprocess.check_output(
            ["bash", "-c", f'declare -A file_permissions; source "{PROFILE}/profiledef.sh"; '
             'for k in "${!file_permissions[@]}"; do echo "$k ${file_permissions[$k]}"; done'], text=True)
        self.perms = dict(line.split(" ", 1) for line in out.splitlines())

    def test_downloaded_apps_stay_executable(self):
        for path in ("/opt/brave-bin/", "/opt/emberos/", "/opt/localsend/", "/usr/local/bin/brightguard"):
            self.assertEqual(self.perms.get(path), "0:0:0755", path)

    def test_every_shipped_script_is_executable(self):
        for d in ("usr/local/bin", "usr/local/sbin"):
            tracked = subprocess.check_output(["git", "ls-files", d], cwd=AIROOTFS, text=True).split()
            for f in tracked:
                self.assertEqual(self.perms.get(f"/{f}"), "0:0:0755", f)


class FaceUnlock(unittest.TestCase):
    def test_lock_looks_for_the_file_enroll_writes(self):
        self.assertIn('f"{user}.npy"', (BIN / "faceunlock").read_text())
        for name in ("ashlar-lock", "ashlar-settings", "ashlar-autostart"):
            self.assertIn("/etc/keyboardpop/face/ashlar.npy", (BIN / name).read_text(), name)


class ShellIpc(unittest.TestCase):
    def test_slow_daemon_does_not_trigger_a_second_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = f"{tmp}/s.sock"
            srv = socket.socket(socket.AF_UNIX)
            srv.bind(path)
            srv.listen(1)

            def slow():
                conn, _ = srv.accept()
                conn.recv(1024)
                time.sleep(0.5)
                conn.close()

            t = threading.Thread(target=slow)
            t.start()
            with mock.patch.dict(os.environ, {"ASHLAR_SHELL_SOCK": path}):
                self.assertTrue(load_shell_ipc().send_shell_cmd("rail", "toggle", timeout=0.1))
            t.join()
            srv.close()
            # Nobody listening: the caller must still fall back to opening it itself
            with mock.patch.dict(os.environ, {"ASHLAR_SHELL_SOCK": path}):
                self.assertFalse(load_shell_ipc().send_shell_cmd("rail", "toggle", timeout=0.1))

    def test_lock_state_ignores_stale_pid_files(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": tmp}):
            ipc = load_shell_ipc()
            self.assertFalse(ipc.screen_locked())
            (Path(tmp) / "ashlar-lock.pid").write_text(str(os.getpid()))
            self.assertTrue(ipc.screen_locked())
            (Path(tmp) / "ashlar-lock.pid").write_text("99999999")
            self.assertFalse(ipc.screen_locked())


class WayfireConfig(unittest.TestCase):
    def test_bindings_and_rules(self):
        ini = (AIROOTFS / "home/ashlar/.config/wayfire.ini").read_text()
        self.assertRegex(ini, r"(?m)^binding_home = <super>$")
        self.assertRegex(ini, r"(?m)^always_binding_power = KEY_POWER$")
        self.assertIsNone(re.search(r"(?m)^rule_.*set fullscreen", ini), "Wayfire has no such rule action")


if __name__ == "__main__":
    unittest.main()
