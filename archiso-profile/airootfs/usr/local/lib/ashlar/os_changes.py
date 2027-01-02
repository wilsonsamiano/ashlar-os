"""Finds the AshlarOS files that were edited on this tablet, so that an update can keep them.

A file counts as edited when it differs from the AshlarOS version the tablet was last updated to. The new version's
copy of this runs before anything of it is compiled, so it can't be in Rust. `ashlar-changes` finds edits in the same
way (rust/src/os_changes.rs), and it alone decides what can be sent: change both.
"""

from __future__ import annotations

import datetime
import os
import re
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

HOME = "home/ashlar"
OVERLAY = "archiso-profile/airootfs"

# Set up per tablet by the installer, so a difference here is not an edit. Updates skip these too.
PER_TABLET = (
    "etc/ashlar-update.conf", "etc/hostname", "etc/hosts", "etc/locale.conf", "etc/locale.gen", "etc/localtime",
    "etc/mkinitcpio.conf.d", "etc/mkinitcpio.d", "etc/pacman.d", "etc/vconsole.conf",
)
# The AshlarOS files in the home folder that an update replaces. Theme files are left out: picking a theme rewrites them.
HOME_MERGED = (".bashrc", "AGENTS.md", "CLAUDE.md", ".config/wayfire.ini", ".config/foot/foot.ini")
# Folders where a file that AshlarOS does not ship was most likely added on purpose.
NEW_FILE_DIRS = (
    "usr/local/bin", "usr/local/sbin", "usr/local/lib/ashlar", "usr/src/ashlar", "usr/share/applications",
    "usr/share/ashlar/icons", "usr/share/ashlar/people", "usr/share/ashlar/news", "usr/share/ashlar/wallpapers", "usr/share/wayfire/metadata",
    "etc/systemd/system", "etc/systemd/user", "etc/udev/rules.d", "etc/profile.d", "etc/modprobe.d", "etc/sysctl.d",
    "etc/wireplumber/wireplumber.conf.d",
    f"{HOME}/.local/bin", f"{HOME}/.local/share/applications", f"{HOME}/.config/systemd/user", f"{HOME}/.config/autostart",
)
MAX_SIZE = 1_000_000
# What `ashlar-sync-repo` published from this tablet, as it was then
SENT = f"{HOME}/.local/state/ashlar-sync"
# One file for each change that people notice. Its first line is the title.
NEWS = "usr/share/ashlar/news"
EMPTY_TREE = "4b825dc642cb6eb9a060e54bf8d69288fbee4904"


@dataclass
class Change:
    path: str  # relative to the root of the drive
    kind: str  # "changed", "new", "removed"
    old: bytes = b""
    new: bytes = b""
    replaced: bool = False  # the update brings its own newer version
    uploaded: bool = False  # the repository has had exactly this file, so it needs no combining and no sending

    @property
    def binary(self) -> bool:
        return b"\0" in self.old[:8192] or b"\0" in self.new[:8192]


def _under(rel: str, folders) -> bool:
    return any(rel == f or rel.startswith(f + "/") for f in folders)


def _exists(path: Path) -> bool:
    return path.is_symlink() or path.exists()


def _read(path: Path) -> bytes:
    if path.is_symlink():
        return b"link to " + os.readlink(path).encode() + b"\n"
    return path.read_bytes()


def _files(top: Path) -> list[str]:
    found = []
    for folder, dirs, names in os.walk(top):
        # What Python and Rust compile is no edit.
        dirs[:] = [d for d in dirs if d != "__pycache__" and not (d == "target" and "Cargo.toml" in names)]
        for name in names + [d for d in dirs if os.path.islink(os.path.join(folder, d))]:
            if not name.endswith(".pyc"):
                found.append(os.path.relpath(os.path.join(folder, name), top))
    return sorted(found)


