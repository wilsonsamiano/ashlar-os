//! The open windows, in a strip at the left edge. A tap makes a window as big as the screen. Held and then
//! dragged, or pulled out to the right, it is dropped on the left or right half of the screen.

use crate::camera::Camera;
use crate::gtk::{self, Align, Fit, Layer, Object, Screen, Style};
use crate::panel::{CLOSED_AFTER_MS, EdgePanel};
use crate::taskbar::{app_icon, window_title};
use ashlar_native::apps::Icons;
use ashlar_native::spawn_shell;
use ashlar_native::wayfire::{self, Window};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

const INNER_WIDTH: i32 = 248;
/// With the margins of 12 and the line on the right
const STRIP_WIDTH: f64 = 273.0;
const PICTURE_WIDTH: f64 = 200.0;
const PICTURE_HEIGHT: f64 = 124.0;
/// Sharp on the Surface's 150 % screen
const PICTURE_SCALE: f64 = 1.5;
const PICTURE_REFRESH_MS: u32 = 250;
const HOLD_MS: u32 = 280;
const ESCAPE: u32 = 0xff1b;

struct Card {
    window: Window,
    /// The number the compositor knows the window by
    view: Option<u64>,
    widget: Object,
    picture: Object,
    frame: Object,
    finger: Object,
}

/// What a finger on a card is doing
#[derive(Clone, Copy, PartialEq)]
enum Touch {
    None,
    /// It may become a tap, a drag or scrolling.
    Down,
    /// The window is carried.
    Carries,
    /// It scrolls, or it only pulled the strip in.
    Ignored,
}

pub struct Switcher {
    me: Weak<Switcher>,
    window: Object,
    strip: Object,
    list: Object,
    scroller: Object,
    zones: Object,
    left: Object,
    right: Object,
    banner: Object,
    panel: EdgePanel,
    cards: RefCell<Vec<Card>>,
    camera: RefCell<Camera>,
    touch: Cell<Touch>,
    /// Counts the touches, so that a timer of an earlier one does nothing
    touches: Cell<u32>,
    /// Where it began on the screen, and where it is now
    start: Cell<f64>,
    now: Cell<f64>,
    scrolled: Cell<f64>,
    /// A finger is pulling the strip in, so that is no tap on a window.
    pulled: Cell<bool>,
    closing: Cell<bool>,
    on_closed: Box<dyn Fn()>,
}

thread_local!(static STYLE: Style = {
    let style = Style::new(600);
    style.load(include_str!("switcher.css"));
    style
});

impl Screen for Switcher {
    fn me(&self) -> &Weak<Switcher> {
        &self.me
    }
}

impl Switcher {
    /// `pulled` is for a finger that pulls it in: it starts out of sight.
    pub fn open(pulled: bool, on_closed: impl Fn() + 'static) -> Rc<Switcher> {
        STYLE.with(|_| ());
        let strip = gtk::column(0).class("switcher-strip").halign(Align::Start);
        let list = gtk::column(10);
        let zone = |text: &str| {
            let text = gtk::label(text).class("snap-zone-lbl").vexpand();
            gtk::column(0).class("snap-zone").hexpand().vexpand().with(&text)
        };
        let switcher = Rc::new_cyclic(|me| Switcher {
            me: me.clone(),
            window: gtk::screen_window("Switch Apps", "ashlar-switcher", Layer::Overlay).class("sw-transparent"),
            panel: EdgePanel::new(&strip, "ashlar-switcher-panel", -1.0, STRIP_WIDTH),
            strip,
            scroller: gtk::scroller(&list, false).vexpand(),
            list,
            zones: gtk::row(0),
            left: zone("◧ Drop Left Half"),
            right: zone("◨ Drop Right Half"),
            banner: gtk::label("").class("drag-banner").halign(Align::Center).valign(Align::Start).margins(24, 0, 0),
            cards: RefCell::default(),
            camera: RefCell::new(Camera::new("switcher", PICTURE_WIDTH * PICTURE_SCALE, PICTURE_HEIGHT * PICTURE_SCALE)),
            touch: Cell::new(Touch::None),
            touches: Cell::new(0),
            start: Cell::new(0.0),
            now: Cell::new(0.0),
            scrolled: Cell::new(0.0),
            pulled: Cell::new(pulled),
            closing: Cell::new(false),
            on_closed: Box::new(on_closed),
        });
        switcher.build();
        switcher.fill();
        switcher.window.present();
        if !pulled {
            switcher.later(1, |switcher| switcher.panel.open());
        }
        switcher
    }

    fn build(&self) {
        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| {
            let escape = values[1].uint() == ESCAPE;
            if let Some(switcher) = me.upgrade().filter(|_| escape) {
                switcher.leave("");
            }
            escape
        });
        self.window.add_controller(keys);

