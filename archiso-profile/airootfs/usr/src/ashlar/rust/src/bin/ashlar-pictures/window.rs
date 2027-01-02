//! The window of the picture viewer. Each picture that is opened has a window, and a program, of its own.

use crate::app;
use crate::gtk::app::{self as window, clipboard, pick_picture};
use crate::gtk::{self, Align, Fit, Object, Screen, Touch};
use crate::reader::{Done, Film, Reader, SCREEN};
use ashlar_native::files::{self, Undo};
use ashlar_native::pictures::{self, Act, Aspect, Crop, Fingers, Handle, Point, View};
use ashlar_native::png;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::{Rc, Weak};
use std::time::Instant;

/// Between two pictures while they slide
const GAP: f64 = 24.0;
/// How long a movement takes
const MOVE_MS: f64 = 230.0;
/// How many dots of the screen a point has, at the most on our own
const DOTS: f64 = 1.5;
/// The mouse, among the fingers
const MOUSE: usize = usize::MAX;

struct Shown {
    texture: Object,
    /// In the memory
    size: (f64, f64),
    /// In the file
    full: (f64, f64),
    clear: bool,
}

#[derive(Clone, Copy)]
enum Move {
    /// From one place aside to another, and then so many pictures further
    Slide { from: f64, to: f64, start: f64, then: i32 },
    Zoom { from: View, to: View, start: f64 },
    /// On by itself after a quick pull, slower and slower
    Glide { speed: Point, last: f64 },
}

struct Window {
    me: Weak<Window>,
    window: RefCell<Option<Object>>,
    frame: RefCell<Option<Object>>,
    title: Object,
    /// Its size is the room for a picture. What is in `layers` lies on top of it.
    room: Object,
    layers: Object,
    stage: Object,
    /// The one before, the one that is looked at, and the next one
    slots: [Object; 3],
    wait: Object,
    empty: Object,
    empty_text: Object,
    bar: Object,
    floating: Object,
    crop_area: Object,
    crop_bar: Object,
    crop_size: Object,
    ratio_buttons: RefCell<Vec<(Aspect, Object)>>,
    toasts: Object,
    all: RefCell<Vec<PathBuf>>,
    at: Cell<usize>,
    /// None for one that cannot be read
    shown: RefCell<HashMap<PathBuf, Option<Shown>>>,
    turns: RefCell<HashMap<PathBuf, u8>>,
    /// Which picture `view` is about
    viewed: RefCell<Option<PathBuf>>,
    view: Cell<View>,
    slide: Cell<f64>,
    moving: Cell<Option<Move>>,
    drawn: Cell<bool>,
    fingers: RefCell<Fingers>,
    /// Counts taps: a second one takes back what the first would do.
    taps: Cell<u32>,
    mouse_from: Cell<Point>,
    pointer: Cell<Point>,
    pinched: Cell<f64>,
    began: Instant,
    reader: Reader,
    film: RefCell<Option<Film>>,
    busy: Cell<bool>,
    cropping: Cell<bool>,
    crop: Cell<Crop>,
    aspect: Cell<Aspect>,
    crop_drag: Cell<Option<(usize, Handle, Point, Crop)>>,
    undo_count: Cell<u32>,
}

impl Screen for Window {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

impl Window {
    fn new() -> Rc<Window> {
        let room = window::area().hexpand().vexpand();
        let layers = gtk::overlay(&room).class("pictures-stage").clipped();
        Rc::new_cyclic(|me: &Weak<Window>| {
            let done = me.clone();
            let draw = me.clone();
            let crop_area = window::drawing(move |pen, width, height| {
                if let Some(window) = draw.upgrade() {
                    window.draw_crop(pen, width, height);
                }
            });
            Window {
                me: me.clone(),
                window: RefCell::default(),
                frame: RefCell::default(),
                title: gtk::label("Pictures").class("title").cut_off(),
                room,
                slots: std::array::from_fn(|_| gtk::picture_empty(Fit::Fill).pass_through()),
                wait: gtk::wait_bar().class("running"),
                empty: gtk::column(14).centered(),
                empty_text: gtk::label("").class("pictures-empty").wrapped().lines_centered(),
                bar: window::wrapping_row(6).class("pictures-bar"),
                floating: window::wrapping_row(6).class("pictures-bar").class("floating"),
                crop_area,
                crop_bar: window::wrapping_row(6).class("pictures-crop-bar"),
                crop_size: gtk::label("").class("crop-size"),
                ratio_buttons: RefCell::default(),
                toasts: window::toasts(&layers),
                layers,
                stage: gtk::fixed().clipped(),
                all: RefCell::default(),
                at: Cell::new(0),
                shown: RefCell::default(),
                turns: RefCell::default(),
                viewed: RefCell::default(),
                view: Cell::default(),
                slide: Cell::new(0.0),
                moving: Cell::new(None),
                drawn: Cell::new(false),
                fingers: RefCell::default(),
                taps: Cell::new(0),
                mouse_from: Cell::default(),
                pointer: Cell::default(),
                pinched: Cell::new(1.0),
                began: Instant::now(),
                reader: Reader::new(move |read| {
                    if let Some(window) = done.upgrade() {
                        window.arrived(read);
                    }
                }),
                film: RefCell::default(),
                busy: Cell::new(false),
                cropping: Cell::new(false),
                crop: Cell::new(Crop::FULL),
                aspect: Cell::new(Aspect::Free),
                crop_drag: Cell::new(None),
                undo_count: Cell::new(0),
            }
        })
    }