def _with_shipped_scale(root: Path, text: bytes) -> bytes:
    """wayfire.ini with the scale AshlarOS comes with, where `ashlar-autorotate fit-screen` chose the one for this screen."""
    for modes in (root / "sys/class/drm").glob("*-eDP-*/modes"):
        size = re.match(rb"(\d+)x(\d+)", modes.read_bytes())
        if not size:
            continue
        # The same as scale_for in rotation.rs
        scale = min(max(int(min(map(int, size.groups())) / 853 * 4 + 0.01) / 4, 1), 3)
        output = re.escape(modes.parent.name.split("-", 1)[1].encode())
        text = re.sub(rb"(?m)^(\[output:%s\]\n(?:(?!\[).*\n)*?)scale = %s$" % (output, re.escape(b"%g" % scale)), rb"\1scale = 1.5", text)
    return text


def tablet_content(rel: str, tablet: bytes, shipped: bytes, root: Path = Path("/")) -> bytes:
    """The tablet's file without what AshlarOS itself writes into it: the theme's lines, the scale and the rotation."""
    if rel != f"{HOME}/.config/wayfire.ini":
        return tablet
    if re.search(rb"(?m)^\[output:eDP-\d+\]\n(?:(?!\[).*\n)*?scale = 1\.5$", shipped):
        tablet = _with_shipped_scale(root, tablet)
    theme = (
        b"active_color =", b"inactive_color =", b"kawase_offset =",
        b"cursor_theme =", b"cursor_size =",
        b"cursor_anim_style =", b"cursor_anim_color =", b"cursor_anim_accent =",
        b"cursor_anim_click =", b"cursor_anim_trail =", b"cursor_anim_shake =",
        b"cursor_anim_intensity =", b"cursor_anim_speed =", b"cursor_anim_size =",
    )
    was = {name: l for l in reversed(shipped.splitlines()) for name in theme if l.startswith(name)}
    shipped_transforms = [l for l in shipped.splitlines() if l.replace(b" ", b"").startswith(b"transform=")]
    lines = []
    for line in tablet.splitlines():
        line = next((l for name, l in was.items() if line.startswith(name)), line)
        if line.replace(b" ", b"").startswith(b"transform="):
            if not shipped_transforms:
                continue
            line = shipped_transforms[0]
        lines.append(line)
    text = b"\n".join(lines) + b"\n"
    # ashlar-autorotate adds such sections for the screens and touchscreens that have none.
    generated = rb"\n\[output:[^\]\n]+\]\nmode = auto\nscale = 1\.[05]\n|\n\[input-device:[^\]\n]+\]\noutput = \S+\ncalibration = 1 0 0 0 1 0\n"
    for added in re.findall(generated, text):
        if added not in shipped:
            text = text.replace(added, b"")
    return text


def _merged_by_update(rel: str) -> bool:
    if rel.startswith("home/"):
        return rel in {f"{HOME}/{f}" for f in HOME_MERGED}
    return not _under(rel, PER_TABLET)


def shipped_changes(root: Path, base: Path) -> list[Change]:
    """Files AshlarOS shipped that are no longer the same on this tablet."""
    found = []
    for rel in _files(base):
        if not _merged_by_update(rel):
            continue
        old = _read(base / rel)
        if not _exists(root / rel):
            found.append(Change(rel, "removed", old=old))
            continue
        if (root / rel).is_dir() and not (root / rel).is_symlink():
            continue
        new = tablet_content(rel, _read(root / rel), old, root)
        if new != old:
            found.append(Change(rel, "changed", old, new))
    return found


def _from_a_package(root: Path, rels: list[str]) -> set[str]:
    """Which of these files a pacman package put there."""
    owned = set()
    wanted = set(rels)
    for listing in (root / "var/lib/pacman/local").glob("*/files"):
        owned |= wanted.intersection(listing.read_text(errors="replace").splitlines())
    return owned


def added_files(root: Path, base: Path) -> list[Change]:
    shipped = set(_files(base))
    rels = []
    for folder in NEW_FILE_DIRS:
        rels += [f"{folder}/{f}" for f in _files(root / folder)]
    rels = [r for r in dict.fromkeys(rels) if r not in shipped]
    owned = _from_a_package(root, rels)
    found = []
    for rel in rels:
        path = root / rel
        # Turning a service on makes such a link, and apps installed from the store or Brave make their own launchers.
        if rel in owned or path.is_symlink() or rel.endswith(".cache") or re.search(r"/(brave|chrome|steam|wine)[^/]*\.desktop$", rel):
            continue
        if path.stat().st_size > MAX_SIZE:
            continue
        change = Change(rel, "new", new=path.read_bytes())
        if not change.binary:
            found.append(change)
    return found