        let close = gtk::button("✕").class("flat");
        self.on_click(&close, |switcher| switcher.leave(""));
        let title = gtk::label("OPEN WINDOWS").class("sw-title").left().hexpand();
        let hint = gtk::label("Tap: Full Screen\nHold & drag: Snap Left or Right").class("sw-hint").left().wrapped();
        let foot = |file: &str, otherwise: &str, name: &str, command: &'static str| {
            // The same icons as in the side rail
            let icon = gtk::icon_or(&format!("/usr/share/ashlar/icons/{file}"), 24, otherwise);
            let content = gtk::row(8).halign(Align::Center).with(&icon).with(&gtk::label(name));
            let button = gtk::button_with(&content).class("sw-foot-btn").hexpand();
            self.on_click(&button, move |switcher| switcher.leave(command));
            button
        };
        let desktop = foot("app-desktop.svg", "◫", "Desktop", "/usr/local/bin/ashlar-desktop enter").class("sw-foot-desktop");
        let home = foot("ashlar-logo.svg", "▤", "Home", "/usr/local/bin/ashlar-home open");
        let inner = gtk::column(10)
            .size(INNER_WIDTH, -1)
            .margins(20, 12, 18)
            .vexpand()
            .with(&gtk::row(6).with(&title).with(&close))
            .with(&hint)
            .with(&self.scroller)
            .with(&gtk::row(8).with(&desktop).with(&home));
        self.strip.clone().with(&inner);

        // The window is as big as the screen, so that a tap anywhere else closes it.
        let outside = gtk::column(0).hexpand().vexpand();
        let tap = gtk::click_gesture();
        tap.on("released", self.handler(|switcher, _| {
            if switcher.touch.get() != Touch::Carries {
                switcher.leave("");
            }
        }));
        outside.add_controller(tap);

        let divider = gtk::column(0).class("snap-divider").vexpand();
        self.zones.clone().hexpand().vexpand().with(&self.left).with(&divider).with(&self.right);
        let whole = gtk::overlay(&gtk::row(0).with(&self.strip).with(&outside));
        whole.add_overlay(&self.zones);
        whole.add_overlay(&self.banner);
        self.show_zones(false);
        self.window.set_child(&whole);
    }

    fn fill(&self) {
        let windows = wayfire::windows();
        if windows.is_empty() {
            let text = "No open apps yet.\nTap Desktop or Home below.";
            self.list.clone().with(&gtk::label(text).left().wrapped().margins(20, 0, 0));
            return;
        }
        let icons = Icons::load();
        let views = self.camera.borrow_mut().views(&windows);
        for (i, (window, view)) in windows.into_iter().zip(views).enumerate() {
            let card = self.card(i, window, view, &icons);
            self.list.clone().with(&card.widget);
            self.cards.borrow_mut().push(card);
        }
        self.later(1, |switcher| switcher.take_picture(0));
    }

    fn card(&self, i: usize, window: Window, view: Option<u64>, icons: &Icons) -> Card {
        let title = window_title(&window);
        let app = if window.app_id.is_empty() { "App" } else { &window.app_id };
        // On its own, a picture asks for the size of its image.
        let picture = gtk::empty_picture(Fit::Contain);
        let frame = gtk::overlay(&gtk::column(0).size(-1, PICTURE_HEIGHT as i32)).clipped().class("win-card-picture");
        frame.add_overlay(&picture);
        frame.show(view.is_some());
        let name = gtk::label(&title.chars().take(24).collect::<String>()).class("win-card-name").cut_off().hexpand();
        let what = if window.activated { "Active" } else { "Hold & drag to snap" };
        let widget = gtk::column(4)
            .class("win-card")
            .with(&frame)
            .with(&gtk::row(8).with(&app_icon(&icons.of(&window.app_id, title), 20)).with(&name))
            .with(&gtk::label(&format!("{app}  •  {what}")).class("win-card-sub").cut_off());
        widget.set_class("win-card-active", window.activated);

        let finger = gtk::drag_gesture();
        finger.on("drag-begin", self.handler(move |switcher, at| switcher.touched(i, at[1].double(), at[2].double())));
        finger.on("drag-update", self.handler(move |switcher, by| switcher.moved(i, by[1].double(), by[2].double())));
        finger.on("drag-end", self.handler(move |switcher, by| switcher.lifted(i, by[1].double(), by[2].double())));
        finger.on("cancel", self.handler(move |switcher, _| {
            switcher.touch.set(Touch::Ignored);
            switcher.put_down(i);
        }));
        widget.add_controller(finger.clone());
        Card { window, view, widget, picture, frame, finger }
    }

    /// Shows one window after the other as it looks now: at first quickly, and then again and again.
    fn take_picture(&self, turn: usize) {
        let cards = self.cards.borrow();
        let Card { view, picture, frame, .. } = &cards[turn % cards.len()];
        let texture = view.and_then(|view| self.camera.borrow_mut().picture(view));
        match texture {
            Some(texture) => picture.set_picture(&texture),
            None if turn < cards.len() => frame.show(false),
            None => {}
        }
        let wait = if turn + 1 < cards.len() { 1 } else { PICTURE_REFRESH_MS };
        self.later(wait, move |switcher| switcher.take_picture(turn + 1));
    }

    // ---- The strip

    pub fn is_closing(&self) -> bool {
        self.closing.get()
    }

    /// Closes at once, and starts this command if there is one.
    fn leave(&self, command: &str) {
        if !command.is_empty() {
            spawn_shell(command);
        }
        (self.on_closed)();
    }

    /// Where the finger is that pulls the strip in: how far from the edge, in screen widths
    pub fn drag(&self, lifted: bool, distance: f64, speed: f64) {
        if self.closing.get() {
            return;
        }
        if !lifted {
            self.pulled.set(true);
            self.panel.drag_to(distance * self.width());
            return;
        }
        self.later(120, |switcher| switcher.pulled.set(false));
        if !self.panel.release(speed) {
            self.closing.set(true);
            self.panel.close();
            self.later(CLOSED_AFTER_MS, |switcher| (switcher.on_closed)());
        }
    }

    fn width(&self) -> f64 {
        let width = self.window.width();
        f64::from(if width > 0 { width } else { 1280 })
    }

    // ---- A finger on a window

    fn touched(&self, i: usize, x: f64, y: f64) {
        self.touches.set(self.touches.get().wrapping_add(1));
        if self.pulled.get() {
            self.touch.set(Touch::Ignored);
            return;
        }
        self.touch.set(Touch::Down);
        self.scrolled.set(self.scroller.scrolled().0);
        let x = self.cards.borrow()[i].widget.x_in(&self.window, x, y);
        self.start.set(x);
        self.now.set(x);
        let touch = self.touches.get();
        self.later(HOLD_MS, move |switcher| {
            if switcher.touches.get() == touch && switcher.touch.get() == Touch::Down {
                switcher.pick_up(i);
            }
        });
    }

    fn has_scrolled(&self) -> bool {
        (self.scroller.scrolled().0 - self.scrolled.get()).abs() > 2.0
    }

    fn moved(&self, i: usize, x: f64, y: f64) {
        self.now.set(self.start.get() + x);
        match self.touch.get() {
            Touch::Down if y.abs() > 10.0 || self.has_scrolled() => self.touch.set(Touch::Ignored),
            Touch::Down if x > 55.0 && x > y.abs() * 1.4 => self.pick_up(i),
            Touch::Carries => drop(self.show_side()),
            _ => {}
        }
    }

    fn pick_up(&self, i: usize) {
        self.touch.set(Touch::Carries);
        let cards = self.cards.borrow();
        let Card { window, widget, finger, .. } = &cards[i];
        finger.claim(); // or the list would scroll with it
        widget.set_class("win-card-grabbed", true);
        let title: String = window_title(window).chars().take(24).collect();
        self.banner.set_text(&format!("✋ Dragging '{title}' — Drop Left or Right"));
        self.show_zones(true);
        self.show_side();
    }

    fn show_zones(&self, on: bool) {
        self.zones.show(on);
        self.banner.show(on);
    }

    /// The half of the screen the finger is over. None over the strip's outer edge, where nothing happens.
    fn show_side(&self) -> Option<&'static str> {
        let x = self.now.get();
        let side = match x {
            ..60.0 => None,
            _ if x < self.width() / 2.0 => Some("left"),
            _ => Some("right"),
        };
        self.left.set_class("snap-zone-hot", side == Some("left"));
        self.right.set_class("snap-zone-hot", side == Some("right"));
        side
    }

    fn put_down(&self, i: usize) {
        self.cards.borrow()[i].widget.set_class("win-card-grabbed", false);
        self.show_zones(false);
    }

    fn lifted(&self, i: usize, x: f64, y: f64) {
        self.now.set(self.start.get() + x);
        let touch = self.touch.replace(Touch::None);
        self.put_down(i);
        let id = self.cards.borrow()[i].window.id;
        match touch {
            Touch::Carries => {
                if let Some(side) = self.show_side() {
                    self.leave(&format!("sleep 0.08 && /usr/local/bin/ashlar-toplevel snap-pair {id} {side}"));
                }
            }
            Touch::Down if !self.has_scrolled() && x.abs() < 14.0 && y.abs() < 14.0 => {
                self.leave(&format!("sleep 0.08 && /usr/local/bin/ashlar-toplevel fullscreen {id}"));
            }
            _ => {}
        }
    }
}

impl Drop for Switcher {
    fn drop(&mut self) {
        self.window.destroy();
    }
}
