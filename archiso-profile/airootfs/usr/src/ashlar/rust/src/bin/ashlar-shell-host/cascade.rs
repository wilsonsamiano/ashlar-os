//! Cascade 3D, the window switcher of Glass Desktop Mode.
//!
//!   - All open windows, and the desktop, as a stack of cards in front of the wallpaper. The one in
//!     use is in front.
//!   - Every card is a live picture of its window, also of a minimized one. A window without a
//!     picture gets a small title bar with the app's icon and name.
//!   - The cards fill almost the whole screen. Swipe left, right or down to move through them.
//!     Down has to travel as far as left or right. Swipe up to close the front window. Two fingers
//!     on the touchpad follow in the same way. A mouse wheel flips one card, and so do Tab and the arrows.
//!     Tap the front window to open it, or a card behind it to bring that forward. A tap beside the
//!     cards, or Escape, closes Cascade.
//!   - Opened with Super+Tab, it opens the front window as soon as Super is let go.

use crate::camera::Camera;
use crate::gtk::{self, Align, Fit, Layer, Object, Style};
use ashlar_native::apps::Icons;
use ashlar_native::cascade_anim::{self as anim, Layout};
use ashlar_native::json::object;
use ashlar_native::wayfire::{Wayfire, Window};
use ashlar_native::{home, now_s, spawn_shell};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// Sharp on the Surface's 150 % screen
const PICTURE_SCALE: f64 = 1.5;
const PICTURE_REFRESH_MS: u32 = 110;
/// After this many pictures it looks which windows are open.
const WINDOWS_EVERY: usize = 5;
/// A window that was closed here and is still open after this time asks something first, and gets its card back.
const ASKS_S: f64 = 1.5;
/// The cards behind the front one, and all of them at first, have pictures of this part of the size.
const SMALL: f64 = 0.5;
/// A finger that moves less than this taps.
const TAP: f64 = anim::FINGER_SLOP;
/// Scroll events closer than this are a touchpad stream, not a mouse wheel.
const SCROLL_STREAM: f64 = 0.03;
/// How long a finger, or that stream, keeps the wheel from also flipping a card.
const SCROLL_QUIET: f64 = 0.25;
/// A lone wheel notch waits this long, so a stream that follows can cancel it.
const SCROLL_HOLD_MS: u32 = 50;
/// Speed comes from samples at least this far apart. One packet must not look like a flick.
const SPEED_GAP: f64 = 0.008;

// From gdkkeysyms.h and gdkenums.h
const TAB: u32 = 0xff09;
const SHIFT_TAB: u32 = 0xfe20;
const ENTER: u32 = 0xff0d;
const ESCAPE: u32 = 0xff1b;
const SPACE: u32 = 0x20;
const LEFT: u32 = 0xff51;
const UP: u32 = 0xff52;
const RIGHT: u32 = 0xff53;
const DOWN: u32 = 0xff54;
const SHIFT: u32 = 1;
const SUPER: u32 = 1 << 26 | 1 << 27 | 1 << 28; // and Hyper and Meta, which some keyboards send for it

struct Card {
    /// None is the desktop
    window: Option<Window>,
    widget: Object,
    /// Not on a card that shows the app's icon
    picture: Option<Object>,
    /// Width and height of what can be seen of it
    size: (f64, f64),
    /// Whether it is shown, and whether it looks like the front card
    look: Cell<(bool, bool)>,
}

impl Card {
    fn of_window(window: Window, layout: &Layout, camera: &mut Camera, icons: &mut Option<Icons>) -> Card {
        let texture = camera.small_picture(window.id, SMALL);
        let picture = texture.as_ref().map(|texture| gtk::picture(texture, Fit::Fill));
        let (card_w, card_h) = (layout.card_w, layout.card_h);
        let (widget, size) = match (&texture, &picture) {
            (Some(texture), Some(picture)) => {
                let (w, h) = texture.texture_size();
                let (w, h) = (f64::from(w), f64::from(h));
                let fit = (card_w / w).min(card_h / h);
                (picture_card(layout, picture, (w * fit) as i32, (h * fit) as i32), (w * fit, h * fit))
            }
            _ => (icon_card(layout, &window.app_id, &window.title, icons.get_or_insert_with(Icons::load)), (card_w, card_h)),
        };
        Card { window: Some(window), widget, picture, size, look: Cell::new((true, false)) }
    }

