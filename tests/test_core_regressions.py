#!/usr/bin/env python3
"""Guards for bugs that shipped in v0.1.0-alpha.1. Needs no display and no Arch system."""

from __future__ import annotations

import array
import ast
import fcntl
import functools
import importlib.util
import json
import math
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
import types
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
    small = ("ashlar-gestures", "ashlar-toplevel", "ashlar-autobrightness", "airborne-mcp", "airborne-web")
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
        cargo(rust_programs().parent, "check", "--bin=ashlar-shell-host", "--bin=ashlar-lock-screen", "--bin=ashlar-autorotate")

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

    def test_home_knows_the_same_removable_apps_as_the_store(self):
        """Home and the screens in Python each have the list, until the last of those is in Rust too."""
        sys.path.insert(0, str(AIROOTFS / "usr/local/lib/ashlar"))
        import builtin_apps

        source = (AIROOTFS / "usr/src/ashlar/rust/src/apps.rs").read_text()
        entries = re.search(r"const REMOVABLE.*?= \[\n(.*?)\n\];", source, re.S)[1]
        in_rust = {app: (launcher, " ".join(re.findall(r'"(.*?)"', words)))
                   for app, launcher, words in re.findall(r'\("(.*?)", "(.*?)", &\[(.*?)\]\)', entries)}
        in_python = {app: (*about["launchers"], *about["programs"]) for app, about in builtin_apps.APPS.items()}
        self.assertEqual(in_rust, in_python)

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
            "0.01 0.5 0.3 0.5 100 1 0": "switcher",
            "0.5 0.02 0.5 0.6 300 1 0": "close-active",
            "0.5 0.02 0.1 0.4 300 1 0": "snap-left",
            "0.5 0.02 0.9 0.4 300 1 0": "snap-right",
            "0.5 0.99 0.5 0.7 100 1 0": "keyboard",
            "0.5 0.99 0.5 0.7 400 1 0": "home",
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


class FaceUnlock(unittest.TestCase):
    def test_lock_looks_for_the_file_enroll_writes(self):
        self.assertIn('f"{user}.npy"', (BIN / "faceunlock").read_text())
        lock_screen = AIROOTFS / "usr/src/ashlar/rust/src/bin/ashlar-lock-screen/main.rs"
        for file in (lock_screen, *(BIN / name for name in ("ashlar-lock-old", "ashlar-settings", "ashlar-autostart"))):
            self.assertIn("/etc/keyboardpop/face/ashlar.npy", file.read_text(), file.name)


class LockScreen(unittest.TestCase):
    """`ashlar-lock` must bring the lock screen back until it was unlocked, or nobody can get in anymore."""

    def lock(self, new: str | None, old: str, desktop_runs: bool = True) -> tuple[int, list[str], bool]:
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
        self.assertEqual(self.lock("exit 0", "exit 0"), (0, [new], False))
        self.assertEqual(self.lock("exit 1", "exit 0"), (0, [new, old], False))
        self.assertEqual(self.lock("kill -9 $$", "exit 0"), (0, [new, old], False))
        self.assertEqual(self.lock(None, "((n == 3))"), (0, [old] * 3, False))
        self.assertEqual(self.lock("((n == 21))", "exit 1"), (0, [new, old] * 10 + [new], False))

    def test_it_ends_with_its_desktop(self):
        self.assertEqual(self.lock("exit 1", "exit 0", desktop_runs=False), (1, ["ashlar-lock-screen"], False))

    def test_only_one_runs(self):
        with tempfile.TemporaryDirectory() as tmp, open(f"{tmp}/ashlar-lock.lock", "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            subprocess.run(["bash", BIN / "ashlar-lock"], check=True, timeout=20,
                           env={**os.environ, "XDG_RUNTIME_DIR": tmp})
            self.assertFalse(Path(tmp, "ashlar-lock.pid").exists())

    def test_settings_saves_no_pin_that_cannot_be_entered(self):
        source = (BIN / "ashlar-settings").read_text()
        rule = re.search(r"if not (\(4 <= .*?\)):\n", source)[1]
        for pin, good in {"2580": True, "123456789012": True, "258": False, "1234567890123": False, "abcd": False,
                          "12 34": False, "\u0661\u0662\u0663\u0664": False}.items():
            self.assertEqual(eval(rule, {"val": pin, "len": len}), good, pin)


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


