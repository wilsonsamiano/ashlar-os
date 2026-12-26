"""Wilson's own web apps, for the App Store ("backend": "web") and `ashlar-webapp`.

Files are fetched from the public GitHub repositories into the home folder, without root, and served to the
window from there, so these apps work offline. An app that is only published as a website ("site") is opened
from its address; its own service worker keeps it available offline after the first visit.
"""

from __future__ import annotations

import hashlib
import json
import mimetypes
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path, PurePosixPath
from urllib.parse import unquote

HOME = Path(os.environ.get("HOME") or Path.home())
ROOT = HOME / ".local/share/ashlar-web"  # <id>/www is the app, <id>/data its saved games and settings
APPLICATIONS = HOME / ".local/share/applications"
ICONS = Path("/usr/share/ashlar/icons")
OWNER = "wilsonsamiano"
SCHEME = "ashlar-app"
# The web engine, and what it needs for sound and for online play.
PACKAGES = ("webkitgtk-6.0", "gst-plugins-good", "gst-plugins-bad", "libnice")

# "repo": a folder of the repository's newest version. "apk": the page inside the newest Android release,
# for an app whose repository lacks it. "site": an address.
APPS = {
    "tic-tac-toe": {"name": "Tic-Tac-Toe", "icon": "web-tic-tac-toe.png", "category": "Game",
                    "repo": "tic-tac-toe", "folder": "", "page": "index.html", "size": (560, 800)},
    "felt-solitaire": {"name": "Felt Solitaire", "icon": "web-felt-solitaire.svg", "category": "Game",
                       "repo": "felt-solitaire", "folder": "public/game", "page": "index.html", "size": (1100, 740)},
    "hex-isle-3d": {"name": "Hex Isle 3D", "icon": "web-hex-isle-3d.svg", "category": "Game",
                    "repo": "hex-isle-3d", "folder": "", "page": "index.html", "size": (1100, 740)},
    "manna-and-milk": {"name": "Manna & Milk", "icon": "web-manna-and-milk.png", "category": "Education",
                       "repo": "manna-and-milk", "folder": "www", "page": "index.html", "size": (900, 740)},
    "stencil": {"name": "Stencil", "icon": "web-stencil.svg", "category": "Utility",
                "apk": "stencil", "folder": "assets/www", "page": "_shell.html", "size": (1000, 740)},
    "aetherwake": {"name": "Aetherwake", "icon": "web-aetherwake.png", "category": "Game",
                   "site": "https://aetherwake.grok.me/", "size": (1100, 740)},
    "army-whtr": {"name": "Army Height & Waist", "icon": "web-army-whtr.png", "category": "Utility",
                  "site": "https://us-army-height-waist-calculator.grok.me/", "size": (900, 740)},
}


def window_id(app_id: str) -> str:
    return f"io.github.{OWNER}." + "".join(part.capitalize() for part in app_id.split("-"))


def start_address(app: dict, app_id: str) -> str:
    return app.get("site") or f"{SCHEME}://{app_id}/"


def file_for(www: Path, page: str, path: str) -> Path | None:
    """The file an address inside an app stands for, or None. Never one outside the app's folder."""
    rel = PurePosixPath(unquote(path).lstrip("/"))
    if ".." in rel.parts:
        return None
    target = www / (page if str(rel) == "." else rel)
    if target.is_dir():
        target = target / "index.html"
    if not target.is_file() and not rel.suffix:
        target = www / page  # an address the app handles by itself
    if not target.is_file() or not target.resolve().is_relative_to(www.resolve()):
        return None
    return target


def content_type(path: Path) -> str:
    known = {".js": "text/javascript", ".mjs": "text/javascript", ".wasm": "application/wasm",
             ".webmanifest": "application/manifest+json", ".woff2": "font/woff2", ".woff": "font/woff"}
    return known.get(path.suffix.lower()) or mimetypes.guess_type(path.name)[0] or "application/octet-stream"


# ---- Install, update, remove ----

def _api(path: str):
    req = urllib.request.Request(f"https://api.github.com/repos/{OWNER}/{path}",
                                 headers={"User-Agent": "ashlar-webapp", "Accept": "application/vnd.github+json"})
    with urllib.request.urlopen(req, timeout=30) as res:
        return json.load(res)


def newest(app: dict) -> tuple[str, str, str]:
    """Version, download address and sha256 ("" when GitHub gives none) of the newest version."""
    if "repo" in app:
        sha = _api(f"{app['repo']}/commits/HEAD")["sha"]
        return sha, f"https://codeload.github.com/{OWNER}/{app['repo']}/tar.gz/{sha}", ""
    for release in _api(f"{app['apk']}/releases?per_page=10"):  # betas count: some apps have no other release
        for asset in release["assets"]:
            if not release["draft"] and asset["name"].endswith(".apk"):
                return release["tag_name"], asset["browser_download_url"], (asset.get("digest") or "").removeprefix("sha256:")
    raise RuntimeError("no release to download")