    fn id(&self) -> Option<u64> {
        self.window.as_ref().map(|window| window.id)
    }

    fn title(&self) -> &str {
        match &self.window {
            Some(window) => [&window.title, &window.app_id].into_iter().find(|s| !s.is_empty()).map_or("Window", |s| s),
            None => "Ashlar Glass Desktop",
        }
    }
}

/// A finger on the cards
#[derive(Clone, Copy)]
struct Swipe {
    x: f64,
    y: f64,
    /// Where the stack was
    start: f64,
    /// The furthest it was from where it began
    furthest: f64,
    /// Smoothed speed on each axis, in points a second, so the first sample is not a flick
    speed_x: f64,
    speed_y: f64,
    /// The last offsets from where the finger touched
    across: f64,
    down: f64,
    time: f64,
    /// None until left, right, down or up has clearly won
    kind: Option<anim::Finger>,
    /// A touchpad swipe has no point on the screen, so letting go must not tap a card.
    from_pad: bool,
}

pub struct Cascade {
    /// For the functions that GTK keeps, which must not keep Cascade itself
    me: Weak<Cascade>,
    window: Object,
    title: Object,
    stage: Object,
    layout: Layout,
    /// The screen, and the function that hears when it is turned
    screen: (Object, Cell<usize>),
    cards: RefCell<Vec<Card>>,
    /// How far the front card is pushed up while a finger closes it. Negative is up.
    lift: Cell<f64>,
    lift_from: Cell<f64>,
    lift_since: Cell<Option<f64>>,
    camera: RefCell<Camera>,
    /// The windows that were closed here, and when
    dismissed: RefCell<Vec<(u64, f64)>>,
    /// Opened with Super+Tab
    hold_super: bool,
    saw_super: Cell<bool>,
    checked_super: Cell<bool>,
    /// Where the stack is: 1.5 is halfway between the second and third card. It may go round.
    position: Cell<f64>,
    from: Cell<f64>,
    target: Cell<f64>,
    swipe: Cell<Option<Swipe>>,
    /// Bumps when a newer scroll, or a finger, should cancel a wheel step that is waiting.
    scroll_gen: Cell<u64>,
    /// When the last scroll event arrived, and until when a stream of them is ignored.
    scroll_at: Cell<f64>,
    scroll_quiet: Cell<f64>,
    // When each movement began, in frame time
    opening: Cell<Option<f64>>,
    open: Cell<f64>,
    opened: Cell<bool>,
    flipping: Cell<Option<f64>>,
    closing_since: Cell<Option<f64>>,
    closing: Cell<bool>,
    moving: Cell<bool>,
    order: RefCell<Vec<usize>>,
    on_closed: Box<dyn Fn()>,
}

