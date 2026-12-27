//! A panel that slides in from the left or right edge of the screen, and follows the finger while a swipe
//! is still going on

use crate::gtk::{Object, Style};
use std::cell::Cell;

const SETTLE_MS: u32 = 220;
/// After this time a closing panel is out of sight.
pub const CLOSED_AFTER_MS: u32 = SETTLE_MS - 40;
/// A finger that moves faster than this decides by its direction, in screen widths per second.
const FLING: f64 = 0.55;

pub struct EdgePanel {
    /// The widget with this name is the panel.
    name: &'static str,
    /// 1 on the right edge, -1 on the left edge
    side: f64,
    width: Cell<f64>,
    /// How much of it is on the screen
    shown: Cell<f64>,
    style: Style,
}

impl EdgePanel {
    /// The panel starts out of sight.
    pub fn new(widget: &Object, name: &'static str, side: f64, width: f64) -> EdgePanel {
        widget.clone().name(name);
        let style = Style::new(601);
        let panel = EdgePanel { name, side, width: Cell::new(width), shown: Cell::new(0.0), style };
        panel.place(0.0, false);
        panel
    }

    fn place(&self, shown: f64, glide: bool) {
        let shown = shown.clamp(0.0, self.width.get());
        self.shown.set(shown);
        let offset = self.side * (self.width.get() - shown);
        let how = if glide { format!("transform {SETTLE_MS}ms cubic-bezier(0.1, 0.9, 0.2, 1.0)") } else { "none".into() };
        self.style.load(&format!("#{} {{ transform: translateX({offset:.1}px); transition: {how}; }}", self.name));
    }

    pub fn set_width(&self, width: f64) {
        self.width.set(width);
    }

    /// Puts the inner side of the panel under a finger that is this far from the edge.
    pub fn drag_to(&self, distance: f64) {
        self.place(distance, false);
    }

    /// The finger lifted, with this speed inwards. Returns whether the panel stays.
    pub fn release(&self, speed: f64) -> bool {
        let stays = speed > FLING || (speed > -FLING && self.shown.get() > self.width.get() * 0.4);
        if stays {
            self.open();
        }
        stays
    }

    pub fn open(&self) {
        self.place(self.width.get(), true);
    }

    pub fn close(&self) {
        self.place(0.0, true);
    }
}

impl Drop for EdgePanel {
    fn drop(&mut self) {
        self.style.remove();
    }
}
