#!/usr/bin/env python3
"""Static and helper checks for Ashlar OS Surface Go 2 security hardening."""

from __future__ import annotations

import ast
import hashlib
import hmac
import os
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROFILE = ROOT / "archiso-profile"
AIROOTFS = PROFILE / "airootfs"
BACKEND = AIROOTFS / "usr/local/sbin/ashlar-install-backend"


def _read(path: Path) -> str:
    return path.read_text(encoding="utf-8")


class PrivilegeAndAuthTests(unittest.TestCase):
    def test_live_sudoers_keeps_passwordless_installer(self):
        live = _read(AIROOTFS / "etc/sudoers.d/ashlar")
        self.assertIn("NOPASSWD: ALL", live)

    def test_installed_sudoers_drops_blanket_nopasswd(self):
        installed = _read(AIROOTFS / "etc/sudoers.d/ashlar.installed")
        self.assertNotIn("NOPASSWD: ALL", installed)
        self.assertIn("%wheel ALL=(ALL:ALL) ALL", installed)
        self.assertIn("/usr/local/sbin/ashlar-power", installed)
        self.assertIn("/usr/local/bin/faceunlock verify", installed)
        self.assertNotIn("faceunlock enroll", installed)
        self.assertNotIn("pacman", installed)

    def test_live_greetd_autologin_installed_greeter(self):
        live = _read(AIROOTFS / "etc/greetd/config.toml")
        installed = _read(AIROOTFS / "etc/greetd/config.installed.toml")
        self.assertIn('user = "ashlar"', live)
        self.assertIn("/usr/local/bin/ashlar-session", live)
        self.assertIn("ashlar-greet", installed)
        self.assertIn('user = "greeter"', installed)

    def test_polkit_login1_is_scoped_to_power_actions(self):
        rules = _read(AIROOTFS / "etc/polkit-1/rules.d/50-ashlar-nm.rules")
        self.assertIn("org.freedesktop.login1.suspend", rules)
        self.assertNotIn('action.id.indexOf("org.freedesktop.login1.") == 0', rules)

    def test_logind_locks_and_suspends_on_lid(self):
        conf = _read(AIROOTFS / "etc/systemd/logind.conf.d/ashlar.conf")
        self.assertIn("HandleLidSwitch=suspend", conf)
        self.assertIn("IdleAction=lock", conf)

    def test_lock_requires_secret_on_installed_systems(self):
        src = _read(AIROOTFS / "usr/local/bin/ashlar-lock")
        self.assertIn("def needs_secret()", src)
        self.assertIn("/etc/ashlar-installed", src)
        self.assertIn("pbkdf2", src)
        self.assertIn("ashlar-unlock-password", src)
        self.assertNotIn("if not has_pin():\n        return True", src)

    def test_faceunlock_requires_root_and_private_templates(self):
        src = _read(AIROOTFS / "usr/local/bin/faceunlock")
        self.assertIn('require_root("verify")', src)
        self.assertIn('require_root("remove")', src)
        self.assertIn("0o600", src)
        pam = _read(AIROOTFS / "etc/pam.d/keyboardpop-face")
        self.assertIn("/usr/local/bin/faceunlock verify", pam)


class NetworkHardeningTests(unittest.TestCase):
    def test_nftables_default_deny_allows_tailscale_and_localsend(self):
        conf = _read(AIROOTFS / "etc/nftables.conf")
        self.assertIn("policy drop", conf)
        self.assertIn('iif "lo" accept', conf)
        self.assertIn("ct state established,related accept", conf)
        self.assertIn('iifname "tailscale0" accept', conf)
        self.assertIn("53317", conf)
        self.assertNotIn("tcp dport 22 accept", conf)
        self.assertNotIn("8765", conf)

    def test_nftables_is_enabled(self):
        link = AIROOTFS / "etc/systemd/system/multi-user.target.wants/nftables.service"
        self.assertTrue(link.is_symlink())
        self.assertEqual(link.readlink().as_posix(), "/usr/lib/systemd/system/nftables.service")

    def test_sshd_drop_in_forbids_root_and_passwords(self):
        conf = _read(AIROOTFS / "etc/ssh/sshd_config.d/ashlar.conf")
        self.assertIn("PermitRootLogin no", conf)
        self.assertIn("PasswordAuthentication no", conf)
        wants = AIROOTFS / "etc/systemd/system/multi-user.target.wants"
        self.assertFalse((wants / "sshd.service").exists())

    def test_sleepydive_web_defaults_to_loopback(self):
        src = _read(AIROOTFS / "usr/local/bin/sleepydive-web")
        self.assertIn('SLEEPYDIVE_BIND", "127.0.0.1"', src)
        self.assertNotIn('ThreadingHTTPServer(("0.0.0.0"', src)


class DiskEncryptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.src = _read(BACKEND)

    def test_backend_syntax(self):
        subprocess.run(["bash", "-n", str(BACKEND)], check=True)

    def test_fresh_install_defaults_to_luks2(self):
        self.assertIn("cryptsetup luksFormat --type luks2", self.src)
        self.assertIn("sd-encrypt", self.src)
        self.assertIn("rd.luks.name=", self.src)
        self.assertIn("/etc/crypttab", self.src)

    def test_upgrade_does_not_reformat_or_force_encrypt(self):
        self.assertIn('if [[ "$UPGRADE" -eq 1 ]]; then', self.src)
        upgrade_at = self.src.index('if [[ "$UPGRADE" -eq 1 ]]; then')
        fresh_at = self.src.index("Creating GPT partition table")
        self.assertLess(upgrade_at, fresh_at)
        upgrade_block = self.src[upgrade_at:fresh_at]
        self.assertNotIn("luksFormat", upgrade_block)
        self.assertNotIn("wipefs", upgrade_block)
        self.assertIn("is_luks", upgrade_block)

    def test_mkinitcpio_helper_adds_sd_encrypt_only_when_encrypted(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "etc").mkdir()
            script = f'''
            set -euo pipefail
            source "{BACKEND}"
            write_mkinitcpio_conf "{root}" 1
            grep -q sd-encrypt "{root}/etc/mkinitcpio.conf"
            write_mkinitcpio_conf "{root}" 0
            ! grep -q sd-encrypt "{root}/etc/mkinitcpio.conf"
            '''
            result = subprocess.run(["bash", "-c", script], text=True, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr + result.stdout)

    def test_cryptenroll_helper_uses_tpm2_pcr7_pin(self):
        src = _read(AIROOTFS / "usr/local/sbin/ashlar-cryptenroll")
        self.assertIn("--tpm2-device=auto", src)
        self.assertIn("--tpm2-pcrs=7", src)
        self.assertIn("--tpm2-with-pin=yes", src)

    def test_packages_include_crypto_and_firewall(self):
        packages = _read(PROFILE / "packages.x86_64").splitlines()
        for pkg in ("cryptsetup", "nftables", "tpm2-tools", "cage"):
            self.assertIn(pkg, packages)


class KernelAndSupplyChainTests(unittest.TestCase):
    def test_sysctl_keeps_vm_tuning_and_adds_hardening(self):
        conf = _read(AIROOTFS / "etc/sysctl.d/99-ashlar.conf")
        self.assertIn("vm.swappiness = 100", conf)
        for key in (
            "kernel.kptr_restrict = 2",
            "kernel.dmesg_restrict = 1",
            "kernel.yama.ptrace_scope = 1",
            "kernel.unprivileged_bpf_disabled = 1",
            "net.ipv4.conf.all.rp_filter = 1",
            "fs.protected_symlinks = 1",
        ):
            self.assertIn(key, conf)
        self.assertNotIn("unprivileged_userns_clone = 0", conf)

    def test_uinput_and_irled_are_not_world_writable(self):
        uinput = _read(AIROOTFS / "etc/udev/rules.d/80-ashlar-uinput.rules")
        irled = _read(AIROOTFS / "etc/udev/rules.d/70-keyboardpop-irled.rules")
        self.assertNotIn('MODE="0666"', uinput)
        self.assertIn("uaccess", uinput)
        self.assertIn('chmod 0600', irled)
        self.assertNotIn("wheel", irled)

    def test_pacman_requires_package_signatures(self):
        for path in (PROFILE / "pacman.conf", AIROOTFS / "etc/pacman.conf"):
            conf = _read(path)
            self.assertIn("SigLevel    = Required DatabaseOptional", conf)
            self.assertIn("[linux-surface]", conf)
            self.assertIn("SigLevel = Required DatabaseOptional", conf)

    def test_updater_uses_private_tempfile_and_optional_digest(self):
        src = _read(AIROOTFS / "usr/local/sbin/ashlar-updater")
        self.assertIn("mktemp /tmp/brave-update.XXXXXX.zip", src)
        self.assertIn("sha256sum", src)
        self.assertNotIn('tmp="/tmp/brave-update.zip"', src)

    def test_pkg_helper_rejects_non_packages(self):
        helper = AIROOTFS / "usr/local/sbin/ashlar-pkg-helper"
        subprocess.run(["bash", "-n", str(helper)], check=True)
        src = _read(helper)
        self.assertIn("*.pkg.tar.zst", src)
        mode = helper.stat().st_mode
        self.assertTrue(mode & stat.S_IXUSR)


class PinHashTests(unittest.TestCase):
    def test_pbkdf2_roundtrip(self):
        salt = os.urandom(16)
        digest = hashlib.pbkdf2_hmac("sha256", b"1234", salt, 200_000)
        stored = f"pbkdf2$sha256$200000${salt.hex()}${digest.hex()}"
        _algo, name, rounds, salt_hex, hash_hex = stored.split("$", 4)
        check = hashlib.pbkdf2_hmac(name, b"1234", bytes.fromhex(salt_hex), int(rounds))
        self.assertTrue(hmac.compare_digest(check.hex(), hash_hex))
        bad = hashlib.pbkdf2_hmac(name, b"9999", bytes.fromhex(salt_hex), int(rounds))
        self.assertFalse(hmac.compare_digest(bad.hex(), hash_hex))


class DocsAndInstallerGuiTests(unittest.TestCase):
    def test_surface_security_guide_covers_required_topics(self):
        doc = _read(ROOT / "docs/SECURITY-SURFACE-GO-2.md")
        for needle in (
            "Surface UEFI",
            "shim",
            "mokutil",
            "tps68470-irled",
            "tpm2-pcrs=7",
            "Boot Configuration Lock",
            "USB boot",
        ):
            self.assertIn(needle, doc)

    def test_installer_gui_collects_password_and_luks_secret(self):
        src = _read(AIROOTFS / "usr/local/bin/ashlar-installer")
        ast.parse(src)
        self.assertIn("--secrets-stdin", src)
        self.assertIn("luks_passphrase", src)
        self.assertIn("LUKS2", src)


if __name__ == "__main__":
    unittest.main()
