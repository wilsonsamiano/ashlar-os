//! ashlar-shell-host — the shell of AshlarOS
//!
//! It is always there, and opens and closes the screens of the shell when it is told to:
//!   - commands, one line of JSON each, on ashlar-shell.sock: {"surface":"cascade","action":"open"}
//!   - where the finger is during a swipe, from ashlar-gestures, on ashlar-drag.sock
//!
//! The shell was moved here from Python, screen by screen (GitHub issue #7). The lock screen is a
//! program of its own, ashlar-lock-screen, so that a crash of one does not touch the other.

mod airborne;
mod blackout;
mod camera;
mod cascade;
mod clipboard;
mod cover;
mod desk;
mod gtk;
mod home;
mod menus;
mod panel;
mod rail;
mod rotate;
mod row_menu;
mod search;
mod start;
mod taskbar;
mod touchpad;
mod uninstall;
mod voice;
mod volume;
mod wifi;

use ashlar_native::json::{Json, object};
use ashlar_native::wayfire::{self, Wayfire};
use ashlar_native::{backlight, running, runtime_dir, screen_locked, spawn_shell};
use airborne::Airborne;
use blackout::Blackout;
use cascade::Cascade;
use clipboard::ClipboardScreen;
use desk::DeskMenu;
use home::Home;
use rail::Rail;
use search::SearchScreen;
use start::Start;
use taskbar::Taskbar;
use touchpad::Touchpad;
use std::cell::{Cell, RefCell};
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

/// ashlar-gestures reads this to decide whether two fingers on the touchpad move Cascade.
fn mark_cascade(open: bool) {
    let path = runtime_dir().join(ashlar_native::CASCADE_MARK);
    if open {
        let _ = fs::File::create(path);
    } else {
        let _ = fs::remove_file(path);
    }
}

/// ashlar-palm reads this: while the windows slide, fingers on the touchpad do not also scroll the app.
fn mark_sliding(sliding: bool) {
    let path = runtime_dir().join(ashlar_native::PAD_STEAL_MARK);
    let _ = fs::remove_file(&path);
    if sliding {
        let _ = fs::File::create(path);
    }
}

struct Shell {
    drag_line: UnixDatagram,
    cascade: RefCell<Option<Rc<Cascade>>>,
    home: RefCell<Option<Rc<Home>>>,
    taskbar: RefCell<Option<Rc<Taskbar>>>,
    rail: RefCell<Option<Rc<Rail>>>,
    start: RefCell<Option<Rc<Start>>>,
    search: RefCell<Option<Rc<SearchScreen>>>,
    clipboard: RefCell<Option<Rc<ClipboardScreen>>>,
    airborne: RefCell<Option<Rc<Airborne>>>,
    blackout: RefCell<Option<Rc<Blackout>>>,
    touchpad: RefCell<Option<Rc<Touchpad>>>,
    desk_menu: RefCell<Option<Rc<DeskMenu>>>,
    wayfire: RefCell<Wayfire>,
    /// The style sheet of the theme and the user's changes, and when these were made
    style: RefCell<Option<(gtk::Style, Option<SystemTime>)>>,
    /// The finger has picked the window up
    carrying: Cell<bool>,
    pull_y: Cell<f64>,
    /// A cover-off bottom swipe is sliding the windows in the compositor
    sliding: Cell<bool>,
    /// Where that swipe began, as a fraction of the screen width
    slide_from: Cell<f64>,
}

fn command(surface: &str, action: &str) -> String {
    object([("surface", surface.into()), ("action", action.into())]).to_string()
}

impl Shell {
    // ---- Commands