impl Cascade {
    /// `step` is 1 or -1 when Super+Tab opened it, which goes to the next or previous window at once.
    /// `on_closed` is called when it has faded out. It is gone from the screen once nobody keeps it.
    pub fn open(step: Option<i64>, on_closed: impl Fn() + 'static) -> Option<Rc<Cascade>> {
        if !gtk::start() {
            return None;
        }
        thread_local!(static STYLE: Style = {
            let style = Style::new(600);
            style.load(include_str!("cascade.css"));
            style
        });
        STYLE.with(|_| ());

        let screen = gtk::monitor()?;
        let (width, height) = gtk::size(&screen);
        let layout = Layout::of_screen(width.into(), height.into());
        let (card_w, card_h) = (layout.card_w, layout.card_h);
        let mut camera = Camera::new("cascade", card_w * PICTURE_SCALE, card_h * PICTURE_SCALE);
        // The window in use first, so that Super+Tab goes to another one. A busy compositor gets a second chance.
        let mut windows = camera.windows().or_else(|| camera.windows()).unwrap_or_default();
        windows.sort_by_key(|window| !window.activated);

        let own = home(".config/ashlar/wallpaper.png");
        let wallpaper = if own.exists() { own } else { "/usr/share/ashlar/aurora.png".into() };
        let wallpaper = gtk::texture_from_file(&wallpaper);

        let mut icons = None;
        let mut cards: Vec<_> = windows.into_iter().map(|window| Card::of_window(window, &layout, &mut camera, &mut icons)).collect();
        let desktop = match &wallpaper {
            Some(wallpaper) => picture_card(&layout, &gtk::picture(wallpaper, Fit::Cover), card_w as i32, card_h as i32),
            None => icon_card(&layout, "Desktop", "Ashlar Glass Desktop", icons.get_or_insert_with(Icons::load)),
        };
        cards.push(Card { window: None, widget: desktop, picture: None, size: (card_w, card_h), look: Cell::new((true, false)) });

        let stage = gtk::fixed().unclipped().halign(Align::Start).valign(Align::Start);
        for card in &cards {
            stage.put(&card.widget, 0, 0);
        }
        let cascade = Rc::new_cyclic(|me| Cascade {
            me: me.clone(),
            window: gtk::screen_window("Cascade 3D", "ashlar-cascade", Layer::Overlay).class("cascade-window"),
            title: gtk::label("").class("flip-header"),
            stage,
            layout,
            screen: (screen, Cell::new(0)),
            swipe: Cell::new(None),
            scroll_gen: Cell::new(0),
            scroll_at: Cell::new(0.0),
            scroll_quiet: Cell::new(0.0),
            target: Cell::new(if cards.len() > 1 { step.unwrap_or(0) as f64 } else { 0.0 }),
            cards: RefCell::new(cards),
            lift: Cell::new(0.0),
            lift_from: Cell::new(0.0),
            lift_since: Cell::new(None),
            camera: RefCell::new(camera),
            dismissed: RefCell::default(),
            hold_super: step.is_some(),
            saw_super: Cell::new(false),
            checked_super: Cell::new(false),
            position: Cell::new(0.0),
            from: Cell::new(0.0),
            opening: Cell::new(None),
            open: Cell::new(0.0),
            opened: Cell::new(false),
            flipping: Cell::new(None),
            closing_since: Cell::new(None),
            closing: Cell::new(false),
            moving: Cell::new(false),
            order: RefCell::new(Vec::new()),
            on_closed: Box::new(on_closed),
        });
        cascade.build(wallpaper.as_ref());
        cascade.listen();
        cascade.show_title();
        cascade.arrange(1.0);
        cascade.window.present();
        cascade.move_cards();
        let me = cascade.me.clone();
        let mut turn = 0;
        gtk::every(PICTURE_REFRESH_MS, move || {
            let Some(cascade) = me.upgrade() else { return false };
            turn += 1;
            if turn % WINDOWS_EVERY == 0 {
                cascade.follow_windows();
            }
            cascade.refresh_picture(turn);
            !cascade.closing.get()
        });
        Some(cascade)
    }

    fn build(&self, wallpaper: Option<&Object>) {
        let backdrop = gtk::column(0).class("cascade-backdrop");
        let whole = match wallpaper {
            // Its own size is that of the image, which must not become that of the window.
            Some(wallpaper) => {
                let whole = gtk::overlay(&gtk::column(0));
                whole.add_overlay(&gtk::picture(wallpaper, Fit::Cover));
                whole.add_overlay(&backdrop);
                whole
            }
            None => gtk::overlay(&backdrop),
        };
        // The stage lies over the whole screen. A card that leaves reaches out of it, and must not make it bigger.
        whole.add_overlay(&self.stage);
        whole.add_overlay(&self.title.clone().cut_off().halign(Align::Center).valign(Align::Start).margins(10, 28, 0));
        self.window.set_child(&whole);
    }