    fn build(&self) -> Object {
        for slot in &self.slots {
            self.stage.put(slot, 0, 0);
            slot.show(false);
        }
        // On top, or the window would have to be as large as the picture.
        self.layers.add_overlay(&self.stage);
        self.crop_area.show(false);
        self.layers.add_overlay(&self.crop_area);
        let open = gtk::button("Open a Picture…").class("suggested-action");
        self.on_click(&open, Window::open);
        let _ = self.empty.clone().with(&self.empty_text).with(&open);
        self.empty.show(false);
        self.layers.add_overlay(&self.empty);
        self.layers.add_overlay(&self.wait.clone().valign(Align::Start));
        self.floating.show(false);
        self.layers.add_overlay(&self.floating.clone().valign(Align::End));
        self.fill(&self.bar, false);
        self.fill(&self.floating, true);
        self.fill_crop_bar();
        self.crop_bar.show(false);
        self.room.on("resize", self.handler(|window, values| {
            window.resized((f64::from(values[1].int()).max(1.0), f64::from(values[2].int()).max(1.0)));
        }));
        self.listen();
        self.listen_crop();
        gtk::column(0).with(&self.toasts).with(&self.bar).with(&self.crop_bar)
    }

    fn fill(&self, bar: &Object, floats: bool) {
        let button = |icon: &str, text: &str, about: &str, call: fn(&Window)| {
            let button = gtk::button_with(&gtk::column(1).centered().with(&gtk::icon_or(icon, 18, "•")).with(&gtk::label(text)));
            let button = button.never_focused().tooltip(about);
            self.on_click(&button, call);
            let _ = bar.clone().wrap(&button);
            button
        };
        button("go-previous-symbolic", "Back", "The one before (←)", |window| window.go(-1));
        button("go-next-symbolic", "Next", "The next one (→)", |window| window.go(1));
        button("zoom-in-symbolic", "Zoom", "Closer, or all of it (tap the picture twice)", |window| {
            let area = window.view.get().area;
            window.toggle_zoom((area.0 / 2.0, area.1 / 2.0));
        });
        button("object-rotate-right-symbolic", "Turn", "To the right (R)", Window::turn);
        button("edit-select-symbolic", "Crop", "Crop the picture (C)", Window::start_crop);
        if floats {
            button("view-restore-symbolic", "Window", "Back to the window (Esc)", |window| window.fill_screen(false));
        } else {
            button("view-fullscreen-symbolic", "Full", "The whole screen (F)", |window| window.fill_screen(true));
        }
        button("edit-copy-symbolic", "Copy", "Copy the picture (Ctrl+C)", Window::copy);
        button("preferences-desktop-wallpaper-symbolic", "Desktop", "Use it as the background of the desktop", Window::use_as_background);
        button("folder-symbolic", "Folder", "Show it in its folder", Window::show_folder);
        button("user-trash-symbolic", "Delete", "To the trash (Del)", Window::delete).set_class("ends", true);
    }

    // ---- Fingers, the mouse and keys

    fn now(&self) -> f64 {
        self.began.elapsed().as_secs_f64() * 1000.0
    }

    fn listen(&self) {
        let me = self.me.clone();
        gtk::on_touch(&self.stage, move |touch, finger, at| {
            let Some(window) = me.upgrade() else { return };
            let Some(whole) = window.window.borrow().clone() else { return };
            window.touched(touch, finger, window.stage.from_window(&whole, at));
        });
        let mouse = gtk::drag_gesture();
        mouse.on("drag-begin", self.handler(|window, values| {
            if !values[0].object().is_finger() {
                window.mouse_from.set((values[1].double(), values[2].double()));
                window.touched(Touch::Down, MOUSE, window.mouse_from.get());
            }
        }));
        let moved = |touch: Touch| {
            self.handler(move |window: &Window, values| {
                if !values[0].object().is_finger() {
                    let from = window.mouse_from.get();
                    window.touched(touch, MOUSE, (from.0 + values[1].double(), from.1 + values[2].double()));
                }
            })
        };
        mouse.on("drag-update", moved(Touch::Move));
        mouse.on("drag-end", moved(Touch::Up));
        self.stage.add_controller(mouse);

        let pointer = window::pointer_controller();
        pointer.on("motion", self.handler(|window, values| window.pointer.set((values[1].double(), values[2].double()))));
        self.stage.add_controller(pointer);
        let wheel = gtk::scroll_controller();
        wheel.on("scroll", self.handler(|window, values| window.zoom(window.pointer.get(), 1.2_f64.powf(-values[2].double()))));
        self.stage.add_controller(wheel);
        let pinch = window::pinch_gesture();
        pinch.on("begin", self.handler(|window, _| window.pinched.set(1.0)));
        pinch.on("scale-changed", self.handler(|window, values| {
            // Fingers on the screen are counted above.
            if !window.fingers.borrow().are_down() && !values[0].object().is_finger() {
                let now = values[1].double().max(0.01);
                window.zoom(window.pointer.get(), now / window.pinched.replace(now));
            }
        }));
        self.stage.add_controller(pinch);
    }

    fn touched(&self, touch: Touch, finger: usize, at: Point) {
        let now = self.now();
        let act = {
            let mut fingers = self.fingers.borrow_mut();
            match touch {
                Touch::Down => {
                    fingers.down(finger, at, now);
                    drop(fingers);
                    return self.catch();
                }
                Touch::Move => fingers.moved(finger, at, now),
                Touch::Up => fingers.up(finger, now),
            }
        };
        match act {
            Act::Nothing => {}
            Act::Pull(x, y) => self.pull(x, y),
            Act::Pinch(at, by, (x, y)) => {
                self.slide.set(0.0);
                let mut view = self.view.get();
                view.zoom_at(at, by);
                view.pull(x, y);
                self.view.set(view);
                self.draw();
            }
            Act::Released(speed) => self.released(speed),
            Act::Tap => self.tapped(),
            Act::DoubleTap(at) => {
                self.taps.set(self.taps.get() + 1);
                self.toggle_zoom(at);
            }
        }
    }

    /// A finger stops whatever moves. The next picture stays the next one.
    fn catch(&self) {
        if let Some(Move::Slide { then, .. }) = self.moving.take() {
            if then != 0 {
                let slide = self.slide.get() + f64::from(then) * (self.view.get().area.0 + GAP);
                self.step(then);
                self.slide.set(slide);
            }
            self.draw();
        }
    }

