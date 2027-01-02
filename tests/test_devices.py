"""The versions for other devices: what is added to the one for the Surface Go 2 (build.sh --device)."""
import os
import subprocess
import tempfile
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


class AnyComputer(unittest.TestCase):
    """The ISO is for any PC with UEFI, not only for the Surface."""

    def backend(self, command):
        script = AIROOTFS / "usr/local/sbin/ashlar-install-backend"
        return subprocess.run(["bash", "-c", f'source "{script}"; {command}'], capture_output=True, text=True, check=True).stdout

    def test_drivers_of_every_maker(self):
        packages = (PROFILE / "packages.x86_64").read_text().split("\n")
        for name in ("linux-firmware", "amd-ucode", "intel-ucode", "vulkan-radeon"):
            self.assertIn(name, packages)
        for file in ("usr/local/bin/ashlar-session", "etc/profile.d/ashlar-agents.sh"):
            self.assertNotIn("LIBVA_DRIVER_NAME", (AIROOTFS / file).read_text())

    def test_every_installation_has_a_name_of_its_own(self):
        self.assertEqual(self.backend('computer_name "Surface Go 2"').strip(), "ashlar-go2")
        self.assertEqual(self.backend('computer_name "HP EliteBook x360 1030 G2"').strip(), "ashlar-elitebook")
        self.assertEqual(self.backend('computer_name "XPS 15 9560"').strip(), "ashlar-xps")
        names = {self.backend('computer_name "ThinkPad X1 Carbon"').strip() for _ in range(4)}
        self.assertGreater(len(names), 1)
        for name in names:
            self.assertRegex(name, r"^ashlar-[0-9a-f]{4}$")
        with tempfile.TemporaryDirectory() as root:
            os.mkdir(f"{root}/etc")
            self.backend(f'name_computer "{root}"')
            name = Path(root, "etc/hostname").read_text().strip()
            self.assertIn(f"127.0.1.1\t{name}.localdomain\t{name}\n", Path(root, "etc/hosts").read_text())

    def test_power_saver_scales_cpu_and_protects_nvidia_and_ath10k(self):
        power = AIROOTFS / "usr/local/sbin/ashlar-power"
        subprocess.run(["bash", str(power), "self-test"], check=True)
        source = power.read_text()
        helpers = source[source.index("pci_driver() {"):source.index("apply_battery_savings() {")]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("i915", "nvidia", "iwlwifi", "ath10k_pci"):
                (root / "drivers" / name).mkdir(parents=True)
            for dev, drv in (("pci_intel", "i915"), ("pci_nv", "nvidia"), ("pci_none", None)):
                (root / dev).mkdir()
                if drv:
                    os.symlink(root / "drivers" / drv, root / dev / "driver")
            for nic, drv in (("wlp_intel", "iwlwifi"), ("wlp_killer", "ath10k_pci")):
                (root / nic / "device").mkdir(parents=True)
                os.symlink(root / "drivers" / drv, root / nic / "device/driver")

            def check(expr: str) -> bool:
                return subprocess.run(["bash", "-c", f"{helpers}\n{expr}"]).returncode == 0

            self.assertTrue(check(f'should_autosuspend_pci "{root}/pci_intel"'))
            self.assertTrue(check(f'should_autosuspend_pci "{root}/pci_none"'))
            self.assertFalse(check(f'should_autosuspend_pci "{root}/pci_nv"'))
            self.assertTrue(check(f'should_powersave_wifi "{root}/wlp_intel"'))
            self.assertFalse(check(f'should_powersave_wifi "{root}/wlp_killer"'))

    def test_a_desktop_computer_is_plugged_in(self):
        source = (AIROOTFS / "usr/local/sbin/ashlar-power").read_text()
        functions = source[source.index("has_battery() {"):source.index("battery_percent() {")]

        def plugged_in(**supplies):
            with tempfile.TemporaryDirectory() as folder:
                for name, files in supplies.items():
                    os.mkdir(f"{folder}/{name}")
                    for file, text in files.items():
                        Path(folder, name, file).write_text(text + "\n")
                env = {**os.environ, "ASHLAR_POWER_SUPPLY": folder}
                return subprocess.run(["bash", "-c", functions + "\non_ac"], env=env).returncode == 0

        battery = {"type": "Battery"}
        self.assertTrue(plugged_in())
        self.assertTrue(plugged_in(mouse={"type": "Battery", "scope": "Device"}))
        self.assertFalse(plugged_in(BAT0=battery))
        self.assertFalse(plugged_in(BAT0=battery, AC={"type": "Mains", "online": "0"}))
        self.assertTrue(plugged_in(BAT0=battery, AC={"type": "Mains", "online": "1"}))

    def test_the_usb_drive_has_safe_graphics(self):
        entry = (PROFILE / "efiboot/loader/entries/03-ashlar-safe.conf").read_text()
        self.assertIn("nomodeset", entry)
        self.assertIn("WLR_RENDERER_ALLOW_SOFTWARE=1", (AIROOTFS / "usr/local/bin/ashlar-session").read_text())


if __name__ == "__main__":
    unittest.main()