def save_edits(root: Path) -> str:
    """The name of the file in Downloads with everything that can be sent. The installed version of this tool makes it."""
    done = subprocess.run([root / "usr/local/bin/ashlar-changes", "--save"], capture_output=True, text=True, timeout=300,
                          env={**os.environ, "ASHLAR_ROOT_DIR": str(root)})
    return done.stdout.strip() if done.returncode == 0 else ""


def _runs(rel: str, content: bytes) -> bool:
    """Whether a combined script can still be read by its interpreter."""
    first = content.split(b"\n", 1)[0]
    if rel.endswith(".py") or (first.startswith(b"#!") and b"python" in first):
        try:
            compile(content, rel, "exec")
        except (SyntaxError, ValueError):
            return False
    elif first.startswith(b"#!") and (b"bash" in first or first.endswith(b"/sh")):
        return subprocess.run(["bash", "-n"], input=content, capture_output=True).returncode == 0
    return True


def _combine(tablet: bytes, base: bytes, new: bytes) -> bytes | None:
    """Both sets of changes together, or None when they changed the same lines."""
    if any(b"\0" in side[:8192] for side in (tablet, base, new)):
        return None
    with tempfile.TemporaryDirectory() as tmp:
        names = []
        for name, content in (("tablet", tablet), ("base", base), ("new", new)):
            Path(tmp, name).write_bytes(content)
            names.append(name)
        done = subprocess.run(["git", "merge-file", "-p", "-q", *names], cwd=tmp, capture_output=True)
    return done.stdout if done.returncode == 0 else None


