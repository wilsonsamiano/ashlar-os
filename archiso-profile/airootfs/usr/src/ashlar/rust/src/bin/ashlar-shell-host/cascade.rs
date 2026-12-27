//! Cascade 3D, the window switcher of Glass Desktop Mode.
//!
//!   - All open windows, and the desktop, as a stack of cards in front of the wallpaper. The one in
//!     use is in front.
//!   - Every card is a live picture of its window, also of a minimized one. A window without a
//!     picture gets a small title bar with the app's icon and name.
//!   - Swipe left or right, scroll, or press Tab or the arrows to flip through the stack. Tap the
//!     front window to open it, or a card behind it to bring that forward.
//!   - Opened with Super+Tab, it opens the front window as soon as Super is let go.

use crate::gtk::{self, Align, Fit, Layer, Object, Style};
use ashlar_native::apps::Icons;
use ashlar_native::cascade_anim::{self as anim, CARD_H, CARD_W};
use ashlar_native::json::{Json, object};
use ashlar_native::wayfire::{self, Wayfire, Window};
use ashlar_native::{home, runtime_dir, spawn_shell};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

/// Sharp on the Surface's 150 % screen
const PICTURE_SCALE: f64 = 1.5;
const PICTURE_REFRESH_MS: u32 = 110;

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
    /// The number the compositor knows the window by
    view: Option<u64>,
    widget: Object,
    /// Not on a card that shows the app's icon
    picture: Option<Object>,
    /// Whether it is shown, and whether it looks like the front card
    look: Cell<(bool, bool)>,
}

impl Card {
    fn title(&self) -> &str {
        match &self.window {
            Some(window) => [&window.title, &window.app_id].into_iter().find(|s| !s.is_empty()).map_or("Window", |s| s),
            None => "Ashlar Glass Desktop",
        }
    }
}

/// Takes pictures of windows, through the ashlar-glass-anim plugin of the compositor
struct Camera {
    wayfire: Wayfire,
    file: PathBuf,
}