    fn neighbour(&self, step: i32) -> Option<usize> {
        self.at.get().checked_add_signed(step as isize).filter(|at| *at < self.all.borrow().len())
    }

    fn pull(&self, x: f64, y: f64) {
        let mut view = self.view.get();
        if view.is_fitted() || self.slide.get() != 0.0 {
            let slide = self.slide.get() + x;
            // At the end of the folder it follows only a little.
            let ends = self.neighbour(if slide < 0.0 { 1 } else { -1 }).is_none();
            self.slide.set(if ends { self.slide.get() + x * 0.3 } else { slide });
        } else {
            view.pull(x, y);
            self.view.set(view);
        }
        self.draw();
    }

    fn released(&self, speed: Point) {
        let slide = self.slide.get();
        if slide != 0.0 {
            let step = pictures::lands(slide, speed.0, self.view.get().area.0);
            self.slide_to(if self.neighbour(step).is_some() { step } else { 0 });
        } else if !self.view.get().is_fitted() && speed.0.hypot(speed.1) > 0.15 {
            self.start(Move::Glide { speed, last: 0.0 });
        } else {
            self.sharpen();
        }
    }

    /// In full screen a tap brings the buttons, or takes them away, unless a second one follows.
    fn tapped(&self) {
        if !self.is_full() {
            return;
        }
        let tap = self.taps.get() + 1;
        self.taps.set(tap);
        let me = self.me.clone();
        gtk::once_after(pictures::DOUBLE_MS as u32 + 20, move || {
            if let Some(window) = me.upgrade().filter(|window| window.taps.get() == tap && window.is_full()) {
                window.floating.show(!window.floating.is_visible());
            }
        });
    }

    fn zoom(&self, at: Point, by: f64) {
        self.catch();
        self.moving.set(None);
        let mut view = self.view.get();
        view.zoom_at(at, by);
        self.view.set(view);
        self.draw();
        self.sharpen();
    }

    fn toggle_zoom(&self, at: Point) {
        self.catch();
        let from = self.view.get();
        self.start(Move::Zoom { from, to: from.toggled(at), start: 0.0 });
    }

    /// Returns whether it was one of our keys.
    fn pressed(&self, key: u32) -> bool {
        const CONTROL: u32 = 4;
        const ALT: u32 = 8;
        let middle = (self.view.get().area.0 / 2.0, self.view.get().area.1 / 2.0);
        let held = gtk::modifiers();
        if held & CONTROL != 0 {
            match char::from_u32(key).map(|key| key.to_ascii_lowercase()) {
                Some('c') => self.copy(),
                Some('o') => self.open(),
                Some('+' | '=') => self.zoom(middle, 1.25),
                Some('-') => self.zoom(middle, 0.8),
                Some('0') => self.zoom(middle, 0.0001),
                _ => return false,
            }
            return true;
        }
        if held & ALT != 0 {
            return false;
        }
        if self.cropping.get() {
            match key {
                0xff1b => self.cancel_crop(),
                0xff0d | 0xff8d => self.save_crop(true),
                _ => return false,
            }
            return true;
        }
        match key {
            0xff51 | 0xff55 => self.go(-1),                       // Left, Page Up
            0xff53 | 0xff56 | 0x20 => self.go(1),                 // Right, Page Down, the space bar
            0xff50 => self.jump(0),                               // Home
            0xff57 => self.jump(self.all.borrow().len().saturating_sub(1)), // End
            0x2b | 0x3d | 0xffab => self.zoom(middle, 1.25),
            0x2d | 0xffad => self.zoom(middle, 0.8),
            0x30 | 0xffb0 => self.zoom(middle, 0.0001),
            0x66 | 0x46 | 0xffc8 => self.fill_screen(!self.is_full()), // F, F11
            0x63 | 0x43 => self.start_crop(),                     // C
            0x72 | 0x52 => self.turn(),
            0xffff => self.delete(),
            0xff1b if self.is_full() => self.fill_screen(false),
            _ => return false,
        }
        true
    }

    // ---- Movement

    fn go(&self, step: i32) {
        self.catch();
        self.slide.set(self.slide.get() * f64::from(u8::from(self.view.get().is_fitted())));
        self.slide_to(if self.neighbour(step).is_some() { step } else { 0 });
    }

    fn jump(&self, at: usize) {
        self.moving.set(None);
        self.slide.set(0.0);
        self.at.set(at);
        self.show();
    }

    /// Slides on to the next one, or back to where it was.
    fn slide_to(&self, then: i32) {
        let (from, to) = (self.slide.get(), -f64::from(then) * (self.view.get().area.0 + GAP));
        if from != to {
            self.start(Move::Slide { from, to, start: 0.0, then });
        }
    }

    fn step(&self, by: i32) {
        self.at.set(self.neighbour(by).unwrap_or(self.at.get()));
        self.show();
    }

    fn start(&self, what: Move) {
        self.moving.set(Some(what));
        if self.drawn.replace(true) {
            return;
        }
        let me = self.me.clone();
        self.stage.on_frame(move || {
            let Some(window) = me.upgrade() else { return false };
            let goes_on = window.frame(gtk::frame_ms());
            window.drawn.set(goes_on);
            goes_on
        });
    }