class History:
    """Every version of a file that the repository had since the tablet's last update."""

    def __init__(self, folder: Path, source: str, old: str, new: str):
        """Fetch the list of versions, without their content. Raises CalledProcessError when that fails."""
        self.folder = folder
        subprocess.run(["git", "init", "-q", "--bare", str(folder)], check=True)
        # git asks this remote for the content of a file when it is needed
        for key, value in (("url", source), ("promisor", "true"), ("partialclonefilter", "blob:none")):
            self._git("config", f"remote.origin.{key}", value)
        self._git("fetch", "-q", "--no-tags", "--filter=blob:none", "origin", new)
        self.new = self._git("rev-parse", "FETCH_HEAD").decode().strip()
        self.old = old if old and self._has(old) else ""

    def _git(self, *args: str, data: bytes | None = None) -> bytes:
        return subprocess.run(["git", "-C", str(self.folder), *args], input=data, check=True, timeout=120,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              env={**os.environ, "GIT_TERMINAL_PROMPT": "0"}).stdout

    def _has(self, commit: str) -> bool:
        try:
            self._git("merge-base", "--is-ancestor", commit, self.new)
        except subprocess.CalledProcessError:
            return False
        return True

    def _blobs(self, rel: str, *options: str) -> list[str]:
        """The git names of a file's versions, oldest first."""
        span = f"{self.old}..{self.new}" if self.old else self.new
        log = self._git("log", "--reverse", "--format=", "--raw", "--no-abbrev", "--no-renames", *options,
                        span, "--", f"{OVERLAY}/{rel}")
        blobs = [line.split()[3] for line in log.decode(errors="replace").splitlines() if line.startswith(":")]
        return [b for b in blobs if b.strip("0")]

    def _name(self, content: bytes) -> str:
        return self._git("hash-object", "--stdin", data=content).decode().strip()

    def had(self, rel: str, content: bytes) -> bool:
        return self._name(content) in self._blobs(rel, "-m", "--full-history")

    def combine(self, rel: str, tablet: bytes, base: bytes | None) -> bytes | None:
        """Follow the repository version by version. What the tablet sent to it is then no clash with itself."""
        steps = [self._git("cat-file", "blob", b) for b in self._blobs(rel, "--first-parent", "-m")]
        if base is None and steps:
            base = steps.pop(0)
        while steps:
            for skip, step in enumerate(steps):
                combined = _combine(tablet, base, step)
                if combined is not None:
                    tablet, base, steps = combined, step, steps[skip + 1:]
                    break
            else:
                return None
        return tablet

    def new_here(self, root: Path) -> list[str]:
        """The files of the newest version that this tablet does not have yet, as they are called in the repository."""
        found = []
        span = (self.old, self.new) if self.old else (EMPTY_TREE, self.new)
        for line in self._git("diff", "--raw", "--no-abbrev", "--no-renames", *span).decode().splitlines():
            info, _, path = line.partition("\t")
            if path == "archiso-profile/packages.x86_64":
                if self._new_packages(root, path):
                    found.append(path)
                continue
            rel = path.removeprefix(f"{OVERLAY}/")
            if rel == path or not _merged_by_update(rel):
                continue
            blob = info.split()[3]
            if not blob.strip("0"):
                continue
            here = root / rel
            if here.is_symlink() and self._name(os.readlink(here).encode()) == blob:
                continue
            if here.is_file() and self._name(tablet_content(rel, here.read_bytes(), self._git("cat-file", "blob", blob), root)) == blob:
                continue
            # It was published from here, and somebody has gone on working on it since.
            sent = root / SENT / rel
            if sent.is_file() and self._name(sent.read_bytes()) == blob:
                continue
            found.append(path)
        return found

    def _new_packages(self, root: Path, path: str) -> set[str]:
        """Packages that AshlarOS did not have before and that are not installed here either."""
        lists = [self._git("show", f"{commit}:{path}").decode().splitlines() if commit else [] for commit in (self.old, self.new)]
        before, now = ({line.split("#")[0].strip() for line in lines} - {""} for lines in lists)
        installed = {entry.name.rsplit("-", 2)[0] for entry in (root / "var/lib/pacman/local").glob("*-*-*")}
        return now - before - installed

    def news(self, root: Path, paths: list[str]) -> list[tuple[str, str]]:
        """What is new in words for everybody, the newest first: a title, and what it means."""
        folder = f"{OVERLAY}/{NEWS}/"
        found = []
        for path in sorted((p for p in paths if p.startswith(folder) and p.endswith(".txt")), reverse=True):
            if (root / path.removeprefix(f"{OVERLAY}/")).exists():
                continue
            title, _, text = self._git("cat-file", "blob", f"{self.new}:{path}").decode(errors="replace").strip().partition("\n")
            found.append((title, " ".join(text.split())))
        if not found and paths:
            # An older version, or one that only has small things: what its changes are called
            span = f"{self.old}..{self.new}" if self.old else self.new
            titles = self._git("log", "--no-merges", "-n", "30", "--format=%s", span, "--", *paths).decode(errors="replace").splitlines()
            found = [(title, "") for title in dict.fromkeys(titles)][:8]
        return found


def fetch_history(root: Path, scratch: Path, new: str) -> History | None:
    """None when it can't be fetched. Everything then works as if the repository's past were unknown."""
    try:
        source = os.environ.get("ASHLAR_HISTORY") or f"https://github.com/{update_source(root)[0]}"
        return History(scratch / "history.git", source, recorded_commit(root), new)
    except (OSError, subprocess.SubprocessError):
        return None


