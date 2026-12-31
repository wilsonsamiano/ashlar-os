#!/usr/bin/env python3
"""Bootloader install and post-install UEFI verification checks."""

from __future__ import annotations

import os
import shutil
import stat
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BACKEND = ROOT / "archiso-profile/airootfs/usr/local/sbin/ashlar-install-backend"
PACKAGES = ROOT / "archiso-profile/packages.x86_64"
INSTALLER = ROOT / "archiso-profile/airootfs/usr/src/ashlar/rust/src/bin/ashlar-installer/main.rs"


def _run_bash(script: str, check: bool = False) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["bash", "-c", script],
        check=check,
        text=True,
        capture_output=True,
    )


def _write_efi(path: Path, payload: bytes = b"fake-sd-boot") -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"MZ" + payload)


def _populate_bootable_esp(esp: Path, partuuid: str = "11111111-2222-3333-4444-555555555555") -> None:
    _write_efi(esp / "EFI/BOOT/BOOTX64.EFI")
    _write_efi(esp / "EFI/systemd/systemd-bootx64.efi")
    _write_efi(esp / "EFI/Microsoft/Boot/bootmgfw.efi")
    (esp / "vmlinuz-linux-surface").write_bytes(b"kernel")
    (esp / "initramfs-linux-surface.img").write_bytes(b"initramfs")
    (esp / "loader/entries").mkdir(parents=True, exist_ok=True)
    (esp / "loader/loader.conf").write_text(
        "default ashlar.conf\ntimeout 1\nconsole-mode keep\neditor no\nbeep off\n",
        encoding="utf-8",
    )
    (esp / "loader/entries/ashlar.conf").write_text(
        textwrap.dedent(
            f"""\
            title    Ashlar OS (Surface Go 2)
            linux    /vmlinuz-linux-surface
            initrd   /initramfs-linux-surface.img
            options  root=PARTUUID={partuuid} rw quiet loglevel=3 vt.global_cursor_default=0
            """
        ),
        encoding="utf-8",
    )