def installed(app_id: str) -> bool:
    return app_id in APPS and (ROOT / app_id / "version").is_file()


def _need_packages() -> None:
    missing = [p for p in PACKAGES if subprocess.run(["pacman", "-Q", p], capture_output=True).returncode != 0]
    if missing:
        print("==> Installing the web engine...", flush=True)
        subprocess.run(["sudo", "/usr/local/sbin/ashlar-updater", "install", *missing], check=True)


def _download(app: dict, url: str, sha: str, tmp: Path) -> Path:
    archive = tmp / "download"
    subprocess.run(["curl", "-fsSL", "--proto", "=https", "--retry", "3", url, "-o", str(archive)], check=True)
    if sha and hashlib.sha256(archive.read_bytes()).hexdigest() != sha:
        raise RuntimeError("the download does not match GitHub's checksum")
    out = tmp / "files"
    out.mkdir()
    subprocess.run(["bsdtar", "-xf", str(archive), "-C", str(out)], check=True)
    if "repo" in app:
        out = next(p for p in out.iterdir() if p.is_dir())  # GitHub puts everything in one folder
    www = out / app["folder"] if app["folder"] else out
    if not (www / app["page"]).is_file():
        raise RuntimeError("the download has no page to open")
    return www


def install(app_id: str) -> None:
    app = APPS.get(app_id)
    if not app:
        raise RuntimeError(f"unknown app: {app_id}")
    _need_packages()
    folder = ROOT / app_id
    folder.mkdir(parents=True, exist_ok=True)
    if "site" in app:
        version = app["site"]
    else:
        version, url, sha = newest(app)
        if installed(app_id) and (folder / "version").read_text() == version and (folder / "www").is_dir():
            print(f"{app['name']} is already up to date.")
            return
        print(f"==> Downloading {app['name']}...", flush=True)
        with tempfile.TemporaryDirectory(prefix=".new-", dir=folder) as name:
            www = _download(app, url, sha, Path(name))
            if (folder / "www").exists():
                (folder / "www").rename(Path(name) / "old")
            www.rename(folder / "www")
    (folder / "version").write_text(version)
    APPLICATIONS.mkdir(parents=True, exist_ok=True)
    (APPLICATIONS / f"{window_id(app_id)}.desktop").write_text(
        f"[Desktop Entry]\nType=Application\nName={app['name']}\nExec=ashlar-webapp run {app_id}\n"
        f"Icon={ICONS / app['icon']}\nCategories={app['category']};\nStartupWMClass={window_id(app_id)}\n")


def remove(app_id: str) -> None:
    """Saved games and settings stay in <id>/data, for when the app is installed again."""
    if app_id not in APPS:
        raise RuntimeError(f"unknown app: {app_id}")
    shutil.rmtree(ROOT / app_id / "www", ignore_errors=True)
    (ROOT / app_id / "version").unlink(missing_ok=True)
    (APPLICATIONS / f"{window_id(app_id)}.desktop").unlink(missing_ok=True)


def update_all() -> bool:
    ok = True
    for app_id in APPS:
        if installed(app_id):
            try:
                install(app_id)
            except (OSError, RuntimeError, ValueError, KeyError, StopIteration, subprocess.CalledProcessError) as exc:
                print(f"Could not update {app_id}: {exc}", flush=True)
                ok = False
    return ok


# ---- The window ----

