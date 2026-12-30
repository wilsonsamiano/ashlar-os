//! A button just inside the camera while auto-rotate is locked and the tablet is held another way.
//!
//! Tapping it turns the screen to match the hold, once, and leaves the lock on. The camera is in the
//! middle of the top of the panel, so the button follows that spot as the picture turns. Left alone,
//! it goes away after 7 seconds.

use crate::gtk::{self, Object, Screen, Style};
use ashlar_native::rotation::{self, camera_edge};
use ashlar_native::{home, runtime_dir, spawn};
use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::{Rc, Weak};

const ICON: &str = "/usr/share/ashlar/icons/rotate-screen.svg";
/// Just inside the bezel, under the camera
const INSET: i32 = 16;

struct Offer {
    me: Weak<Offer>,
    window: Object,
    /// The rotation a tap applies: normal, 90, 180 or 270
    target: RefCell<String>,
    /// Bumps each time the button is shown, so an older timer cannot hide a newer one.
    shown: Cell<u64>,
}

thread_local! {
    static STYLE: Style = {
        let style = Style::new(900); // above the theme, which would make it as small as other buttons
        style.load(include_str!("rotate.css"));
        style
    };
    static KEPT: RefCell<Option<Rc<Offer>>> = const { RefCell::new(None) };
}

impl Screen for Offer {
    fn me(&self) -> &Weak<Offer> {
        &self.me
    }
}

impl Offer {
    fn open() -> Rc<Offer> {
        STYLE.with(|_| ());
        let mark = gtk::icon_or(ICON, 32, "↻");
        let button = gtk::button_with(&mark).class("rotate-btn").tooltip("Rotate the screen");
        let offer = Rc::new_cyclic(|me| Offer {
            me: me.clone(),
            window: gtk::osd_window("Rotate", "ashlar-rotate").class("rotate-offer"),
            target: RefCell::new(String::new()),
            shown: Cell::new(0),
        });
        offer.window.set_child(&button);
        offer.window.show(false);
        offer.on_click(&button, |offer| offer.accept());
        offer
    }

    fn accept(&self) {
        let target = self.target.borrow().clone();
        self.window.show(false);
        if matches!(target.as_str(), "normal" | "90" | "180" | "270") {
            spawn(&["/usr/local/bin/ashlar-autorotate", "set", &target]);
        }
    }

    fn place(&self, target: &str) {
        let screen = fs::read_to_string(home(".local/state/autorotate/transform")).unwrap_or_default();
        let left = rotation::offer_left(offer_age());
        self.target.replace(target.to_string());
        if left == 0 {
            self.window.show(false);
            return;
        }
        gtk::pin_to_edge(&self.window, camera_edge(screen.trim()), INSET);
        let generation = self.shown.get() + 1;
        self.shown.set(generation);
        self.window.show(true);
        self.window.present();
        let me = self.me.clone();
        gtk::once_after(left, move || {
            if let Some(offer) = me.upgrade() {
                if offer.shown.get() == generation {
                    offer.window.show(false);
                }
            }
        });
    }
}

/// How long ago autorotate wrote the offer, in milliseconds. A missing file counts as new.
fn offer_age() -> u128 {
    let path = home(".local/state/autorotate/offer");
    fs::metadata(path).and_then(|meta| meta.modified()).ok().and_then(|time| time.elapsed().ok()).map(|age| age.as_millis()).unwrap_or(0)
}

fn kept() -> Option<Rc<Offer>> {
    KEPT.with(|kept| kept.borrow().clone())
}

/// Starts the button, hidden until a turn while locked asks for it. It stays for as long as the shell does.
pub fn start() {
    let offer = Offer::open();
    KEPT.with(|kept| kept.replace(Some(offer)));
    restore();
}

/// `normal`, `90`, `180`, `270`, or `hide`. Anything else leaves the button as it is.
pub fn command(action: &str) -> String {
    match action {
        "hide" => {
            if let Some(offer) = kept() {
                offer.window.show(false);
            }
            "ok".into()
        }
        "normal" | "90" | "180" | "270" => {
            if let Some(offer) = kept() {
                offer.place(action);
            }
            "ok".into()
        }
        "refresh" => {
            restore();
            "ok".into()
        }
        _ => format!("err rotate:{action}"),
    }
}

/// What the files say right now, for a shell that started after the tablet was already turned.
fn restore() {
    let held = fs::read_to_string(home(".local/state/autorotate/orientation")).unwrap_or_default();
    let screen = fs::read_to_string(home(".local/state/autorotate/transform")).unwrap_or_default();
    let locked = home(".local/state/autorotate/locked").exists();
    let game = runtime_dir().join("ashlar-gamemode").exists();
    match rotation::rotate_offer(locked, game, screen.trim(), held.trim()) {
        Some(target) => command(target),
        None => command("hide"),
    };
}
