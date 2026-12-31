//! A touchpad on the screen, for whatever is too small for a finger: opened from the side rail.
//!
//! What the fingers mean is in `ashlar_native::touchpad`. The bar on top is dragged to another corner.

use crate::gtk::{self, Align, Object, Screen, Style, Touch};
use ashlar_native::touchpad::{Act, DRAG_WAIT_MS, LEFT, Pad, Pointer, RIGHT};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Instant;

const INSET: i32 = 14;

pub struct Touchpad {
    me: Weak<Touchpad>,
    window: Object,
    pad: RefCell<Pad>,
    pointer: RefCell<Pointer>,
    began: Instant,
    /// The buttons below it that a finger holds down
    held: RefCell<Vec<u32>>,
    /// Which corner: at the right, at the bottom
    corner: Cell<(bool, bool)>,
    on_closed: Box<dyn Fn()>,
}

thread_local! {
    static STYLE: Style = {
        let style = Style::new(600);
        style.load(include_str!("touchpad.css"));
        style
    };
    /// It opens again where it was.
    static CORNER: Cell<(bool, bool)> = const { Cell::new((true, true)) };
}

impl Screen for Touchpad {
    fn me(&self) -> &Weak<Touchpad> {
        &self.me
    }
}

impl Touchpad {
    pub fn open(on_closed: impl Fn() + 'static) -> Option<Rc<Touchpad>> {
        STYLE.with(|_| ());
        let pointer = Pointer::connect()?;
        let touchpad = Rc::new_cyclic(|me| Touchpad {
            me: me.clone(),
            window: gtk::osd_window("Touchpad", "ashlar-touchpad").class("tpad-window"),
            pad: RefCell::default(),
            pointer: RefCell::new(pointer),
            began: Instant::now(),
            held: RefCell::default(),
            corner: Cell::new(CORNER.get()),
            on_closed: Box::new(on_closed),
        });
        touchpad.build();
        touchpad.place();
        touchpad.window.present();
        Some(touchpad)
    }

    fn build(&self) {
        let close = gtk::button("✕").class("tpad-close").class("ends").tooltip("Close the touchpad");
        self.on_click(&close, |touchpad| (touchpad.on_closed)());
        let grip = gtk::label("⠿").class("tpad-grip");
        let bar = gtk::row(8).class("tpad-bar").with(&grip).with(&gtk::label("Touchpad").left().hexpand());
        let drag = gtk::drag_gesture();
        drag.on("drag-end", self.handler(|touchpad, values| touchpad.dragged(values[1].double(), values[2].double())));
        bar.add_controller(drag);
        let top = gtk::row(0).with(&bar.hexpand()).with(&close);

        let hint = gtk::label("Tap to click, two fingers to scroll\nor for the right button").class("tpad-hint").lines_centered();
        let area = gtk::column(0).class("tpad-area").vexpand().with(&hint.valign(Align::Center).vexpand().pass_through());
        gtk::on_touch(&area, self.on_finger(|touchpad, touch, finger, at| touchpad.touched(touch, finger, at)));

        let buttons = gtk::row(8).even();
        for (name, button) in [("Left", LEFT), ("Right", RIGHT)] {
            let key = gtk::column(0).class("tpad-btn").hexpand().with(&gtk::label(name).size(-1, 48).pass_through());
            gtk::on_touch(&key, self.on_finger(move |touchpad, touch, _, _| match touch {
                Touch::Down => touchpad.press(button, true),
                Touch::Up => touchpad.press(button, false),
                Touch::Move => {}
            }));
            buttons.clone().with(&key);
        }
        self.window.set_child(&gtk::column(8).class("tpad-card").size(348, 268).with(&top).with(&area).with(&buttons));
    }

    fn on_finger(&self, call: impl Fn(&Touchpad, Touch, usize, (f64, f64)) + 'static) -> impl Fn(Touch, usize, (f64, f64)) + 'static {
        let me = self.me.clone();
        move |touch, finger, at| {
            if let Some(touchpad) = me.upgrade() {
                call(&touchpad, touch, finger, at);
            }
        }
    }

    fn ms(&self) -> f64 {
        self.began.elapsed().as_secs_f64() * 1000.0
    }

    fn act(&self, acts: Vec<Act>) {
        for act in acts {
            self.pointer.borrow_mut().act(act, self.ms());
        }
    }

    fn touched(&self, touch: Touch, finger: usize, at: (f64, f64)) {
        let ms = self.ms();
        let acts = match touch {
            Touch::Down => self.pad.borrow_mut().down(finger, at, ms),
            Touch::Move => self.pad.borrow_mut().moved(finger, at, ms),
            Touch::Up => self.pad.borrow_mut().up(finger, ms),
        };
        if acts.contains(&Act::Button(LEFT, true)) {
            self.later(DRAG_WAIT_MS, |touchpad| {
                let acts = touchpad.pad.borrow_mut().wait_is_over();
                touchpad.act(acts);
            });
        }
        self.act(acts);
    }

    fn press(&self, button: u32, down: bool) {
        let was_down = self.held.borrow().contains(&button);
        if down == was_down {
            return;
        }
        if down {
            self.held.borrow_mut().push(button);
        } else {
            self.held.borrow_mut().retain(|held| *held != button);
        }
        self.act(vec![Act::Button(button, down)]);
    }

    /// The bar was dragged this far: into the corner in that direction.
    fn dragged(&self, across: f64, down: f64) {
        let (mut right, mut bottom) = self.corner.get();
        if across.abs() > 40.0 {
            right = across > 0.0;
        }
        if down.abs() > 40.0 {
            bottom = down > 0.0;
        }
        self.corner.set((right, bottom));
        CORNER.set((right, bottom));
        self.place();
    }

    fn place(&self) {
        let (right, bottom) = self.corner.get();
        gtk::pin_to_corner(&self.window, right, bottom, INSET);
    }
}

impl Drop for Touchpad {
    fn drop(&mut self) {
        let mut acts = self.pad.borrow_mut().let_go();
        acts.extend(self.held.borrow_mut().drain(..).map(|button| Act::Button(button, false)));
        self.act(acts);
        self.window.destroy();
    }
}
