"""Finds the AshlarOS files that were edited on this tablet, so that an update can keep them and
the person can send them to the AshlarOS repository.

A file counts as edited when it differs from the AshlarOS version the tablet was last updated to.
Personal files, passwords, Wi-Fi details and sign-ins are never collected.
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
# Worth sending, but never replaced by an update.
HOME_SENT = (".config/ashlar/shell.css", ".config/ashlar/store-catalog.json", "ashlar-changes.md")
# Folders where a file that AshlarOS does not ship was most likely added on purpose.
NEW_FILE_DIRS = (
    "usr/local/bin", "usr/local/sbin", "usr/local/lib/ashlar", "usr/src/ashlar", "usr/share/applications",
    "usr/share/ashlar/icons", "usr/share/wayfire/metadata",
    "etc/systemd/system", "etc/systemd/user", "etc/udev/rules.d", "etc/profile.d", "etc/modprobe.d", "etc/sysctl.d",
    "etc/wireplumber/wireplumber.conf.d",
    f"{HOME}/.local/bin", f"{HOME}/.local/share/applications", f"{HOME}/.config/systemd/user", f"{HOME}/.config/autostart",
)
MAX_SIZE = 1_000_000

SECRETS = (
    ("a sign-in key", re.compile(
        r"-----BEGIN [A-Z ]*PRIVATE KEY|\bgh[pousr]_\w{20}|\bgithub_pat_\w{20}|\bsk-[\w-]{20}|\bAIza[\w-]{30}|\bxox[abprs]-[\w-]{10}"
        r"|\bAKIA[A-Z0-9]{16}|\btskey-[\w-]{10}|\beyJ[\w-]{15,}\.[\w-]{10,}|\bBearer\s+[\w.-]{20}")),
    ("a password", re.compile(
        r"(?i)(?:passw(?:or)?d|passphrase|psk|secret|token|api[_-]?key)[\"']?\s*[=:]\s*[\"'][^\"'{}$\s]{6,}[\"']")),
    ("an email address", re.compile(r"\b[\w.+-]+@(?!example\.)[\w-]+\.(?:com|net|org|edu|io|me|co|us)\b(?!:)")),
)
PLAIN_PASSWORD = re.compile(r"(?im)^\s*(?:export\s+)?\w*(?:passw(?:or)?d|passphrase|psk|secret|token|api_?key)\w*\s*=\s*[^\s\"'$({]{6,}\s*$")


@dataclass
class Change:
    path: str  # relative to the root of the drive
    kind: str  # "changed", "new", "removed"
    old: bytes = b""
    new: bytes = b""
    skipped: str = ""  # why it must not be sent
    replaced: bool = False  # the update brings its own newer version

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
        dirs[:] = [d for d in dirs if d != "__pycache__"]
        for name in names + [d for d in dirs if os.path.islink(os.path.join(folder, d))]:
            if not name.endswith(".pyc"):
                found.append(os.path.relpath(os.path.join(folder, name), top))
    return sorted(found)


def tablet_content(rel: str, tablet: bytes, shipped: bytes) -> bytes:
    """The tablet's file without what AshlarOS itself writes into it: the theme color and the rotation."""
    if rel != f"{HOME}/.config/wayfire.ini":
        return tablet
    was = next((l for l in shipped.splitlines() if l.startswith(b"active_color =")), None)
    shipped_transforms = [l for l in shipped.splitlines() if l.replace(b" ", b"").startswith(b"transform=")]
    lines = []
    for line in tablet.splitlines():
        if line.startswith(b"active_color =") and was is not None:
            line = was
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
    sent = {f"{HOME}/{f}" for f in HOME_SENT}
    for rel in _files(base):
        if not (_merged_by_update(rel) or rel in sent):
            continue
        old = _read(base / rel)
        if not _exists(root / rel):
            found.append(Change(rel, "removed", old=old))
            continue
        if (root / rel).is_dir() and not (root / rel).is_symlink():
            continue
        new = tablet_content(rel, _read(root / rel), old)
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
    rels += [f"{HOME}/{f}" for f in HOME_SENT if (root / HOME / f).is_file()]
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


