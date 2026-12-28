#!/usr/bin/env python3
"""Guards for bugs that shipped in v0.1.0-alpha.1. Needs no display and no Arch system."""

from __future__ import annotations

import fcntl
import functools
import importlib.util
import json
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from importlib.machinery import SourceFileLoader
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
PROFILE = ROOT / "archiso-profile"
AIROOTFS = PROFILE / "airootfs"
BIN = AIROOTFS / "usr/local/bin"


def load_shell_ipc():
    spec = importlib.util.spec_from_file_location("shell_ipc", AIROOTFS / "usr/local/lib/ashlar/shell_ipc.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def cargo(target: Path, command: str, *args: str):
    subprocess.run(["cargo", command, "--release", "--offline", "--locked", "--quiet", "--manifest-path",
                    AIROOTFS / "usr/src/ashlar/rust/Cargo.toml", *args], check=True,
                   env={**os.environ, "CARGO_TARGET_DIR": str(target), "RUSTFLAGS": "-C target-cpu=x86-64 -D warnings"})


@functools.cache
def rust_programs() -> Path:
    """The folder with AshlarOS's Rust programs, compiled from this repository."""
    target = Path(tempfile.gettempdir(), f"ashlar-rust-tests-{os.getuid()}")
    # The shell needs GTK's libraries, which a computer that only runs the tests does not have.
    small = ("ashlar-gestures", "ashlar-palm", "ashlar-toplevel", "ashlar-autobrightness", "ashlar-theme", "ashlar-wallpaper", "ashlar-open", "ashlar-ai", "airborne-mcp",
             "airborne-web")
    cargo(target, "build", *(f"--bin={name}" for name in small))
    return target / "release"


def rust_program(name: str) -> str:
    return str(rust_programs() / name)


class RustPrograms(unittest.TestCase):
    def test_every_program_is_built_and_kept_out_of_the_repository(self):
        script = (AIROOTFS / "usr/src/ashlar/build-native.sh").read_text()
        listed = set(re.search(r"RUST_PROGRAMS=\((.*?)\)", script)[1].split())
        self.assertEqual(listed, {p.stem for p in (AIROOTFS / "usr/src/ashlar/rust/src/bin").iterdir()})
        ignored = (ROOT / ".gitignore").read_text()
        for name in listed:
            self.assertIn(f"usr/local/bin/{name}\n", ignored)
        self.assertIn("rust", (PROFILE / "packages.x86_64").read_text().split())

    def test_the_shell_and_the_lock_screen_compile(self):
        # Without the libraries it can be checked, but not linked.
        cargo(rust_programs().parent, "check", "--bin=ashlar-shell-host", "--bin=ashlar-lock-screen", "--bin=ashlar-autorotate",
              "--bin=ashlar-settings", "--bin=ashlar-store", "--bin=ashlar-webapp")

    def test_the_ais_get_an_answer_to_every_request(self):
        requests = [{"id": 1, "method": "initialize"}, {"method": "notifications/initialized"},
                    {"id": "two", "method": "tools/list"}, {"id": 3, "method": "no/such"},
                    {"id": 4, "method": "tools/call", "params": {"name": "run_shell", "arguments": {"command": "echo hé; exit 2"}}},
                    {"id": 5, "method": "tools/call", "params": {"name": "mouse_click", "arguments": {"x": 1}}}]
        lines = "not json\n" + "".join(json.dumps({"jsonrpc": "2.0", **request}) + "\n" for request in requests)
        printed = subprocess.run([rust_program("airborne-mcp")], input=lines, capture_output=True, text=True, check=True, timeout=30)
        answers = {answer["id"]: answer for answer in map(json.loads, printed.stdout.splitlines())}
        self.assertEqual(list(answers), [1, "two", 3, 4, 5])
        self.assertIn("run_shell", {tool["name"] for tool in answers["two"]["result"]["tools"]})
        self.assertEqual(answers[3]["error"]["code"], -32601)
        self.assertEqual(answers[4]["result"], {"isError": True, "content": [{"type": "text", "text": "exit=2\nhé\n"}]})
        self.assertTrue(answers[5]["result"]["isError"])

    def test_the_phone_page_needs_its_token(self):
        with tempfile.TemporaryDirectory() as home:
            with socket.socket() as free:
                free.bind(("127.0.0.1", 0))
                port = free.getsockname()[1]
            page = subprocess.Popen([rust_program("airborne-web")], env={**os.environ, "HOME": home, "AIRBORNE_PORT": str(port)})
            try:
                def status(query: str) -> str:
                    for _ in range(100):
                        try:
                            with socket.create_connection(("127.0.0.1", port), timeout=5) as line:
                                line.sendall(f"GET /{query} HTTP/1.1\r\nHost: x\r\n\r\n".encode())
                                return line.makefile().readline().split()[1]
                        except ConnectionRefusedError:
                            time.sleep(0.05)
                    self.fail("it does not answer")

                self.assertEqual(status(""), "403")
                token_file = Path(home, ".config/airborne/token")
                token = token_file.read_text().strip()
                self.assertEqual(token_file.stat().st_mode & 0o777, 0o600)
                self.assertGreaterEqual(len(token), 24)
                self.assertEqual([status(f"?token={token[:-1]}"), status(f"?token={token}")], ["403", "200"])
            finally:
                page.kill()
                page.wait()

    def test_the_commands_of_the_screens_reach_the_shell(self):
        script = (AIROOTFS / "usr/src/ashlar/build-native.sh").read_text()
        names = re.search(r"SCREENS=\((.*?)\)", script)[1].split()
        ignored = (ROOT / ".gitignore").read_text()
        said = {"ashlar-prism-bar": ("prism-bar", "open"), "airborne-voice": ("airborne", "toggle"), "ashlar-blackout": ("blackout", "open")}
        with tempfile.TemporaryDirectory() as tmp, socket.socket(socket.AF_UNIX) as shell:
            env = {**os.environ, "XDG_RUNTIME_DIR": tmp, "PATH": f"{tmp}:{os.environ['PATH']}"}
            Path(tmp, "brightnessctl").write_text(f'#!/bin/sh\necho "$@" >>{tmp}/brightness; echo 300\n')
            Path(tmp, "brightnessctl").chmod(0o755)

            def run(name: str, *words: str) -> int:
                Path(tmp, name).unlink(missing_ok=True)
                Path(tmp, name).symlink_to(rust_program("ashlar-open"))
                return subprocess.run([f"{tmp}/{name}", *words], env=env, stderr=subprocess.DEVNULL, timeout=10).returncode

            self.assertNotEqual(run("ashlar-home"), 0)  # there is no shell
            self.assertEqual(run("ashlar-blackout", "wake"), 0)  # the screen must come on all the same
            self.assertEqual(Path(tmp, "brightness").read_text().split(), ["set", "50%"])
            # A shell that is on its way is waited for.
            Path(tmp, "ashlar-shell.pid").write_text(str(os.getpid()))
            heard = []

            def answer():
                time.sleep(0.4)
                shell.bind(f"{tmp}/ashlar-shell.sock")
                shell.listen(4)
                for _ in names:
                    client = shell.accept()[0]
                    heard.append(json.loads(client.recv(1024)))
                    client.sendall(b"ok\n")
                    client.close()

            listener = threading.Thread(target=answer)
            listener.start()
            for name in names:
                self.assertIn(f"usr/local/bin/{name}\n", ignored)
                self.assertEqual(run(name), 0, name)
            listener.join(5)
            wanted = [said.get(name, (name.removeprefix("ashlar-"), "toggle")) for name in names]
            self.assertEqual([(command["surface"], command["action"]) for command in heard], wanted)

    def crash_the_shell(self, tmp: str, *files: str, desktop_runs: bool = True) -> list[str] | None:
        """What is in the runtime folder when the shell runs again after a crash. None when it does not."""
        run = Path(tmp)
        with socket.socket(socket.AF_UNIX) as display, open(run / "wayland-1.lock", "w") as lock:
            display.bind(f"{tmp}/wayland-1")
            if desktop_runs:
                fcntl.flock(lock, fcntl.LOCK_EX)
            for name in (*files, "ashlar-shell.sock"):  # the socket is left behind by the crash
                (run / name).touch()
            (run / "ashlar-shell-host").write_text(
                f'#!/bin/bash\n[[ -e "{tmp}/crashed" ]] && {{ sleep 0.3; ls "{tmp}" >"{tmp}/after"; exit 0; }}\n'
                f'touch "{tmp}/crashed"; exit 1\n')
            for screen in ("home", "prism-bar"):
                (run / f"ashlar-{screen}").write_text(f'#!/bin/bash\ntouch "{tmp}/{screen}-$1"\n')
            script = (AIROOTFS / "usr/local/bin/ashlar-shell-run").read_text()
            (run / "run").write_text(script.replace("/usr/local/bin", tmp))
            for name in ("ashlar-shell-host", "ashlar-home", "ashlar-prism-bar", "run"):
                (run / name).chmod(0o755)
            subprocess.run([run / "run"], check=True, stderr=subprocess.DEVNULL,
                           env={**os.environ, "XDG_RUNTIME_DIR": tmp, "WAYLAND_DISPLAY": "wayland-1"})
            return (run / "after").read_text().split() if (run / "after").exists() else None

    def test_home_or_taskbar_returns_after_the_shell_crashed(self):
        for files, expected in ((["ashlar-desktop-mode"], {"prism-bar-open"}), (["ashlar-home.open"], {"home-open"}),
                                (["ashlar-home.open", "ashlar-desktop-mode"], {"home-open"}), ([], set())):
            with tempfile.TemporaryDirectory() as tmp:
                after = self.crash_the_shell(tmp, *files)
                self.assertEqual({name for name in after if name.endswith("-open")}, expected, files)
                self.assertNotIn("ashlar-shell.sock", after)

    def test_shell_does_not_outlive_its_desktop(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertIsNone(self.crash_the_shell(tmp, "ashlar-desktop-mode", desktop_runs=False))

    def test_rust_never_replaces_part_of_an_older_system(self):
        """A newer llvm-libs alone leaves Mesa without its library, and then the desktop does not start."""
        script = (AIROOTFS / "usr/src/ashlar/build-native.sh").read_text()
        step = script[script.index("# Tablets installed before AshlarOS used Rust"):script.index("if command -v cargo")]
        step = step.replace("command -v cargo", "false").replace('"$EUID" == 0', "1 == 1")
        for installed, expected in (("mesa llvm-libs", False), ("mesa", True)):
            with tempfile.TemporaryDirectory() as tmp:
                stub = Path(tmp, "pacman")
                stub.write_text(f"""#!/bin/bash
case "$1" in
    -Sp) printf '%s\\n' llvm-libs llvm rust ;;
    -Qq) for p in "${{@:2}}"; do [[ " {installed} " == *" $p "* ]] && echo "$p"; done; true ;;
    -S) touch "{tmp}/installed" ;;
esac
""")
                stub.chmod(0o755)
                subprocess.run(["bash", "-euo", "pipefail", "-c", step], check=True, stdout=subprocess.DEVNULL,
                               env={**os.environ, "PATH": f"{tmp}:{os.environ['PATH']}"})
                self.assertEqual(Path(tmp, "installed").exists(), expected, installed)

    def test_shared_code(self):
        """The tests inside of the Rust code: JSON, icons, pairing of windows, the movement of Cascade 3D."""
        cargo(rust_programs().parent, "test", "--lib")

    def test_the_shell_starts_again_after_a_crash(self):
        script = (AIROOTFS / "usr/local/bin/ashlar-shell-run").read_text()
        for ends, wanted in (("exit 0", 1), ("[[ $(wc -l < $RUNS) == 3 ]]", 3)):
            with (tempfile.TemporaryDirectory() as tmp, socket.socket(socket.AF_UNIX) as desktop,
                  open(f"{tmp}/wayland-1.lock", "w") as lock):
                desktop.bind(f"{tmp}/wayland-1")
                fcntl.flock(lock, fcntl.LOCK_EX)  # as a running desktop does
                Path(tmp, "host").write_text(f"#!/bin/bash\necho >> $RUNS\n{ends}\n")
                Path(tmp, "host").chmod(0o755)
                Path(tmp, "run").write_text(script.replace("/usr/local/bin/ashlar-shell-host", f"{tmp}/host")
                                            .replace("sleep 1", ":"))
                env = {**os.environ, "RUNS": f"{tmp}/runs", "XDG_RUNTIME_DIR": tmp, "WAYLAND_DISPLAY": "wayland-1"}
                subprocess.run(["bash", f"{tmp}/run"], env=env, check=True, timeout=20, stderr=subprocess.DEVNULL)
                self.assertEqual(len(Path(tmp, "runs").read_text().splitlines()), wanted)

    def test_gestures_do_what_the_swipe_means(self):
        for swipe, wanted in {
            "0.98 0.5 0.7 0.5 100 1 0": "rail",
            "0.01 0.5 0.3 0.5 100 1 0": "none",  # the left edge is no longer a switcher
            "0.01 0.5 0.3 0.5 100 1 0 0 1": "none",
            "0.5 0.02 0.5 0.6 300 1 0": "close-active",
            "0.5 0.02 0.1 0.4 300 1 0": "snap-left",
            "0.5 0.02 0.9 0.4 300 1 0": "snap-right",
            "0.5 0.99 0.5 0.7 100 1 0": "keyboard",
            "0.5 0.99 0.5 0.7 400 1 0": "home",
            "0.5 0.99 0.5 0.7 100 1 0 0 1": "cascade",  # cover off: swipe up opens Cascade
            "0.5 0.99 0.5 0.7 400 1 0 0 1": "cascade",
            "0.7 0.98 0.4 0.97 120 1 0 0 1": "next-window",  # bottom, finger moves left
            "0.3 0.98 0.6 0.97 120 1 0 0 1": "prev-window",
            "0.7 0.86 0.4 0.86 140 1 0 0 1": "next-window",  # a fingertip above the bezel
            "0.97 0.88 0.70 0.88 140 1 0 0 1": "next-window",  # the bottom corner is not the side rail
            "0.7 0.98 0.4 0.97 120 1 0": "none",  # the same swipe does nothing with the cover on
            "0.7 0.5 0.3 0.5 100 3 0": "next-window",
            "0.98 0.5 0.7 0.5 100 1 1": "none",  # a thumb on a controller
            "0.98 0.5 0.7 0.5 100 2 1": "rail",
            "0.5 0.02 0.5 0.3 100 1 0 90": "rail",  # the same edge with the tablet turned
        }.items():
            done = subprocess.run([rust_program("ashlar-gestures"), "--test-eval", *swipe.split()],
                                  capture_output=True, text=True)
            self.assertEqual(done.stdout.strip(), wanted, swipe)

    def test_window_list_is_empty_without_a_desktop(self):
        env = {k: v for k, v in os.environ.items() if k != "WAYLAND_DISPLAY"}
        done = subprocess.run([rust_program("ashlar-toplevel"), "list"], capture_output=True, text=True,
                              env={**env, "XDG_RUNTIME_DIR": "/nonexistent"})
        self.assertEqual((done.returncode, done.stdout), (0, "[]\n"))


class IsoPermissions(unittest.TestCase):
    """mkarchiso drops every mode bit that file_permissions does not list."""

    def setUp(self):
        out = subprocess.check_output(
            ["bash", "-c", f'declare -A file_permissions; source "{PROFILE}/profiledef.sh"; '
             'for k in "${!file_permissions[@]}"; do echo "$k ${file_permissions[$k]}"; done'], text=True)
        self.perms = dict(line.split(" ", 1) for line in out.splitlines())

    def test_downloaded_apps_stay_executable(self):
        for path in ("/opt/brave-bin/", "/opt/emberos/", "/opt/localsend/", "/usr/local/bin/brightguard"):
            self.assertEqual(self.perms.get(path), "0:0:0755", path)

    def test_every_shipped_script_is_executable(self):
        for d in ("usr/local/bin", "usr/local/sbin"):
            tracked = subprocess.check_output(["git", "ls-files", d], cwd=AIROOTFS, text=True).split()
            for f in tracked:
                self.assertEqual(self.perms.get(f"/{f}"), "0:0:0755", f)


class Games(unittest.TestCase):
    def setUp(self):
        loader = SourceFileLoader("ashlar_games", str(BIN / "ashlar-games"))
        self.games = importlib.util.module_from_spec(importlib.util.spec_from_loader("ashlar_games", loader))
        loader.exec_module(self.games)

    def test_released_ember_package_is_found(self):
        """Ember's package starts with AppRun; without it every tap downloaded Ember again."""
        with tempfile.TemporaryDirectory() as tmp:
            run = Path(tmp) / "AppRun"
            run.write_text("#!/bin/sh\n")
            run.chmod(0o755)
            with mock.patch.object(self.games, "USER_EMBER_DIR", Path(tmp) / "none"), \
                    mock.patch.object(self.games, "SYS_EMBER_DIR", Path(tmp)):
                self.assertEqual(self.games.find_ember(), run)

    def test_failed_download_says_so_and_returns_home(self):
        calls = []
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": tmp}), \
                mock.patch.dict(self.games.GAMES, {"ember": ("Ember OS", lambda: None, lambda: None)}), \
                mock.patch.object(self.games.subprocess, "run", side_effect=lambda a, **k: calls.append(a)), \
                mock.patch.object(self.games.subprocess, "Popen", side_effect=lambda a, **k: calls.append(a)):
            self.assertEqual(self.games.launch_game("ember", True, None), 1)
        self.assertIn("Downloading Ember OS", calls[0])
        self.assertIn("Ember OS could not be downloaded", calls[1])
        self.assertEqual(calls[2], ["/usr/local/bin/ashlar-home", "open"])

    def test_launch_follows_current_orientation_by_default(self):
        for target in ("ember", "brightguard"):
            with mock.patch.object(self.games.sys, "argv", ["ashlar-games", "launch", target]), \
                    mock.patch.object(self.games, "launch_game", return_value=0) as launch:
                self.assertEqual(self.games.main(), 0)
            launch.assert_called_once_with(target, False, None)

        calls = []
        fake_exe = Path("/bin/true")
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": tmp}), \
                mock.patch.dict(self.games.GAMES, {"ember": ("Ember OS", lambda: fake_exe, lambda: None)}), \
                mock.patch.object(self.games.subprocess, "run", side_effect=lambda a, **k: calls.append(a) or mock.Mock(returncode=0)), \
                mock.patch.object(self.games.subprocess, "Popen", return_value=mock.Mock(poll=lambda: 0, wait=lambda: 0)):
            self.assertEqual(self.games.launch_game("ember"), 0)
        self.assertFalse(any("game-portrait-enter" in c or "game-portrait-exit" in c for c in calls))

    def test_portrait_flags_still_enable_game_mode(self):
        for argv, expected in [
            (["ashlar-games", "launch", "ember", "--portrait"], ("ember", True, None)),
            (["ashlar-games", "launch", "brightguard", "--transform", "270"], ("brightguard", True, "270")),
            (["ashlar-games", "launch", "ember", "--landscape"], ("ember", False, None)),
            (["ashlar-games", "launch", "ember", "--follow"], ("ember", False, None)),
        ]:
            with mock.patch.object(self.games.sys, "argv", argv), \
                    mock.patch.object(self.games, "launch_game", return_value=0) as launch:
                self.assertEqual(self.games.main(), 0)
            launch.assert_called_once_with(*expected)

        calls = []
        fake_exe = Path("/bin/true")
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": tmp}), \
                mock.patch.dict(self.games.GAMES, {"ember": ("Ember OS", lambda: fake_exe, lambda: None)}), \
                mock.patch.object(self.games.subprocess, "run", side_effect=lambda a, **k: calls.append(a) or mock.Mock(returncode=0)), \
                mock.patch.object(self.games.subprocess, "Popen", return_value=mock.Mock(poll=lambda: 0, wait=lambda: 0)):
            self.assertEqual(self.games.launch_game("ember", True, "270"), 0)
        self.assertIn(["/usr/local/bin/ashlar-autorotate", "game-portrait-enter", "270"], calls)
        self.assertIn(["/usr/local/bin/ashlar-autorotate", "game-portrait-exit"], calls)

    def test_shipped_launchers_do_not_force_portrait(self):
        shipped = [
            AIROOTFS / "usr/share/applications/ashlar-brightguard.desktop",
            AIROOTFS / "usr/share/applications/ashlar-emberos.desktop",
            AIROOTFS / "home/ashlar/.config/ashlar/tiles.json",
            AIROOTFS / "usr/src/ashlar/rust/src/store.rs",
            AIROOTFS / "usr/src/ashlar/rust/src/bin/ashlar-settings/pages.rs",
            AIROOTFS / "usr/src/ashlar/rust/src/bin/airborne-mcp.rs",
            AIROOTFS / "usr/src/ashlar/rust/src/airborne-web.html",
        ]
        for path in shipped:
            self.assertNotIn("--portrait", path.read_text(), str(path))
        tiles_rs = (AIROOTFS / "usr/src/ashlar/rust/src/tiles.rs").read_text()
        default_tiles = tiles_rs.split("const DEFAULT_TILES", 1)[1].split("]\"##;", 1)[0]
        self.assertNotIn("--portrait", default_tiles)

    def test_ember_loads_touch_shim_only_for_ember(self):
        fake_exe = Path("/bin/true")
        with tempfile.TemporaryDirectory() as tmp:
            fake_so = Path(tmp) / "libashlar-ember-touch.so"
            fake_so.write_bytes(b"")
            seen_envs = {}

            def record_popen(target):
                def _popen(cmd, **kwargs):
                    if cmd[0] == str(fake_exe):
                        seen_envs[target] = kwargs.get("env", {})
                    return mock.Mock(poll=lambda: 0, wait=lambda: 0)
                return _popen

            with mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": tmp}, clear=False), \
                    mock.patch.object(self.games, "EMBER_TOUCH_LIB", fake_so), \
                    mock.patch.dict(self.games.GAMES, {
                        "ember": ("Ember OS", lambda: fake_exe, lambda: None),
                        "brightguard": ("Brightguard", lambda: fake_exe, lambda: None),
                    }), \
                    mock.patch.object(self.games.subprocess, "run", return_value=mock.Mock(returncode=0)):
                os.environ.pop("LD_PRELOAD", None)
                with mock.patch.object(self.games.subprocess, "Popen", side_effect=record_popen("ember")):
                    self.assertEqual(self.games.launch_game("ember"), 0)
                with mock.patch.object(self.games.subprocess, "Popen", side_effect=record_popen("brightguard")):
                    self.assertEqual(self.games.launch_game("brightguard"), 0)

            self.assertIn(str(fake_so), seen_envs["ember"].get("LD_PRELOAD", ""))
            self.assertNotIn(str(fake_so), seen_envs["brightguard"].get("LD_PRELOAD", ""))
            self.assertEqual({env.get("SDL_VIDEO_WAYLAND_ALLOW_LIBDECOR") for env in seen_envs.values()}, {"0"})

    def test_build_native_compiles_ember_touch_baseline_x86_64(self):
        script = (AIROOTFS / "usr/src/ashlar/build-native.sh").read_text()
        self.assertIn("libashlar-ember-touch.so", script)
        self.assertIn("ember_touch_preload.rs", script)
        self.assertIn("-C target-cpu=x86-64", script)