    fn run(self: &Rc<Self>, line: &str) -> String {
        let Some(message) = Json::parse(line) else { return "err json".into() };
        let surface = message.text("surface").trim();
        let action = Some(message.text("action").trim()).filter(|action| !action.is_empty()).unwrap_or("toggle");
        match (surface, action) {
            ("ping", _) => "ok pong".into(),
            ("css", "reload") => {
                self.load_style(true);
                if let Some(home) = self.home.borrow().as_ref() {
                    home::load_style();
                    home.color_tiles();
                }
                "ok css".into()
            }
            ("all", "close") => {
                self.close_cascade();
                self.close_home();
                self.close(&self.taskbar);
                self.close(&self.rail);
                self.close(&self.start);
                self.close(&self.search);
                self.close(&self.clipboard);
                self.close(&self.airborne);
                self.close(&self.touchpad);
                "ok closed".into()
            }
            ("window", "close" | "left" | "right") => self.finish_window(action),
            ("super-nav", _) => self.super_key(action),
            ("cascade", _) => self.cascade_command(action),
            ("home", _) => self.home_command(action),
            ("rail", _) => self.rail_command(action),
            // The left-edge switcher is gone. The old command opens Cascade, which took its place.
            ("switcher", _) => self.cascade_command(if action == "drag" { "open" } else { action }),
            ("prism-bar", _) => self.taskbar_command(action),
            ("start", _) => self.simple_command(|shell| &shell.start, action, |on_closed| Some(Start::open(on_closed))),
            ("search", _) => self.simple_command(|shell| &shell.search, action, |on_closed| Some(SearchScreen::open(on_closed))),
            ("clipboard", _) => self.simple_command(|shell| &shell.clipboard, action, |on_closed| Some(ClipboardScreen::open(on_closed))),
            ("airborne", _) => self.simple_command(|shell| &shell.airborne, action, |on_closed| Airborne::open(on_closed)),
            ("blackout", _) => self.simple_command(|shell| &shell.blackout, action, |on_closed| Some(Blackout::open(on_closed))),
            ("touchpad", _) => self.simple_command(|shell| &shell.touchpad, action, |on_closed| Touchpad::open(on_closed)),
            ("desktop-menu", _) => {
                // Another right click moves it.
                self.close(&self.desk_menu);
                let Some(at) = desk::place(action) else { return "ok".into() };
                self.simple_command(|shell| &shell.desk_menu, "open", |on_closed| Some(DeskMenu::open(at, on_closed)))
            }
            ("rotate", _) => rotate::command(action),
            ("brightness", _) => volume::show_brightness(action),
            ("microphone", "on" | "off") => volume::show_microphone(action == "on"),
            _ => format!("err unknown-surface:{surface}"),
        }
    }