    /// Moves on by a frame. Returns whether there is more to come.
    fn frame(&self, now: f64) -> bool {
        let Some(moving) = self.moving.get() else { return false };
        // The first frame is where it begins.
        let since = |start: f64| if start == 0.0 { now } else { start };
        match moving {
            Move::Slide { from, to, start, then } => {
                let start = since(start);
                let part = (now - start) / MOVE_MS;
                if part >= 1.0 {
                    self.moving.set(None);
                    self.slide.set(0.0);
                    self.step(then);
                    return self.moving.get().is_some();
                }
                self.slide.set(from + (to - from) * pictures::eased(part));
                self.moving.set(Some(Move::Slide { from, to, start, then }));
            }
            Move::Zoom { from, to, start } => {
                let start = since(start);
                let part = (now - start) / MOVE_MS;
                self.view.set(from.between(&to, pictures::eased(part)));
                self.moving.set((part < 1.0).then_some(Move::Zoom { from, to, start }));
            }
            Move::Glide { speed, last } => {
                let passed = (now - since(last)).clamp(0.0, 50.0);
                let slower = (-passed / 260.0).exp();
                let speed = (speed.0 * slower, speed.1 * slower);
                let mut view = self.view.get();
                view.pull(speed.0 * passed, speed.1 * passed);
                self.view.set(view);
                self.moving.set((speed.0.hypot(speed.1) > 0.02).then_some(Move::Glide { speed, last: now }));
            }
        }
        self.draw();
        if self.moving.get().is_none() {
            self.sharpen();
            return false;
        }
        true
    }

    // ---- What is shown

    fn current(&self) -> Option<PathBuf> {
        self.all.borrow().get(self.at.get()).cloned()
    }

    fn turned(&self, path: &Path) -> u8 {
        self.turns.borrow().get(path).copied().unwrap_or(0)
    }

    /// The size of a picture as it is seen
    fn upright(&self, path: &Path, shown: &Shown) -> Point {
        if self.turned(path) % 2 == 1 { (shown.full.1, shown.full.0) } else { shown.full }
    }

    fn resized(&self, area: Point) {
        if let Some(Move::Slide { then, .. }) = self.moving.take() {
            self.slide.set(0.0);
            self.step(then);
        }
        if self.cropping.get() {
            let view = if let Some(path) = self.current()
                && let Some(Some(picture)) = self.shown.borrow().get(&path)
            {
                View::new(area, self.upright(&path, picture))
            } else {
                self.view.get().resized(area)
            };
            self.view.set(view);
            self.draw();
            self.crop_area.redraw();
            return;
        }
        self.view.set(self.view.get().resized(area));
        self.draw();
        self.sharpen();
    }

    /// After another picture is the one that is looked at, or one has been read
    fn show(&self) {
        let path = self.current();
        let area = self.view.get().area;
        if *self.viewed.borrow() != path {
            self.film.take();
            self.viewed.replace(None);
        }
        let mut problem = None;
        {
            let shown = self.shown.borrow();
            let read = path.as_ref().and_then(|path| shown.get(path));
            self.wait.show(path.is_some() && read.is_none());
            match (&path, read) {
                (Some(path), Some(Some(picture))) if self.viewed.borrow().is_none() => {
                    self.view.set(View::new(area, self.upright(path, picture)));
                    self.viewed.replace(Some(path.clone()));
                    self.film.replace(self.reader.play(path));
                }
                (Some(_), Some(None)) => problem = Some("This picture cannot be shown."),
                (None, _) => problem = Some("There is no picture here."),
                _ => {}
            }
        }
        self.empty_text.set_text(problem.unwrap_or_default());
        self.empty.show(problem.is_some());
        for (step, slot) in (-1..=1).zip(&self.slots) {
            let path = self.neighbour(step).and_then(|at| self.all.borrow().get(at).cloned());
            let shown = self.shown.borrow();
            match path.and_then(|path| shown.get(&path)?.as_ref()) {
                Some(picture) => {
                    slot.set_picture(&picture.texture);
                    slot.set_class("clear", picture.clear);
                    let _ = slot.clone().size(picture.size.0 as i32, picture.size.1 as i32);
                    slot.set_shown(true);
                }
                None => {
                    slot.no_picture();
                    slot.set_shown(false);
                }
            }
        }
        let all = self.all.borrow().len();
        let name = path.as_ref().and_then(|path| path.file_name()).map_or("Pictures".into(), |name| name.to_string_lossy().into_owned());
        let title = if all > 1 { format!("{name} — {} of {all}", self.at.get() + 1) } else { name };
        self.title.set_text(&title);
        self.title.set_tooltip(&self.about().unwrap_or_default());
        if let Some(window) = &*self.window.borrow() {
            window.set_title(&title);
        }
        [&self.bar, &self.floating].iter().for_each(|bar| bar.enable(path.is_some()));
        self.draw();
        self.fetch();
    }

    /// Its size, for who wants to know
    fn about(&self) -> Option<String> {
        let path = self.current()?;
        let shown = self.shown.borrow();
        let picture = shown.get(&path)?.as_ref()?;
        let entry = files::Entry::new(path.clone())?;
        Some(format!("{} × {}, {}, {}", picture.full.0, picture.full.1, files::size_text(entry.size), entry.changed_text()))
    }

    /// Puts the three pictures where they belong now.
    fn draw(&self) {
        let (now, slide) = (self.view.get(), self.slide.get());
        for (step, slot) in (-1..=1).zip(&self.slots) {
            let Some(path) = self.neighbour(step).and_then(|at| self.all.borrow().get(at).cloned()) else { continue };
            let shown = self.shown.borrow();
            let Some(Some(picture)) = shown.get(&path) else { continue };
            let view = if step == 0 { now } else { View::new(now.area, self.upright(&path, picture)) };
            let aside = slide + f64::from(step) * (now.area.0 + GAP);
            let turns = self.turned(&path);
            let corner = pictures::corner(turns, (view.x + aside, view.y), view.size());
            self.stage.place_turned(slot, corner, view.zoom * picture.full.0 / picture.size.0, turns);
            // One that is far away need not be drawn.
            slot.set_opacity(if step == 0 || slide != 0.0 { 1.0 } else { 0.0 });
        }
    }

    // ---- Reading