class FaceUnlock(unittest.TestCase):
    def test_lock_looks_for_the_file_enroll_writes(self):
        self.assertIn('f"{user}.npy"', (BIN / "faceunlock").read_text())
        lock_screen = AIROOTFS / "usr/src/ashlar/rust/src/bin/ashlar-lock-screen/main.rs"
        settings = AIROOTFS / "usr/src/ashlar/rust/src/bin/ashlar-settings/pages.rs"
        for file in (lock_screen, settings, BIN / "ashlar-autostart"):
            self.assertIn("/etc/keyboardpop/face/ashlar.npy", file.read_text(), file.name)


class LockScreen(unittest.TestCase):
    """`ashlar-lock` must bring the lock screen back until it was unlocked, or nobody can get in anymore."""

    def lock(self, new: str | None, old: str | None, desktop_runs: bool = True) -> tuple[int, list[str], bool]:
        """How it ended, which lock screens ran, and whether the tablet still counts as locked"""
        with (tempfile.TemporaryDirectory() as tmp, socket.socket(socket.AF_UNIX) as desktop,
              open(f"{tmp}/wayland-1.lock", "w") as held):
            desktop.bind(f"{tmp}/wayland-1")
            if desktop_runs:
                fcntl.flock(held, fcntl.LOCK_EX)  # as a running desktop does
            for name, ends in (("ashlar-lock-screen", new), ("ashlar-lock-old", old)):
                if ends is not None:
                    Path(tmp, name).write_text(f'#!/bin/bash\n[[ -s "{tmp}/ashlar-lock.pid" ]] || exit 0\n'
                                               f'echo {name} >> "{tmp}/ran"\nn=$(wc -l < "{tmp}/ran")\n{ends}\n')
                    Path(tmp, name).chmod(0o755)
            script = (BIN / "ashlar-lock").read_text().replace("/usr/local/bin", tmp)
            Path(tmp, "lock").write_text(re.sub(r"\n    sleep .*", "", script))
            done = subprocess.run(["bash", f"{tmp}/lock"], timeout=20, stderr=subprocess.DEVNULL, check=False,
                                  env={**os.environ, "XDG_RUNTIME_DIR": tmp, "WAYLAND_DISPLAY": "wayland-1"})
            return done.returncode, Path(tmp, "ran").read_text().split(), Path(tmp, "ashlar-lock.pid").exists()

    def test_it_comes_back_until_it_was_unlocked(self):
        new, old = "ashlar-lock-screen", "ashlar-lock-old"
        self.assertEqual(self.lock("exit 0", None), (0, [new], False))
        self.assertEqual(self.lock("((n == 21))", None), (0, [new] * 21, False))
        self.assertEqual(self.lock("((n == 3)) || kill -9 $$", None), (0, [new] * 3, False))
        self.assertEqual(self.lock(None, "((n == 3))"), (0, [old] * 3, False))  # a tablet that could not build it yet

    def test_it_ends_with_its_desktop(self):
        self.assertEqual(self.lock("exit 1", None, desktop_runs=False), (1, ["ashlar-lock-screen"], False))

    def test_only_one_runs(self):
        with tempfile.TemporaryDirectory() as tmp, open(f"{tmp}/ashlar-lock.lock", "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            subprocess.run(["bash", BIN / "ashlar-lock"], check=True, timeout=20,
                           env={**os.environ, "XDG_RUNTIME_DIR": tmp})
            self.assertFalse(Path(tmp, "ashlar-lock.pid").exists())


