"""The Wi-Fi list in Settings and the Prism Bar Wi-Fi flyout.

Each network shows its real signal-strength icon, lock state, and live status:
connecting, connected, or why it failed.
"""

from __future__ import annotations

import re
import subprocess
import threading

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import GLib, Gtk, Pango  # noqa: E402

CSS = """
.wifi-net { border-radius: 8px; border: 1px solid alpha(currentColor, 0.22); background: alpha(currentColor, 0.05); }
.wifi-net > button { background: none; box-shadow: none; border: none; min-height: 48px; padding: 4px 12px; }
.wifi-net.online { border: 2px solid #22c55e; background: alpha(#22c55e, 0.16); }
.wifi-net.busy { border: 2px solid #38a8f5; background: alpha(#38a8f5, 0.16); }
.wifi-net.failed { border: 2px solid #ef4444; background: alpha(#ef4444, 0.14); }
.wifi-name { font-size: 1.05em; font-weight: 600; }
.wifi-state { font-size: 0.9em; opacity: 0.86; }
.wifi-more { padding: 2px 12px 10px 12px; }
.wifi-now { font-size: 1.05em; font-weight: 600; }
"""


def split_nmcli(line: str) -> list[str]:
    """Split `nmcli -t` output, where a colon inside a field is written as backslash-colon."""
    return [re.sub(r"\\(.)", r"\1", p) for p in re.split(r"(?<!\\):", line)]


def nmcli(*args: str, timeout: int = 20) -> tuple[bool, str]:
    """(worked, output). Never includes the command, which may hold a password."""
    try:
        res = subprocess.run(["nmcli", *args], capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return False, "timeout"
    except OSError:
        return False, "Wi-Fi is not available on this device."
    return res.returncode == 0, res.stdout if res.returncode == 0 else (res.stderr or res.stdout)


def parse_networks(out: str) -> list[dict]:
    """One entry per name, the connected one first and then by signal."""
    found: dict[str, dict] = {}
    for line in out.splitlines():
        parts = split_nmcli(line)
        if len(parts) != 4 or not parts[0]:
            continue
        net = {
            "ssid": parts[0],
            "signal": int(parts[1]) if parts[1].isdigit() else 0,
            "secure": parts[2] not in ("", "--"),
            "active": parts[3] == "yes",
        }
        old = found.get(net["ssid"])
        if old is None:
            found[net["ssid"]] = net
        else:
            old["active"] = old["active"] or net["active"]
            old["signal"] = max(old["signal"], net["signal"])
    return sorted(found.values(), key=lambda n: (not n["active"], -n["signal"]))


def explain_failure(text: str, gave_password: bool) -> tuple[str, bool]:
    """(what to tell the person, whether to ask for the password)."""
    low = text.lower()
    if any(s in low for s in ("secrets were required", "802-11-wireless-security", "psk", "password")):
        if gave_password:
            return "That password did not work. Check it and try again.", True
        return "This network needs its password.", True
    if "no network with ssid" in low or "could not be found" in low:
        return "This network is out of range now.", False
    if "timeout" in low or "timed out" in low:
        return "The network did not answer. Move closer to it and try again.", False
    return "Could not connect. Tap to try again.", False


def signal_words(signal: int) -> str:
    return "Strong signal" if signal >= 65 else "Good signal" if signal >= 40 else "Weak signal"


def signal_icon_name(signal: int) -> str:
    if signal >= 75:
        return "network-wireless-signal-excellent-symbolic"
    if signal >= 50:
        return "network-wireless-signal-good-symbolic"
    if signal >= 25:
        return "network-wireless-signal-ok-symbolic"
    return "network-wireless-signal-weak-symbolic"


class NetworkRow(Gtk.Box):
    """One network, with its password box or Disconnect button folded underneath it."""

    def __init__(self, panel: "WifiPanel", net: dict):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, css_classes=["wifi-net"])
        self.panel, self.net = panel, net
        line = Gtk.Box(spacing=10)
        self.sig_icon = Gtk.Image.new_from_icon_name(signal_icon_name(net["signal"]))
        self.sig_icon.set_pixel_size(18)
        self.sig_icon.set_valign(Gtk.Align.CENTER)
        line.append(self.sig_icon)

        words = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1, valign=Gtk.Align.CENTER, hexpand=True)
        words.append(Gtk.Label(label=net["ssid"], xalign=0, ellipsize=Pango.EllipsizeMode.END, css_classes=["wifi-name"]))
        self.state = Gtk.Label(xalign=0, wrap=True, css_classes=["wifi-state"])
        words.append(self.state)
        line.append(words)

        if net["secure"]:
            lock_ic = Gtk.Image.new_from_icon_name("system-lock-screen-symbolic")
            lock_ic.set_pixel_size(13)
            lock_ic.set_opacity(0.7)
            lock_ic.set_valign(Gtk.Align.CENTER)
            lock_ic.set_tooltip_text("Secured network")
            line.append(lock_ic)

        self.spinner = Gtk.Spinner(valign=Gtk.Align.CENTER, visible=False)
        self.spinner.set_size_request(20, 20)
        self.mark = Gtk.Label(valign=Gtk.Align.CENTER, css_classes=["wifi-name"])
        line.append(self.spinner)
        line.append(self.mark)
        self.button = Gtk.Button(child=line)
        self.button.connect("clicked", lambda *_: panel.tapped(self))
        self.append(self.button)

        self.entry = Gtk.PasswordEntry(placeholder_text=f"Password for {net['ssid']}", show_peek_icon=True, hexpand=True)
        self.entry.connect("activate", lambda *_: self._join())
        join = Gtk.Button(label="Connect", css_classes=["suggested-action"])
        join.connect("clicked", lambda *_: self._join())
        ask = Gtk.Box(spacing=8, css_classes=["wifi-more"])
        ask.append(self.entry)
        ask.append(join)
        self.ask = Gtk.Revealer(child=ask)
        self.append(self.ask)

        off = Gtk.Button(label="Disconnect")
        off.connect("clicked", lambda *_: panel.disconnect_from(self))
        leave = Gtk.Box(css_classes=["wifi-more"])
        leave.append(off)
        self.leave = Gtk.Revealer(child=leave)
        self.append(self.leave)
        self.show_state()

    def _join(self):
        password = self.entry.get_text()
        if password:
            self.panel.join(self, password)
        else:
            self.entry.grab_focus()

    def show_state(self, kind: str = "", text: str = ""):
        """kind is busy, failed, or empty for how the network was found."""
        self.sig_icon.set_from_icon_name(signal_icon_name(self.net["signal"]))
        if not kind and self.net["active"]:
            kind, text = "online", "Connected"
        if not kind:
            text = f"{signal_words(self.net['signal'])}, {'needs a password' if self.net['secure'] else 'open'}"
            if self.net["ssid"] in self.panel.known:
                text = f"{signal_words(self.net['signal'])}, saved"
        for name in ("online", "busy", "failed"):
            (self.add_css_class if name == kind else self.remove_css_class)(name)
        self.state.set_text(text)
        self.spinner.set_visible(kind == "busy")
        self.spinner.set_spinning(kind == "busy")
        self.mark.set_text({"online": "✓", "failed": "✕"}.get(kind, ""))

    def ask_password(self):
        self.panel.fold_all(but=self)
        self.ask.set_reveal_child(True)
        self.entry.grab_focus()