    /// The one that is looked at first, then the next one and the one before
    fn fetch(&self) {
        let near: Vec<PathBuf> = [0, 1, -1].iter().filter_map(|step| self.all.borrow().get(self.neighbour(*step)?).cloned()).collect();
        self.shown.borrow_mut().retain(|path, _| near.contains(path));
        let shown = self.shown.borrow();
        self.reader.want(near.into_iter().filter(|path| !shown.contains_key(path)).map(|path| (path, SCREEN)).collect());
    }

    /// Reads it again, larger, when more of it can be seen now.
    fn sharpen(&self) {
        let Some(path) = self.current() else { return };
        let more = {
            let shown = self.shown.borrow();
            let Some(Some(picture)) = shown.get(&path) else { return };
            let long = |size: Point| size.0.max(size.1);
            pictures::sharper(long(picture.full), long(self.view.get().size()) * DOTS, long(picture.size))
        };
        if let Some(most) = more.filter(|_| self.film.borrow().is_none()) {
            self.reader.want(vec![(path, most)]);
        }
    }

    fn arrived(&self, read: Done) {
        // It is in the trash by now, or a last frame of one that is no longer looked at.
        if !self.all.borrow().contains(&read.path) || (read.moving && self.current().as_ref() != Some(&read.path)) {
            return;
        }
        let same = |shown: &Shown, pixels: &window::Pixels| shown.size == (pixels.width as f64, pixels.height as f64);
        let picture = read.pixels.and_then(|pixels| {
            let texture = gtk::texture_from_pixels(pixels.width, pixels.height, &pixels.rgba)?;
            let full = (f64::from(pixels.full.0), f64::from(pixels.full.1));
            if read.moving
                && let Some(Some(shown)) = self.shown.borrow_mut().get_mut(&read.path)
                && same(shown, &pixels)
            {
                shown.texture = texture.clone();
                self.slots[1].set_picture(&texture);
                return None;
            }
            Some(Shown { texture, size: (pixels.width as f64, pixels.height as f64), full, clear: pixels.clear })
        });
        if read.moving {
            if let Some(film) = &*self.film.borrow() {
                let seen = film.seen();
                self.stage.on_frame(move || {
                    seen();
                    false
                });
            }
            return;
        }
        let mut shown = self.shown.borrow_mut();
        // A larger one that could not be read does not take the smaller one away.
        if picture.is_some() || !matches!(shown.get(&read.path), Some(Some(_))) {
            shown.insert(read.path, picture);
        }
        drop(shown);
        self.show();
    }

    // ---- What the buttons do

    fn is_full(&self) -> bool {
        self.window.borrow().as_ref().is_some_and(Object::is_fullscreen)
    }

    fn fill_screen(&self, on: bool) {
        if let Some(window) = &*self.window.borrow() {
            window.set_fullscreen(on);
        }
    }

    fn full_changed(&self) {
        let full = self.is_full();
        if let Some(frame) = &*self.frame.borrow() {
            frame.show_bar(!full);
        }
        if self.cropping.get() {
            self.bar.show(false);
            self.floating.show(false);
            return;
        }
        self.bar.show(!full);
        self.floating.show(full);
        // They leave by themselves, so that only the picture is there.
        self.tapped();
    }

    // ---- Cropping

    fn fill_crop_bar(&self) {
        let mut buttons = Vec::new();
        for aspect in Aspect::ALL {
            let button = gtk::button(aspect.label()).class("ratio").never_focused();
            button.set_class("chosen", aspect == Aspect::Free);
            let me = self.me.clone();
            button.on("clicked", move |_| {
                if let Some(window) = me.upgrade() {
                    window.set_aspect(aspect);
                }
                true
            });
            let _ = self.crop_bar.clone().wrap(&button);
            buttons.push((aspect, button));
        }
        self.ratio_buttons.replace(buttons);
        let _ = self.crop_bar.clone().wrap(&self.crop_size);
        let _ = self.crop_bar.clone().wrap(&gtk::column(0).class("crop-sep"));
        let action = |icon: &str, text: &str, about: &str, primary: bool, call: fn(&Window)| {
            let child = gtk::row(6).centered().with(&gtk::icon_or(icon, 16, "•")).with(&gtk::label(text));
            let button = gtk::button_with(&child).never_focused().tooltip(about);
            if primary {
                button.set_class("suggested-action", true);
            }
            self.on_click(&button, call);
            let _ = self.crop_bar.clone().wrap(&button);
            button
        };
        action("view-refresh-symbolic", "Reset", "Reset to the whole picture", false, Window::reset_crop);
        action("window-close-symbolic", "Cancel", "Cancel cropping (Esc)", false, Window::cancel_crop);
        action("document-save-as-symbolic", "Save as…", "Save the cropped picture as a new file", false, |window| window.save_crop(false));
        action("object-select-symbolic", "Save", "Save the cropped picture (Enter)", true, |window| window.save_crop(true));
    }

    fn listen_crop(&self) {
        let me = self.me.clone();
        gtk::on_touch(&self.crop_area, move |touch, finger, at| {
            let Some(window) = me.upgrade() else { return };
            let Some(whole) = window.window.borrow().clone() else { return };
            window.crop_touched(touch, finger, window.crop_area.from_window(&whole, at), true);
        });
        let mouse = gtk::drag_gesture();
        mouse.on("drag-begin", self.handler(|window, values| {
            if !values[0].object().is_finger() {
                let at = (values[1].double(), values[2].double());
                window.mouse_from.set(at);
                window.crop_touched(Touch::Down, MOUSE, at, false);
            }
        }));
        let moved = |touch: Touch| {
            self.handler(move |window: &Window, values| {
                if !values[0].object().is_finger() {
                    let from = window.mouse_from.get();
                    window.crop_touched(touch, MOUSE, (from.0 + values[1].double(), from.1 + values[2].double()), false);
                }
            })
        };
        mouse.on("drag-update", moved(Touch::Move));
        mouse.on("drag-end", moved(Touch::Up));
        self.crop_area.add_controller(mouse);
    }