def make_app(app_id: str):
    import gi
    gi.require_version("Gtk", "4.0")
    gi.require_version("Adw", "1")
    gi.require_version("WebKit", "6.0")
    from gi.repository import Adw, Gdk, Gio, GLib, Gtk, WebKit

    from single_window import bring_forward

    app, folder = APPS[app_id], ROOT / app_id
    home = start_address(app, app_id)

    class WebApp(Adw.Application):
        def __init__(self):
            super().__init__(application_id=window_id(app_id))
            self.win = self.view = None

        def do_activate(self):
            if self.win:
                bring_forward(window_id(app_id))
                return
            try:
                mode = json.loads((HOME / ".config/ashlar/settings.json").read_text()).get("color_mode", "day")
            except (OSError, ValueError):
                mode = "day"
            Adw.StyleManager.get_default().set_color_scheme(
                Adw.ColorScheme.FORCE_DARK if mode == "night" else Adw.ColorScheme.FORCE_LIGHT)

            context = WebKit.WebContext()
            security = context.get_security_manager()
            security.register_uri_scheme_as_secure(SCHEME)
            security.register_uri_scheme_as_cors_enabled(SCHEME)
            context.register_uri_scheme(SCHEME, self.serve)
            session = WebKit.NetworkSession.new(str(folder / "data"), str(folder / "cache"))
            session.connect("download-started", self.download)
            self.view = WebKit.WebView(
                web_context=context, network_session=session,
                website_policies=WebKit.WebsitePolicies(autoplay=WebKit.AutoplayPolicy.ALLOW))
            settings = self.view.get_settings()
            settings.set_enable_webrtc(True)  # online play
            settings.set_enable_back_forward_navigation_gestures(False)  # a swipe belongs to the game
            settings.set_javascript_can_access_clipboard(True)
            self.view.connect("decide-policy", self.decide)
            self.view.connect("enter-fullscreen", lambda *_: self.bars(False))
            self.view.connect("leave-fullscreen", lambda *_: self.bars(True))
            self.view.connect("web-process-terminated", lambda *_: self.toast("The app stopped. Open it again."))

            self.toasts = Adw.ToastOverlay(child=self.view)
            self.box = Adw.ToolbarView(content=self.toasts)
            self.box.add_top_bar(Adw.HeaderBar())
            width, height = app["size"]
            self.win = Adw.ApplicationWindow(application=self, title=app["name"], default_width=width,
                                             default_height=height, content=self.box)
            keys = Gtk.EventControllerKey(propagation_phase=Gtk.PropagationPhase.CAPTURE)
            keys.connect("key-pressed", self.key)
            self.win.add_controller(keys)
            self.view.load_uri(home)
            self.win.present()

        def bars(self, show: bool) -> bool:
            self.box.set_reveal_top_bars(show)
            return False

        def key(self, _ctl, key, _code, _state) -> bool:
            if key != Gdk.KEY_F11:
                return False
            full = not self.win.is_fullscreen()
            self.win.set_fullscreened(full)
            self.bars(not full)
            return True

        def toast(self, text: str):
            self.toasts.add_toast(Adw.Toast(title=GLib.markup_escape_text(text), timeout=4))

        def serve(self, request):
            target = file_for(folder / "www", app["page"], request.get_path() or "/")
            if target is None:
                request.finish_error(GLib.Error.new_literal(Gio.io_error_quark(), "Not found", Gio.IOErrorEnum.NOT_FOUND))
                return
            data = target.read_bytes()
            request.finish(Gio.MemoryInputStream.new_from_bytes(GLib.Bytes.new(data)), len(data), content_type(target))

        def decide(self, _view, decision, kind) -> bool:
            """Links to other places open in the browser, not inside the app."""
            if kind == WebKit.PolicyDecisionType.RESPONSE:
                return False
            action = decision.get_navigation_action()
            uri = action.get_request().get_uri()
            new_window = kind == WebKit.PolicyDecisionType.NEW_WINDOW_ACTION
            if not new_window and (uri.startswith((home, "about:", "blob:")) or not action.is_user_gesture()):
                return False
            if re.match(r"(https?|mailto|tel):", uri):
                Gtk.UriLauncher.new(uri).launch(self.win, None, None)
            elif new_window and uri.startswith((home, "blob:")):
                self.view.load_uri(uri)
            decision.ignore()
            return True

        def download(self, _session, download):
            def choose(item, suggested):
                downloads = Path(GLib.get_user_special_dir(GLib.UserDirectory.DIRECTORY_DOWNLOAD) or HOME / "Downloads")
                downloads.mkdir(parents=True, exist_ok=True)
                name = Path(suggested or "download").name or "download"
                target, n = downloads / name, 1
                while target.exists():
                    target = downloads / f"{Path(name).stem} ({n}){Path(name).suffix}"
                    n += 1
                item.set_destination(str(target))
                return True

            download.connect("decide-destination", choose)
            download.connect("finished", lambda d: d.get_destination() and self.toast(
                f"Saved to Downloads: {Path(d.get_destination()).name}"))
            download.connect("failed", lambda *_: self.toast("The file could not be saved."))

    return WebApp()


def run(app_id: str) -> int:
    if not installed(app_id):
        print(f"ashlar-webapp: {app_id} is not installed", file=sys.stderr)
        return 1
    return make_app(app_id).run([])


def main(argv: list[str]) -> int:
    action, app_id = (argv + ["", ""])[:2]
    try:
        if action == "install" and app_id:
            install(app_id)
        elif action == "remove" and app_id:
            remove(app_id)
        elif action == "run" and app_id:
            return run(app_id)
        elif action == "update":
            return 0 if update_all() else 1
        elif action == "list":
            for key, app in APPS.items():
                print(f"{key}\t{'installed' if installed(key) else '-'}\t{app['name']}")
        else:
            print("Usage: ashlar-webapp <install|remove|run> <app> | update | list")
            return 1
    except (OSError, RuntimeError, ValueError, KeyError, StopIteration, subprocess.CalledProcessError) as exc:
        print(f"ashlar-webapp: {exc}", file=sys.stderr)
        return 1
    return 0