class WifiPanel(Gtk.Box):
    def __init__(self, compact: bool = False, on_status_changed=None):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        self.compact = compact
        self.on_status_changed = on_status_changed
        self.known: set[str] = set()
        self.rows: list[NetworkRow] = []
        self.busy = False
        self.scanning = False
        self.timer = 0
        self._syncing_radio = False

        top = Gtk.Box(spacing=8)
        self.now = Gtk.Label(label="Looking for networks…", xalign=0, wrap=True, hexpand=True, css_classes=["wifi-now"])
        self.radio_sw = Gtk.Switch(valign=Gtk.Align.CENTER, active=True)
        self.radio_sw.set_tooltip_text("Turn Wi-Fi on or off")
        self.radio_sw.connect("state-set", self._on_radio_toggle)
        self.b_scan = Gtk.Button(label="↻" if compact else "↻ Scan", valign=Gtk.Align.CENTER)
        self.b_scan.set_tooltip_text("Rescan Wi-Fi networks")
        self.b_scan.connect("clicked", lambda *_: self.refresh(rescan=True))
        top.append(self.now)
        top.append(self.radio_sw)
        top.append(self.b_scan)
        self.append(top)

        self.list = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        self.append(self.list)
        self.connect("map", self._on_map)
        self.connect("unmap", self._on_unmap)

    def _on_map(self, *_):
        self.refresh(rescan=True)
        if not self.timer:
            self.timer = GLib.timeout_add_seconds(6, self._tick)

    def _on_unmap(self, *_):
        if self.timer:
            GLib.source_remove(self.timer)
            self.timer = 0

    def _tick(self) -> bool:
        self.refresh(rescan=False)
        return True

    def _later(self, work, done):
        def worker():
            result = work()
            GLib.idle_add(lambda: (done(result), False)[1])
        threading.Thread(target=worker, daemon=True).start()

    def _on_radio_toggle(self, _sw, state: bool) -> bool:
        if self._syncing_radio:
            return False
        self.now.set_text("Turning Wi-Fi on…" if state else "Turning Wi-Fi off…")
        self.radio_sw.set_sensitive(False)

        def work():
            return nmcli("radio", "wifi", "on" if state else "off", timeout=10)

        def done(_res):
            self.radio_sw.set_sensitive(True)
            if state:
                GLib.timeout_add(700, lambda: (self.refresh(rescan=True), False)[1])
            else:
                self.refresh(rescan=False)
            if self.on_status_changed:
                self.on_status_changed()

        self._later(work, done)
        return False

    def refresh(self, rescan: bool, then=None):
        if self.scanning or (self.busy and not then):
            return
        self.scanning = True
        self.b_scan.set_sensitive(False)
        if rescan and not self.compact:
            self.b_scan.set_label("Scanning…")

        def work():
            ok_r, radio_out = nmcli("radio", "wifi", timeout=5)
            radio_on = (not ok_r) or radio_out.strip().lower() != "disabled"
            if not radio_on:
                return True, "", set(), False
            _ok, saved = nmcli("-t", "-f", "NAME,TYPE", "connection", "show")
            known = {p[0] for p in map(split_nmcli, saved.splitlines()) if len(p) == 2 and "wireless" in p[1]}
            ok, out = nmcli("-t", "-f", "SSID,SIGNAL,SECURITY,ACTIVE", "device", "wifi", "list",
                            "--rescan", "yes" if rescan else "no")
            return ok, out, known, True

        def done(result):
            self.scanning = False
            self.b_scan.set_sensitive(True)
            self.b_scan.set_label("↻" if self.compact else "↻ Scan")
            ok, out, self.known, radio_on = result
            self._syncing_radio = True
            self.radio_sw.set_active(radio_on)
            self._syncing_radio = False
            if then:
                self.busy = False
            if self.busy:
                return
            self._show(parse_networks(out) if (ok and radio_on) else [], ok, radio_on)
            if then:
                then()
            if self.on_status_changed:
                self.on_status_changed()

        self._later(work, done)

    def _show(self, nets: list[dict], ok: bool, radio_on: bool = True):
        if not radio_on:
            self.now.set_text("Wi-Fi is turned off")
        else:
            online = next((n["ssid"] for n in nets if n["active"]), None)
            if online:
                self.now.set_text(f"✓ Connected to {online}")
            elif nets:
                self.now.set_text("Not connected. Tap your network.")
            else:
                self.now.set_text("No networks found yet." if ok else "Wi-Fi is off or not available.")
        # While a password is being typed, or a failure is on show, keep the rows where they are
        if radio_on and any(r.ask.get_reveal_child() or r.has_css_class("failed") for r in self.rows):
            fresh = {n["ssid"]: n for n in nets}
            for row in self.rows:
                if row.net["ssid"] in fresh:
                    row.net = fresh[row.net["ssid"]]
                    if row.net["active"] or not row.has_css_class("failed"):
                        row.show_state()
            return
        opened = next((r.net["ssid"] for r in self.rows if r.leave.get_reveal_child()), None)
        if [r.net for r in self.rows] == nets:
            for row in self.rows:
                row.show_state()
            return
        for row in self.rows:
            self.list.remove(row)
        self.rows = [NetworkRow(self, n) for n in nets]
        for row in self.rows:
            self.list.append(row)
            if row.net["active"] and row.net["ssid"] == opened:
                row.leave.set_reveal_child(True)

    def fold_all(self, but: NetworkRow | None = None):
        for row in self.rows:
            if row is not but:
                row.ask.set_reveal_child(False)
                row.entry.set_text("")
                if row.has_css_class("failed"):
                    row.show_state()
            row.leave.set_reveal_child(False)

    def tapped(self, row: NetworkRow):
        if self.busy:
            return
        if row.net["active"]:
            shown = row.leave.get_reveal_child()
            self.fold_all()
            row.leave.set_reveal_child(not shown)
        elif row.ask.get_reveal_child():
            self.fold_all()
            row.ask.set_reveal_child(False)
        elif row.net["secure"] and (row.net["ssid"] not in self.known or row.has_css_class("failed")):
            row.ask_password()
        else:
            self.join(row)

    def join(self, row: NetworkRow, password: str = ""):
        if self.busy:
            return
        ssid = row.net["ssid"]
        was_known = ssid in self.known
        self.busy = True
        self.fold_all(but=row)
        row.ask.set_reveal_child(False)
        row.show_state("busy", "Connecting…")
        self.now.set_text(f"Connecting to {ssid}…")

        def work():
            if password and was_known:
                nmcli("connection", "delete", "id", ssid)  # it holds the old password
            args = ["device", "wifi", "connect", ssid] + (["password", password] if password else [])
            ok, text = nmcli("--wait", "40", *args, timeout=50)
            if not ok and (password or not was_known):
                nmcli("connection", "delete", "id", ssid)  # do not keep a password that failed
            return ok, text

        def done(result):
            ok, text = result
            if ok:
                row.entry.set_text("")
                row.net = {**row.net, "active": True}
                row.show_state()
                self.now.set_text(f"✓ Connected to {ssid}")
                self._after_change()
                return
            self.busy = False
            why, ask = explain_failure(text, bool(password))
            row.show_state("failed", why)
            self.now.set_text(f"Not connected to {ssid}")
            if ask:
                row.ask_password()

        self._later(work, done)

    def disconnect_from(self, row: NetworkRow):
        if self.busy:
            return
        self.busy = True
        row.leave.set_reveal_child(False)
        row.show_state("busy", "Disconnecting…")
        self._later(lambda: nmcli("connection", "down", "id", row.net["ssid"]), lambda _r: self._after_change())

    def _after_change(self):
        """Read the list again, so that every row tells the truth and the old network loses its mark."""
        if self.scanning:
            GLib.timeout_add(500, lambda: (self._after_change(), False)[1])
        else:
            self.refresh(rescan=False, then=lambda: None)