    /// A function for GTK that does nothing any more once Cascade is gone
    fn handler(&self, call: impl Fn(&Cascade, &[gtk::Value]) + 'static) -> impl Fn(&[gtk::Value]) -> bool + 'static {
        let me = self.me.clone();
        move |values| {
            if let Some(cascade) = me.upgrade() {
                call(&cascade, values);
            }
            true
        }
    }

    fn listen(&self) {
        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| {
            me.upgrade().is_some_and(|cascade| cascade.key(values[1].uint(), values[3].flags()))
        });
        if self.hold_super {
            let let_go = |key: u32| matches!(key, 0xffe7 | 0xffe8 | 0xffeb..=0xffee);
            keys.on("key-released", self.handler(move |cascade, values| {
                if let_go(values[1].uint()) {
                    cascade.open_front();
                }
            }));
            keys.on("modifiers", self.handler(|cascade, values| {
                if values[1].flags() & SUPER != 0 {
                    cascade.saw_super.set(true);
                } else if cascade.saw_super.get() {
                    cascade.open_front();
                }
            }));
            self.window.on("notify::is-active", self.handler(|cascade, _| cascade.check_super()));
        }
        self.window.add_controller(keys);

        let scroll = gtk::scroll_controller();
        scroll.on("scroll", self.handler(|cascade, values| cascade.note_scroll(values[2].double())));
        self.window.add_controller(scroll);

        let swipe = gtk::drag_gesture();
        swipe.on("drag-begin", self.handler(|cascade, values| cascade.finger_down(values[1].double(), values[2].double())));
        swipe.on("drag-update", self.handler(|cascade, values| cascade.finger_moves(values[1].double(), values[2].double())));
        swipe.on("drag-end", self.handler(|cascade, _| cascade.finger_up()));
        swipe.on("cancel", self.handler(|cascade, _| {
            cascade.quiet_scroll();
            cascade.spring_lift();
            cascade.settle(cascade.position.get().round());
        }));
        self.window.add_controller(swipe);

        // The cards have the size of the screen as it was.
        let (screen, handler) = &self.screen;
        handler.set(screen.on("notify::geometry", self.handler(|cascade, _| cascade.close())));
    }

    // ---- The finger

    /// A two-finger swipe on the touchpad. `across` and `down` are how far the fingers have moved,
    /// in the same points as a finger on the screen. Down is positive.
    pub fn pad(&self, phase: &str, across: f64, down: f64) {
        match phase {
            "begin" => {
                self.finger_down(0.0, 0.0);
                if let Some(mut swipe) = self.swipe.get() {
                    swipe.from_pad = true;
                    self.swipe.set(Some(swipe));
                }
            }
            "move" => self.finger_moves(across, down),
            "end" => self.finger_up(),
            "cancel" => {
                let start = self.swipe.get().map(|swipe| swipe.start);
                self.quiet_scroll();
                self.swipe.set(None);
                self.spring_lift();
                if let Some(start) = start {
                    self.settle(start.round());
                }
            }
            _ => {}
        }
    }

    fn finger_down(&self, x: f64, y: f64) {
        if !self.closing.get() {
            self.quiet_scroll();
            let start = self.position.get();
            self.lift.set(0.0);
            self.swipe.set(Some(Swipe {
                x,
                y,
                start,
                furthest: 0.0,
                speed_x: 0.0,
                speed_y: 0.0,
                across: 0.0,
                down: 0.0,
                time: now_s(),
                kind: None,
                from_pad: false,
            }));
        }
    }

    fn finger_moves(&self, across: f64, down: f64) {
        let Some(mut swipe) = self.swipe.get().filter(|_| !self.closing.get()) else { return };
        let now = now_s();
        let passed = now - swipe.time;
        // Samples closer than this stay out of the speed, or the first packet looks like a flick.
        if passed >= SPEED_GAP {
            let weight = (passed / 0.04).min(1.0);
            let smooth = |speed: f64, delta: f64| speed + (delta / passed - speed) * weight;
            swipe.speed_x = smooth(swipe.speed_x, across - swipe.across);
            swipe.speed_y = smooth(swipe.speed_y, down - swipe.down);
            swipe.across = across;
            swipe.down = down;
            swipe.time = now;
        }
        swipe.kind = anim::finger_kind(across, down, swipe.kind);
        swipe.furthest = swipe.furthest.max(across.hypot(down));
        self.swipe.set(Some(swipe));
        match swipe.kind {
            Some(anim::Finger::Close) => {
                let (y, _) = anim::closing_card((-down).max(0.0), self.layout.card_h);
                self.lift.set(y);
                self.move_cards();
            }
            Some(kind) if self.cards.borrow().len() > 1 => {
                self.lift.set(0.0);
                let distance = if kind == anim::Finger::Browse { down } else { across };
                let position = swipe.start + self.layout.flips(distance);
                self.position.set(position);
                if self.target.replace(position.round()) != position.round() {
                    self.show_title();
                }
                self.move_cards();
            }
            _ => {}
        }
    }

