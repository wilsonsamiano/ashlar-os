#!/usr/bin/env python3
"""Edits made to AshlarOS on the tablet survive an update."""

from __future__ import annotations

import contextlib
import io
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

    def test_cursor_settings_are_not_edits(self):
        shipped = (
            "[output:eDP-1]\nscale = 1.5\n\n"
            "[input]\ncursor_theme = Adwaita\ncursor_size = 24\n\n"
            "[ashlar-cursor]\ncursor_anim_style = glass_ripple\ncursor_anim_size = 24\n"
        )
        for side in (self.base, self.new):
            self.write(side, WAYFIRE, shipped)
        self.write(
            self.root,
            WAYFIRE,
            "[output:eDP-1]\nscale = 1.5\n\n"
            "[input]\ncursor_theme = ashlar-cursor-deadbeef\ncursor_size = 48\n\n"
            "[ashlar-cursor]\ncursor_anim_style = crystal_spark\ncursor_anim_size = 48\n",
        )
        self.assertEqual(self.merge(), ([], []))

    def test_the_scale_that_fits_the_screen_is_not_an_edit(self):
        modes = self.root / "sys/class/drm/card1-eDP-1/modes"
        modes.parent.mkdir(parents=True)
        modes.write_text("1920x1080\n1280x720\n")
        ini = "[output:eDP-1]\n%sscale = %s\n\n[glass]\nactive_color = 1 1 1 1\n"
        shipped = (ini % ("", "1.5")).encode()
        for scale, wanted in (("1.25", "1.5"), ("1.75", "1.75")):
            here = (ini % ("transform = 90\n", scale)).encode()
            self.assertEqual(os_changes.tablet_content(WAYFIRE, here, shipped, self.root), (ini % ("", wanted)).encode())

    def test_a_clash_waits_for_the_user_and_saves_their_version(self):
        tree = self.root.parent / "tree"
        (tree / "archiso-profile").mkdir(parents=True)
        self.new.rename(tree / os_changes.OVERLAY)
        self.write(self.root, RAIL, SCRIPT.replace("echo 5\n", "echo mine\n"))
        self.write(tree / os_changes.OVERLAY, RAIL, SCRIPT.replace("echo 5\n", "echo theirs\n"))
        kept = self.root / "var/lib/ashlar/base"
        kept.mkdir(parents=True)
        (kept / "archiso-profile").mkdir()
        self.base.rename(kept / os_changes.OVERLAY)
        for file in (kept / "commit", self.root / "var/lib/ashlar/commit"):
            file.write_text("a" * 40)
        tool = self.root / "usr/local/bin/ashlar-changes"
        for ends, says in (("echo saved.txt", "saved in Downloads as saved.txt."), ("exit 1", "Copies of yours are in")):
            tool.write_text(f'#!/bin/bash\n[[ "$1 $ASHLAR_ROOT_DIR" == "--save {self.root}" ]] || exit 1\n{ends}\n')
            tool.chmod(0o755)
            with contextlib.redirect_stdout(io.StringIO()) as printed:
                self.assertEqual(os_changes.merge(self.root, tree, ask=True), 4)
            self.assertIn(f"/{RAIL}", printed.getvalue())
            self.assertIn(says, printed.getvalue())
        self.assertIn("echo mine", next((self.root / "var/lib/ashlar/my-changes").glob(f"*/{RAIL}")).read_text())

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
        self.assertEqual(history.new_here(self.root), [])
        self.write(self.root, RAIL, SCRIPT)
        self.assertEqual(history.new_here(self.root), [f"{os_changes.OVERLAY}/{RAIL}"])
        # It was published from here, and somebody has gone on with it since.
        self.write(self.root, RAIL, mine + "echo not published yet\n")
        self.write(self.root / os_changes.SENT, RAIL, mine)
        self.assertEqual(history.new_here(self.root), [])

    def test_tells_what_is_new_in_plain_words(self):
        history = self.with_history(SCRIPT, SCRIPT + "echo new\n")
        self.write(self.root, RAIL, SCRIPT)
        self.assertEqual(history.news(self.root, history.new_here(self.root)), [("x", "")])  # the name of the commit
        repo, folder = self.root.parent / "repo", f"{os_changes.OVERLAY}/{os_changes.NEWS}"
        git = ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@example.com"]
        for name, text in (("2027-01-01-a", "Old\nKnown here\n"), ("2027-01-02-b", "First\nTwo\nlines\n"), ("2027-01-03-c", "Second\n")):
            self.write(repo, f"{folder}/{name}.txt", text)
        self.write(self.root, f"{os_changes.NEWS}/2027-01-01-a.txt", "Old\nKnown here\n")
        subprocess.run([*git, "add", "-A"], check=True)
        subprocess.run([*git, "commit", "-q", "-m", "y"], check=True)
        newest = subprocess.check_output([*git, "rev-parse", "HEAD"], text=True).strip()
        history = os_changes.History(self.root.parent / "history2.git", str(repo), history.old, newest)
        self.assertEqual(history.news(self.root, history.new_here(self.root)), [("Second", ""), ("First", "Two lines")])


if __name__ == "__main__":
    unittest.main()