class WindowPictures(unittest.TestCase):
    def test_windows_are_paired_with_the_right_picture(self):
        spec = importlib.util.spec_from_file_location("wp", AIROOTFS / "usr/local/lib/ashlar/window_pictures.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        view = {"role": "toplevel", "mapped": True}
        views = [
            {**view, "id": 9, "app-id": "foot", "title": "same"},
            {**view, "id": 4, "app-id": "foot", "title": "same"},
            {**view, "id": 6, "app-id": "brave", "title": "News"},
            {"id": 1, "role": "desktop-environment", "app-id": "foot", "title": "same"},
        ]
        windows = [
            {"id": 100, "app_id": "brave", "title": "News"},
            {"id": 101, "app_id": "foot", "title": "same"},
            {"id": 102, "app_id": "foot", "title": "same"},
            {"id": "__desktop__", "app_id": "Desktop", "title": "Desktop"},
        ]
        self.assertEqual(mod.match_views(windows, views), {100: 6, 101: 4, 102: 9})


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
                    subprocess.check_output(["python3", str(BIN / "ashlar-theme"), "apply", name, mode], env=env)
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

    def test_a_window_dragged_from_the_top_only_closes_on_the_taskbar(self):
        source = (AIROOTFS / "usr/local/bin/ashlar-shell").read_text()
        body = source[source.index("    def _pull_window"):source.index("    def _handle_super_nav")]
        body += source[source.index("    def _finish_window"):source.index("    # ---- A new window must never")]
        for desktop, y, action, closes in ((True, 0.5, "close", False), (True, 0.95, "close", True),
                                           (True, 0.5, "left", False), (False, 0.5, "close", True)):
            with self.subTest(desktop=desktop, y=y, action=action), tempfile.TemporaryDirectory() as tmp:
                if desktop:
                    (Path(tmp) / "ashlar-desktop-mode").touch()
                started, calls = [], []
                fake = types.SimpleNamespace(Popen=lambda cmd, **_: started.append(cmd), DEVNULL=None)
                space = {"RUNTIME": Path(tmp), "subprocess": fake}
                exec("class Shell:\n" + body, space)
                shell = space["Shell"]()
                shell.pulling = shell.carrying = False
                shell._over_windows = lambda: False
                shell.wayfire = types.SimpleNamespace(call=lambda method, **kw: calls.append(method) or {"result": "ok"})
                shell._pull_window("begin", 0.5, 0.01)
                shell._pull_window("move", 0.5, y)
                shell._finish_window(action)
                self.assertEqual(bool(started), closes)
                self.assertEqual(calls[0], "ashlar/grab-window" if desktop else "ashlar/pull-window")

    def test_blur_knows_about_rotated_screens(self):
        """Wayfire 0.11.0's own blur draws every window squeezed in portrait."""
        ini = (AIROOTFS / "home/ashlar/.config/wayfire.ini").read_text()
        self.assertIsNone(re.search(r"(?m)^  blur\b", ini))
        self.assertNotIn('"mvp", wf::gles::render_target_aligned', (AIROOTFS / "usr/src/ashlar/ashlar-blur/blur-base.cpp").read_text())


class AirborneEar(unittest.TestCase):
    """Notices speech. A frame is 80 ms, and here just as loud as its number."""

    def hear(self, levels: list[int]):
        source = (BIN / "airborne-voice").read_text()
        parts = [ast.get_source_segment(source, node) for node in ast.parse(source).body
                 if getattr(node, "name", "") in ("Ear", "frame_rms")]
        names = {"math": math, "array": array, "LOUD_ROOM": 900.0}
        exec("from __future__ import annotations\n" + "\n".join(parts), names)
        ear = names["Ear"]()
        for level in levels:
            ear.hear(array.array("h", [level, -level] * 640).tobytes())
        return ear

    def test_keeps_the_first_words_when_speech_starts_at_once(self):
        speech = [1500, 1800, 1400, 1700, 1600, 1500, 1700, 1500, 700, 2500, 3000, 2600, 2400]
        ear = self.hear(speech + [100] * 13)
        self.assertTrue(ear.speaking)
        self.assertEqual((len(ear.frames), ear.silent_frames), (len(speech) + 13, 13))

    def test_leaves_out_the_silence_before(self):
        ear = self.hear([100] * 40 + [2000] * 10 + [100] * 3)
        self.assertEqual((ear.speaking, len(ear.frames), ear.silent_frames), (True, 5 + 10 + 3, 3))
        self.assertFalse(self.hear([100, 130, 90, 110] * 20).speaking)


class WifiPanel(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        source = (AIROOTFS / "usr/local/lib/ashlar/wifi_panel.py").read_text()
        cls.m = {"re": re, "subprocess": subprocess}
        exec(source[source.index("def split_nmcli"):source.index("class NetworkRow")], cls.m)  # the part without GTK

    def test_one_row_per_network_with_the_connected_one_first(self):
        nets = self.m["parse_networks"]("Cafe:90::no\nHome\\: 5G:40:WPA2:no\nHome\\: 5G:30:WPA2:yes\n:70:WPA2:no\n")
        self.assertEqual([(n["ssid"], n["active"], n["secure"], n["signal"]) for n in nets],
                         [("Home: 5G", True, True, 40), ("Cafe", False, False, 90)])

    def test_failures_say_what_to_do(self):
        why = self.m["explain_failure"]
        self.assertEqual(why("Error: Secrets were required, but not provided.", True), ("That password did not work. Check it and try again.", True))
        self.assertTrue(why("Error: Secrets were required, but not provided.", False)[1])
        self.assertFalse(why("Error: No network with SSID 'x' found.", True)[1])


class StoreAiApps(unittest.TestCase):
    def test_every_ai_entry_has_a_recipe_and_starts_it(self):
        import json
        spec = importlib.util.spec_from_file_location("ai_apps", AIROOTFS / "usr/local/lib/ashlar/ai_apps.py")
        ai = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(ai)
        catalog = json.loads((AIROOTFS / "home/ashlar/.config/ashlar/store-catalog.json").read_text())
        self.assertEqual(len({a["id"] for a in catalog}), len(catalog))
        entries = {a["pkg"]: a["cmd"] for a in catalog if a["backend"] == "ai"}
        self.assertEqual(set(entries), {*ai.SCRIPTS, *ai.NPM, *ai.DESKTOP, *ai.BUNDLES})
        for app_id, cmd in entries.items():
            if app_id in ai.BUNDLES:
                self.assertEqual(cmd, ai.command_of(app_id))
            else:
                self.assertEqual(cmd, app_id if app_id in ai.DESKTOP else f"foot -e ashlar-ai run {app_id}")

    def test_artcraft_launcher_gets_the_themed_title_bar(self):
        ini = (AIROOTFS / "home/ashlar/.config/wayfire.ini").read_text()
        forced = next(line for line in ini.splitlines() if line.startswith("forced_views"))
        self.assertIn('app_id is "ai.storyteller.artcraft-launcher"', forced)
        frame = (AIROOTFS / "usr/src/ashlar/ashlar-decoration/deco-subsurface.cpp").read_text()
        self.assertIn('{"ai.storyteller.artcraft-launcher", 140, 62}', frame)  # its own buttons are covered
        self.assertIn('{"ai.storyteller.craft-anything", 140, 40}', frame)

    def test_web_apps_have_one_set_of_window_buttons(self):
        """Brave shows its own in every installed website, also with the system's title bar."""
        frame = (AIROOTFS / "usr/src/ashlar/ashlar-decoration/deco-subsurface.cpp").read_text()
        code = frame[frame.index("static bool is_web_app"):frame.index("static const own_buttons_t *find_own_buttons")]
        names = {"brave-kmginadceoohphchbhblodgccgebnbci-Default": 1, "brave-kmginadceoohphchbhblodgccgebnbci-Profile 1": 1,
                 "brave-www.youtube.com__-Default": 0, "chrome-localhost__page.html-Default": 0,
                 "chrome-kmginadceoohphchbhblodgccgebnbci-Default": 1, "brave-browser": 0, "chromium": 0, "x-Default": 0}
        checks = "".join(f'if (is_web_app("{name}") != {wanted}) return 1;' for name, wanted in names.items())
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "a.cpp").write_text(f"#include <string>\n{code}\nint main() {{ {checks} return 0; }}\n")
            subprocess.run(["g++", "-std=c++20", "-o", f"{tmp}/a", f"{tmp}/a.cpp"], check=True)
            subprocess.run([f"{tmp}/a"], check=True)

    def test_craft_apps_leave_the_window_buttons_to_the_frame(self):
        import tempfile
        import tomllib
        spec = importlib.util.spec_from_file_location("app_frames", AIROOTFS / "usr/local/lib/ashlar/app_frames.py")
        frames = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(frames)
        self.assertIn("--env=CRAFT_TITLEBAR=system", frames.FLATPAK_DEFAULTS)
        self.assertIn("--env=GRIDCRAFT_SYSTEM_TITLEBAR=1", frames.FLATPAK_DEFAULTS)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp, "notecraft/settings.toml")
            self.assertTrue(frames._set_toml_default(path, "window_frame", "system"))
            self.assertEqual(tomllib.loads(path.read_text()), {"window_frame": "system"})
            path.write_text('recent = "a"\n[more]\nx = 1\n')
            self.assertTrue(frames._set_toml_default(path, "window_frame", "system"))
            self.assertEqual(tomllib.loads(path.read_text()), {"window_frame": "system", "recent": "a", "more": {"x": 1}})
            for kept in ('window_frame = "own"\n', "not toml ="):  # the user's choice, and a file it can't read
                path.write_text(kept)
                self.assertFalse(frames._set_toml_default(path, "window_frame", "system"))
                self.assertEqual(path.read_text(), kept)

    def test_brave_takes_the_theme_colors_unless_another_look_was_picked(self):
        import json
        import tempfile
        spec = importlib.util.spec_from_file_location("app_frames", AIROOTFS / "usr/local/lib/ashlar/app_frames.py")
        frames = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(frames)
        self.assertIn("--gtk-version=3", (AIROOTFS / "etc/brave/ashlar-flags.conf").read_text().splitlines())
        with tempfile.TemporaryDirectory() as tmp:
            root, prefs = Path(tmp), Path(tmp, "Default/Preferences")
            frames.CHROMIUM = [(root, root, ("browser", "custom_chrome_frame"), False)]
            frames.GTK_COLORS, frames.NATIVE_FRAME, frames.FLATPAK_APPS = [root], [], root / "none"

            def after(saved):
                prefs.parent.mkdir(exist_ok=True)
                prefs.write_text(json.dumps(saved))
                frames.set_app_defaults()
                return json.loads(prefs.read_text()).get("extensions", {}).get("theme", {}).get("system_theme")

            self.assertEqual(after({}), 1)
            self.assertEqual(after({"extensions": {"theme": {"id": "", "system_theme": 0}}}), 0)
            self.assertIsNone(after({"extensions": {"theme": {"id": "sometheme"}}}))
            self.assertIsNone(after({"browser": {"theme": {"user_color2": -123}}}))

    def test_brave_new_tab_shows_the_wallpaper_unless_another_was_picked(self):
        import json
        import tempfile
        spec = importlib.util.spec_from_file_location("app_frames", AIROOTFS / "usr/local/lib/ashlar/app_frames.py")
        frames = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(frames)
        with tempfile.TemporaryDirectory() as tmp:
            prefs, wall = Path(tmp, "Preferences"), Path(tmp, "wall.png")
            copy = Path(tmp, "sanitized_background_images", frames.AURORA)
            frames.WALLPAPERS = [Path(tmp, "tinted.png"), wall]
            wall.write_bytes(b"blue")

            def after(page):
                prefs.write_text(json.dumps({"brave": {"new_tab_page": page}}))
                frames._new_tab_wallpaper(Path(tmp))
                return json.loads(prefs.read_text())["brave"]["new_tab_page"]

            for picked in ({"background": {"type": "color", "selected_value": "#fff"}},
                           {"background": {"type": "brave"}, "custom_background_image_list": ["mine.png"]}):
                self.assertEqual(after(picked), picked)
                self.assertFalse(copy.exists())
            page = after({"custom_background_image_list": ["mine.png"]})
            self.assertEqual(page["custom_background_image_list"], ["mine.png", frames.AURORA])
            self.assertEqual(page["background"], {"type": "custom_image", "random": False, "selected_value": frames.AURORA})
            self.assertEqual(copy.read_bytes(), b"blue")
            Path(tmp, "tinted.png").write_bytes(b"green")  # another theme
            self.assertEqual(after(page), page)
            self.assertEqual(copy.read_bytes(), b"green")


