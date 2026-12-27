#!/usr/bin/env python3
"""Edits made to AshlarOS on the tablet survive an update, can be sent, and never include private details."""

from __future__ import annotations

import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "archiso-profile/airootfs/usr/local/lib/ashlar"))
import os_changes  # noqa: E402

SCRIPT = "#!/bin/bash\n" + "".join(f"echo {n}\n" for n in range(20))
RAIL = "usr/local/bin/rail"
WAYFIRE = "home/ashlar/.config/wayfire.ini"


class TabletChanges(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root, self.base, self.new = (Path(tmp.name, d) for d in ("root", "base", "new"))
        for side in (self.root, self.base, self.new):
            self.write(side, RAIL, SCRIPT)
            self.write(side, WAYFIRE, "[output:eDP-1]\nscale = 1.5\n\n[glass]\nactive_color = 1 1 1 1\n")

    def write(self, side: Path, rel: str, text: str) -> None:
        path = side / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def merge(self):
        return os_changes.merge_into(self.root, self.base, self.new)

    def test_untouched_tablet_gets_the_new_version(self):
        self.write(self.new, RAIL, SCRIPT + "echo newer\n")
        self.assertEqual(self.merge(), ([], []))
        self.assertTrue((self.new / RAIL).read_text().endswith("echo newer\n"))

    def test_both_sets_of_changes_are_combined(self):
        self.write(self.root, RAIL, SCRIPT.replace("echo 2\n", "echo mine\n"))
        self.write(self.new, RAIL, SCRIPT.replace("echo 17\n", "echo theirs\n"))
        changes, clashes = self.merge()
        self.assertEqual(([c.path for c in changes], clashes), ([RAIL], []))
        merged = (self.new / RAIL).read_text()
        self.assertIn("echo mine", merged)
        self.assertIn("echo theirs", merged)

    def test_same_line_changed_twice_stops_the_update(self):
        self.write(self.root, RAIL, SCRIPT.replace("echo 5\n", "echo mine\n"))
        self.write(self.new, RAIL, SCRIPT.replace("echo 5\n", "echo theirs\n"))
        self.assertEqual(self.merge()[1], [RAIL])

    def test_newer_build_of_a_program_replaces_the_tablets(self):
        for side, content in ((self.base, b"\0old"), (self.root, b"\0mine"), (self.new, b"\0newer")):
            (side / RAIL).write_bytes(content)
        changes, clashes = self.merge()
        self.assertEqual((clashes, changes[0].replaced), ([], True))
        self.assertEqual((self.new / RAIL).read_bytes(), b"\0newer")

    def test_combination_that_does_not_run_stops_the_update(self):
        self.write(self.root, RAIL, SCRIPT.replace("echo 2\n", "if true; then\necho 2\nfi\n"))
        self.write(self.new, RAIL, SCRIPT.replace("echo 17\n", "fi\n"))
        self.assertEqual(self.merge()[1], [RAIL])

    def test_file_that_both_sides_added_stops_the_update(self):
        self.write(self.root, "usr/local/bin/helper", "mine\n")
        self.write(self.new, "usr/local/bin/helper", "theirs\n")
        changes, clashes = self.merge()
        self.assertEqual(clashes, ["usr/local/bin/helper"])
        self.assertEqual(changes[0].new, b"mine\n")

    def test_removed_file_stays_removed(self):
        (self.root / RAIL).unlink()
        self.merge()
        self.assertFalse((self.new / RAIL).exists())

    def test_what_a_test_run_compiled_is_no_edit(self):
        rust = "usr/src/ashlar/rust"
        self.write(self.root, f"{rust}/Cargo.toml", "[package]\n")
        self.write(self.root, f"{rust}/target/debug/leftover.d", "compiled\n")
        self.write(self.root, f"{rust}/src/target/mine.rs", "written\n")
        found = [change.path for change in os_changes.added_files(self.root, self.base)]
        self.assertEqual(sorted(p for p in found if p.startswith(rust)), [f"{rust}/Cargo.toml", f"{rust}/src/target/mine.rs"])

    def test_theme_color_and_rotation_are_not_edits(self):
        self.write(self.root, WAYFIRE, "[output:eDP-1]\ntransform = 90\nscale = 1.5\n\n[glass]\nactive_color = 0 1 0 1\n"
                   "\n[output:DP-1]\ntransform = normal\nmode = auto\nscale = 1.0\n"
                   "\n[input-device:ELAN9038:00 04F3:2A1C]\noutput = eDP-1\ncalibration = 1 0 0 0 1 0\n")
        self.assertEqual(self.merge(), ([], []))
        self.write(self.root, WAYFIRE, "[output:eDP-1]\ntransform = 90\nscale = 2\n\n[glass]\nactive_color = 0 1 0 1\n")
        self.merge()
        self.assertIn("scale = 2", (self.new / WAYFIRE).read_text())

    def collect(self):
        return {c.path: c for c in os_changes.collect(self.root, self.base)}

    def test_private_details_are_left_out(self):
        self.write(self.root, "etc/NetworkManager/system-connections/x.nmconnection", "ssid=Blue Lantern\npsk=river-stone-44\n")
        lines = {
            "wifi": "nmcli dev wifi connect 'Blue Lantern'", "psk": "x river-stone-44", "key": "K=ghp_" + "a1B2" * 9,
            "pass": "PASSWORD=hunter2hunter2", "mail": "git config user.email someone@mail.com",
        }
        for name, line in lines.items():
            self.write(self.root, f"usr/local/bin/{name}", f"#!/bin/bash\n{line}\n")
        self.write(self.root, RAIL, SCRIPT + "# fixed\n")
        self.write(self.root, "home/ashlar/Documents/diary.txt", "dear diary\n")
        found = self.collect()
        for name in lines:
            self.assertTrue(found[f"usr/local/bin/{name}"].skipped, name)
        self.assertFalse(any("diary" in p or "NetworkManager" in p for p in found))
        text = os_changes.report(list(found.values()), "abc", [])
        for secret in ("Blue Lantern", "river-stone", "ghp_", "hunter2", "someone@"):
            self.assertNotIn(secret, text)
        self.assertIn("+# fixed", text)

    def test_ordinary_password_code_can_be_sent(self):
        self.write(self.root, "usr/local/bin/ok.py", "password = entry.get_text()\npin_token = make_token(x)\n")
        self.assertEqual(self.collect()["usr/local/bin/ok.py"].skipped, "")

    def test_report_is_a_patch_for_the_repository(self):
        self.write(self.root, RAIL, SCRIPT.replace("echo 5\n", "echo mine\n"))
        self.write(self.root, "usr/local/bin/extra", "#!/bin/sh\necho extra\n")
        text = os_changes.report(list(self.collect().values()), "abc", ["libfoo"])
        done = subprocess.run(["patch", "-p1", "-d", str(self.base)], input=text, text=True, capture_output=True)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        for rel in (RAIL, "usr/local/bin/extra"):
            self.assertEqual((self.base / rel).read_text(), (self.root / rel).read_text())

    def test_sending_keeps_what_the_repository_changed_meanwhile(self):
        script = Path(__file__).resolve().parents[1] / "archiso-profile/airootfs/usr/local/bin/ashlar-sync-repo"
        sync = runpy.run_path(str(script))
        sync["combine"].__globals__["BASE_OVERLAY"] = self.base
        combine = lambda text: sync["combine"](RAIL, text.encode(), self.new / RAIL)  # noqa: E731
        mine, theirs = SCRIPT.replace("echo 2\n", "echo mine\n"), SCRIPT.replace("echo 17\n", "echo theirs\n")
        self.assertEqual(combine(mine).decode(), mine)
        self.write(self.new, RAIL, theirs)
        self.assertEqual(combine(SCRIPT).decode(), theirs)
        self.assertIn("echo theirs", combine(mine).decode())
        self.assertIn("echo mine", combine(mine).decode())
        self.assertIsNone(combine(SCRIPT.replace("echo 17\n", "echo other\n")))

    def with_history(self, *versions: str) -> os_changes.History:
        """A repository in which the script had these versions, starting with the one the tablet came from."""
        repo = self.root.parent / "repo"
        git = ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@example.com"]
        subprocess.run(["git", "init", "-q", str(repo)], check=True)
        commits = []
        for text in versions:
            self.write(repo / os_changes.OVERLAY, RAIL, text)
            subprocess.run([*git, "add", "-A"], check=True)
            subprocess.run([*git, "commit", "-q", "-m", "x"], check=True)
            commits.append(subprocess.check_output([*git, "rev-parse", "HEAD"], text=True).strip())
        self.write(self.base, RAIL, versions[0])
        self.write(self.new, RAIL, versions[-1])
        return os_changes.History(self.root.parent / "history.git", str(repo), commits[0], commits[-1])

    def test_a_change_that_is_on_github_is_no_clash_with_itself(self):
        mine = SCRIPT.replace("echo 5\n", "echo mine\n")
        later = mine.replace("echo mine\n", "echo mine, improved\n")
        self.write(self.root, RAIL, mine)
        history = self.with_history(SCRIPT, mine, later)
        self.assertEqual(self.merge()[1], [RAIL])  # what used to stop the update
        self.write(self.new, RAIL, later)
        changes, clashes = os_changes.merge_into(self.root, self.base, self.new, history)
        self.assertEqual((clashes, changes[0].uploaded), ([], True))
        self.assertEqual((self.new / RAIL).read_text(), later)

    def test_newer_edits_on_top_of_what_is_on_github_are_kept(self):
        mine = SCRIPT.replace("echo 5\n", "echo mine\n")
        later = mine.replace("echo mine\n", "echo mine, improved\n")
        self.write(self.root, RAIL, mine.replace("echo 15\n", "echo newest edit\n"))
        history = self.with_history(SCRIPT, mine, later)
        changes, clashes = os_changes.merge_into(self.root, self.base, self.new, history)
        self.assertEqual((clashes, changes[0].uploaded), ([], False))
        self.assertEqual((self.new / RAIL).read_text(), later.replace("echo 15\n", "echo newest edit\n"))

    def test_a_real_clash_is_still_found(self):
        mine = SCRIPT.replace("echo 5\n", "echo mine\n")
        self.write(self.root, RAIL, mine)
        history = self.with_history(SCRIPT, SCRIPT.replace("echo 5\n", "echo theirs\n"))
        self.assertEqual(os_changes.merge_into(self.root, self.base, self.new, history)[1], [RAIL])

    def test_nothing_to_install_when_the_newest_version_came_from_here(self):
        mine = SCRIPT.replace("echo 5\n", "echo mine\n")
        self.write(self.root, RAIL, mine)
        history = self.with_history(SCRIPT, mine)
        self.assertFalse(history.differs_from(self.root))
        self.write(self.root, RAIL, SCRIPT)
        self.assertTrue(history.differs_from(self.root))


if __name__ == "__main__":
    unittest.main()