def merge_into(root: Path, base: Path, stage: Path, history: History | None = None) -> tuple[list[Change], list[str]]:
    """Put the tablet's edits into the new version in stage.

    Returns the edits, and the files where the tablet and the new version changed the same thing.
    """
    changes = [c for c in shipped_changes(root, base) if _merged_by_update(c.path)]
    clashes = []

    def in_history(method: str, *args):
        try:
            return getattr(history, method)(*args) if history else None
        except (OSError, subprocess.SubprocessError):
            return None

    for change in changes:
        target = stage / change.path
        if change.kind == "removed":
            if _exists(target):
                if _read(target) == change.old:
                    target.unlink()
                else:
                    clashes.append(change.path)
            continue
        if not _exists(target):
            continue  # The new version no longer has this file, so nothing replaces the tablet's.
        new = _read(target)
        if new == change.new:
            change.uploaded = True
            continue
        if new != change.old and not (root / change.path).is_symlink() and in_history("had", change.path, change.new):
            change.uploaded = True  # and the repository has changed it further since
            continue
        source = root / change.path
        if source.is_symlink() or target.is_symlink():
            if new != change.old:
                clashes.append(change.path)
            else:
                target.unlink()
                shutil.copy2(source, target, follow_symlinks=False)
            continue
        if change.binary and new != change.old:
            # A program can't be combined, so the newer build is used. keep_copies still saves the tablet's.
            change.replaced = True
            continue
        combined = change.new if new == change.old else _combine(change.new, change.old, new)
        if new != change.old and (combined is None or not _runs(change.path, combined)):
            combined = in_history("combine", change.path, change.new, change.old)
        if combined is None or (new != change.old and not _runs(change.path, combined)):
            clashes.append(change.path)
        else:
            target.write_bytes(combined)

    # A file the tablet added under a name that the new version now uses too.
    shipped = set(_files(base))
    for rel in _files(stage):
        if rel in shipped or not _merged_by_update(rel) or not _exists(root / rel):
            continue
        if (root / rel).is_dir():
            continue
        change = Change(rel, "new", new=_read(root / rel))
        if change.new == _read(stage / rel):
            continue
        changes.append(change)
        if in_history("had", rel, change.new):
            change.uploaded = True
            continue
        combined = None if change.binary else in_history("combine", rel, change.new, None)
        if combined is None or not _runs(rel, combined):
            clashes.append(rel)
        else:
            (stage / rel).write_bytes(combined)
    return changes, clashes


def keep_copies(root: Path, changes: list[Change], folder: Path) -> None:
    """Copies of the edited files that no later update removes. Only root can read them."""
    folder.mkdir(parents=True, exist_ok=True)
    folder.parent.chmod(0o700)
    for change in changes:
        if change.kind != "removed":
            target = folder / change.path
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(root / change.path, target, follow_symlinks=False)


class NoBase(Exception):
    """The AshlarOS version this tablet came from could not be fetched."""


def recorded_commit(root: Path) -> str:
    saved = root / "var/lib/ashlar/commit"
    return saved.read_text().strip() if saved.is_file() else ""


def update_source(root: Path) -> tuple[str, str]:
    """The repository and branch that updates come from."""
    found = {"REPO": "wilsonsamiano/ashlar-os", "BRANCH": "main"}
    conf = root / "etc/ashlar-update.conf"
    if conf.is_file():
        for line in conf.read_text().splitlines():
            key, _, value = line.partition("=")
            if key in found:
                found[key] = value.strip().strip("\"'")
    return found["REPO"], found["BRANCH"]


def base_tree(root: Path, scratch: Path) -> Path | None:
    """The unedited AshlarOS version this tablet was last updated to, or None when that is not known."""
    commit = recorded_commit(root)
    kept = root / "var/lib/ashlar/base"
    if commit and (kept / "commit").is_file() and (kept / "commit").read_text().strip() == commit:
        return kept
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        return None
    repo = update_source(root)[0]
    archive = scratch / "base.tar.gz"
    done = subprocess.run(
        ["curl", "-sSL", "--retry", "3", "--retry-all-errors", "-w", "%{http_code}", "-o", str(archive),
         f"https://codeload.github.com/{repo}/tar.gz/{commit}"], capture_output=True, text=True)
    if done.returncode == 0 and done.stdout == "404":
        return None
    if done.returncode != 0 or done.stdout != "200":
        raise NoBase
    tree = scratch / "base"
    tree.mkdir()
    if subprocess.run(["tar", "-xzf", str(archive), "-C", str(tree), "--strip-components=1"]).returncode != 0:
        raise NoBase
    return tree


def remember_base(root: Path, tree: Path, commit: str) -> None:
    """Keep the unedited new version, so that the next comparison needs no download."""
    kept = root / "var/lib/ashlar/base"
    shutil.rmtree(kept, ignore_errors=True)
    shutil.copytree(tree / OVERLAY, kept / OVERLAY, symlinks=True)
    shutil.copy2(tree / "archiso-profile/packages.x86_64", kept / "archiso-profile/packages.x86_64")
    (kept / "commit").write_text(commit + "\n")


