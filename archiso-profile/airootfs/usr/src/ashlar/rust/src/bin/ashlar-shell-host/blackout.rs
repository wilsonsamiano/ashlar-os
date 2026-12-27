//! Screen Off: a black screen over everything, with the backlight off. Two taps, Space, Escape or the power button wake it.

use crate::gtk::{self, Layer, Object, Screen, Style};
use ashlar_native::{backlight, now_s, runtime_dir};
use std::cell::Cell;
use std::fs;
use std::rc::{Rc, Weak};

const ESCAPE: u32 = 0xff1b;
const SPACE: u32 = 0x20;
const POWER: u32 = 0x1008_ff2a;
/// Two taps within this many seconds
const DOUBLE_TAP: f64 = 0.55;

pub struct Blackout {
    me: Weak<Blackout>,
    window: Object,
    last_tap: Cell<f64>,
    on_closed: Box<dyn Fn()>,
}

thread_local!(static STYLE: Style = {
    // Above the theme and the user's own changes: it has to be black.
    let style = Style::new(900);
    style.load(".blackout { background: #000; }");
    style
});

impl Screen for Blackout {
    fn me(&self) -> &Weak<Blackout> {
        &self.me
    }
}

impl Blackout {
    pub fn open(on_closed: impl Fn() + 'static) -> Rc<Blackout> {
        STYLE.with(|_| ());
        let screen = Rc::new_cyclic(|me| Blackout {
            me: me.clone(),
            window: gtk::screen_window("Screen Off", "ashlar-blackout", Layer::Overlay).class("blackout"),
            last_tap: Cell::new(f64::NEG_INFINITY),
            on_closed: Box::new(on_closed),
        });
        let keys = gtk::key_controller();
        let me = screen.me.clone();
        keys.on("key-pressed", move |values| {
            let Some(screen) = me.upgrade() else { return false };
            let wakes = matches!(values[1].uint(), ESCAPE | SPACE | POWER);
            if wakes {
                (screen.on_closed)();
            }
            wakes
        });
        screen.window.add_controller(keys);
        let tap = gtk::click_gesture();
        tap.on("pressed", screen.handler(|screen, _| {
            let now = now_s();
            if now - screen.last_tap.replace(now) < DOUBLE_TAP {
                (screen.on_closed)();
            }
        }));
        screen.window.add_controller(tap);
        screen.window.present();
        let _ = fs::write(runtime_dir().join(backlight::PID_FILE), std::process::id().to_string());
        backlight::turn_off();
        screen
    }
}

impl Drop for Blackout {
    fn drop(&mut self) {
        backlight::turn_on();
        let _ = fs::remove_file(runtime_dir().join(backlight::PID_FILE));
        self.window.destroy();
    }
}