    fn finger_up(&self) {
        let Some(swipe) = self.swipe.get().filter(|_| !self.closing.get()) else { return };
        self.quiet_scroll();
        self.swipe.set(None);
        if swipe.furthest < TAP {
            if swipe.from_pad {
                self.swipe.set(None);
                return;
            }
            let cards = self.cards.borrow();
            let poses = anim::poses(&self.layout, self.position.get(), cards.len(), 1.0, 1.0);
            let sizes: Vec<_> = cards.iter().map(|card| card.size).collect();
            let count = cards.len();
            let hit = anim::card_at(&self.layout, &poses, &sizes, swipe.x, swipe.y);
            drop(cards);
            match hit {
                None => self.close(),
                Some(card) => match anim::flips_to(card, self.target.get(), count) {
                    0 => self.open_front(),
                    flips => self.step(flips),
                },
            }
            return;
        }
        // A finger that rested before it let go has no speed left.
        let rested = now_s() - swipe.time > 0.08;
        match swipe.kind {
            Some(anim::Finger::Close) => {
                let up = (-swipe.down).max(0.0);
                let speed = if rested { 0.0 } else { -swipe.speed_y };
                if anim::should_close(up, speed) && self.dismiss_front() {
                    return;
                }
                self.spring_lift();
                self.settle(self.position.get());
            }
            Some(kind) => {
                self.lift.set(0.0);
                let (distance, speed) = if kind == anim::Finger::Browse {
                    (swipe.down, swipe.speed_y)
                } else {
                    (swipe.across, swipe.speed_x)
                };
                let speed = if rested { 0.0 } else { speed };
                self.settle(self.layout.settle(swipe.start, self.position.get(), distance, speed));
            }
            None => {
                self.lift.set(0.0);
                self.settle(swipe.start);
            }
        }
    }

    /// Lets a card that was pushed up fall back into the stack.
    fn spring_lift(&self) {
        self.lift_from.set(self.lift.get());
        self.lift_since.set(None);
    }

    /// Closes the front window and lets the card behind it take the front. False when the front
    /// card is the desktop, which is not a window.
    fn dismiss_front(&self) -> bool {
        let cards = self.cards.borrow();
        let count = cards.len();
        if count == 0 {
            return false;
        }
        let front = anim::front_card(self.position.get(), count);
        let Some(id) = cards[front].id() else { return false };
        drop(cards);
        self.take_card(front);
        self.lift.set(0.0);
        self.rest_at(anim::after_dismiss(front, count));
        self.dismissed.borrow_mut().push((id, now_s()));
        Wayfire::default().call("window-rules/close-view", object([("id", (id as f64).into())]));
        true
    }

    fn take_card(&self, at: usize) {
        let card = self.cards.borrow_mut().remove(at);
        self.stage.remove(&card.widget);
    }

    /// Shows this card in front at once, after the cards have changed.
    fn rest_at(&self, card: usize) {
        self.position.set(card as f64);
        self.from.set(card as f64);
        self.target.set(card as f64);
        self.flipping.set(None);
        self.order.borrow_mut().clear();
        self.show_title();
        self.arrange(1.0);
    }