class EncryptedInstallTests(unittest.TestCase):
    """What keeps a thief out who has the tablet. Each was tried in a virtual machine (2026-12-29)."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.src = BACKEND.read_text(encoding="utf-8")
        cls.hook = (ROOT / "archiso-profile/airootfs/etc/initcpio/post/ashlar-boot").read_text(encoding="utf-8")
        cls.disk = (ROOT / "archiso-profile/airootfs/usr/src/ashlar/rust/src/disk.rs").read_text(encoding="utf-8")

    def test_files_next_to_the_start_file_are_ignored(self) -> None:
        # Without this, the chip of the tablet itself can seal a service for root that the signed system then starts.
        self.assertRegex(self.src, r'echo "root=/dev/mapper/\$CRYPT_NAME rw [^"]* systemd\.import_credentials=no"')

    def test_only_the_whole_start_file_is_signed(self) -> None:
        code = [line for line in (self.src + self.hook).splitlines() if not line.lstrip().startswith("#")]
        signed = [line.strip() for line in code if "sbctl sign" in line]
        self.assertEqual(signed, ['sbctl sign "$uki"'])
        self.assertIn('[[ "$uki" == /boot/EFI/Linux/ashlar.efi ]] || exit 0', self.hook)

    def test_the_chip_checks_secure_boot_and_that_nothing_was_opened(self) -> None:
        self.assertIn("--tpm2-pcrs=7:{bank}+15:{bank}={}", self.disk)
        self.assertIn("tpm2-measure-pcr=yes", self.src)

    def test_an_encrypted_drive_needs_a_pin(self) -> None:
        self.assertIn('[[ "$NEW_PIN" =~ ^[0-9]{6,12}$ ]] || die', self.src)
        self.assertIn('set_pin "$NEW_PIN"', self.src)

    def test_the_programs_are_in_the_image(self) -> None:
        packages = PACKAGES.read_text(encoding="utf-8").split()
        for name in ("cryptsetup", "tpm2-tss", "sbctl", "efibootmgr"):
            self.assertIn(name, packages)
        profile = (ROOT / "archiso-profile/profiledef.sh").read_text(encoding="utf-8")
        self.assertIn('["/etc/initcpio/post/ashlar-boot"]="0:0:0755"', profile)


class InstallBootSourceTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.src = BACKEND.read_text(encoding="utf-8")
        cls.packages = PACKAGES.read_text(encoding="utf-8").splitlines()

    def test_backend_is_executable_bash(self):
        mode = BACKEND.stat().st_mode
        self.assertTrue(mode & stat.S_IXUSR)
        subprocess.run(["bash", "-n", str(BACKEND)], check=True)

    def test_fresh_install_does_not_rely_on_bootctl_update(self):
        self.assertNotIn("bootctl update", self.src)
        self.assertNotIn("bootctl update 2>/dev/null", self.src)
        self.assertIn("bootctl --root=\"$ROOT_MNT\" --esp-path=\"$ESP_MNT\" install", self.src)
        self.assertNotIn("arch-chroot /mnt bootctl", self.src)
        self.assertNotIn("arch-chroot \"$ROOT_MNT\" bootctl", self.src)

    def test_surface_fallback_paths_are_installed(self):
        self.assertIn("EFI/BOOT/BOOTX64.EFI", self.src)
        self.assertIn("EFI/systemd/systemd-bootx64.efi", self.src)
        self.assertIn("EFI/Microsoft/Boot/bootmgfw.efi", self.src)

    def test_success_requires_boot_verification(self):
        self.assertIn("verify_installed_boot", self.src)
        self.assertIn("verify_esp_partition", self.src)
        self.assertIn('progress 100 "Ashlar OS installed!', self.src)
        verify_at = self.src.index('verify_installed_boot "$ESP_MNT"')
        success_at = self.src.rindex('progress 100 "Ashlar OS installed!')
        self.assertLess(verify_at, success_at)

    def test_live_iso_ships_efibootmgr(self):
        self.assertIn("efibootmgr", self.packages)
        self.assertIn("dosfstools", self.packages)
        self.assertIn("parted", self.packages)

    def test_gui_reports_backend_failure(self):
        installer = INSTALLER.read_text(encoding="utf-8")
        self.assertIn("Install failed:", installer)
        self.assertIn("Ok(Some(0)) => Ok((key, notes", installer)


class InstallBootHelperTests(unittest.TestCase):
    def test_install_and_verify_bootable_esp(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            src = tmp_path / "systemd-bootx64.efi"
            esp = tmp_path / "esp"
            _write_efi(src, b"systemd-boot-payload")
            script = f"""
            set -euo pipefail
            source "{BACKEND}"
            install_systemd_boot_files "{src}" "{esp}"
            mkdir -p "{esp}"
            printf 'kernel' > "{esp}/vmlinuz-linux-surface"
            printf 'initramfs' > "{esp}/initramfs-linux-surface.img"
            printf 'ucode' > "{esp}/intel-ucode.img"
            write_loader_config "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee" "{esp}"
            verify_installed_boot "{esp}"
            grep -q 'root=PARTUUID=aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee' "{esp}/loader/entries/ashlar.conf"
            grep -q 'initrd   /intel-ucode.img' "{esp}/loader/entries/ashlar.conf"
            """
            result = _run_bash(script)
            self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
            self.assertTrue((esp / "EFI/BOOT/BOOTX64.EFI").is_file())
            self.assertTrue((esp / "EFI/Microsoft/Boot/bootmgfw.efi").is_file())

    def test_verify_fails_when_fallback_loader_is_missing(self):
        with tempfile.TemporaryDirectory() as tmp:
            esp = Path(tmp) / "esp"
            _populate_bootable_esp(esp)
            (esp / "EFI/BOOT/BOOTX64.EFI").unlink()
            result = _run_bash(
                f'source "{BACKEND}"; verify_installed_boot "{esp}"'
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("UEFI fallback bootloader", result.stderr)

    def test_verify_fails_when_surface_windows_path_is_missing(self):
        with tempfile.TemporaryDirectory() as tmp:
            esp = Path(tmp) / "esp"
            _populate_bootable_esp(esp)
            (esp / "EFI/Microsoft/Boot/bootmgfw.efi").unlink()
            result = _run_bash(
                f'source "{BACKEND}"; verify_installed_boot "{esp}"'
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("Surface firmware bootloader path", result.stderr)

    def test_verify_fails_when_partuuid_is_empty(self):
        with tempfile.TemporaryDirectory() as tmp:
            esp = Path(tmp) / "esp"
            _populate_bootable_esp(esp, partuuid="")
            result = _run_bash(
                f'source "{BACKEND}"; verify_installed_boot "{esp}"'
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("PARTUUID", result.stderr)

    def test_write_loader_config_rejects_empty_partuuid(self):
        with tempfile.TemporaryDirectory() as tmp:
            esp = Path(tmp) / "esp"
            result = _run_bash(
                f'source "{BACKEND}"; write_loader_config "" "{esp}"'
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("PARTUUID is empty", result.stderr)

    def test_non_efi_payload_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            esp = Path(tmp) / "esp"
            _populate_bootable_esp(esp)
            (esp / "EFI/BOOT/BOOTX64.EFI").write_bytes(b"not-an-efi-binary")
            result = _run_bash(
                f'source "{BACKEND}"; verify_installed_boot "{esp}"'
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("not a UEFI executable", result.stderr)

    def test_sourcing_backend_does_not_require_root_or_disk(self):
        result = _run_bash(f'source "{BACKEND}"; declare -F verify_installed_boot >/dev/null')
        self.assertEqual(result.returncode, 0, result.stderr)


@unittest.skipUnless(shutil.which("rsync"), "needs rsync")
class UpgradeKeepsFilesTests(unittest.TestCase):
    """"Upgrade and keep my files" once deleted Documents, Downloads and Pictures."""

    def test_upgrade_replaces_the_system_and_keeps_the_user(self):
        with tempfile.TemporaryDirectory() as tmp:
            live, disk = Path(tmp) / "live", Path(tmp) / "disk"

            def put(root: Path, files: dict[str, str]) -> None:
                for name, text in files.items():
                    (root / name).parent.mkdir(parents=True, exist_ok=True)
                    (root / name).write_text(text)
                    if root == disk:
                        os.utime(root / name, (1_700_000_000, 1_700_000_000))

            home = "home/ashlar"
            put(live, {
                "usr/bin/tool": "new",
                "usr/local/bin/ashlar-home": "new",
                "etc/shadow": "root:x\nashlar:livepw:1\nnewservice:!\n",
                "opt/brave-bin/brave": "new",
                "var/lib/pacman/local/tool-2/desc": "new",
                f"{home}/.config/wayfire.ini": "new",
                f"{home}/.config/ashlar/settings.json": "default",
                f"{home}/.config/keyboardpop/keyboardpop.conf": "default",
                f"{home}/.config/BraveSoftware/live-session": "live",
            })
            kept = {
                f"{home}/Documents/taxes.pdf": "mine",
                f"{home}/Downloads/a/b.zip": "mine",
                f"{home}/Pictures/cat.jpg": "mine",
                f"{home}/loose-file.txt": "mine",
                f"{home}/.var/app/org.app/data": "mine",
                f"{home}/.config/otherapp/conf": "mine",
                f"{home}/.config/BraveSoftware/Login Data": "mine",
                f"{home}/.config/ashlar/settings.json": "mine",
                "home/someone-else/file": "mine",
                "root/note": "mine",
                "swapfile": "mine",
                "opt/my-app/run": "mine",
                "usr/local/bin/my-script": "mine",
                "var/lib/flatpak/app/x": "mine",
                "var/lib/my-service/db": "mine",
                "etc/fstab": "mine",
                "etc/NetworkManager/system-connections/wifi": "mine",
            }
            put(disk, kept)
            put(disk, {
                "usr/bin/tool": "old",
                "usr/bin/gone": "old",
                "opt/brave-bin/old-lib": "old",
                "etc/shadow": "root:x\nashlar:mypw:1\n",
                "var/lib/pacman/local/tool-1/desc": "old",
                f"{home}/.config/wayfire.ini": "my edits",
            })
            result = _run_bash(f'source "{BACKEND}"; upgrade_copy "{live}" "{disk}"')
            self.assertEqual(result.returncode, 0, result.stderr + result.stdout)

            for name, text in kept.items():
                self.assertTrue((disk / name).is_file(), f"{name} was deleted")
                self.assertEqual((disk / name).read_text(), text, name)
            for name in ("usr/bin/tool", "opt/brave-bin/brave", f"{home}/.config/wayfire.ini"):
                self.assertEqual((disk / name).read_text(), "new", name)
            for name in ("usr/bin/gone", "opt/brave-bin/old-lib", "var/lib/pacman/local/tool-1"):
                self.assertFalse((disk / name).exists(), name)
            self.assertTrue((disk / home / ".config/keyboardpop/keyboardpop.conf").is_file())
            self.assertFalse((disk / home / ".config/BraveSoftware/live-session").exists())
            shadow = (disk / "etc/shadow").read_text()
            self.assertIn("ashlar:mypw:1", shadow)
            self.assertNotIn("livepw", shadow)
            self.assertIn("newservice:!", shadow)
            backups = list((disk / home / ".config/ashlar").glob("before-upgrade-*/**/wayfire.ini"))
            self.assertEqual([b.read_text() for b in backups], ["my edits"])

    def test_voice_assistant_gets_its_new_name(self):
        with tempfile.TemporaryDirectory() as tmp:
            disk = Path(tmp)
            home = disk / "home/ashlar"
            old = {
                disk / "usr/local/bin/sleepydive-voice": "old",
                home / ".config/ashlar/tiles.json": '[{"id": "sleepydive", "title": "SleepyDive"}, {"id": "mine"}]',
                home / ".local/state/sleepydive/history.jsonl": "talk",
            }
            for path, text in old.items():
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(text)
            script = f'source "{BACKEND}"; rename_voice_assistant "{disk}" .config/ashlar/before-upgrade-1'
            for _ in range(2):
                result = _run_bash(script)
                self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
            self.assertFalse((disk / "usr/local/bin/sleepydive-voice").exists())
            self.assertEqual(
                (home / ".config/ashlar/tiles.json").read_text(),
                '[{"id": "airborne", "title": "Airborne"}, {"id": "mine"}]',
            )
            self.assertEqual((home / ".local/state/airborne/history.jsonl").read_text(), "talk")


if __name__ == "__main__":
    unittest.main()