    fn crop_touched(&self, touch: Touch, finger: usize, at: Point, is_touch: bool) {
        if !self.cropping.get() {
            return;
        }
        match touch {
            Touch::Down => {
                if self.crop_drag.get().is_some() {
                    return;
                }
                if let Some(handle) = pictures::hit_crop(self.crop.get(), self.view.get(), at, is_touch) {
                    self.crop_drag.set(Some((finger, handle, at, self.crop.get())));
                }
            }
            Touch::Move => {
                let Some((active, handle, start_at, start_crop)) = self.crop_drag.get() else { return };
                if active != finger {
                    return;
                }
                let view = self.view.get();
                let (pw, ph) = view.size();
                if pw <= 1.0 || ph <= 1.0 {
                    return;
                }
                let Some(full) = self.current_upright() else { return };
                let (dx, dy) = ((at.0 - start_at.0) / pw, (at.1 - start_at.1) / ph);
                self.crop.set(pictures::drag_crop(start_crop, handle, dx, dy, full, self.aspect.get().ratio()));
                self.update_crop_size();
                self.crop_area.redraw();
            }
            Touch::Up => {
                if self.crop_drag.get().is_some_and(|(active, ..)| active == finger) {
                    self.crop_drag.set(None);
                }
            }
        }
    }

    fn current_upright(&self) -> Option<Point> {
        let path = self.current()?;
        let shown = self.shown.borrow();
        let picture = shown.get(&path)?.as_ref()?;
        Some(self.upright(&path, picture))
    }

    fn start_crop(&self) {
        if self.busy.get() || self.cropping.get() {
            return;
        }
        let Some(full) = self.current_upright() else { return };
        if self.film.borrow().is_some() {
            return self.toasts.add_toast("Animated pictures cannot be cropped.");
        }
        self.catch();
        self.moving.set(None);
        self.slide.set(0.0);
        self.view.set(View::new(self.view.get().area, full));
        self.draw();
        self.crop.set(Crop::FULL);
        self.aspect.set(Aspect::Free);
        self.crop_drag.set(None);
        self.mark_aspect();
        self.update_crop_size();
        self.cropping.set(true);
        self.bar.show(false);
        self.floating.show(false);
        self.crop_bar.show(true);
        self.crop_area.show(true);
        self.crop_area.redraw();
    }

    fn cancel_crop(&self) {
        if !self.cropping.replace(false) {
            return;
        }
        self.crop_drag.set(None);
        self.crop_area.show(false);
        self.crop_bar.show(false);
        let full = self.is_full();
        self.bar.show(!full);
        self.floating.show(full);
    }

    fn reset_crop(&self) {
        self.crop.set(Crop::FULL);
        self.aspect.set(Aspect::Free);
        self.mark_aspect();
        self.update_crop_size();
        self.crop_area.redraw();
    }

    fn set_aspect(&self, aspect: Aspect) {
        self.aspect.set(aspect);
        self.mark_aspect();
        if let Some(ratio) = aspect.ratio()
            && let Some(full) = self.current_upright()
        {
            self.crop.set(self.crop.get().fitted(full, ratio));
            self.update_crop_size();
        }
        self.crop_area.redraw();
    }

    fn mark_aspect(&self) {
        let now = self.aspect.get();
        for (aspect, button) in self.ratio_buttons.borrow().iter() {
            button.set_class("chosen", *aspect == now);
        }
    }

    fn update_crop_size(&self) {
        let Some(full) = self.current_upright() else { return self.crop_size.set_text("") };
        let (_, _, w, h) = self.crop.get().to_pixels((full.0 as i32, full.1 as i32));
        self.crop_size.set_text(&format!("{w} × {h}"));
    }

    fn draw_crop(&self, pen: &window::Pen, _width: f64, _height: f64) {
        if !self.cropping.get() {
            return;
        }
        let view = self.view.get();
        let (pw, ph) = view.size();
        let (px, py) = (view.x, view.y);
        let (cx, cy, cw, ch) = self.crop.get().on_screen(view);

        // Dim outside the crop box
        pen.color([0.0, 0.0, 0.0, 0.56]);
        if cy > py { pen.rectangle(px, py, pw, cy - py); }
        if py + ph > cy + ch { pen.rectangle(px, cy + ch, pw, (py + ph) - (cy + ch)); }
        if cx > px { pen.rectangle(px, cy, cx - px, ch); }
        if px + pw > cx + cw { pen.rectangle(cx + cw, cy, (px + pw) - (cx + cw), ch); }

        // Subtle rule-of-thirds grid
        if cw > 48.0 && ch > 48.0 {
            pen.color([1.0, 1.0, 1.0, 0.34]);
            for part in [1.0 / 3.0, 2.0 / 3.0] {
                pen.line(&[(cx + cw * part, cy), (cx + cw * part, cy + ch)], 1.0);
                pen.line(&[(cx, cy + ch * part), (cx + cw, cy + ch * part)], 1.0);
            }
        }

        // Crisp border
        pen.color([1.0, 1.0, 1.0, 0.88]);
        pen.frame(cx, cy, cw, ch, 1.2);

        // Rounded corner L-brackets with subtle shadow so they read on any photo
        let arm = 22.0_f64.min(cw / 3.0).min(ch / 3.0).max(8.0);
        let corners = [
            [(cx, cy + arm), (cx, cy), (cx + arm, cy)],
            [(cx + cw - arm, cy), (cx + cw, cy), (cx + cw, cy + arm)],
            [(cx + cw, cy + ch - arm), (cx + cw, cy + ch), (cx + cw - arm, cy + ch)],
            [(cx + arm, cy + ch), (cx, cy + ch), (cx, cy + ch - arm)],
        ];
        for (color, width) in [([0.0, 0.0, 0.0, 0.45], 5.6), ([1.0, 1.0, 1.0, 0.98], 3.2)] {
            pen.color(color);
            for corner in &corners {
                pen.line(corner, width);
            }
            // Centered edge grab bars when there is room
            let bar = 12.0;
            if cw > 76.0 {
                pen.line(&[(cx + cw / 2.0 - bar, cy), (cx + cw / 2.0 + bar, cy)], width);
                pen.line(&[(cx + cw / 2.0 - bar, cy + ch), (cx + cw / 2.0 + bar, cy + ch)], width);
            }
            if ch > 76.0 {
                pen.line(&[(cx, cy + ch / 2.0 - bar), (cx, cy + ch / 2.0 + bar)], width);
                pen.line(&[(cx + cw, cy + ch / 2.0 - bar), (cx + cw, cy + ch / 2.0 + bar)], width);
            }
        }

        // Live dimension badge
        if let Some(full) = self.current_upright() {
            let (_, _, w, h) = self.crop.get().to_pixels((full.0 as i32, full.1 as i32));
            let text = format!("{w} × {h}");
            pen.letters(12.0);
            let tw = pen.width_of(&text);
            let (bw, bh) = (tw + 16.0, 24.0);
            let bx = (cx + (cw - bw) / 2.0).clamp(px + 4.0, (px + pw - bw - 4.0).max(px + 4.0));
            let by = if ch > 56.0 { cy + ch - bh - 10.0 } else { cy + ch + 8.0 };
            pen.color([0.05, 0.07, 0.10, 0.72]);
            pen.pill(bx, by, bw, bh, 12.0);
            pen.color([1.0, 1.0, 1.0, 0.96]);
            pen.text(&text, bx + bw / 2.0, by + 16.0, 0.5);
        }
    }

