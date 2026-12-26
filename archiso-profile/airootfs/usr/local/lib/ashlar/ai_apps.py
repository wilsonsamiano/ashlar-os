"""AI and creative apps that are in neither the Arch repos nor Flathub, for the App Store and `ashlar-ai`.

Every recipe fetches from the maker's own site or npm package and installs into the
user's home folder, without root:
- SCRIPTS: tools whose maker ships an install script (agy, Claude Code, ...).
- NPM:     tools published on npm.
- DESKTOP: desktop apps, unpacked to ~/.local/opt/<id> with a launcher.
- BUNDLES: Flatpak apps whose maker publishes them as a file on GitHub, not on Flathub.

Left out on purpose: apps that need AVX/AVX2, which this tablet's processor lacks
(Jan and LM Studio say so themselves).
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

HOME = Path(os.environ.get("HOME") or Path.home())
NPM_PREFIX = HOME / ".npm-global"
OPT = HOME / ".local/opt"
BIN = HOME / ".local/bin"
APPLICATIONS = HOME / ".local/share/applications"
ICONS = HOME / ".local/share/icons/hicolor/512x512/apps"

# id: (command, install script, shell that runs it, what "Remove" deletes). Logins and settings are kept.
SCRIPTS = {
    "agy": ("agy", "https://antigravity.google/cli/install.sh", "bash", [".local/bin/agy"]),
    "claude-code": ("claude", "https://claude.ai/install.sh", "bash", [".local/bin/claude", ".local/share/claude"]),
    "grok": ("grok", "https://x.ai/cli/install.sh", "bash", [".grok/bin"]),
    "cursor-agent": ("cursor-agent", "https://cursor.com/install", "bash",
                     [".local/bin/cursor-agent", ".local/bin/agent", ".local/share/cursor-agent"]),
    "copilot-cli": ("copilot", "https://gh.io/copilot-install", "bash", [".local/bin/copilot"]),
    "amp": ("amp", "https://ampcode.com/install.sh", "bash", [".local/bin/amp", ".amp/bin"]),
    "kiro-cli": ("kiro-cli", "https://cli.kiro.dev/install", "bash",
                 [".local/bin/kiro-cli", ".local/bin/kiro-cli-chat", ".local/bin/kiro-cli-term"]),
    "mistral-vibe": ("vibe", "https://mistral.ai/vibe/install.sh", "bash",
                     [".local/bin/vibe", ".local/bin/vibe-acp", ".local/share/uv/tools/mistral-vibe"]),
    "aider": ("aider", "https://aider.chat/install.sh", "sh", [".local/bin/aider", ".local/share/uv/tools/aider-chat"]),
    "goose": ("goose", "https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh", "bash",
              [".local/bin/goose"]),
    "coderabbit": ("coderabbit", "https://cli.coderabbit.ai/install.sh", "sh",
                   [".local/bin/coderabbit", ".local/bin/cr"]),
    "junie": ("junie", "https://junie.jetbrains.com/install.sh", "bash", [".local/bin/junie", ".local/share/junie"]),
}

# id: (command, npm package)
NPM = {
    "gemini-cli": ("gemini", "@google/gemini-cli"),
    "droid": ("droid", "@factory/cli"),
    "crush": ("crush", "@charmland/crush"),
    "auggie": ("auggie", "@augmentcode/auggie"),
    "kilo": ("kilo", "@kilocode/cli"),
    "cline": ("cline", "cline"),
    "continue-cli": ("cn", "@continuedev/cli"),
    "pi-agent": ("pi", "@earendil-works/pi-coding-agent"),
    "kimi-code": ("kimi", "@moonshot-ai/kimi-code"),
    "codebuddy": ("codebuddy", "@tencent-ai/codebuddy-code"),
    "iflow": ("iflow", "@iflow-ai/iflow-cli"),
    "openclaw": ("openclaw", "openclaw"),
    "letta-code": ("letta", "@letta-ai/letta-code"),
    "forgecode": ("forge", "forgecode"),
    "qoder-cli": ("qodercli", "@qoder-ai/qodercli"),
    "nanocoder": ("nanocoder", "@nanocollective/nanocoder"),
    "jules": ("jules", "@google/jules"),
    "abacus-cli": ("abacusai", "@abacus-ai/cli"),
    "ccusage": ("ccusage", "ccusage"),
}

# id: (name, Flatpak app id, GitHub repository, what the file's name ends with)
BUNDLES = {
    "artcraft-launcher": ("ArtCraft Launcher", "ai.storyteller.artcraft-launcher", "storytold/craft-launcher",
                          "-linux-x86_64.flatpak"),
}
FLATPAKS = HOME / ".local/share/flatpak/app"

# Arch packages whose bare command is not enough to start using them.
START = {
    "ollama": "pgrep -x ollama >/dev/null || { ollama serve >/dev/null 2>&1 & sleep 3; }; ollama",
    "tgpt": "tgpt -i",
}

ENV = {
    **os.environ,
    "HOME": str(HOME),
    "NPM_CONFIG_PREFIX": str(NPM_PREFIX),
    "PATH": ":".join([f"{HOME}/.local/bin", f"{HOME}/.grok/bin", f"{HOME}/.amp/bin", f"{NPM_PREFIX}/bin",
                      os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin")]),
}


def fetch(url: str) -> str:
    req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0 (X11; Linux x86_64)"})
    with urllib.request.urlopen(req, timeout=30) as res:
        return res.read().decode("utf-8", "replace")


# ---- Desktop apps: each finder returns (version, download address, sha256 or "") ----

def _claude():
    base = "https://downloads.claude.ai/claude-desktop/apt/stable/"
    found = []
    for block in fetch(base + "dists/stable/main/binary-amd64/Packages").split("\n\n"):
        f = dict(re.findall(r"^(\S+): (.+)$", block, re.M))
        if f.get("Package") == "claude-desktop":
            found.append((tuple(int(n) for n in re.findall(r"\d+", f["Version"])), f))
    f = max(found, key=lambda v: v[0])[1]
    return f["Version"], base + f["Filename"], f["SHA256"]


def _antigravity(file: str):
    def find():
        page = fetch("https://antigravity.google/download/")
        url = re.search(r'https://[^"\'\s<>\\]+/linux-x64/' + re.escape(file), page).group(0)
        return re.search(r"/(\d+\.\d+\.\d+)", url).group(1), url, ""
    return find


def _cursor():
    d = json.loads(fetch("https://cursor.com/api/download?platform=linux-x64&releaseTrack=stable"))
    return d["version"], d["debUrl"], ""


def _kiro():
    d = json.loads(fetch("https://prod.download.desktop.kiro.dev/stable/metadata-linux-x64-stable.json"))
    return d["currentRelease"], next(r["updateTo"]["url"] for r in d["releases"]
                                     if r["updateTo"]["url"].endswith(".tar.gz")), ""


def _devin():
    d = json.loads(fetch("https://windsurf-stable.codeium.com/api/update/linux-x64/stable/latest"))
    return d["windsurfVersion"], d["url"], d["sha256hash"]


def _latest(url: str):
    """An address that always serves the newest version; its ETag tells versions apart."""
    def find():
        req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0 (X11; Linux x86_64)"})
        with urllib.request.urlopen(req, timeout=30) as res:  # closed before the body is read
            tag = res.headers.get("ETag") or res.headers.get("Last-Modified") or res.url
            return tag.strip('"'), res.url, ""
    return find


# id: (name, finder, program inside the download, extra arguments or NAME=value settings)
# The tablet has no Xwayland, so every app has to use Wayland itself.
ELECTRON = ["--ozone-platform=wayland", "--enable-wayland-ime", "--wayland-text-input-version=3"]
DESKTOP = {
    "claude-desktop": ("Claude Desktop", _claude, "claude-desktop", ELECTRON),
    "chatgpt-desktop": ("ChatGPT", _latest(
        "https://persistent.oaistatic.com/codex-app-prod/linux/deb/latest/chatgpt_amd64.deb"), "chatgpt", ELECTRON),
    "antigravity": ("Antigravity", _antigravity("Antigravity.tar.gz"), "antigravity", ELECTRON),
    "antigravity-ide": ("Antigravity IDE", _antigravity("Antigravity%20IDE.tar.gz"), "antigravity-ide", ELECTRON),
    "cursor": ("Cursor", _cursor, "cursor", ELECTRON),
    "kiro": ("Kiro", _kiro, "kiro", ELECTRON),
    "devin-desktop": ("Devin (Windsurf)", _devin, "devin", ELECTRON),
    "warp": ("Warp", _latest("https://app.warp.dev/download?package=pacman"), "warp",
             ["WARP_ENABLE_WAYLAND=1"]),
    "msty": ("Msty Studio", _latest("https://next-assets.msty.studio/app/latest/linux/MstyStudio_x86_64.AppImage"),
             "mstystudio", ELECTRON),
    "anythingllm": ("AnythingLLM", _latest("https://cdn.anythingllm.com/latest/AnythingLLMDesktop.AppImage"),
                    "anythingllm-desktop", ELECTRON),
}


def is_elf(path: Path) -> bool:
    try:
        with path.open("rb") as f:
            return f.read(4) == b"\x7fELF"
    except OSError:
        return False


def find_program(root: Path, name: str) -> Path:
    """The app's main program: the ELF file next to Electron's resources, or else the one of that name."""
    files = [p for p in root.rglob("*") if p.is_file() and not p.is_symlink() and os.access(p, os.X_OK)]
    named = [p for p in files if p.name.lower() == name and is_elf(p)]
    beside = [p for p in files if (p.parent / "resources").is_dir() and is_elf(p)
              and p.name not in ("chrome-sandbox", "chrome_crashpad_handler") and ".so" not in p.name]
    for group in (beside, named):
        if group:
            return min(group, key=lambda p: (len(p.relative_to(root).parts), -p.stat().st_size))
    raise RuntimeError("the download has no program in it")


def unpack(archive: Path, url: str, dest: Path) -> None:
    dest.mkdir(parents=True)
    if url.split("?")[0].endswith(".AppImage"):
        archive.chmod(0o755)
        subprocess.run([str(archive), "--appimage-extract"], cwd=dest, check=True, stdout=subprocess.DEVNULL)
    elif url.split("?")[0].endswith(".deb"):
        inner = next(n for n in subprocess.check_output(["bsdtar", "-tf", str(archive)], text=True).split()
                     if n.startswith("data.tar"))
        data = subprocess.Popen(["bsdtar", "-xOf", str(archive), inner], stdout=subprocess.PIPE)
        subprocess.run(["bsdtar", "-xf", "-", "-C", str(dest)], stdin=data.stdout, check=True)
        if data.wait():
            raise RuntimeError("the download is damaged")
    else:
        subprocess.run(["bsdtar", "-xf", str(archive), "-C", str(dest)], check=True)


def install_desktop(app_id: str) -> None:
    name, finder, program, args = DESKTOP[app_id]
    version, url, sha = finder()
    target = OPT / app_id
    marker = target / ".ashlar-version"
    if marker.is_file() and marker.read_text() == version:
        print(f"{name} is already up to date.")
        return
    OPT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=f".{app_id}-", dir=OPT) as tmp_name:
        tmp = Path(tmp_name)
        print(f"==> Downloading {name}...", flush=True)
        subprocess.run(["curl", "-fsSL", "--proto", "=https", "--retry", "3", url, "-o", str(tmp / "download")], check=True)
        if sha:
            with (tmp / "download").open("rb") as f:
                if hashlib.file_digest(f, "sha256").hexdigest() != sha:
                    raise RuntimeError("the download does not match the maker's checksum")
        print("==> Unpacking...", flush=True)
        unpack(tmp / "download", url, tmp / "app")
        exe = find_program(tmp / "app", program).relative_to(tmp / "app")
        (tmp / "app/.ashlar-version").write_text(version)
        if target.exists():
            target.rename(tmp / "old")
        (tmp / "app").rename(target)

    BIN.mkdir(parents=True, exist_ok=True)
    launcher = BIN / app_id
    settings = [a for a in args if not a.startswith("-")]
    flags = [a for a in args if a.startswith("-")]
    launcher.write_text(f"#!/bin/sh\nexec {shlex.join(['env', *settings, str(target / exe), *flags])} \"$@\"\n")
    launcher.chmod(0o755)
    icons = [p for p in target.rglob("*.png") if p.is_file() and p.stat().st_size > 2000
             and re.search(r"icons/hicolor|pixmaps|resources/(app/)?resources/linux|/(icon|logo)[^/]*$|squashfs-root/[^/]+$", str(p))]
    icon = app_id  # the icon theme's own, for an app that ships none
    if icons:
        icon = f"ashlar-ai-{app_id}"
        ICONS.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(max(icons, key=lambda p: p.stat().st_size), ICONS / f"{icon}.png")
    shipped = "".join(p.read_text(errors="replace") for p in target.rglob("*.desktop") if p.is_file())
    schemes = "".join(sorted({f"x-scheme-handler/{s};" for s in re.findall(r"x-scheme-handler/([\w.+-]+)", shipped)}))
    wm = re.search(r"^StartupWMClass=(.+)$", shipped, re.M)
    APPLICATIONS.mkdir(parents=True, exist_ok=True)
    (APPLICATIONS / f"{app_id}.desktop").write_text(
        f"[Desktop Entry]\nType=Application\nName={name}\nExec={launcher} %U\nIcon={icon}\nCategories=Development;\n"
        + (f"MimeType={schemes}\n" if schemes else "") + (f"StartupWMClass={wm.group(1)}\n" if wm else ""))
    subprocess.run(["update-desktop-database", str(APPLICATIONS)], check=False, stderr=subprocess.DEVNULL)


def bundle_version(flatpak_id: str) -> str:
    """The installed version, or "". Asked of Flatpak, as the app may also update itself."""
    out = subprocess.run(["flatpak", "info", "--user", flatpak_id], capture_output=True, text=True,
                         env={**os.environ, "LC_ALL": "C"}).stdout
    found = re.search(r"^\s*Version: (\S+)", out, re.M)
    return found.group(1) if found else ""


def install_bundle(app_id: str) -> None:
    name, flatpak_id, repo, ending = BUNDLES[app_id]
    release = json.loads(fetch(f"https://api.github.com/repos/{repo}/releases/latest"))
    if bundle_version(flatpak_id) == release["tag_name"].removeprefix("v"):
        print(f"{name} is already up to date.")
        return
    asset = next(a for a in release["assets"] if a["name"].endswith(ending))
    sha = (asset.get("digest") or "").removeprefix("sha256:")
    if not sha:
        raise RuntimeError("the maker gives no checksum for this download")
    # The runtime it needs comes from Flathub.
    subprocess.run(["flatpak", "remote-add", "--if-not-exists", "--user", "flathub",
                    "https://flathub.org/repo/flathub.flatpakrepo"], check=True)
    with tempfile.TemporaryDirectory(prefix="ashlar-ai-", dir="/var/tmp") as tmp:
        file = Path(tmp) / "app.flatpak"
        print(f"==> Downloading {name}...", flush=True)
        subprocess.run(["curl", "-fsSL", "--proto", "=https", "--retry", "3", asset["browser_download_url"],
                        "-o", str(file)], check=True)
        with file.open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != sha:
                raise RuntimeError("the download does not match the maker's checksum")
        print(f"==> Installing {name}...", flush=True)
        subprocess.run(["flatpak", "install", "--user", "-y", "--noninteractive", "--or-update", "--bundle", str(file)],
                       check=True)


# ---- What the store and `ashlar-ai` use ----

def command_of(app_id: str) -> str:
    if app_id in BUNDLES:
        return f"flatpak run {BUNDLES[app_id][1]}"
    return (SCRIPTS.get(app_id) or NPM.get(app_id) or (app_id,))[0]


def installed(app_id: str) -> bool:
    if app_id in DESKTOP:
        return (OPT / app_id / ".ashlar-version").is_file()
    if app_id in BUNDLES:
        return (FLATPAKS / BUNDLES[app_id][1] / "current").exists()
    if app_id in NPM:
        return (NPM_PREFIX / "bin" / NPM[app_id][0]).exists()
    if app_id in SCRIPTS:
        return shutil.which(SCRIPTS[app_id][0], path=ENV["PATH"]) is not None
    return False


def install(app_id: str) -> None:
    if app_id in DESKTOP:
        install_desktop(app_id)
    elif app_id in BUNDLES:
        install_bundle(app_id)
    elif app_id in NPM:
        if not shutil.which("npm"):
            subprocess.run(["sudo", "/usr/local/sbin/ashlar-updater", "install", "npm"], check=True)
        print(f"==> Installing {NPM[app_id][1]} from npm...", flush=True)
        subprocess.run(["npm", "install", "-g", "--no-fund", "--no-audit", "--loglevel=error", f"{NPM[app_id][1]}@latest"],
                       env=ENV, check=True)
    elif app_id in SCRIPTS:
        _cmd, url, shell, _ = SCRIPTS[app_id]
        with tempfile.TemporaryDirectory(prefix="ashlar-ai-") as tmp:
            script = Path(tmp) / "install.sh"
            subprocess.run(["curl", "-fsSL", "--proto", "=https", "--retry", "3", url, "-o", str(script)], check=True)
            print(f"==> Running the installer from {url}...", flush=True)
            subprocess.run([shell, str(script)], env={**ENV, "CI": "1", "NONINTERACTIVE": "1", "CONFIGURE": "false"},
                           stdin=subprocess.DEVNULL, cwd=HOME, check=True)
    else:
        raise RuntimeError(f"unknown app: {app_id}")
    if not installed(app_id):
        raise RuntimeError("the installer finished but the app is missing")


def remove(app_id: str) -> None:
    if app_id in DESKTOP:
        shutil.rmtree(OPT / app_id, ignore_errors=True)
        for path in (BIN / app_id, APPLICATIONS / f"{app_id}.desktop", ICONS / f"ashlar-ai-{app_id}.png"):
            path.unlink(missing_ok=True)
    elif app_id in BUNDLES:
        subprocess.run(["flatpak", "uninstall", "--user", "-y", "--noninteractive", BUNDLES[app_id][1]], check=True)
    elif app_id in NPM:
        subprocess.run(["npm", "uninstall", "-g", NPM[app_id][1]], env=ENV, check=True)
    elif app_id in SCRIPTS:
        for rel in SCRIPTS[app_id][3]:
            path = HOME / rel
            if path.is_dir() and not path.is_symlink():
                shutil.rmtree(path)
            else:
                path.unlink(missing_ok=True)
    else:
        raise RuntimeError(f"unknown app: {app_id}")


def update_all() -> bool:
    """Bring npm tools, desktop apps and bundles up to date; tools with an install script update themselves."""
    ok = True
    for app_id in [*NPM, *DESKTOP, *BUNDLES]:
        if installed(app_id):
            try:
                install(app_id)
            except (OSError, RuntimeError, subprocess.CalledProcessError, AttributeError, KeyError, StopIteration) as exc:
                print(f"Could not update {app_id}: {exc}", flush=True)
                ok = False
    return ok


def main(argv: list[str]) -> int:
    action, app_id = (argv + ["", ""])[:2]
    try:
        if action == "install" and app_id:
            install(app_id)
        elif action == "remove" and app_id:
            remove(app_id)
        elif action == "update":
            return 0 if update_all() else 1
        elif action == "run" and app_id:
            # In a terminal: start the tool, and leave a shell open afterwards so messages stay readable.
            os.chdir(HOME)
            os.execvpe("bash", ["bash", "-c", f"{START.get(app_id) or command_of(app_id)}; exec bash"], ENV)
        elif action == "list":
            for a in [*SCRIPTS, *NPM, *DESKTOP, *BUNDLES]:
                print(f"{a}\t{'installed' if installed(a) else '-'}\t{command_of(a)}")
        else:
            print("Usage: ashlar-ai <install|remove|run> <app> | update | list")
            return 1
    except (OSError, RuntimeError, subprocess.CalledProcessError, AttributeError, KeyError, StopIteration) as exc:
        print(f"ashlar-ai: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