class TerminalDayMode(unittest.TestCase):
    def setUp(self):
        source = (AIROOTFS / "usr/local/lib/ashlar/terminal_theme.py").read_text()
        import sys
        sys.path.insert(0, str(AIROOTFS / "usr/local/lib/ashlar"))
        self.tt = {"__name__": "terminal_theme"}
        exec(source.replace('sys.path.insert(0, "/usr/local/lib/ashlar")\n', ""), self.tt)

    def test_the_apps_keep_their_theme_in_the_other_version(self):
        twin = self.tt["twin"]
        for dark, light in (("dark-daltonized", "light-daltonized"), ("dark", "light"),
                            ("colorblind-friendly dark", "colorblind-friendly light")):
            self.assertEqual(twin(dark, "day"), light)
            self.assertEqual(twin(light, "night"), dark)
            self.assertEqual(twin(light, "day"), light)
        for other in ("auto", "tokyo night", "custom:my-dark", "one dark"):
            self.assertEqual(twin(other, "day"), other)

    def test_only_windows_that_stay_readable_switch(self):
        processes = {1: ("systemd", 0), 10: ("foot", 1), 11: ("bash", 10), 20: ("foot", 1), 21: ("bash", 20),
                     22: ("claude", 21), 30: ("foot", 1), 31: ("agy", 30), 40: ("foot", 1), 41: ("grok", 40)}
        self.assertEqual(self.tt["switchable"](processes), [10, 40])

    def test_foot_has_light_colors_and_starts_in_the_current_mode(self):
        ini = (AIROOTFS / "home/ashlar/.config/foot/foot.ini").read_text()
        self.assertIn("[colors-light]", ini)
        self.assertIn("[colors-dark]", ini)
        self.assertIn("initial-color-theme=$colors", (AIROOTFS / "usr/local/bin/foot").read_text())
        self.assertIn("terminal_theme.switch(mode)", (AIROOTFS / "usr/local/bin/ashlar-theme").read_text())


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