class ShellIpc(unittest.TestCase):
    def test_slow_daemon_does_not_trigger_a_second_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = f"{tmp}/s.sock"
            srv = socket.socket(socket.AF_UNIX)
            srv.bind(path)
            srv.listen(1)

            def slow():
                conn, _ = srv.accept()
                conn.recv(1024)
                time.sleep(0.5)
                conn.close()

            t = threading.Thread(target=slow)
            t.start()
            with mock.patch.dict(os.environ, {"ASHLAR_SHELL_SOCK": path}):
                self.assertTrue(load_shell_ipc().send_shell_cmd("rail", "toggle", timeout=0.1))
            t.join()
            srv.close()
            # Nobody listening: the caller must still fall back to opening it itself
            with mock.patch.dict(os.environ, {"ASHLAR_SHELL_SOCK": path}):
                self.assertFalse(load_shell_ipc().send_shell_cmd("rail", "toggle", timeout=0.1))

    def test_lock_state_ignores_stale_pid_files(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": tmp}):
            ipc = load_shell_ipc()
            self.assertFalse(ipc.screen_locked())
            (Path(tmp) / "ashlar-lock.pid").write_text(str(os.getpid()))
            self.assertTrue(ipc.screen_locked())
            (Path(tmp) / "ashlar-lock.pid").write_text("99999999")
            self.assertFalse(ipc.screen_locked())


@unittest.skipUnless(shutil.which("gcc"), "needs gcc")
class FingerFollowingSwipe(unittest.TestCase):
    """The side menu must hear about a swipe while the finger is still down, not after it lifts."""

    def test_right_edge_swipe_streams_positions(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = rust_program("ashlar-gestures")
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
            sock.bind(f"{tmp}/ashlar-drag.sock")
            sock.settimeout(2)
            env = {**os.environ, "XDG_RUNTIME_DIR": tmp, "HOME": tmp}
            proc = subprocess.Popen([exe, "--replay"], stdin=subprocess.PIPE, env=env)

            def frame(*events):
                proc.stdin.write(b"".join(struct.pack("llHHi", 0, 0, *e) for e in (*events, (0, 0, 0))))
                proc.stdin.flush()
                time.sleep(0.01)

            frame((3, 0x2F, 0), (3, 0x39, 1), (3, 0x35, 9950), (3, 0x36, 5000))
            for x in (9700, 9400, 9000):
                frame((3, 0x35, x))
            heard = [sock.recv(128).decode().split() for _ in range(3)]
            self.assertEqual([m[1] for m in heard], ["begin", "move", "move"])
            self.assertEqual({m[0] for m in heard}, {"rail"})
            self.assertAlmostEqual(float(heard[-1][2]), 0.10, places=3)
            frame((3, 0x39, -1))
            self.assertEqual(sock.recv(128).decode().split()[1], "end")
            proc.stdin.close()
            proc.wait(5)
            sock.close()


    def test_window_follows_a_pull_from_the_top_edge(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = rust_program("ashlar-gestures")
            drag = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
            drag.bind(f"{tmp}/ashlar-drag.sock")
            drag.settimeout(2)
            env = {**os.environ, "XDG_RUNTIME_DIR": tmp, "HOME": tmp}
            proc = subprocess.Popen([exe, "--replay"], stdin=subprocess.PIPE, env=env)

            def frame(*events):
                proc.stdin.write(b"".join(struct.pack("llHHi", 0, 0, *e) for e in (*events, (0, 0, 0))))
                proc.stdin.flush()
                time.sleep(0.01)

            frame((3, 0x2F, 0), (3, 0x39, 1), (3, 0x35, 5000), (3, 0x36, 100))
            for y in (800, 1500):
                frame((3, 0x36, y))
            frame((3, 0x39, -1))
            heard = [drag.recv(128).decode().split() for _ in range(4)]
            self.assertEqual([m[:2] for m in heard], [["window", p] for p in ("begin", "move", "move", "cancel")])
            self.assertAlmostEqual(float(heard[2][2]), 0.15, places=3)
            self.assertAlmostEqual(float(heard[2][3]), 0.5, places=3)
            proc.stdin.close()
            proc.wait(5)
            drag.close()

    def test_bottom_swipe_slides_the_windows_while_the_finger_is_down(self):
        """Cover off: a sideways swipe along the bottom streams a slide, and does not wait for the lift."""
        with tempfile.TemporaryDirectory() as tmp:
            exe = rust_program("ashlar-gestures")
            drag = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
            drag.bind(f"{tmp}/ashlar-drag.sock")
            drag.settimeout(2)
            env = {**os.environ, "XDG_RUNTIME_DIR": tmp, "HOME": tmp, "ASHLAR_GESTURE_AWAY": "1"}
            proc = subprocess.Popen([exe, "--replay"], stdin=subprocess.PIPE, env=env)

            def frame(*events):
                proc.stdin.write(b"".join(struct.pack("llHHi", 0, 0, *e) for e in (*events, (0, 0, 0))))
                proc.stdin.flush()
                time.sleep(0.02)

            frame((3, 0x2F, 0), (3, 0x39, 1), (3, 0x35, 7000), (3, 0x36, 9000))
            for x in (6400, 5000, 4000):
                frame((3, 0x35, x))
            frame((3, 0x39, -1))
            heard = [drag.recv(128).decode().split() for _ in range(5)]
            self.assertEqual([m[0] for m in heard], ["slide"] * 5)
            self.assertEqual([m[1] for m in heard], ["begin", "move", "move", "move", "end"])
            self.assertAlmostEqual(float(heard[0][2]), 0.70, places=2)  # where the finger landed
            self.assertAlmostEqual(float(heard[-2][2]), 0.40, places=2)
            proc.stdin.close()
            proc.wait(5)
            drag.close()

    def test_bottom_swipe_does_not_slide_while_the_cover_is_on(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = rust_program("ashlar-gestures")
            drag = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
            drag.bind(f"{tmp}/ashlar-drag.sock")
            drag.settimeout(0.4)
            env = {**os.environ, "XDG_RUNTIME_DIR": tmp, "HOME": tmp, "ASHLAR_GESTURE_AWAY": "0"}
            proc = subprocess.Popen([exe, "--replay"], stdin=subprocess.PIPE, env=env)

            def frame(*events):
                proc.stdin.write(b"".join(struct.pack("llHHi", 0, 0, *e) for e in (*events, (0, 0, 0))))
                proc.stdin.flush()
                time.sleep(0.02)

            frame((3, 0x2F, 0), (3, 0x39, 1), (3, 0x35, 7000), (3, 0x36, 9000))
            for x in (6400, 4000):
                frame((3, 0x35, x))
            frame((3, 0x39, -1))
            with self.assertRaises(TimeoutError):
                drag.recv(128)
            proc.stdin.close()
            proc.wait(5)
            drag.close()

    def test_touchpad_swipes_switch_or_open_cascade(self):
        # Millimetres: right and down are positive. Three fingers left is the next window.
        for swipe, wanted in {
            "-20 1 3": "next-window",
            "20 1 3": "prev-window",
            "1 -20 3": "cascade",
            "1 20 3": "none",
            "-20 0 2": "none",  # two fingers slide while they move, not when they lift
            "8 0 3": "none",
        }.items():
            done = subprocess.run([rust_program("ashlar-gestures"), "--test-pad", *swipe.split()],
                                  capture_output=True, text=True)
            self.assertEqual(done.stdout.strip(), wanted, swipe)

    def test_two_fingers_follow_cascade_or_slide_the_windows(self):
        """The touchpad reports 32 units per millimetre. Two fingers stream that distance to Cascade while
        it is open, and otherwise slide the windows as a finger along the bottom of the screen does."""
        exe = rust_program("ashlar-gestures")

        def swipe(tmp, mark, down=False):
            if mark:
                Path(tmp, "ashlar-cascade").write_text("")
            drag = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
            drag.bind(f"{tmp}/ashlar-drag.sock")
            drag.settimeout(0.4 if down else 2)
            env = {**os.environ, "XDG_RUNTIME_DIR": tmp, "HOME": tmp}
            proc = subprocess.Popen([exe, "--replay-pad"], stdin=subprocess.PIPE, env=env)

            def frame(*events):
                proc.stdin.write(b"".join(struct.pack("llHHi", 0, 0, *e) for e in (*events, (0, 0, 0))))
                proc.stdin.flush()
                time.sleep(0.02)

            frame((3, 0x2F, 0), (3, 0x39, 1), (3, 0x35, 1500), (3, 0x36, 800),
                  (3, 0x2F, 1), (3, 0x39, 2), (3, 0x35, 1800), (3, 0x36, 800))
            axis = 0x36 if down else 0x35
            start = 800 if down else 1500
            for d in (-320, -640):
                if down:
                    frame((3, 0x2F, 0), (3, axis, start - d), (3, 0x2F, 1), (3, axis, start - d))
                else:
                    frame((3, 0x2F, 0), (3, axis, 1500 + d), (3, 0x2F, 1), (3, axis, 1800 + d))
            frame((3, 0x2F, 0), (3, 0x39, -1), (3, 0x2F, 1), (3, 0x39, -1))
            return drag, proc

        # Two fingers up or down scroll the app, as before.
        with tempfile.TemporaryDirectory() as tmp:
            drag, proc = swipe(tmp, False, down=True)
            with self.assertRaises(TimeoutError):
                drag.recv(128)
            proc.stdin.close()
            proc.wait(5)
            drag.close()

        # Sideways with Cascade closed: the windows slide. A replay's pad is 100 mm wide, the whole screen.
        with tempfile.TemporaryDirectory() as tmp:
            drag, proc = swipe(tmp, False)
            heard = [drag.recv(128).decode().split() for _ in range(4)]
            self.assertEqual([m[:2] for m in heard], [["slide", p] for p in ("begin", "move", "move", "end")])
            self.assertAlmostEqual(float(heard[0][2]), 0.5, places=2)
            self.assertAlmostEqual(float(heard[-1][2]), 0.3, places=2)
            proc.stdin.close()
            proc.wait(5)
            drag.close()

        # The first move is still more down than sideways, so the windows stay put. Once sideways leads, it slides.
        with tempfile.TemporaryDirectory() as tmp:
            drag = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
            drag.bind(f"{tmp}/ashlar-drag.sock")
            drag.settimeout(2)
            env = {**os.environ, "XDG_RUNTIME_DIR": tmp, "HOME": tmp}
            proc = subprocess.Popen([exe, "--replay-pad"], stdin=subprocess.PIPE, env=env)

            def frame(*events):
                proc.stdin.write(b"".join(struct.pack("llHHi", 0, 0, *e) for e in (*events, (0, 0, 0))))
                proc.stdin.flush()
                time.sleep(0.02)

            frame((3, 0x2F, 0), (3, 0x39, 1), (3, 0x35, 1500), (3, 0x36, 800),
                  (3, 0x2F, 1), (3, 0x39, 2), (3, 0x35, 1800), (3, 0x36, 800))
            frame((3, 0x2F, 0), (3, 0x35, 1500 - 128), (3, 0x36, 800 + 160),
                  (3, 0x2F, 1), (3, 0x35, 1800 - 128), (3, 0x36, 800 + 160))
            frame((3, 0x2F, 0), (3, 0x35, 1500 - 640), (3, 0x36, 800 + 192),
                  (3, 0x2F, 1), (3, 0x35, 1800 - 640), (3, 0x36, 800 + 192))
            frame((3, 0x2F, 0), (3, 0x39, -1), (3, 0x2F, 1), (3, 0x39, -1))
            heard = [drag.recv(128).decode().split() for _ in range(3)]
            self.assertEqual([m[:2] for m in heard], [["slide", p] for p in ("begin", "move", "end")])
            proc.stdin.close()
            proc.wait(5)
            drag.close()

        def replay(frames):
            with tempfile.TemporaryDirectory() as tmp:
                drag = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
                drag.bind(f"{tmp}/ashlar-drag.sock")
                drag.settimeout(0.5)
                env = {**os.environ, "XDG_RUNTIME_DIR": tmp, "HOME": tmp}
                proc = subprocess.Popen([exe, "--replay-pad"], stdin=subprocess.PIPE, env=env)

                def frame(*events):
                    proc.stdin.write(b"".join(struct.pack("llHHi", 0, 0, *e) for e in (*events, (0, 0, 0))))
                    proc.stdin.flush()
                    time.sleep(0.02)

                for events in frames:
                    frame(*events)
                heard = []
                while True:
                    try:
                        heard.append(drag.recv(128).decode().split())
                    except TimeoutError:
                        break
                proc.stdin.close()
                proc.wait(5)
                drag.close()
                return heard

        land = [(3, 0x2F, 0), (3, 0x39, 1), (3, 0x35, 1500), (3, 0x36, 800),
                (3, 0x2F, 1), (3, 0x39, 2), (3, 0x35, 1800), (3, 0x36, 800)]
        lift = [(3, 0x2F, 0), (3, 0x39, -1), (3, 0x2F, 1), (3, 0x39, -1)]

        def moved(dx, dy):
            return [(3, 0x2F, 0), (3, 0x35, 1500 + dx), (3, 0x36, 800 + dy),
                    (3, 0x2F, 1), (3, 0x35, 1800 + dx), (3, 0x36, 800 + dy)]

        # Pressing down first, then going left, is still the window slide.
        heard = replay([land, moved(-64, 192), moved(-576, 256), lift])
        self.assertEqual([m[:2] for m in heard], [["slide", p] for p in ("begin", "move", "end")])
        self.assertAlmostEqual(float(heard[-1][2]), 0.32, places=2)

        # Sideways still leads when the swipe also moves well down (20 mm across, 16 mm down).
        heard = replay([land, moved(-640, 512), lift])
        self.assertEqual([m[:2] for m in heard], [["slide", p] for p in ("begin", "move", "end")])
        self.assertAlmostEqual(float(heard[-1][2]), 0.30, places=2)

        # Up or down leading, and going far enough, keeps scrolling.
        heard = replay([land, moved(-128, 448), lift])
        self.assertEqual(heard, [])

        # The pad can report touch up in the same frame as the fingers that are still down.
        heard = replay([land, moved(-640, 0) + [(1, 0x14A, 0)], lift])
        self.assertEqual([m[:2] for m in heard], [["slide", p] for p in ("begin", "move", "end")])
        self.assertAlmostEqual(float(heard[-1][2]), 0.30, places=2)

        # One finger missing for a single frame does not end the slide early.
        heard = replay([
            land,
            moved(-320, 0),
            [(3, 0x2F, 1), (3, 0x39, -1)],
            [(3, 0x2F, 1), (3, 0x39, 3), (3, 0x35, 1800 - 640), (3, 0x36, 800),
             (3, 0x2F, 0), (3, 0x35, 1500 - 640), (3, 0x36, 800)],
            lift,
        ])
        self.assertEqual(heard[0][:2], ["slide", "begin"])
        self.assertEqual(heard[-1][:2], ["slide", "end"])
        self.assertAlmostEqual(float(heard[-1][2]), 0.30, places=2)

        with tempfile.TemporaryDirectory() as tmp:
            drag, proc = swipe(tmp, True)
            heard = [drag.recv(128).decode().split() for _ in range(4)]
            self.assertEqual([m[:2] for m in heard], [["cascade", p] for p in ("begin", "move", "move", "end")])
            self.assertAlmostEqual(float(heard[-1][2]), -20.0, places=1)
            self.assertAlmostEqual(float(heard[-1][3]), 0.0, places=1)
            proc.stdin.close()
            proc.wait(5)
            drag.close()

    def test_stick_games_of_ember_keep_the_left_thumb(self):
        """The thumb of a game with a stick rests where a sideways swipe changes windows; only while that game runs."""
        exe = rust_program("ashlar-gestures")

        def slides(tmp):
            with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as drag:
                Path(tmp, "ashlar-drag.sock").unlink(missing_ok=True)
                drag.bind(f"{tmp}/ashlar-drag.sock")
                drag.settimeout(0.35)
                env = {**os.environ, "XDG_RUNTIME_DIR": tmp, "HOME": tmp, "ASHLAR_GESTURE_AWAY": "1"}
                proc = subprocess.Popen([exe, "--replay"], stdin=subprocess.PIPE, env=env)
                for events in ([(3, 0x2F, 0), (3, 0x39, 1), (3, 0x35, 1500), (3, 0x36, 8800)],
                               [(3, 0x35, 2500)], [(3, 0x35, 4000)], [(3, 0x39, -1)]):
                    proc.stdin.write(b"".join(struct.pack("llHHi", 0, 0, *e) for e in (*events, (0, 0, 0))))
                    proc.stdin.flush()
                    time.sleep(0.02)
                heard = []
                try:
                    while True:
                        heard.append(drag.recv(128).decode().split()[0])
                except TimeoutError:
                    pass
                proc.stdin.close()
                proc.wait(5)
                return "slide" in heard

        with tempfile.TemporaryDirectory() as tmp:
            fake = Path(tmp, "ember-honeyace")
            # Not `sleep`: on some systems that is one program with many names, and ends at once under this one.
            shutil.copy("/usr/bin/bash", fake)
            game = subprocess.Popen([str(fake), "-c", "read"], stdin=subprocess.PIPE)
            try:
                Path(tmp, "ashlar-stick-game.pid").write_text(str(game.pid))
                self.assertFalse(slides(tmp))
            finally:
                game.kill()
                game.communicate()
            self.assertTrue(slides(tmp), "a game that ended without tidying up must not switch the swipes off")
            Path(tmp, "ashlar-stick-game.pid").write_text(str(os.getpid()))
            self.assertTrue(slides(tmp), "another program with that number is no game")

    def test_touches_on_keyboardpop_do_not_trigger_os_gestures(self):
        """Typing or glide-typing on a bottom-docked KeyboardPOP must not slide windows, open the rail, or trigger bottom swipes."""
        exe = rust_program("ashlar-gestures")

        def run_swipe(points, timeout=0.35):
            with tempfile.TemporaryDirectory() as tmp:
                drag = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
                drag.bind(f"{tmp}/ashlar-drag.sock")
                drag.settimeout(timeout)
                shell_hit = []
                shell = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                shell.bind(f"{tmp}/ashlar-shell.sock")
                shell.listen(2)
                shell.settimeout(timeout)

                def watch_shell():
                    try:
                        conn, _ = shell.accept()
                        shell_hit.append(conn.recv(256).decode())
                        conn.sendall(b"ok\n")
                        conn.close()
                    except OSError:
                        pass

                t = threading.Thread(target=watch_shell, daemon=True)
                t.start()
                env = {
                    **os.environ,
                    "XDG_RUNTIME_DIR": tmp,
                    "HOME": tmp,
                    "ASHLAR_GESTURE_AWAY": "1",
                    "ASHLAR_GESTURE_KEYBOARD_RECT": "0,0.75,1,1",
                }
                proc = subprocess.Popen([exe, "--replay"], stdin=subprocess.PIPE, env=env)

                def frame(*events):
                    proc.stdin.write(b"".join(struct.pack("llHHi", 0, 0, *e) for e in (*events, (0, 0, 0))))
                    proc.stdin.flush()
                    time.sleep(0.02)

                x0, y0 = points[0]
                frame((3, 0x2F, 0), (3, 0x39, 1), (3, 0x35, x0), (3, 0x36, y0))
                for x, y in points[1:]:
                    frame((3, 0x35, x), (3, 0x36, y))
                frame((3, 0x39, -1))
                heard = []
                try:
                    while True:
                        heard.append(drag.recv(128).decode().split())
                except TimeoutError:
                    pass
                proc.stdin.close()
                proc.wait(5)
                t.join(timeout=0.5)
                drag.close()
                shell.close()
                return heard, shell_hit

        # Bottom sideways swipe on keyboard -> no slide
        heard, shell_hit = run_swipe([(8500, 9000), (6000, 9000), (2000, 9000)])
        self.assertEqual((heard, shell_hit), ([], []))

        # Right-edge inward swipe on keyboard -> no rail
        heard, shell_hit = run_swipe([(9900, 8800), (8500, 8800), (7000, 8800)])
        self.assertEqual((heard, shell_hit), ([], []))

        # Bottom-edge upward swipe on keyboard -> no Cascade/Home/Keyboard command
        heard, shell_hit = run_swipe([(5000, 9800), (5000, 8200), (5000, 6500)])
        self.assertEqual((heard, shell_hit), ([], []))

        # Right-edge inward swipe ABOVE the keyboard -> still opens rail
        heard, shell_hit = run_swipe([(9900, 3500), (9200, 3500), (8500, 3500)], timeout=0.5)
        self.assertEqual([m[:2] for m in heard], [["rail", "begin"], ["rail", "move"], ["rail", "end"]])
        self.assertEqual(shell_hit, [])


class Rotation(unittest.TestCase):
    def test_rotation_is_stored_where_reloads_keep_it(self):
        script = (AIROOTFS / "usr/src/ashlar/rust/src/bin/ashlar-autorotate.rs").read_text()
        self.assertNotIn("--transform", script)
        rule = (AIROOTFS / "etc/udev/rules.d/71-ashlar-touchscreen.rules").read_text()
        self.assertIn('ENV{WL_OUTPUT}="eDP-1"', rule)


class Themes(unittest.TestCase):
    def test_every_theme_recolors_the_shell(self):
        with tempfile.TemporaryDirectory() as home:
            # Without the screen and the session bus, or it would change the theme of the tablet it runs on
            env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS")}
            env |= {"HOME": home, "XDG_RUNTIME_DIR": home, "GSETTINGS_BACKEND": "memory"}
            env = {k: v for k, v in env.items() if not k.startswith("XDG_") or k == "XDG_RUNTIME_DIR"}
            seen = set()
            for name in ("crystal", "obsidian", "emerald", "amethyst", "ruby", "slate"):
                for mode in ("day", "night"):
                    subprocess.check_output([rust_program("ashlar-theme"), "apply", name, mode], env=env)
                seen.add((Path(home) / ".config/ashlar/theme.css").read_text())
            self.assertEqual(len(seen), 6)


class WayfireConfig(unittest.TestCase):
    def test_bindings_and_rules(self):
        ini = (AIROOTFS / "home/ashlar/.config/wayfire.ini").read_text()
        self.assertRegex(ini, r"(?m)^binding_home = <super>$")
        self.assertIn("ashlar-ctl super", ini)
        self.assertRegex(ini, r"(?m)^always_binding_power = KEY_POWER$")
        self.assertIsNone(re.search(r"(?m)^rule_.*set fullscreen", ini), "Wayfire has no such rule action")

    def test_keyboard_can_open_by_itself(self):
        ini = (AIROOTFS / "home/ashlar/.config/wayfire.ini").read_text()
        self.assertIn("\nenable_input_method_v2 = true\n", ini)
        self.assertIsNone(re.search(r"(?m)^  input-method-v1\b", ini))

    def test_every_ashlar_plugin_is_built_and_described(self):
        ini = (AIROOTFS / "home/ashlar/.config/wayfire.ini").read_text()
        listed = set(re.findall(r"(?m)^  (ashlar-[a-z-]+)", ini))
        built = set(re.findall(r"build_plugin (ashlar-[a-z-]+)", (AIROOTFS / "usr/src/ashlar/build-native.sh").read_text()))
        self.assertEqual(listed, built)
        for name in listed:
            self.assertTrue((AIROOTFS / f"usr/share/wayfire/metadata/{name}.xml").exists(), name)

    def test_flicked_windows_have_one_owner(self):
        """Both Wayfire's grid and ashlar-snap would place a dropped window. And Wayfire stops the session when
        something still listens to a window that is gone."""
        ini = (AIROOTFS / "home/ashlar/.config/wayfire.ini").read_text()
        self.assertIsNone(re.search(r"(?m)^  grid\b", ini))
        snap = (AIROOTFS / "usr/src/ashlar/ashlar-snap/ashlar-snap.cpp").read_text()
        self.assertRegex(snap, r"view_unmapped_signal \*ev\) \{\s+ev->view->erase_data<move_listener_t>")

    def test_blur_knows_about_rotated_screens(self):
        """Wayfire 0.11.0's own blur draws every window squeezed in portrait."""
        ini = (AIROOTFS / "home/ashlar/.config/wayfire.ini").read_text()
        self.assertIsNone(re.search(r"(?m)^  blur\b", ini))
        self.assertNotIn('"mvp", wf::gles::render_target_aligned', (AIROOTFS / "usr/src/ashlar/ashlar-blur/blur-base.cpp").read_text())


class StoreAiApps(unittest.TestCase):
    def test_artcraft_launcher_gets_the_themed_title_bar(self):
        ini = (AIROOTFS / "home/ashlar/.config/wayfire.ini").read_text()
        forced = next(line for line in ini.splitlines() if line.startswith("forced_views"))
        self.assertIn('app_id is "ai.storyteller.artcraft-launcher"', forced)
        frame = (AIROOTFS / "usr/src/ashlar/ashlar-decoration/deco-subsurface.cpp").read_text()
        self.assertIn('{"ai.storyteller.artcraft-launcher", 140, 62}', frame)  # its own buttons are covered
        self.assertIn('{"ai.storyteller.craft-anything", 140, 40}', frame)

    def test_antigravity_has_one_set_of_window_buttons(self):
        source = (AIROOTFS / "usr/src/ashlar/ashlar-decoration/deco-subsurface.cpp").read_text()
        self.assertIn('{"antigravity-app", 100, 41}', source)

    def test_web_apps_have_one_set_of_window_buttons(self):
        """Brave shows its own in every installed website, also with the system's title bar."""
        frame = (AIROOTFS / "usr/src/ashlar/ashlar-decoration/deco-subsurface.cpp").read_text()
        start = frame.index("static bool is_web_app")
        code = frame[start:frame.index("\n}\n", start) + 3]
        # Their own bar takes the place of the title bar, so that there is one.
        self.assertIn("deco->app_has_bar ? thickness : titlebar", frame)
        names = {"brave-kmginadceoohphchbhblodgccgebnbci-Default": 1, "brave-kmginadceoohphchbhblodgccgebnbci-Profile 1": 1,
                 "brave-www.youtube.com__-Default": 0, "chrome-localhost__page.html-Default": 0,
                 "chrome-kmginadceoohphchbhblodgccgebnbci-Default": 1, "brave-browser": 0, "chromium": 0, "x-Default": 0}
        checks = "".join(f'if (is_web_app("{name}") != {wanted}) return 1;' for name, wanted in names.items())
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "a.cpp").write_text(f"#include <string>\n{code}\nint main() {{ {checks} return 0; }}\n")
            subprocess.run(["g++", "-std=c++20", "-o", f"{tmp}/a", f"{tmp}/a.cpp"], check=True)
            subprocess.run([f"{tmp}/a"], check=True)

    def test_other_apps_leave_the_window_buttons_to_the_frame(self):
        source = (AIROOTFS / "usr/src/ashlar/rust/src/app_look.rs").read_text()
        for setting in ("CRAFT_TITLEBAR=system", "GRIDCRAFT_SYSTEM_TITLEBAR=1", "MOZ_GTK_TITLEBAR_DECORATION=none"):
            self.assertIn(f'"--env={setting}"', source)
        self.assertIn("--gtk-version=3", (AIROOTFS / "etc/brave/ashlar-flags.conf").read_text().splitlines())


class TerminalDayMode(unittest.TestCase):
    def test_foot_has_light_colors_and_starts_in_the_current_mode(self):
        ini = (AIROOTFS / "home/ashlar/.config/foot/foot.ini").read_text()
        self.assertIn("[colors-light]", ini)
        self.assertIn("[colors-dark]", ini)
        self.assertIn("initial-color-theme=$colors", (AIROOTFS / "usr/local/bin/foot").read_text())


class SyncRepo(unittest.TestCase):
    def test_a_file_that_was_left_out_is_an_error(self):
        source = (AIROOTFS / "usr/local/bin/ashlar-sync-repo").read_text()
        body = source[source.index("LEFT_OUT:"):source.index("def run_tests(")]
        import sys
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "etc").mkdir()
            Path(tmp, "etc/x.conf").write_text("mine")
            space = {"ROOT": Path(tmp), "REPO_DIR": Path(tmp, "repo"), "EXCLUDED_PATHS": set(), "EXCLUDED_PREFIXES": (),
                     "read_live_bytes": Path.read_bytes, "combine": lambda *_: None, "sys": sys, "os": None, "stat": None}
            exec(body, space)
            self.assertEqual(space["sync_changes"]([{"path": "etc/x.conf", "kind": "changed"}]), 0)
            self.assertEqual(space["LEFT_OUT"], ["etc/x.conf"])
        self.assertIn("return 3", source[source.index("if LEFT_OUT:"):])

    def test_editing_the_same_lines_twice_is_no_clash(self):
        import tempfile
        source = (AIROOTFS / "usr/local/bin/ashlar-sync-repo").read_text()
        body = source[source.index("def combine("):source.index("def git_identity(")]
        with tempfile.TemporaryDirectory() as tmp:
            space = {"BASE_OVERLAY": Path(tmp, "base"), "SENT": Path(tmp, "sent"),
                     "Path": Path, "os_changes": type("Merge", (), {"_combine": staticmethod(lambda mine, base, theirs: None)})}
            exec("from __future__ import annotations\n" + body, space)
            target = Path(tmp, "repo.txt")
            space["BASE_OVERLAY"].mkdir()
            Path(tmp, "base/x").write_bytes(b"shipped")
            target.write_bytes(b"first edit")
            self.assertIsNone(space["combine"]("x", b"second edit", target))
            space["remember_sent"]("x", b"first edit")
            self.assertEqual(space["combine"]("x", b"second edit", target), b"second edit")
            target.write_bytes(b"someone else's edit")
            self.assertIsNone(space["combine"]("x", b"second edit", target))


class SmoothScreen(unittest.TestCase):
    def test_brightness_moves_smoothly(self):
        result = subprocess.run([rust_program("ashlar-autobrightness"), "--self-test"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_panel_self_refresh_stays_off(self):
        options = (AIROOTFS / "etc/modprobe.d/99-ashlar-power.conf").read_text()
        self.assertRegex(options, r"(?m)^options i915 .*enable_psr=0")


class BuiltinApps(unittest.TestCase):
    def test_every_one_can_be_removed_and_its_launcher_exists(self):
        updater = (AIROOTFS / "usr/local/sbin/ashlar-updater").read_text()
        source = (AIROOTFS / "usr/src/ashlar/rust/src/apps.rs").read_text()
        entries = re.search(r"const REMOVABLE.*?= \[\n(.*?)\n\];", source, re.S)[1]
        apps = re.findall(r'\("(.*?)", "(.*?)", &\[', entries)
        self.assertEqual(len(apps), 5)
        for app, launcher in apps:
            self.assertRegex(updater, rf"(?m)^ +{app}\) rm -r?f /")
            self.assertTrue((AIROOTFS / f"usr/share/applications/{launcher}.desktop").is_file())


class DarkMode(unittest.TestCase):
    def test_the_saved_mode_is_read(self):
        spec = importlib.util.spec_from_file_location("theme_follow", AIROOTFS / "usr/local/lib/ashlar/theme_follow.py")
        theme = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(theme)
        with tempfile.TemporaryDirectory() as tmp:
            settings = Path(tmp, "settings.json")
            self.assertEqual(theme.color_mode(settings), "day")
            for text, mode in (('{"color_mode": "night"}', "night"), ('{"color_mode": "day"}', "day"), ("broken", "day")):
                settings.write_text(text)
                self.assertEqual(theme.color_mode(settings), mode)

    def test_an_update_puts_the_chosen_theme_back(self):
        update = (AIROOTFS / "usr/local/sbin/ashlar-self-update").read_text()
        self.assertGreater(update.index("ashlar-theme restore"), update.index('renew_home "$stage"'))


class StoreWebApps(unittest.TestCase):
    def test_every_entry_has_an_icon(self):
        # That each has a recipe, and the other way round, is tested in store.rs.
        catalog = json.loads((AIROOTFS / "home/ashlar/.config/ashlar/store-catalog.json").read_text())
        entries = [app for app in catalog if app["backend"] == "web"]
        self.assertTrue(entries)
        for entry in entries:
            self.assertTrue((AIROOTFS / entry["icon_name"].lstrip("/")).is_file())


if __name__ == "__main__":
    unittest.main()
