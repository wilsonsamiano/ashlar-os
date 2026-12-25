"""A panel that slides in from the left or right screen edge and follows the finger.

ashlar-gestures streams the finger position while an edge swipe is still in progress;
the shell passes it to drag_to(), and release() decides whether the panel stays.
"""

from __future__ import annotations

from gi.repository import Gdk, GLib, Gtk

SETTLE_MS = 220
EASE = "cubic-bezier(0.1, 0.9, 0.2, 1.0)"
FLING = 0.55  # screen widths per second


class EdgePanel:
    _providers: dict[str, Gtk.CssProvider] = {}

    def __init__(self, widget: Gtk.Widget, name: str, side: str, width: int):
        self.widget = widget
        self.name = name
        self.sign = 1 if side == "right" else -1
        self.width = width
        self.shown = 0.0
        widget.set_name(name)
        if name not in self._providers:
            prov = Gtk.CssProvider()
            Gtk.StyleContext.add_provider_for_display(
                Gdk.Display.get_default(), prov, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION + 1
            )
            self._providers[name] = prov
        self._place(0.0, animate=False)

    def _place(self, shown: float, animate: bool) -> None:
        self.shown = max(0.0, min(float(self.width), shown))
        offset = self.sign * (self.width - self.shown)
        transition = f"transform {SETTLE_MS}ms {EASE}" if animate else "none"
        self._providers[self.name].load_from_data(
            f"#{self.name} {{ transform: translateX({offset:.1f}px); transition: {transition}; }}".encode()
        )

    def drag_to(self, distance_px: float) -> None:
        """Put the panel's leading edge under a finger distance_px in from the screen edge."""
        self._place(distance_px, animate=False)

    def release(self, velocity: float) -> bool:
        """Finger lifted. velocity is inward, in screen widths per second. True if the panel stays."""
        stay = velocity > FLING or (velocity > -FLING and self.shown > self.width * 0.4)
        if stay:
            self.open()
        return stay

    def open(self) -> None:
        self._place(self.width, animate=True)

    def close(self, done) -> None:
        self._place(0.0, animate=True)
        GLib.timeout_add(SETTLE_MS - 40, lambda: (done(), False)[1])