class StoreLaunchers(unittest.TestCase):
    def test_flathub_apps_with_extra_options_start_the_same_everywhere(self):
        import json
        import tempfile
        source = (AIROOTFS / "usr/local/bin/ashlar-store").read_text()
        body = source[source.index("def sync_launchers("):source.index("def ensure_flathub(")]
        space = {"Path": Path, "HOME": Path("/nonexistent"), "re": re}
        exec(body, space)
        catalog = json.loads((AIROOTFS / "home/ashlar/.config/ashlar/store-catalog.json").read_text())
        vpn = next(a for a in catalog if a["id"] == "vpn-unlimited")
        plain = {"backend": "flatpak", "pkg": "org.x.Plain", "cmd": "flatpak run org.x.Plain"}
        own = {"backend": "flatpak", "pkg": "org.x.Own", "cmd": "flatpak run org.x.Own --flag"}
        with tempfile.TemporaryDirectory() as tmp:
            exports, launchers = Path(tmp, "exports"), Path(tmp, "launchers")
            exports.mkdir()
            launchers.mkdir()
            for app in (vpn, plain, own):
                (exports / f"{app['pkg']}.desktop").write_text(
                    "[Desktop Entry]\nName=X\nExec=shipped @@u %U @@\n[Desktop Action new]\nExec=shipped --new\n")
            (launchers / "org.x.Own.desktop").write_text("[Desktop Entry]\nExec=mine\n")
            sync = lambda: space["sync_launchers"]([vpn, plain, own], exports, launchers)
            sync()
            sync()
            made = launchers / f"{vpn['pkg']}.desktop"
            self.assertIn("Exec=flatpak run com.keepsolid.VpnUnlimited -platform wayland @@u %U @@\n", made.read_text())
            self.assertIn("Exec=shipped --new\n", made.read_text())
            self.assertFalse((launchers / "org.x.Plain.desktop").exists())
            (exports / made.name).unlink()  # the app was removed
            sync()
            self.assertFalse(made.exists())
            self.assertEqual((launchers / "org.x.Own.desktop").read_text(), "[Desktop Entry]\nExec=mine\n")