impl Camera {
    fn picture(&mut self, view: u64) -> Option<Object> {
        let request = object([
            ("id", (view as f64).into()),
            ("path", self.file.to_string_lossy().as_ref().into()),
            ("width", (CARD_W * PICTURE_SCALE).floor().into()),
            ("height", (CARD_H * PICTURE_SCALE).floor().into()),
        ]);
        let answer = self.wayfire.call("ashlar/window-picture", request)?;
        let pixels = std::fs::read(&self.file).ok()?;
        gtk::texture_from_pixels(answer.number("width")? as usize, answer.number("height")? as usize, &pixels)
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

pub struct Cascade {
    /// For the functions that GTK keeps, which must not keep Cascade itself
    me: Weak<Cascade>,
    window: Object,
    title: Object,
    stage: Object,
    cards: Vec<Card>,
    camera: RefCell<Camera>,
    /// Opened with Super+Tab
    hold_super: bool,
    saw_super: Cell<bool>,
    checked_super: Cell<bool>,
    /// Where the stack is: 1.5 is halfway between the second and third card. It may go round.
    position: Cell<f64>,
    from: Cell<f64>,
    target: Cell<f64>,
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

        // The window in use first, so that Super+Tab goes to another one.
        let mut windows = wayfire::windows();
        windows.sort_by_key(|window| !window.activated);
        let mut wayfire = Wayfire::default();
        let views = wayfire.call("window-rules/list-views", object([])).unwrap_or(Json::Null);
        let views = wayfire::match_views(&windows, &views);
        let file = runtime_dir().join(format!("ashlar-window-picture-{}", std::process::id()));
        let mut camera = Camera { wayfire, file };

        let own = home(".config/ashlar/wallpaper.png");
        let wallpaper = if own.exists() { own } else { "/usr/share/ashlar/aurora.png".into() };
        let wallpaper = gtk::texture_from_file(&wallpaper);

        let mut icons = None;
        let mut cards: Vec<_> = windows
            .into_iter()
            .zip(views)
            .map(|(window, view)| {
                let texture = view.and_then(|view| camera.picture(view));
                let picture = texture.as_ref().map(|texture| gtk::picture(texture, Fit::Fill));
                let widget = match (&texture, &picture) {
                    (Some(texture), Some(picture)) => {
                        let (w, h) = texture.texture_size();
                        let (w, h) = (f64::from(w), f64::from(h));
                        let fit = (CARD_W / w).min(CARD_H / h);
                        picture_card(picture, (w * fit) as i32, (h * fit) as i32)
                    }
                    _ => icon_card(&window.app_id, &window.title, icons.get_or_insert_with(Icons::load)),
                };
                Card { window: Some(window), view, widget, picture, look: Cell::new((true, false)) }
            })
            .collect();
        let desktop = match &wallpaper {
            Some(wallpaper) => picture_card(&gtk::picture(wallpaper, Fit::Cover), CARD_W as i32, CARD_H as i32),
            None => icon_card("Desktop", "Ashlar Glass Desktop", icons.get_or_insert_with(Icons::load)),
        };
        cards.push(Card { window: None, view: None, widget: desktop, picture: None, look: Cell::new((true, false)) });

        let stage = gtk::fixed().unclipped().halign(Align::Start).valign(Align::Start);
        for card in &cards {
            stage.put(&card.widget, 0, 0);
        }
        let cascade = Rc::new_cyclic(|me| Cascade {
            me: me.clone(),
            window: gtk::screen_window("Cascade 3D", "ashlar-cascade", Layer::Overlay).class("cascade-window"),
            title: gtk::label("").class("flip-header"),
            stage,
            target: Cell::new(if cards.len() > 1 { step.unwrap_or(0) as f64 } else { 0.0 }),
            cards,
            camera: RefCell::new(camera),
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
            cascade.refresh_picture(turn);
            !cascade.closing.get()
        });
        Some(cascade)
    }

    fn build(&self, wallpaper: Option<&Object>) {
        let help = if self.hold_super {
            "Cascade 3D  •  Keep holding Super + Tab / Arrows to flip  •  Release Super to open"
        } else {
            "Cascade 3D  •  Swipe left/right or press Tab to flip  •  Tap front window to open"
        };
        // The stage lies over an empty box of its size: a card that leaves reaches out of it, and must
        // not make it bigger, which would move all the others.
        let stage = gtk::overlay(&gtk::column(0).size(anim::STAGE_W as i32, anim::STAGE_H as i32));
        stage.add_overlay(&self.stage);
        let buttons = gtk::row(12).halign(Align::Center);
        let actions: [(&str, fn(&Cascade)); 4] = [
            ("◀ Prev", |cascade| cascade.step(-1)),
            ("✓ Open Front Window", Cascade::open_front),
            ("Next ▶", |cascade| cascade.step(1)),
            ("✕ Cancel", Cascade::close),
        ];
        let buttons = actions.into_iter().fold(buttons, |buttons, (text, action)| {
            let button = gtk::button(text).class("flip-nav-btn");
            button.on("clicked", self.handler(move |cascade, _| action(cascade)));
            buttons.with(&button)
        });
        let content = gtk::column(10)
            .margins(26, 28, 24)
            .with(&self.title)
            .with(&gtk::label(help).class("flip-sub"))
            .with(&stage.centered().hexpand().vexpand())
            .with(&buttons);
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
        whole.add_overlay(&content);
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
        scroll.on("scroll", self.handler(|cascade, values| cascade.step(if values[2].double() > 0.0 { 1 } else { -1 })));
        self.window.add_controller(scroll);

        let swipe = gtk::drag_gesture();
        swipe.on("drag-end", self.handler(|cascade, values| match values[1].double() {
            ..-55.0 => cascade.step(1),
            distance if distance > 55.0 => cascade.step(-1),
            _ => {}
        }));
        self.window.add_controller(swipe);

        for (i, card) in self.cards.iter().enumerate() {
            let tap = gtk::click_gesture();
            tap.on("released", self.handler(move |cascade, _| match anim::flips_to(i, cascade.target.get(), cascade.cards.len()) {
                0 => cascade.open_front(),
                flips => cascade.step(flips),
            }));
            card.widget.add_controller(tap);
        }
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

    /// Flips this many cards on.
    pub fn step(&self, flips: i64) {
        if self.closing.get() || flips == 0 {
            return;
        }
        self.from.set(self.position.get());
        self.target.set(self.target.get() + flips as f64);
        self.flipping.set(None);
        self.show_title();
        self.move_cards();
    }

    /// Fades out, and is gone after that.
    pub fn close(&self) {
        if !self.closing.replace(true) {
            self.move_cards();
        }
    }

    fn front(&self) -> &Card {
        &self.cards[anim::front_card(self.target.get(), self.cards.len())]
    }

    fn open_front(&self) {
        if self.closing.get() {
            return;
        }
        spawn_shell(&match &self.front().window {
            Some(window) => format!("sleep 0.06 && /usr/local/bin/ashlar-toplevel activate {}", window.id),
            None => "sleep 0.06 && /usr/local/bin/ashlar-toplevel show-desktop".into(),
        });
        self.close();
    }

    fn show_title(&self) {
        self.title.set_text(self.front().title());
    }

    /// Keeps the pictures live, one window at a time and the front one most often. Never during a
    /// flip, which has to be smooth.
    fn refresh_picture(&self, turn: usize) {
        if self.moving.get() {
            return;
        }
        let live = || self.cards.iter().filter(|card| card.picture.is_some());
        let card = if turn % 2 == 1 { Some(self.front()) } else { live().nth(turn / 2 % live().count().max(1)) };
        if let Some(Card { picture: Some(picture), view: Some(view), .. }) = card
            && let Some(texture) = self.camera.borrow_mut().picture(*view)
        {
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
        if self.position.get() != self.target.get() {
            let flip = progress(&self.flipping, now, anim::FLIP_MS);
            let (from, target) = (self.from.get(), self.target.get());
            self.position.set(if flip < 1.0 { from + (target - from) * anim::ease_out_cubic(flip) } else { target });
        }
        self.arrange(1.0);
        let moving = !self.opened.get() || self.position.get() != self.target.get();
        self.moving.set(moving);
        moving
    }

    /// Puts every card where it belongs right now. `shown` goes from 1 to 0 while closing.
    fn arrange(&self, shown: f64) {
        let poses = anim::poses(self.position.get(), self.cards.len(), self.open.get(), shown);
        let order = anim::paint_order(&poses);
        if order != *self.order.borrow() {
            for card in &order {
                self.stage.raise(&self.cards[*card].widget);
            }
            self.order.replace(order);
        }
        for (card, pose) in self.cards.iter().zip(&poses) {
            let (was_visible, was_front) = card.look.replace((pose.visible, pose.front));
            if was_visible != pose.visible {
                card.widget.show(pose.visible);
            }
            if was_front != pose.front {
                card.widget.set_class("flip-card-front", pose.front);
            }
            if pose.visible {
                card.widget.set_opacity(pose.opacity);
                self.stage.place(&card.widget, pose.x, pose.y, pose.scale_x, pose.scale_y);
            }
        }
    }
}

impl Drop for Cascade {
    fn drop(&mut self) {
        self.window.destroy();
    }
}

/// An empty card
fn card() -> Object {
    gtk::column(0).class("flip-card").size(CARD_W as i32, CARD_H as i32)
}

/// A card with a picture of exactly this size in it
fn picture_card(picture: &Object, width: i32, height: i32) -> Object {
    // On its own, a picture asks for the size of its image.
    let frame = gtk::overlay(&gtk::column(0).size(width, height));
    frame.add_overlay(picture);
    card().class("flip-card-picture").with(&frame.clipped().centered().vexpand().class("flip-picture"))
}

/// A card with a small title bar, and the icon and name of the app
fn icon_card(app_id: &str, title: &str, icons: &Icons) -> Object {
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
        .with(&icon(64))
        .with(&gtk::label(if app_id.is_empty() { "Desktop" } else { app_id }).class("flip-body-meta"));
    card().clipped().with(&bar).with(&body)
}