def wifi_secrets(root: Path) -> list[bytes]:
    """The names and passwords of the saved networks, to make sure that none of them is sent."""
    found = []
    for saved in (root / "etc/NetworkManager/system-connections").glob("*"):
        for line in saved.read_bytes().splitlines():
            key, _, value = line.partition(b"=")
            if key.strip() in (b"ssid", b"psk", b"password", b"identity") and len(value.strip()) >= 6:
                found.append(value.strip())
    return found


def why_private(change: Change, wifi: list[bytes]) -> str:
    before = set(change.old.splitlines())
    added = b"\n".join(l for l in change.new.splitlines() if l not in before)
    if any(secret in added for secret in wifi):
        return "it contains Wi-Fi details"
    text = added.decode(errors="replace")
    for what, pattern in SECRETS:
        if pattern.search(text):
            return f"it seems to contain {what}"
    if PLAIN_PASSWORD.search(text) and not change.path.endswith((".py", ".cpp", ".c")):
        return "it seems to contain a password"
    return ""


def added_packages(root: Path, tree: Path | None) -> list[str]:
    """Packages someone installed on the tablet, which a fix may depend on."""
    listing = tree / "archiso-profile/packages.x86_64" if tree else None
    if listing is None or not listing.is_file() or not shutil.which("pacman"):
        return []
    shipped = {l.strip() for l in listing.read_text().splitlines()}
    done = subprocess.run(["pacman", "-Qqe", "--dbpath", str(root / "var/lib/pacman")], capture_output=True, text=True)
    return sorted(set(done.stdout.split()) - shipped)


def collect(root: Path, base: Path) -> list[Change]:
    """Everything that can be sent. Files that must stay on the tablet have .skipped set."""
    wifi = wifi_secrets(root)
    found = shipped_changes(root, base) + added_files(root, base)
    for change in found:
        change.skipped = why_private(change, wifi) or ("it is not a text file" if change.binary else "")
    return found


def diff(changes: list[Change]) -> str:
    """One patch that `git apply` understands, made from the text files in changes."""
    with tempfile.TemporaryDirectory() as tmp:
        for change in changes:
            for side, content, missing in (("a", change.old, "new"), ("b", change.new, "removed")):
                if change.kind != missing:
                    target = Path(tmp, side, change.path)
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_bytes(content)
        for side in "ab":
            Path(tmp, side).mkdir(exist_ok=True)
        done = subprocess.run(
            ["git", "-c", "core.quotepath=off", "diff", "--no-index", "--no-color", "--no-ext-diff", "--no-prefix", "a", "b"],
            cwd=tmp, capture_output=True,
        )
    return done.stdout.decode(errors="replace")


def report(changes: list[Change], commit: str, packages: list[str]) -> str:
    sent = [c for c in changes if not c.skipped]
    kept = [c for c in changes if c.skipped]
    lines = [
        "AshlarOS changes made on the tablet",
        f"Made from AshlarOS version: {commit or 'unknown'}",
        f"Saved: {datetime.date.today().isoformat()}",
        "", "Files in this list:", *([f"  {c.kind:8} /{c.path}" for c in sent] or ["  none"]),
    ]
    if kept:
        lines += ["", "Left out:", *[f"  /{c.path}: {c.skipped}" for c in kept]]
    if packages:
        lines += ["", "Packages added on the tablet:", "  " + " ".join(packages)]
    return "\n".join(lines) + "\n\n" + (diff(sent) if sent else "")


def save_report(root: Path, text: str) -> Path:
    downloads = root / HOME / "Downloads"
    downloads.mkdir(exist_ok=True)
    stem = f"ashlar-changes-{datetime.datetime.now():%Y-%m-%d-%H%M}"
    target = downloads / f"{stem}.txt"
    target.write_text(text)
    if os.geteuid() == 0:
        owner = (root / HOME).stat()
        for path in (downloads, target):
            os.chown(path, owner.st_uid, owner.st_gid)
    return target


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