class BuiltinApps(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location("builtin_apps", AIROOTFS / "usr/local/lib/ashlar/builtin_apps.py")
        self.builtin = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.builtin)

    def test_every_one_can_be_removed_and_its_launcher_exists(self):
        updater = (AIROOTFS / "usr/local/sbin/ashlar-updater").read_text()
        ids = {i["pkg"] for i in self.builtin.STORE_ITEMS if i["backend"] == "builtin"}
        self.assertEqual(ids, set(self.builtin.APPS))
        for app_id, app in self.builtin.APPS.items():
            self.assertRegex(updater, rf"(?m)^ +{app_id}\) rm -r?f /")
            for launcher in app["launchers"]:
                self.assertTrue((AIROOTFS / f"usr/share/applications/{launcher}.desktop").is_file())
        store = (AIROOTFS / "usr/local/bin/ashlar-store").read_text()
        self.assertNotIn('app_id != "localsend"', store)

    def test_tiles_of_removed_apps_are_left_out(self):
        self.builtin.removed = lambda: {"brave", "ember"}
        opens = self.builtin.launchable
        self.assertFalse(opens("/usr/local/bin/ashlar-desktop tile /usr/local/bin/ashlar-browser"))
        self.assertFalse(opens("/usr/local/bin/ashlar-games launch ember --portrait"))
        self.assertTrue(opens("/usr/local/bin/ashlar-games launch brightguard --portrait"))
        self.assertTrue(opens("/usr/local/bin/ashlar-desktop enter"))
        self.assertTrue(opens("/usr/local/bin/ashlar-browser --app=https://www.youtube.com"))
        self.assertEqual(self.builtin.hidden_launchers(), {"ashlar-brave", "ashlar-emberos"})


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
    def setUp(self):
        spec = importlib.util.spec_from_file_location("web_apps", AIROOTFS / "usr/local/lib/ashlar/web_apps.py")
        self.web = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.web)

    def test_every_entry_has_a_recipe_and_an_icon(self):
        import json
        catalog = json.loads((AIROOTFS / "home/ashlar/.config/ashlar/store-catalog.json").read_text())
        entries = {a["pkg"]: a for a in catalog if a["backend"] == "web"}
        self.assertEqual(set(entries), set(self.web.APPS))
        for app_id, entry in entries.items():
            self.assertEqual(entry["cmd"], f"ashlar-webapp run {app_id}")
            self.assertEqual(entry["icon_name"], str(self.web.ICONS / self.web.APPS[app_id]["icon"]))
            self.assertTrue((AIROOTFS / entry["icon_name"].lstrip("/")).is_file())

    def test_pages_are_served_from_the_app_folder_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            www = Path(tmp, "www")
            (www / "js").mkdir(parents=True)
            (www / "index.html").write_text("page")
            (www / "js/a.js").write_text("code")
            Path(tmp, "private.txt").write_text("private")
            (www / "link.txt").symlink_to(Path(tmp, "private.txt"))
            find = lambda path: self.web.file_for(www, "index.html", path)
            self.assertEqual(find("/"), www / "index.html")
            self.assertEqual(find("/js/a.js"), www / "js/a.js")
            self.assertEqual(find("/settings"), www / "index.html")
            for path in ("/../private.txt", "/%2e%2e/private.txt", "/link.txt", "/missing.png"):
                self.assertIsNone(find(path), path)
        self.assertEqual(self.web.content_type(Path("x.wasm")), "application/wasm")


if __name__ == "__main__":
    unittest.main()
