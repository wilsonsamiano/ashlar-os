"""Keep an open window in the chosen theme, day or night, also when it changes in the meantime."""

from __future__ import annotations

import json
from pathlib import Path

HOME = Path.home()
SETTINGS = HOME / ".config/ashlar/settings.json"
GTK_CSS = HOME / ".config/gtk-4.0/gtk.css"


def color_mode(settings: Path = SETTINGS) -> str:
    try:
        return "night" if json.loads(settings.read_text()).get("color_mode") == "night" else "day"
    except (OSError, ValueError, AttributeError):
        return "day"


def follow_theme():
    """Call once, when the app starts. Keep what it returns for as long as the app runs."""
    from gi.repository import Adw, Gdk, Gio, Gtk

    # GTK reads gtk.css only at startup, so a newer one goes on top of it
    provider = Gtk.CssProvider()

    def load(*_):
        if GTK_CSS.is_file():
            provider.load_from_path(str(GTK_CSS))
        Adw.StyleManager.get_default().set_color_scheme(
            Adw.ColorScheme.FORCE_DARK if color_mode() == "night" else Adw.ColorScheme.FORCE_LIGHT)

    def changed(_monitor, _file, _other, event):
        if event == Gio.FileMonitorEvent.CHANGES_DONE_HINT:
            load()

    load()
    if display := Gdk.Display.get_default():
        Gtk.StyleContext.add_provider_for_display(display, provider, Gtk.STYLE_PROVIDER_PRIORITY_USER + 1)
    monitor = Gio.File.new_for_path(str(GTK_CSS)).monitor_file(Gio.FileMonitorFlags.NONE, None)
    monitor.connect("changed", changed)
    return monitor
