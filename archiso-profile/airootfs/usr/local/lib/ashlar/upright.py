"""For windows that also have to fit when the tablet is held upright (853 points wide), or beside another window then (426)."""

from __future__ import annotations

from gi.repository import Adw, Gdk, GLib, Gtk


def wrapping_row(spacing: int = 8) -> Gtk.Widget:
    """A row that goes on in the next line when there is no room. Everything in it is stretched to fill the line."""
    return Adw.WrapBox(child_spacing=spacing, line_spacing=spacing, justify=Adw.JustifyMode.FILL, justify_last_line=True,
                       wrap_policy=Adw.WrapPolicy.MINIMUM)


def fill_when_upright(win: Gtk.Window):
    """A window made for the wide screen leaves half of the upright one empty, so it gets all of it there, and its
    size back afterwards. Call it before present()."""
    display = Gdk.Display.get_default()
    monitor = display.get_monitors().get_item(0) if display else None
    if monitor is None:
        return
    filled = False
    size = (0, 0)

    def is_free() -> bool:
        """Not beside another window, and not filling the screen already"""
        surface = win.get_surface()
        return not win.is_maximized() and not (surface and surface.get_state() & Gdk.ToplevelState.TILED)

    def fit(*_):
        nonlocal filled, size
        area = monitor.get_geometry()
        if area.height > area.width:
            if not filled and is_free():
                filled = True
                size = win.get_default_size()
                win.maximize()
        elif filled:
            filled = False
            if win.is_maximized():  # not when it was put beside another window in the meantime
                win.unmaximize()
                GLib.timeout_add(300, give_size_back)

    def give_size_back() -> bool:
        """The desktop gives the window a size that fits the upright screen."""
        if min(size) > 0 and is_free():
            win.set_default_size(*size)
        return False

    handler = monitor.connect("notify::geometry", fit)
    win.connect("destroy", lambda *_: monitor.disconnect(handler))
    fit()