    fn save_crop(&self, overwrite: bool) {
        let Some(path) = self.current().filter(|_| !self.busy.get()) else { return };
        let (turns, crop) = (self.turned(&path), self.crop.get());
        if overwrite {
            if crop.is_full() && turns == 0 {
                self.cancel_crop();
                return self.toasts.add_toast("Nothing to crop.");
            }
            self.write_crop(path.clone(), path, turns, crop, true);
        } else if let Some(window) = &*self.window.borrow() {
            let me = self.me.clone();
            let suggested = pictures::cropped_name(&path);
            window::pick_place(window, "Save Cropped Picture", &suggested, move |dest| {
                if let Some(window) = me.upgrade() {
                    window.write_crop(path, dest, turns, crop, false);
                }
            });
        }
    }

    fn write_crop(&self, from: PathBuf, to: PathBuf, turns: u8, crop: Crop, overwrite: bool) {
        self.busy.set(true);
        let id = self.undo_count.get() + 1;
        self.undo_count.set(id);
        let backup = overwrite.then(|| ashlar_native::runtime_dir().join(format!("ashlar-crop-undo-{}-{id}", std::process::id())));
        let (from_bg, to_bg, backup_bg) = (from.clone(), to.clone(), backup.clone());
        let me = self.me.clone();
        gtk::in_background(
            move || {
                if let Some(bak) = &backup_bg {
                    let _ = std::fs::copy(&from_bg, bak);
                }
                let result = window::crop_picture(&from_bg, &to_bg, turns, crop);
                if result.is_err()
                    && let Some(bak) = &backup_bg
                {
                    let _ = std::fs::remove_file(bak);
                }
                result
            },
            move |outcome| {
                let Some(window) = me.upgrade() else { return };
                window.busy.set(false);
                let (w, h) = match outcome {
                    Ok(size) => size,
                    Err(err) => return window.toasts.add_toast(&err),
                };
                window.cancel_crop();
                if overwrite {
                    window.turns.borrow_mut().remove(&to);
                    window.shown.borrow_mut().remove(&to);
                    window.viewed.replace(None);
                    window.show();
                    if let Some(bak) = backup {
                        let me = me.clone();
                        let target = to.clone();
                        window.toasts.add_toast_with(&format!("Cropped to {w} × {h}"), "Undo", move || {
                            let Some(window) = me.upgrade() else { return };
                            let (bak, target, target_bg, me) = (bak.clone(), target.clone(), target.clone(), window.me.clone());
                            gtk::in_background(
                                move || {
                                    let res = std::fs::copy(&bak, &target_bg);
                                    let _ = std::fs::remove_file(&bak);
                                    res
                                },
                                move |res| {
                                    let Some(window) = me.upgrade() else { return };
                                    if res.is_ok() {
                                        window.shown.borrow_mut().remove(&target);
                                        window.viewed.replace(None);
                                        window.show();
                                        window.toasts.add_toast("Restored original");
                                    } else {
                                        window.toasts.add_toast("Could not restore the original picture.");
                                    }
                                },
                            );
                        });
                    } else {
                        window.toasts.add_toast(&format!("Cropped to {w} × {h}"));
                    }
                } else {
                    window.look_at(&to);
                    window.toasts.add_toast(&format!("Saved {w} × {h}"));
                }
            },
        );
    }

    fn turn(&self) {
        let Some(path) = self.current() else { return };
        self.catch();
        self.moving.set(None);
        let turns = (self.turned(&path) + 1) % 4;
        self.turns.borrow_mut().insert(path.clone(), turns);
        if let Some(Some(picture)) = self.shown.borrow().get(&path) {
            self.view.set(View::new(self.view.get().area, self.upright(&path, picture)));
        }
        self.draw();
    }

    fn open(&self) {
        let me = self.me.clone();
        if let Some(window) = &*self.window.borrow() {
            pick_picture(window, "Open a Picture", move |file| {
                if let Some(window) = me.upgrade() {
                    window.look_at(&file);
                }
            });
        }
    }

