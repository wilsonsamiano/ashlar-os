#!/usr/bin/env python3
"""Sanity checks for the Settings Buy Me a Coffee support action."""

from __future__ import annotations

import ast
import unittest
from pathlib import Path

SETTINGS = Path(__file__).resolve().parents[1] / "archiso-profile/airootfs/usr/local/bin/ashlar-settings"


class SettingsSupportTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.src = SETTINGS.read_text(encoding="utf-8")
        cls.tree = ast.parse(cls.src)

    def test_bmc_url_is_https(self):
        self.assertIn('BMC_URL = "https://buymeacoffee.com/wilsonsamiano"', self.src)

    def test_support_section_and_open_helpers_exist(self):
        self.assertIn("About & Support", self.src)
        self.assertIn("Buy Me a Coffee", self.src)
        names = {node.name for node in ast.walk(self.tree) if isinstance(node, ast.FunctionDef)}
        self.assertIn("open_url", names)
        self.assertIn("copy_text", names)
        self.assertIn("ashlar-browser", self.src)
        self.assertIn("xdg-open", self.src)

    def test_cli_support_opens_system_tab(self):
        self.assertIn('("updates", "update", "about", "support")', self.src)


if __name__ == "__main__":
    unittest.main()