    /// Takes away the cards of windows that have closed, and adds those of new ones. Never while something moves.
    fn follow_windows(&self) {
        if self.moving.get() || self.swipe.get().is_some() || self.closing.get() {
            return;
        }
        let Some(windows) = self.camera.borrow_mut().windows() else { return };
        let now = now_s();
        self.dismissed.borrow_mut().retain(|(_, when)| now - when < ASKS_S);
        let cards = self.cards.borrow();
        let front = anim::front_card(self.position.get(), cards.len());
        let front_id = cards[front].id();
        let is_open = |id: u64| windows.iter().any(|window| window.id == id);
        let gone: Vec<usize> = (0..cards.len()).rev().filter(|at| cards[*at].id().is_some_and(|id| !is_open(id))).collect();
        let is_known = |id: u64| cards.iter().any(|card| card.id() == Some(id)) || self.dismissed.borrow().iter().any(|(other, _)| *other == id);
        let new: Vec<Window> = windows.iter().filter(|window| !is_known(window.id)).cloned().collect();
        drop(cards);
        if gone.is_empty() && new.is_empty() {
            return;
        }
        let before = gone.iter().filter(|at| **at < front).count();
        for at in gone {
            self.take_card(at);
        }
        let mut icons = None;
        for window in new {
            let card = Card::of_window(window, &self.layout, &mut self.camera.borrow_mut(), &mut icons);
            self.stage.put(&card.widget, 0, 0);
            let mut cards = self.cards.borrow_mut();
            let last = cards.len() - 1; // The desktop stays the last one.
            cards.insert(last, card);
        }
        let cards = self.cards.borrow();
        // The same card stays in front. If that one has closed, the one behind it is.
        let front = cards.iter().position(|card| card.id() == front_id).unwrap_or((front - before).min(cards.len() - 1));
        drop(cards);
        self.rest_at(front);
    }

    /// Lets the stack come to rest at this card.
    fn settle(&self, target: f64) {
        self.swipe.set(None);
        self.from.set(self.position.get());
        self.target.set(if self.cards.borrow().len() > 1 { target } else { 0.0 });
        self.flipping.set(None);
        self.show_title();
        self.move_cards();
    }

    fn key(&self, key: u32, modifiers: u32) -> bool {
        match key {
            ESCAPE => self.close(),
            ENTER | SPACE => self.open_front(),
            TAB | RIGHT | DOWN => self.step(if modifiers & SHIFT != 0 { -1 } else { 1 }),
            SHIFT_TAB | LEFT | UP => self.step(-1),
            _ => return false,
        }
        true
    }

    /// Super may have been let go before Cascade was there to see it. Then this was a quick tap of
    /// Super+Tab, which goes to the previous window.
    fn check_super(&self) {
        if !self.window.is_active() || self.checked_super.replace(true) {
            return;
        }
        let me = self.me.clone();
        let look = move || {
            let Some(cascade) = me.upgrade() else { return true };
            let down = gtk::modifiers() & SUPER != 0;
            cascade.saw_super.set(cascade.saw_super.get() || down);
            down
        };
        if !look() {
            let me = self.me.clone();
            gtk::once_after(45, move || {
                if !look() && let Some(cascade) = me.upgrade() {
                    cascade.open_front();
                }
            });
        }
    }

    pub fn is_closing(&self) -> bool {
        self.closing.get()
    }

    /// A touchpad streams scroll on the same fingers that move the cards. That stream must not
    /// also flip a card on every tick. A mouse wheel is one notch on its own, so it waits a moment
    /// and flips one card when nothing else arrives.
    fn note_scroll(&self, down: f64) {
        if down == 0.0 || self.closing.get() {
            return;
        }
        let now = now_s();
        if self.swipe.get().is_some() || now < self.scroll_quiet.get() {
            self.quiet_scroll();
            return;
        }
        let gap = now - self.scroll_at.replace(now);
        if gap < SCROLL_STREAM {
            self.quiet_scroll();
            return;
        }
        let dir = if down > 0.0 { 1 } else { -1 };
        let generation = self.scroll_gen.get().wrapping_add(1);
        self.scroll_gen.set(generation);
        let me = self.me.clone();
        gtk::once_after(SCROLL_HOLD_MS, move || {
            let Some(cascade) = me.upgrade() else { return };
            if cascade.scroll_gen.get() != generation || cascade.swipe.get().is_some() || now_s() < cascade.scroll_quiet.get() {
                return;
            }
            cascade.step(dir);
        });
    }