    /// Shows this one now. Which others are in its folder may take a moment.
    fn look_at(&self, file: &Path) {
        self.moving.set(None);
        self.slide.set(0.0);
        self.shown.borrow_mut().clear();
        self.all.replace(vec![file.to_path_buf()]);
        self.at.set(0);
        self.show();
        let (file, me) = (file.to_path_buf(), self.me.clone());
        let asked = file.clone();
        gtk::in_background(move || pictures::beside(&file), move |(all, at)| {
            let Some(window) = me.upgrade() else { return };
            // Unless something else was opened, or this was deleted, since then
            if *window.all.borrow() == [asked] {
                window.all.replace(all);
                window.at.set(at);
                window.show();
            }
        });
    }

    fn copy(&self) {
        let Some(path) = self.current().filter(|_| !self.busy.replace(true)) else { return };
        /// For a chat or a document. Who wants all of it gets the file.
        const MOST: i32 = 2560;
        let (file, me) = (path.clone(), self.me.clone());
        let work = move || {
            let picture = window::read_picture(&file, MOST)?;
            let place = ashlar_native::runtime_dir().join(format!("ashlar-pictures-{}.png", std::process::id()));
            let written = png::write_fast(&place, &picture).and_then(|()| std::fs::read(&place).ok());
            let _ = std::fs::remove_file(&place);
            written
        };
        gtk::in_background(work, move |image| {
            let Some(window) = me.upgrade() else { return };
            window.busy.set(false);
            let (text, address) = (files::clipboard_text(std::slice::from_ref(&path), false), files::address(&path) + "\r\n");
            let mut kinds: Vec<(&str, &[u8])> = vec![(files::CLIPBOARD, text.as_bytes()), ("text/uri-list", address.as_bytes())];
            if let Some(image) = &image {
                kinds.push(("image/png", image));
            }
            clipboard().hold_bytes(&kinds);
            window.toasts.add_toast("Copied");
        });
    }

    fn use_as_background(&self) {
        let Some(path) = self.current().filter(|_| !self.busy.replace(true)) else { return };
        /// Also turned, it covers the screen.
        const MOST: i32 = 2160;
        self.toasts.add_toast("One moment…");
        let me = self.me.clone();
        let work = move || {
            let new = ashlar_native::runtime_dir().join(format!("ashlar-new-wallpaper-{}.png", std::process::id()));
            let ready = window::read_picture(&path, MOST).and_then(|picture| png::write_fast(&new, &picture)).is_some();
            let worked = ready && Command::new("/usr/local/bin/ashlar-theme").arg("wallpaper").arg(&new).status().is_ok_and(|status| status.success());
            let _ = std::fs::remove_file(&new);
            worked
        };
        gtk::in_background(work, move |worked| {
            if let Some(window) = me.upgrade() {
                window.busy.set(false);
                window.toasts.add_toast(if worked { "This is your background now." } else { "This picture cannot be the background." });
            }
        });
    }

    fn show_folder(&self) {
        let Some(path) = self.current() else { return };
        if let Err(error) = Command::new("/usr/local/bin/ashlar-stand-in").arg("show").arg(&path).spawn() {
            self.toasts.add_toast(&format!("The folder cannot be shown: {error}."));
        }
        self.fill_screen(false);
    }

    fn delete(&self) {
        let Some(path) = self.current().filter(|_| !self.busy.replace(true)) else { return };
        self.catch();
        let (file, me) = (path.clone(), self.me.clone());
        gtk::in_background(move || files::trash_all(&[file]), move |mut outcome| {
            let Some(window) = me.upgrade() else { return };
            window.busy.set(false);
            let Some(Undo::Trashed(place)) = outcome.undo.pop() else {
                return window.toasts.add_toast(outcome.errors.first().map_or("It could not be deleted.", |error| error));
            };
            window.without(&path);
            let me = me.clone();
            window.toasts.add_toast_with("In the trash", "Undo", move || {
                let (Some(window), place) = (me.upgrade(), place.clone()) else { return };
                let me = window.me.clone();
                gtk::in_background(move || files::restore(&place), move |back| {
                    let Some(window) = me.upgrade() else { return };
                    match back {
                        Ok(back) => window.look_at(&back),
                        Err(error) => window.toasts.add_toast(&error),
                    }
                });
            });
        });
    }

    /// Goes on with the next one, or at the end with the one before.
    fn without(&self, path: &Path) {
        self.moving.set(None);
        self.slide.set(0.0);
        let Some(gone) = self.all.borrow().iter().position(|other| other == path) else { return };
        self.all.borrow_mut().remove(gone);
        self.shown.borrow_mut().remove(path);
        let at = self.at.get();
        let last = self.all.borrow().len().saturating_sub(1);
        self.at.set(if gone < at { at - 1 } else { at }.min(last));
        self.show();
    }
}

pub fn run(asked: Option<PathBuf>) {
    let pictures = Window::new();
    let content = pictures.build();
    let window = window::window("Pictures", 960, 680).size(360, 300);
    let bar = window::header_bar(&pictures.title);
    let open = gtk::icon_button("folder-open-symbolic").tooltip("Open a picture (Ctrl+O)").never_focused();
    pictures.on_click(&open, Window::open);
    bar.at_start(&open);
    let frame = window::below_bar(&bar, &content);
    window.set_content(&frame);
    pictures.frame.replace(Some(frame));
    pictures.window.replace(Some(window.clone()));
    window.on("notify::fullscreened", pictures.handler(|pictures, _| pictures.full_changed()));
    let (keys, me) = (gtk::key_controller(), pictures.me.clone());
    keys.on("key-pressed", move |values| me.upgrade().is_some_and(|pictures| pictures.pressed(values[1].uint())));
    window.add_controller(keys);
    window.fills_upright_screen();
    app::ends_with(&window);
    let first = asked.unwrap_or_else(files::pictures);
    match if first.is_dir() { pictures::newest(&first) } else { Some(first) } {
        Some(file) => pictures.look_at(&file),
        None => pictures.show(),
    }
    window.present();
    gtk::run_main_loop();
}
