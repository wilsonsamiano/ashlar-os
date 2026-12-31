"""The versions for other devices: what is added to the one for the Surface Go 2 (build.sh --device)."""
import os
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROFILE = ROOT / "archiso-profile"
AIROOTFS = PROFILE / "airootfs"


class Devices(unittest.TestCase):
    def test_every_device_is_complete(self):
        for device in (PROFILE / "devices").iterdir():
            packages = [line for line in (device / "packages").read_text().splitlines() if line and line[0] != "#"]
            common = (PROFILE / "packages.x86_64").read_text().split()
            self.assertTrue(packages and not set(packages) & set(common), device)
            name = (device / "airootfs/etc/hostname").read_text().strip()
            self.assertIn(name, (device / "airootfs/etc/hosts").read_text())
        reader = PROFILE / "devices/elitebook/airootfs/etc/systemd/system/sockets.target.wants/pcscd.socket"
        self.assertEqual(os.readlink(reader), "/usr/lib/systemd/system/pcscd.socket")

    def test_an_unknown_device_is_refused(self):
        done = subprocess.run(["bash", ROOT / "build.sh", "--device", "toaster"], capture_output=True, text=True)
        self.assertEqual(done.returncode, 1)
        self.assertIn("There is no archiso-profile/devices/toaster", done.stderr)

    def test_what_is_only_for_the_surface_asks_first(self):
        surface = '/sys/class/dmi/id/product_name 2>/dev/null)" == "Surface Go 2"'
        for file in ("usr/local/bin/ashlar-autostart", "usr/local/sbin/ashlar-irled-setup"):
            self.assertIn(surface, (AIROOTFS / file).read_text())


if __name__ == "__main__":
    unittest.main()