def merge_into(root: Path, base: Path, stage: Path) -> tuple[list[Change], list[str]]:
    """Put the tablet's edits into the new version in stage.

    Returns the edits, and the files where the tablet and the new version changed the same thing.
    """
    changes = [c for c in shipped_changes(root, base) if _merged_by_update(c.path)]
    clashes = []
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
        if combined is None or (new != change.old and not _runs(change.path, combined)):
            clashes.append(change.path)
        else:
            target.write_bytes(combined)

    # A file the tablet added under a name that the new version now uses too.
    shipped = set(_files(base))
    for rel in _files(stage):
        if rel in shipped or not _merged_by_update(rel) or not _exists(root / rel):
            continue
        if (root / rel).is_dir() or _read(root / rel) == _read(stage / rel):
            continue
        clashes.append(rel)
        changes.append(Change(rel, "new", new=_read(root / rel)))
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


def base_tree(root: Path, scratch: Path) -> Path | None:
    """The unedited AshlarOS version this tablet was last updated to, or None when that is not known."""
    commit = recorded_commit(root)
    kept = root / "var/lib/ashlar/base"
    if commit and (kept / "commit").is_file() and (kept / "commit").read_text().strip() == commit:
        return kept
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        return None
    repo = "wilsonsamiano/ashlar-os"
    conf = root / "etc/ashlar-update.conf"
    if conf.is_file():
        for line in conf.read_text().splitlines():
            if line.startswith("REPO="):
                repo = line[5:].strip().strip("\"'")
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


def merge(root: Path, tree: Path) -> int:
    """Called by ashlar-self-update on the downloaded version, before anything is installed."""
    with tempfile.TemporaryDirectory(dir="/var/tmp") as tmp:
        try:
            base = base_tree(root, Path(tmp))
        except NoBase:
            print("ERROR: Could not compare this tablet with the version it came from. Nothing was changed. "
                  "Check the Wi-Fi, then try again.")
            return 1
        if base is None:
            print("==> It is not known which version this tablet came from, so changes made on it can't be combined.")
            print("    Copies of the replaced files are kept in /var/lib/ashlar/my-changes.")
            return 3
        changes, clashes = merge_into(root, base / OVERLAY, tree / OVERLAY)
        if not changes:
            return 0
        folder = root / "var/lib/ashlar/my-changes" / f"{datetime.datetime.now():%Y%m%d-%H%M%S}"
        keep_copies(root, changes, folder)
        if clashes:
            everything = collect(root, base / OVERLAY)
            saved = save_report(root, report(everything, recorded_commit(root), added_packages(root, base)))
            print("ERROR: You and the new version changed the same part of these files:")
            for rel in clashes:
                print(f"    /{rel}")
            print("Nothing was changed, and your version still works as before.")
            print(f"Your changes are saved in Downloads as {saved.name}. Attach that file in the Claude chat to have them combined.")
            return 1
        kept = [c for c in changes if not c.replaced]
        if kept:
            print(f"==> Keeping {len(kept)} file{'s' if len(kept) != 1 else ''} that you changed on this tablet:")
        for change in kept:
            print(f"    /{change.path}" + (" (removed)" if change.kind == "removed" else ""))
        for change in changes:
            if change.replaced:
                print(f"==> Using the newer /{change.path}. A copy of yours is in {folder}.")
    return 0


def main(args: list[str]) -> int:
    if len(args) == 3 and args[0] == "merge":
        return merge(Path(args[1] or "/"), Path(args[2]))
    if len(args) == 4 and args[0] == "remember":
        remember_base(Path(args[1] or "/"), Path(args[2]), args[3])
        return 0
    print("Usage: os_changes.py merge ROOT TREE | remember ROOT TREE COMMIT", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