    /// Opens or closes a screen that needs nothing special.
    fn simple_command<T: 'static>(
        self: &Rc<Self>,
        place: fn(&Shell) -> &RefCell<Option<Rc<T>>>,
        action: &str,
        open: impl FnOnce(Box<dyn Fn()>) -> Option<Rc<T>>,
    ) -> String {
        let is_open = place(self).borrow().is_some();
        match action {
            "close" => self.close(place(self)),
            _ if screen_locked() => return "ok locked".into(),
            "toggle" if is_open => self.close(place(self)),
            _ if is_open => {}
            _ => {
                if !gtk::start() {
                    return "err no-screen".into();
                }
                self.load_style(false);
                let shell = Rc::downgrade(self);
                let screen = open(Box::new(move || {
                    if let Some(shell) = shell.upgrade() {
                        shell.close(place(&shell));
                    }
                }));
                if screen.is_none() {
                    return "err no-screen".into();
                }
                place(self).replace(screen);
            }
        }
        "ok".into()
    }

    fn close<T>(&self, place: &RefCell<Option<Rc<T>>>) {
        if place.take().is_some() {
            gtk::once_after(2000, gtk::tidy_memory);
        }
    }

    fn home_command(self: &Rc<Self>, action: &str) -> String {
        let open = self.home.borrow().is_some();
        match action {
            "close" => self.leave_home(),
            // Start has changed what is pinned there.
            "tiles" => {
                if let Some(home) = self.home.borrow().as_ref() {
                    home.read_tiles();
                }
            }
            // From `ashlar-autostart`: Home is ready behind the lock screen when that opens.
            "start" if open => {}
            _ if action != "start" && screen_locked() => return "ok locked".into(),
            // A swipe up from the bottom. Home deals with it by itself; elsewhere it is for the keyboard.
            "edge-up" => return if open { "ok" } else { "err closed" }.into(),
            // Cascade or another overlay is on top of Home, which was open below it and could not be seen.
            "toggle" if open && self.cascade.borrow().is_some() => self.close_cascade(),
            "toggle" if open => self.leave_home(),
            "open" if open => self.close_overlays_for_home(),
            _ => {
                self.close_overlays_for_home();
                self.close_home();
                if gtk::start() {
                    self.load_style(false);
                }
                // The taskbar is there before Home, which ends above it. So the windows behind keep their size.
                if cover::taskbar_belongs() {
                    self.open_taskbar();
                }
                let shell = Rc::downgrade(self);
                let home = Home::open(action == "search", move || {
                    if let Some(shell) = shell.upgrade() {
                        shell.leave_home();
                    }
                });
                if home.is_none() {
                    return "err no-screen".into();
                }
                self.home.replace(home);
                // ashlar-shell-run looks here whether to bring it back after a crash.
                let _ = fs::write(runtime_dir().join("ashlar-home.open"), std::process::id().to_string());
            }
        }
        "ok".into()
    }

    /// Closes overlays that would cover Home when the user asks to go Home.
    fn close_overlays_for_home(&self) {
        self.close_cascade();
        if self.rail.borrow().as_ref().is_some_and(|rail| !rail.is_closing()) {
            self.close(&self.rail);
        }
        self.close(&self.start);
        self.close(&self.search);
        self.close(&self.clipboard);
        self.close(&self.desk_menu);
    }

    fn close_home(&self) {
        if self.home.take().is_some() {
            let _ = fs::remove_file(runtime_dir().join("ashlar-home.open"));
            gtk::once_after(2000, gtk::tidy_memory);
        }
    }

    /// Closes Home for what is behind it. A keyboard that was attached meanwhile brings the taskbar now.
    fn leave_home(&self) {
        let open = self.home.borrow().is_some();
        self.close_home();
        if open && cover::taskbar_belongs() {
            self.taskbar_command("open");
        }
    }

    fn taskbar_command(&self, action: &str) -> String {
        let open = self.taskbar.borrow().is_some();
        match action {
            "close" => self.close(&self.taskbar),
            "pins" => {
                if let Some(taskbar) = self.taskbar.borrow().as_ref() {
                    taskbar.read_pins();
                }
            }
            _ if screen_locked() => return "ok locked".into(),
            // The cover is off or folded back. Attaching a keyboard brings the bar back.
            _ if cover::keyboard_away() => {
                self.close(&self.taskbar);
                return "ok no-keyboard".into();
            }
            // A key of the keyboard
            "calendar" | "sound" => {
                if !self.open_taskbar() {
                    return "err no-screen".into();
                }
                if let Some(taskbar) = self.taskbar.borrow().as_ref() {
                    if action == "calendar" { taskbar.calendar_menu() } else { taskbar.sound_menu() }
                }
            }
            "toggle" if open => self.close(&self.taskbar),
            _ => {
                if !self.open_taskbar() {
                    return "err no-screen".into();
                }
            }
        }
        "ok".into()
    }

    /// Also behind the lock screen, which is in front of everything
    fn open_taskbar(&self) -> bool {
        if self.taskbar.borrow().is_none() {
            if gtk::start() {
                self.load_style(false);
            }
            self.taskbar.replace(Taskbar::open());
        }
        self.taskbar.borrow().is_some()
    }

    /// `drag` opens it for a finger that has just begun to pull it in.
    fn rail_command(self: &Rc<Self>, action: &str) -> String {
        let open = self.rail.borrow().as_ref().is_some_and(|rail| !rail.is_closing());
        match action {
            "close" => self.close(&self.rail),
            _ if screen_locked() => return "ok locked".into(),
            "toggle" if open => self.close(&self.rail),
            "open" | "drag" if open => {}
            _ => {
                self.close(&self.rail);
                if !gtk::start() {
                    return "err no-screen".into();
                }
                self.load_style(false);
                let start = match action {
                    "controls" | "devices" => rail::Start::Controls,
                    "drag" => rail::Start::Finger,
                    _ => rail::Start::Buttons,
                };
                let (shell, starting) = (Rc::downgrade(self), Rc::downgrade(self));
                let bar = self.taskbar.borrow().as_ref().map_or(0, |taskbar| taskbar.height());
                let on_start = move || {
                    // What the rail opens would be hidden behind Cascade.
                    if let Some(shell) = starting.upgrade() {
                        shell.close_cascade();
                    }
                };
                let rail = Rail::open(start, self.home.borrow().is_some(), bar, on_start, move || {
                    if let Some(shell) = shell.upgrade() {
                        shell.close(&shell.rail);
                    }
                });
                self.rail.replace(Some(rail));
            }
        }
        "ok".into()
    }

    fn drag_rail(self: &Rc<Self>, phase: &str, distance: f64, speed: f64) {
        if phase == "begin" {
            self.rail_command("drag");
        }
        let rail = self.rail.borrow().clone();
        if let Some(rail) = rail {
            rail.drag(phase == "end", distance, speed);
        }
    }

    fn cascade_command(self: &Rc<Self>, action: &str) -> String {
        if action != "close" && screen_locked() {
            return "ok locked".into(); // It would be on top of the lock screen.
        }
        let open = self.cascade.borrow().clone();
        match (open, action) {
            (_, "close") => self.close_cascade(),
            (Some(cascade), _) if cascade.is_closing() => {
                // A new one takes its place at once.
                if action != "toggle" {
                    return self.open_cascade(action);
                }
            }
            (Some(cascade), "next") => cascade.step(1),
            (Some(cascade), "prev") => cascade.step(-1),
            (Some(cascade), "toggle") => cascade.close(),
            (Some(_), _) => {}
            (None, _) => return self.open_cascade(action),
        }
        "ok".into()
    }

    fn open_cascade(self: &Rc<Self>, action: &str) -> String {
        if gtk::start() {
            self.load_style(false);
        }
        let step = match action {
            "next" => Some(1),
            "prev" => Some(-1),
            _ => None,
        };
        let shell = Rc::downgrade(self);
        let on_closed = move || {
            if let Some(shell) = shell.upgrade() {
                shell.cascade.replace(None);
            }
            mark_cascade(false);
            gtk::once_after(2000, gtk::tidy_memory);
        };
        let cascade = Cascade::open(step, on_closed);
        let answer = if cascade.is_some() { "ok" } else { "err no-screen" };
        mark_cascade(cascade.is_some());
        self.cascade.replace(cascade);
        answer.into()
    }

    fn close_cascade(&self) {
        if let Some(cascade) = self.cascade.borrow().clone() {
            cascade.close();
        }
    }

    /// theme.css is written by ashlar-theme, shell.css is the user's own. Read again when changed.
    fn load_style(&self, again: bool) {
        let mut style = self.style.borrow_mut();
        if again && style.is_none() {
            return; // Nothing has been shown yet, and it will be read then.
        }
        let files = ashlar_native::style_files();
        let changed = files.iter().filter_map(|file| fs::metadata(file).ok()?.modified().ok()).max();
        let (sheet, loaded) = style.get_or_insert_with(|| (gtk::Style::new(800), None));
        if again || *loaded != changed {
            let texts: Vec<_> = files.iter().filter_map(|file| fs::read_to_string(file).ok()).collect();
            sheet.load(&texts.join("\n"));
            *loaded = changed;
        }
    }

    /// Super with Tab or an arrow: flips through Cascade while that is open. Otherwise Tab opens it,
    /// and the arrows snap the window.
    fn super_key(self: &Rc<Self>, key: &str) -> String {
        if screen_locked() {
            return "ok locked".into();
        }
        let cascade = self.cascade.borrow().clone().filter(|cascade| !cascade.is_closing());
        match (key, cascade) {
            ("tab" | "right" | "down", Some(cascade)) => cascade.step(1),
            ("shift-tab" | "left" | "up", Some(cascade)) => cascade.step(-1),
            ("tab", None) => return self.cascade_command("next"),
            ("shift-tab", None) => return self.cascade_command("prev"),
            ("left", None) => self.snap("grid/slot_l"),
            ("right", None) => self.snap("grid/slot_r"),
            ("up", None) => self.snap("grid/slot_c"),
            ("down", None) => self.snap("grid/restore"),
            _ => return format!("err unknown-super-nav:{key}"),
        }
        "ok".into()
    }

    fn snap(&self, method: &str) {
        let mut wayfire = self.wayfire.borrow_mut();
        let output = wayfire.call("window-rules/get-focused-output", object([]));
        let output = output.as_ref().and_then(|output| output.get("info")?.number("id"));
        let views = wayfire.call("window-rules/list-views", object([])).unwrap_or(Json::Null);
        let windows = || {
            let window = |view: &&Json| view.text("type") == "toplevel" || view.text("role") == "toplevel";
            views.list().iter().filter(window).filter(|view| view.flag("mapped", true))
        };
        let window = windows().find(|view| view.flag("activated", false)).or_else(|| windows().next());
        if let (Some(output), Some(window)) = (output, window.and_then(|window| window.number("id"))) {
            wayfire.call(method, object([("output_id", output.into()), ("view_id", window.into())]));
        }
    }

    // ---- Swipes

    /// Reads what ashlar-gestures sends: 'rail <begin|move|end> <distance> <speed>',
    /// 'window <begin|move|cancel> <y> <x>' for a pull from the top,
    /// 'slide <begin|move|end|cancel> <x> <speed>' for the cover-off bottom window change and two fingers
    /// sideways on the touchpad, or
    /// 'cascade <begin|move|end|cancel> <dx_mm> <dy_mm>' for two fingers on the touchpad.
    fn read_drag_line(self: &Rc<Self>) {
        let mut messages: Vec<String> = Vec::new();
        let mut message = [0; 256];
        while let Ok(size) = self.drag_line.recv(&mut message) {
            messages.push(String::from_utf8_lossy(&message[..size]).into_owned());
        }
        let moves = |message: &String| {
            ["window move ", "rail move ", "slide move ", "cascade move "]
                .into_iter()
                .find(|start| message.starts_with(start))
        };
        for (i, message) in messages.iter().enumerate() {
            if moves(message).is_some_and(|what| messages.get(i + 1).and_then(moves) == Some(what)) {
                continue; // Only the newest position matters.
            }
            let words: Vec<_> = message.split_whitespace().collect();
            match words[..] {
                ["window", phase, y, _] => {
                    if let Ok(y) = y.parse() {
                        self.pull_window(phase, y);
                    }
                }
                ["slide", phase, x, speed] => {
                    if let (Ok(x), Ok(speed)) = (x.parse(), speed.parse()) {
                        self.slide_windows(phase, x, speed);
                    }
                }
                ["cascade", phase, x, y] => {
                    if let (Ok(x), Ok(y)) = (x.parse(), y.parse()) {
                        self.drag_cascade(phase, x, y);
                    }
                }
                [screen, phase, distance, speed] => {
                    if let (Ok(distance), Ok(speed)) = (distance.parse(), speed.parse()) {
                        if screen == "rail" {
                            self.drag_rail(phase, distance, speed);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// The windows slide in the compositor. If that picture is not available, a finished swipe still changes the window.
    fn slide_windows(&self, phase: &str, x: f64, speed: f64) {
        let mut wayfire = self.wayfire.borrow_mut();
        let tell = |wayfire: &mut Wayfire, phase: &str| {
            let data = object([("phase", phase.into()), ("x", x.into()), ("velocity", speed.into())]);
            wayfire.call("ashlar/slide", data)
        };
        if phase == "begin" {
            self.slide_from.set(x);
            let ok = !self.over_windows() && tell(&mut wayfire, "begin").is_some();
            self.sliding.set(ok);
            // Without the picture, a finished swipe still changes the window, so it is still a slide.
            mark_sliding(!self.over_windows());
            return;
        }
        if phase != "move" {
            mark_sliding(false);
        }
        if self.sliding.get() {
            tell(&mut wayfire, phase);
            if phase != "move" {
                self.sliding.set(false);
            }
            return;
        }
        // The picture could not move (the compositor has no slide, or Home or Cascade is open).
        // A finished sideways swipe still changes the window, the same as before the animation.
        if phase == "end" && !self.over_windows() && (x - self.slide_from.get()).abs() >= 0.12 {
            let which = if x < self.slide_from.get() { "next" } else { "prev" };
            spawn_shell(&format!("/usr/local/bin/ashlar-toplevel cycle {which}"));
        }
    }

    /// Two fingers on the touchpad, in millimetres. Right and down are positive.
    /// The long edge of this panel is 214 mm, so the cards move as far as a finger on the screen.
    fn drag_cascade(&self, phase: &str, dx_mm: f64, dy_mm: f64) {
        let Some(cascade) = self.cascade.borrow().clone().filter(|cascade| !cascade.is_closing()) else { return };
        let (width, height) = gtk::monitor().map(|monitor| gtk::size(&monitor)).unwrap_or((1280, 853));
        let points = f64::from(width.max(height)) / 214.0;
        cascade.pad(phase, dx_mm * points, dy_mm * points);
    }

    /// Whether a screen hides the windows, so that a swipe cannot be meant for a window
    fn over_windows(&self) -> bool {
        screen_locked() || self.home.borrow().is_some() || self.cascade.borrow().is_some()
    }

    fn pull_window(&self, phase: &str, y: f64) {
        self.pull_y.set(y);
        let mut wayfire = self.wayfire.borrow_mut();
        if phase == "begin" {
            // The finger picks the window up, as on iPadOS.
            self.carrying.set(!self.over_windows());
            if self.carrying.get() {
                wayfire.call("ashlar/grab-window", object([]));
            }
        } else if phase == "cancel" {
            self.carrying.set(false);
        }
    }

    /// The finger lifted: closes the window, or snaps it to a side.
    fn finish_window(&self, action: &str) -> String {
        if self.over_windows() {
            return "ok".into();
        }
        // A window that was carried is where it was let go. Only one dropped on the taskbar closes.
        if wayfire::stays_where_dropped(self.carrying.replace(false), action, self.pull_y.get()) {
            return "ok".into();
        }
        if action == "close" {
            spawn_shell("/usr/local/bin/ashlar-toplevel close-active || /usr/local/bin/ashlar-ctl key alt+F4");
        } else {
            spawn_shell(&format!("/usr/local/bin/ashlar-ctl snap {action}"));
        }
        "ok".into()
    }

    // ---- Windows

    /// A new window must not stay hidden behind Home or Start, and the taskbar shows all of them.
    fn watch_windows(self: &Rc<Self>) -> std::io::Result<()> {
        let mut socket = wayfire::connect()?;
        let events = ["mapped", "unmapped", "focused", "minimized", "title-changed", "app-id-changed"];
        let events = Json::List(events.iter().map(|event| format!("view-{event}").as_str().into()).collect());
        socket.write_all(&wayfire::message("window-rules/events/watch", object([("events", events)])))?;
        socket.set_nonblocking(true)?;
        let shell = self.clone();
        let mut received = Vec::new();
        gtk::on_readable(socket.as_raw_fd(), move || {
            let mut part = [0; 16384];
            match socket.read(&mut part) {
                Ok(size @ 1..) => received.extend(&part[..size]),
                Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => return true,
                // The desktop has ended. Staying would leave a second shell in the next one. The files in the
                // runtime folder may be those of the next one already. ashlar-shell-run starts this again if
                // the desktop is still there after all.
                _ => std::process::exit(1),
            }
            while let Some((size, rest)) = received.split_first_chunk() {
                let Some(text) = rest.get(..u32::from_le_bytes(*size) as usize) else { break };
                let event = Json::parse(&String::from_utf8_lossy(text)).unwrap_or(Json::Null);
                received.drain(..4 + text.len());
                if let Some(taskbar) = shell.taskbar.borrow().as_ref() {
                    taskbar.windows_changed(event.text("event") == "view-title-changed");
                }
                let window = event.get("view").is_some_and(|view| view.text("type") == "toplevel");
                if window && event.text("event") == "view-mapped" {
                    shell.leave_home();
                    shell.close(&shell.start);
                }
            }
            true
        });
        Ok(())
    }

    /// A screen that was opened while there was no shell runs on its own. This ends it and opens its own instead,
    /// so that there is never a second taskbar or Home.
    fn replace_strays(self: &Rc<Self>) {
        for (surface, program) in [("home", "ashlar-home"), ("prism-bar", "ashlar-prism-bar"), ("start", "ashlar-start"), ("search", "ashlar-search"), ("airborne", "airborne-voice")] {
            let Some(pid) = running(&format!("{program}.pid")) else { continue };
            let is_it = fs::read_to_string(format!("/proc/{pid}/cmdline")).is_ok_and(|command| command.contains(program));
            if is_it && std::process::Command::new("kill").arg(pid.to_string()).status().is_ok_and(|done| done.success()) {
                self.run(&command(surface, "open"));
            }
        }
    }

    // ---- Sockets

    fn accept(self: &Rc<Self>, listener: &UnixListener) {
        while let Ok((mut client, _)) = listener.accept() {
            let line = read_line(&mut client);
            let _ = client.write_all(format!("{}\n", self.run(&line)).as_bytes());
        }
    }
}

fn read_line(client: &mut UnixStream) -> String {
    let _ = client.set_read_timeout(Some(Duration::from_millis(300)));
    let _ = client.set_write_timeout(Some(Duration::from_millis(300)));
    let (mut line, mut part) = (Vec::new(), [0; 1024]);
    while !line.contains(&b'\n') && line.len() < 4096 {
        match client.read(&mut part) {
            Ok(size @ 1..) => line.extend(&part[..size]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&line).trim().to_string()
}

fn main() -> std::io::Result<()> {
    let runtime = runtime_dir();
    // First of all, so that programs which need the shell wait for it.
    let pid_file = runtime.join("ashlar-shell.pid");
    fs::write(&pid_file, std::process::id().to_string())?;

    if std::env::var_os("WAYFIRE_SOCKET").is_none() {
        let files = fs::read_dir(&runtime)?.flatten().map(|entry| entry.path());
        let ours = |name: &str| name.starts_with("wayfire-wayland-") && name.ends_with(".socket");
        let found = files.filter(|path| path.file_name().is_some_and(|name| ours(&name.to_string_lossy()))).min();
        if let Some(path) = found {
            // SAFETY: no other thread has been started yet.
            unsafe { std::env::set_var("WAYFIRE_SOCKET", path) };
        }
    }

    ashlar_native::terminal::move_over();

    let own_socket = |name: &str| {
        let path = runtime.join(name);
        let _ = fs::remove_file(&path);
        path
    };
    let private = |name: &str| fs::set_permissions(runtime.join(name), fs::Permissions::from_mode(0o600));
    let _ = fs::remove_file(runtime.join("ashlar-home.open")); // left behind by a crash
    let _ = fs::remove_file(runtime.join(ashlar_native::CASCADE_MARK));
    if fs::remove_file(runtime.join(backlight::PID_FILE)).is_ok() {
        backlight::turn_on(); // it crashed while the screen was off
    }
    let drag_line = UnixDatagram::bind(own_socket("ashlar-drag.sock"))?;
    private("ashlar-drag.sock")?;
    drag_line.set_nonblocking(true)?;

    let shell = Rc::new(Shell {
        drag_line,
        cascade: RefCell::new(None),
        home: RefCell::new(None),
        taskbar: RefCell::new(None),
        rail: RefCell::new(None),
        start: RefCell::new(None),
        search: RefCell::new(None),
        clipboard: RefCell::new(None),
        airborne: RefCell::new(None),
        blackout: RefCell::new(None),
        touchpad: RefCell::new(None),
        desk_menu: RefCell::new(None),
        wayfire: RefCell::default(),
        style: RefCell::new(None),
        carrying: Cell::new(false),
        pull_y: Cell::new(0.0),
        sliding: Cell::new(false),
        slide_from: Cell::new(0.0),
    });
    clipboard::listen();
    let on_drag = shell.clone();
    gtk::on_readable(shell.drag_line.as_raw_fd(), move || {
        on_drag.read_drag_line();
        true
    });
    if let Err(error) = shell.watch_windows() {
        eprintln!("cannot watch for new windows: {error}");
    }

    let socket = own_socket("ashlar-shell.sock");
    let listener = UnixListener::bind(&socket)?;
    private("ashlar-shell.sock")?;
    listener.set_nonblocking(true)?;
    let on_command = shell.clone();
    gtk::on_readable(listener.as_raw_fd(), move || {
        on_command.accept(&listener);
        true
    });

    shell.replace_strays();
    if gtk::start_without_portals() {
        if let Err(error) = volume::start() {
            eprintln!("volume indicator: {error}");
        }
        shell.load_style(false); // the button may be the first thing to show
        rotate::start();
    }
    cover::start(&shell);
    // A shell that crashed during a swipe left the windows where the finger had them.
    shell.wayfire.borrow_mut().call("ashlar/slide", object([("phase", "cancel".into()), ("x", 0.0.into())]));
    gtk::run_main_loop();

    shell.close_home();
    shell.close(&shell.taskbar);
    shell.close(&shell.rail);
    shell.close(&shell.start);
    shell.close(&shell.search);
    shell.close(&shell.airborne);
    shell.close(&shell.blackout);
    shell.close(&shell.touchpad);
    for name in ["ashlar-shell.sock", "ashlar-drag.sock", ashlar_native::CASCADE_MARK, ashlar_native::PAD_STEAL_MARK] {
        let _ = fs::remove_file(runtime.join(name));
    }
    if fs::read_to_string(&pid_file).is_ok_and(|pid| pid.trim() == std::process::id().to_string()) {
        let _ = fs::remove_file(&pid_file);
    }
    Ok(())
}
