#!/usr/bin/env python3
"""Sanity checks for the Ashlar OS Plymouth boot splash wiring."""

from __future__ import annotations

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROFILE = ROOT / "archiso-profile"
AIROOTFS = PROFILE / "airootfs"
THEME = AIROOTFS / "usr/share/plymouth/themes/ashlar"


class BootSplashTests(unittest.TestCase):
    def test_plymouth_is_an_iso_package(self):
        packages = (PROFILE / "packages.x86_64").read_text(encoding="utf-8").splitlines()
        self.assertIn("plymouth", packages)

    def test_live_initramfs_loads_the_graphics_then_plymouth(self):
        conf = (AIROOTFS / "etc/mkinitcpio.conf.d/archiso.conf").read_text(encoding="utf-8")
        self.assertIn("i915", conf)
        hooks = next(line for line in conf.splitlines() if line.startswith("HOOKS="))
        self.assertRegex(hooks, r"\bplymouth\b.*\barchiso\b")
        # By name, as the hook kms would pack the firmware of every NVIDIA chip
        self.assertNotRegex(hooks, r"\bkms\b")
        self.assertRegex(conf, r"MODULES=\(i915 .*amdgpu")

    def test_live_kernel_cmdline_enables_quiet_splash(self):
        entry = (PROFILE / "efiboot/loader/entries/01-ashlar.conf").read_text(encoding="utf-8")
        options = next(line for line in entry.splitlines() if line.startswith("options"))
        for token in ("quiet", "splash", "loglevel=3", "vt.global_cursor_default=0"):
            self.assertIn(token, options)

    def test_debug_boot_stays_verbose(self):
        entry = (PROFILE / "efiboot/loader/entries/02-ashlar-debug.conf").read_text(encoding="utf-8")
        options = next(line for line in entry.splitlines() if line.startswith("options"))
        self.assertNotIn("splash", options)
        self.assertNotIn("quiet", options)

    def test_installed_system_keeps_plymouth_handoff(self):
        backend = (AIROOTFS / "usr/local/sbin/ashlar-install-backend").read_text(encoding="utf-8")
        self.assertRegex(
            backend,
            r"HOOKS=\(base systemd autodetect microcode modconf kms plymouth ",
        )
        self.assertIn("quiet splash loglevel=3", backend)

    def test_theme_is_configured_and_tiny(self):
        conf = (AIROOTFS / "etc/plymouth/plymouthd.conf").read_text(encoding="utf-8")
        self.assertIn("Theme=ashlar", conf)
        self.assertIn("ShowDelay=0", conf)

        plymouth = (THEME / "ashlar.plymouth").read_text(encoding="utf-8")
        self.assertIn("ModuleName=script", plymouth)
        script = (THEME / "ashlar.script").read_text(encoding="utf-8")
        self.assertIn("Plymouth.SetDisplayPasswordFunction", script)  # or nobody sees that the recovery key is wanted
        self.assertIn("Plymouth.SetRefreshFunction", script)

        total = 0
        for name in ("stone-1.png", "stone-2.png", "stone-3.png", "stone-4.png", "wordmark.png", "track.png", "light.png", "dot.png",
                     "ashlar.plymouth", "ashlar.script"):
            path = THEME / name
            self.assertTrue(path.is_file(), name)
            if name.endswith(".png"):
                self.assertIn(name, script)
            total += path.stat().st_size
        self.assertLess(total, 32 * 1024)

    def test_greetd_is_the_display_manager(self):
        alias = AIROOTFS / "etc/systemd/system/display-manager.service"
        self.assertTrue(alias.is_symlink())
        self.assertEqual(alias.readlink().as_posix(), "/usr/lib/systemd/system/greetd.service")
        greetd = (AIROOTFS / "etc/greetd/config.toml").read_text(encoding="utf-8")
        self.assertIn("/usr/local/bin/ashlar-session", greetd)

    def test_plymouth_start_survives_initramfs_handoff(self):
        drop_in = (
            AIROOTFS / "etc/systemd/system/plymouth-start.service.d/ashlar.conf"
        ).read_text(encoding="utf-8")
        self.assertIn("ExecStart=-/usr/bin/plymouthd", drop_in)


class NoFailuresAtTheStart(unittest.TestCase):
    UNITS = ("systemd-tpm2-setup-early", "systemd-pcrproduct", "systemd-pcrlogin@")

    def test_measurements_that_nothing_uses_stay_off(self):
        for unit in self.UNITS:
            file = AIROOTFS / f"etc/systemd/system/{unit}.service.d/ashlar.conf"
            self.assertFalse(file.is_symlink())
            self.assertIn("\n[Unit]\nConditionKernelCommandLine=ashlar.nvpcr\n", file.read_text(encoding="utf-8"))

    def test_an_update_puts_them_into_the_start_up_image(self):
        script = (AIROOTFS / "usr/local/sbin/ashlar-self-update").read_text(encoding="utf-8")
        pattern = re.search(r"grep -qE '(.*?)' \"\$STATE/last-update.log\"; then\n.*start-up image", script)[1]
        for unit in self.UNITS:
            self.assertRegex(f">f+++++++++ etc/systemd/system/{unit}.service.d/ashlar.conf", pattern)
        self.assertNotRegex(">f+++++++++ etc/systemd/system/tailscaled.service.d/ashlar.conf", pattern)


if __name__ == "__main__":
    unittest.main()