def merge(root: Path, tree: Path, commit: str = "", ask: bool = False) -> int:
    """Called by ashlar-self-update on the downloaded version, before anything is installed.

    Where both sides changed the same lines, the repository's version is used and a copy of the tablet's is kept.
    With ask, nothing is changed in that case: Settings then lets the person confirm it.
    """
    with tempfile.TemporaryDirectory(dir="/var/tmp") as tmp:
        try:
            base = base_tree(root, Path(tmp))
        except NoBase:
            print("ERROR: Could not compare this device with the version it came from. Nothing was changed. "
                  "Check the Wi-Fi, then try again.")
            return 1
        if base is None:
            print("==> It is not known which version this device came from, so changes made on it can't be combined.")
            print("    Copies of the replaced files are kept in /var/lib/ashlar/my-changes.")
            return 3
        edited = any(_merged_by_update(c.path) for c in shipped_changes(root, base / OVERLAY) + added_files(root, base / OVERLAY))
        history = fetch_history(root, Path(tmp), commit) if commit and edited else None
        changes, clashes = merge_into(root, base / OVERLAY, tree / OVERLAY, history)
        if not changes:
            return 0
        folder = root / "var/lib/ashlar/my-changes" / f"{datetime.datetime.now():%Y%m%d-%H%M%S}"
        keep_copies(root, [c for c in changes if not c.uploaded], folder)
        uploaded = [c for c in changes if c.uploaded]
        if uploaded:
            print(f"✓ {len(uploaded)} file{'s' if len(uploaded) != 1 else ''} changed on this device "
                  f"{'are' if len(uploaded) != 1 else 'is'} already on GitHub. Nothing to do for {'them' if len(uploaded) != 1 else 'it'}.")
        if clashes:
            try:
                saved = save_edits(root)
            except (OSError, subprocess.SubprocessError):
                saved = ""
            print("These files were changed on this device and also on GitHub, in the same place:")
            for rel in clashes:
                print(f"    /{rel}")
            print(f"Your version of them is saved in Downloads as {saved}." if saved else f"Copies of yours are in {folder}.")
            if ask:
                print("Nothing was changed yet. Confirm to use the GitHub version of these files.")
                return 4
        for change in changes:
            if change.path in clashes:
                change.replaced = True
        kept = [c for c in changes if not c.replaced and not c.uploaded]
        if kept:
            print(f"==> Keeping {len(kept)} file{'s' if len(kept) != 1 else ''} that you changed on this device:")
        for change in kept:
            print(f"    /{change.path}" + (" (removed)" if change.kind == "removed" else ""))
        for change in changes:
            if change.replaced:
                print(f"==> Using the newer /{change.path}. A copy of yours is in {folder}.")
    return 0


def check(root: Path, commit: str) -> str:
    """"mine" when the newest version only has what this tablet has already, for example because it came from here.

    After "update" there is a line for everything that is new: its title, a tab, and what it means.
    """
    with tempfile.TemporaryDirectory(dir="/var/tmp") as tmp:
        history = fetch_history(root, Path(tmp), commit)
        try:
            paths = history.new_here(root) if history else []
            if history and not paths:
                return "mine"
            news = history.news(root, paths) if history else []
        except (OSError, subprocess.SubprocessError):
            news = []
        clean = lambda text: "".join(c if c.isprintable() else " " for c in text)
        return "\n".join(["update", *(f"{clean(title)}\t{clean(text)}" for title, text in news)])


def main(args: list[str]) -> int:
    if len(args) in (3, 4) and args[0] == "merge":
        return merge(Path(args[1] or "/"), Path(args[2]), *args[3:], ask=bool(os.environ.get("ASHLAR_ASK")))
    if len(args) == 3 and args[0] == "check":
        print(check(Path(args[1] or "/"), args[2]))
        return 0
    if len(args) == 4 and args[0] == "remember":
        remember_base(Path(args[1] or "/"), Path(args[2]), args[3])
        return 0
    print("Usage: os_changes.py merge ROOT TREE [COMMIT] | check ROOT COMMIT | remember ROOT TREE COMMIT", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