    /// The fingers own the cards until this quiet time has passed.
    fn quiet_scroll(&self) {
        self.scroll_gen.set(self.scroll_gen.get().wrapping_add(1));
        let until = now_s() + SCROLL_QUIET;
        if self.scroll_quiet.get() < until {
            self.scroll_quiet.set(until);
        }
    }

    /// Flips this many cards on.
    pub fn step(&self, flips: i64) {
        if self.closing.get() || flips == 0 {
            return;
        }
        self.settle(self.target.get() + flips as f64);
    }

    /// Fades out, and is gone after that.
    pub fn close(&self) {
        if !self.closing.replace(true) {
            self.move_cards();
        }
    }

    fn open_front(&self) {
        if self.closing.get() {
            return;
        }
        let cards = self.cards.borrow();
        let window = cards[anim::front_card(self.target.get(), cards.len())].id();
        drop(cards);
        match window {
            Some(id) => gtk::once_after(60, move || {
                let (mut wayfire, id) = (Wayfire::default(), id as f64);
                wayfire.call("wm-actions/set-minimized", object([("view_id", id.into()), ("state", false.into())]));
                wayfire.call("window-rules/focus-view", object([("id", id.into())]));
            }),
            None => spawn_shell("sleep 0.06 && /usr/local/bin/ashlar-toplevel show-desktop"),
        }
        self.close();
    }

    fn show_title(&self) {
        let cards = self.cards.borrow();
        if cards.is_empty() {
            return;
        }
        let title = cards[anim::front_card(self.target.get(), cards.len())].title().to_string();
        drop(cards);
        self.title.set_text(&title);
    }

    /// Keeps the pictures live, one window at a time and the front one most often. Never during a
    /// flip, which has to be smooth.
    fn refresh_picture(&self, turn: usize) {
        if self.moving.get() || self.swipe.get().is_some() {
            return;
        }
        let cards = self.cards.borrow();
        if cards.is_empty() {
            return;
        }
        let front = anim::front_card(self.target.get(), cards.len());
        let live: Vec<usize> = cards.iter().enumerate().filter(|(_, card)| card.picture.is_some()).map(|(index, _)| index).collect();
        let index = if turn % 2 == 1 {
            front
        } else if live.is_empty() {
            return;
        } else {
            live[turn / 2 % live.len()]
        };
        let part = if index == front { 1.0 } else { SMALL };
        let Some(view) = cards[index].id() else { return };
        let Some(picture) = cards[index].picture.clone() else { return };
        drop(cards);
        if let Some(texture) = self.camera.borrow_mut().small_picture(view, part) {
            picture.set_picture(&texture);
        }
    }

    // ---- Movement

    /// Draws frames until everything is at rest.
    fn move_cards(&self) {
        if self.moving.replace(true) {
            return;
        }
        let me = self.me.clone();
        self.window.on_frame(move || me.upgrade().is_some_and(|cascade| cascade.frame(gtk::frame_ms())));
    }

    /// One frame. False when nothing moves any more.
    fn frame(&self, now: f64) -> bool {
        /// How far a movement is: 0 is its beginning, which is the first frame of it, and 1 its end.
        fn progress(began: &Cell<Option<f64>>, now: f64, length: f64) -> f64 {
            let start = began.get().unwrap_or(now);
            began.set(Some(start));
            (now - start) / length
        }
        if self.closing.get() {
            let closed = progress(&self.closing_since, now, anim::CLOSE_MS);
            self.arrange(1.0 - anim::ease_in_cubic(closed));
            if closed >= 1.0 {
                (self.on_closed)();
                return false;
            }
            return true;
        }
        if !self.opened.get() {
            let open = progress(&self.opening, now, anim::OPEN_MS);
            self.open.set(anim::ease_out_cubic(open));
            self.opened.set(open >= 1.0);
        }
        // While a finger is down the cards follow it, once a frame. They are not placed on every event.
        let tracking = self.swipe.get().is_some_and(|swipe| swipe.furthest >= TAP);
        if !tracking && self.position.get() != self.target.get() {
            let flip = progress(&self.flipping, now, anim::FLIP_MS);
            let (from, target) = (self.from.get(), self.target.get());
            self.position.set(if flip < 1.0 { from + (target - from) * anim::ease_out_cubic(flip) } else { target });
        }
        // A card pushed up to be closed falls back when the finger lets go short of closing it.
        let holding_close = self.swipe.get().is_some_and(|swipe| swipe.kind == Some(anim::Finger::Close));
        if !holding_close && self.lift.get() != 0.0 {
            let back = progress(&self.lift_since, now, 200.0);
            let from = self.lift_from.get();
            self.lift.set(if back < 1.0 { from * (1.0 - anim::ease_out_cubic(back)) } else { 0.0 });
        }
        self.arrange(1.0);
        let moving = !self.opened.get() || tracking || self.position.get() != self.target.get() || self.lift.get() != 0.0;
        self.moving.set(moving);
        moving
    }

    /// Puts every card where it belongs right now. `shown` goes from 1 to 0 while closing.
    fn arrange(&self, shown: f64) {
        let cards = self.cards.borrow();
        let poses = anim::poses(&self.layout, self.position.get(), cards.len(), self.open.get(), shown);
        let order = anim::paint_order(&poses);
        if order != *self.order.borrow() {
            for card in &order {
                self.stage.raise(&cards[*card].widget);
            }
            self.order.replace(order);
        }
        let front = anim::front_card(self.position.get(), cards.len());
        let lift = self.lift.get();
        for (index, (card, pose)) in cards.iter().zip(&poses).enumerate() {
            let (was_visible, was_front) = card.look.replace((pose.visible, pose.front));
            if was_visible != pose.visible {
                card.widget.show(pose.visible);
            }
            if was_front != pose.front {
                card.widget.set_class("flip-card-front", pose.front);
            }
            if pose.visible {
                let (y, opacity) = if index == front && lift < 0.0 {
                    let (_, fade) = anim::closing_card(-lift, self.layout.card_h);
                    (pose.y + lift, pose.opacity * fade)
                } else {
                    (pose.y, pose.opacity)
                };
                card.widget.set_opacity(opacity);
                self.stage.place(&card.widget, pose.x, y, pose.scale, pose.scale);
            }
        }
    }
}

impl Drop for Cascade {
    fn drop(&mut self) {
        self.screen.0.off(self.screen.1.get());
        self.window.destroy();
    }
}

/// An empty card
fn card(layout: &Layout) -> Object {
    gtk::column(0).class("flip-card").size(layout.card_w as i32, layout.card_h as i32)
}

/// A card with a picture of exactly this size in it
fn picture_card(layout: &Layout, picture: &Object, width: i32, height: i32) -> Object {
    // On its own, a picture asks for the size of its image.
    let frame = gtk::overlay(&gtk::column(0).size(width, height));
    frame.add_overlay(picture);
    card(layout).class("flip-card-picture").with(&frame.clipped().centered().vexpand().class("flip-picture"))
}

/// A card with a small title bar, and the icon and name of the app
fn icon_card(layout: &Layout, app_id: &str, title: &str, icons: &Icons) -> Object {
    let name = icons.of(app_id, title);
    let icon = |size| {
        let icon = gtk::icon(&name, size).or_else(|| gtk::icon("application-x-executable", size));
        icon.unwrap_or_else(|| gtk::label("▢").class("flip-body-glyph")).centered()
    };
    let shown_title = [title, app_id, "Window"].into_iter().find(|text| !text.is_empty()).unwrap_or_default();
    let bar = gtk::row(6)
        .class("flip-titlebar")
        .with(&icon(16))
        .with(&gtk::label(shown_title).cut_off().class("flip-win-title").hexpand().valign(Align::Center))
        .with(&gtk::label("—").class("candy-mini"))
        .with(&gtk::label("□").class("candy-mini"))
        .with(&gtk::label("✕").class("candy-mini").class("candy-mini-close"));
    let body = gtk::column(8)
        .vexpand()
        .valign(Align::Center)
        .with(&icon(96))
        .with(&gtk::label(if app_id.is_empty() { "Desktop" } else { app_id }).class("flip-body-meta"));
    card(layout).clipped().with(&bar).with(&body)
}
