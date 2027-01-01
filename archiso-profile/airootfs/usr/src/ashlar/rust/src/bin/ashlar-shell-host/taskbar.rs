//! The taskbar of the glass desktop: Start, pinned apps, open windows, Wi-Fi, battery and clock.
//! Its menus are in menus.rs.

use crate::volume;
use ashlar_native::sound::Microphone;
use crate::gtk::{self, Align, Object, Screen, Style};
use ashlar_native::apps::{self, App, Icons, launchable};
use ashlar_native::json::{Json, object};
use ashlar_native::network::{self, Network};
use ashlar_native::power::{self, Battery};
use ashlar_native::taskbar::Config;
use ashlar_native::wayfire::{Wayfire, Window, open_windows, windows};
use ashlar_native::share::{self, Together};
use ashlar_native::{clock, link, runtime_dir, spawn_shell};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::time::SystemTime;

const TICK_MS: u32 = 1500;
const HOME: &str = "/usr/local/bin/ashlar-desktop exit";
const SHOW_DESKTOP: &str = "/usr/local/bin/ashlar-ctl show-desktop";

/// The installed apps, read again after a change
pub struct Installed {
    pub apps: Vec<App>,
    pub icons: Icons,
    removed: Vec<String>,
    changed: Vec<Option<SystemTime>>,
}

impl Installed {
    fn read() -> Installed {
        let changed = apps::last_change();
        let apps = apps::installed_apps();
        Installed { icons: Icons::of_apps(&apps), apps, removed: apps::removed_apps(), changed }
    }
}

/// The button of a window
struct Pill {
    window: Window,
    button: Object,
    text: Object,
}

/// What is open above the taskbar
pub struct Menu {
    pub name: String,
    pub window: Object,
    /// What its buttons work with. It lives as long as the menu.
    pub _parts: Option<Rc<dyn Any>>,
}

impl Drop for Menu {
    fn drop(&mut self) {
        self.window.destroy();
    }
}

pub struct Taskbar {
    pub me: Weak<Taskbar>,
    pub window: Object,
    pins_box: Object,
    windows_box: Object,
    update: Object,
    /// Connects this computer with the user's others, or keeps the pointer here
    link: Object,
    network: Object,
    sound: Object,
    microphone: Object,
    battery: Object,
    battery_icon: Object,
    battery_text: Object,
    clock: Object,
    pub show_desktop: Object,
    keyboard: Object,
    pub config: RefCell<Config>,
    pub installed: RefCell<Installed>,
    pins: RefCell<Vec<Object>>,
    pills: RefCell<Vec<Pill>>,
    pub menu: RefCell<Option<Menu>>,
    linked: Cell<Option<Together>>,
    ticks: Cell<u32>,
    links: RefCell<String>,
    last_battery: RefCell<Option<Battery>>,
    /// Whether the windows will be read again soon, after a new title and after something else
    planned: [Cell<bool>; 2],
    /// The number of the last time they were read
    round: Cell<u32>,
}

thread_local!(static STYLE: Style = {
    let style = Style::new(600);
    style.load(concat!(include_str!("taskbar.css"), include_str!("wifi.css")));
    style
});

impl Screen for Taskbar {
    fn me(&self) -> &Weak<Taskbar> {
        &self.me
    }
}

impl Taskbar {
    pub fn open() -> Option<Rc<Taskbar>> {
        if !gtk::start() {
            return None;
        }
        STYLE.with(|_| ());
        let config = Config::load();
        let taskbar = Rc::new_cyclic(|me| Taskbar {
            me: me.clone(),
            window: gtk::bar_window("Ashlar Prism Bar", "ashlar-prism-bar").class("prism-bar"),
            pins_box: gtk::row(2).valign(Align::Center).left_margin(2),
            windows_box: gtk::row(6).valign(Align::Center).margins(0, 8, 0),
            update: gtk::button("⬆ Update").class("prism-pill-green").valign(Align::Center),
            link: gtk::button("").class("prism-ql").valign(Align::Center),
            network: gtk::icon_button(Network::Offline.icon()).class("prism-ql").valign(Align::Center).tooltip("Wi-Fi"),
            sound: gtk::icon_button("audio-volume-medium-symbolic").class("prism-ql").valign(Align::Center).tooltip("Sound"),
            microphone: gtk::icon_button("microphone-sensitivity-high-symbolic").class("prism-ql").valign(Align::Center),
            battery: gtk::button("").class("prism-ql").valign(Align::Center),
            battery_icon: gtk::icon_or("battery-level-50-symbolic", 17, ""),
            battery_text: gtk::label("--%").class("prism-bat-pct"),
            clock: gtk::label("--:--").class("prism-clock").lines_centered(),
            show_desktop: gtk::button("").class("prism-show-desktop"),
            keyboard: gtk::button("").class("prism-ql").valign(Align::Center).tooltip("KeyboardPOP"),
            config: RefCell::new(config),
            installed: RefCell::new(Installed::read()),
            pins: RefCell::default(),
            pills: RefCell::default(),
            menu: RefCell::default(),
            linked: Cell::new(None),
            ticks: Cell::new(0),
            links: RefCell::default(),
            last_battery: RefCell::default(),
            planned: Default::default(),
            round: Cell::new(0),
        });
        taskbar.build();
        taskbar.show_pins();
        taskbar.tick();
        taskbar.every(TICK_MS, Taskbar::tick);
        Some(taskbar)
    }

    pub fn height(&self) -> i32 {
        self.window.height()
    }

    fn build(&self) {
        let icon = |file: &str, size, otherwise| gtk::icon_or(&format!("/usr/share/ashlar/icons/{file}"), size, otherwise);
        let jewel = gtk::overlay(&gtk::row(0)).class("ashlar-jewel").size(34, 34).centered();
        jewel.add_overlay(&icon("ashlar-logo.svg", 20, "▤").centered());
        let start = gtk::button_with(&jewel).class("ashlar-jewel-hit").tooltip("Start");
        self.starts(&start, "/usr/local/bin/ashlar-start toggle");

        let windows = gtk::row_scroller(&self.windows_box).hexpand();
        self.on_hold(&windows, Taskbar::customize_menu);

        let mut tray = gtk::row(3).class("prism-tray");
        self.on_hold(&tray, Taskbar::customize_menu);
        if Path::new("/run/archiso").exists() {
            let install = gtk::button("⬇ Install").class("prism-pill-green").valign(Align::Center);
            self.starts(&install, "/usr/local/bin/ashlar-installer");
            tray = tray.with(&install);
        }
        self.update.show(false);
        self.starts(&self.update, "/usr/local/bin/ashlar-settings --system");
        tray = tray.with(&self.update);
        self.keyboard.set_button_child(&icon("app-keyboard.svg", 18, "⌨"));
        self.keyboard.show(self.config.borrow().keyboard);
        self.starts(&self.keyboard, "/usr/local/bin/keyboardpop toggle");
        self.on_button_hold(&self.keyboard, Taskbar::customize_menu);
        let dark = gtk::button_with(&icon("app-blackout.svg", 18, "🌙")).class("prism-ql").valign(Align::Center);
        self.starts(&dark, "/usr/local/bin/ashlar-blackout");
        tray = tray.with(&self.keyboard).with(&dark.tooltip("Screen Off")).with(&self.link);
        self.on_click(&self.link, |taskbar| {
            taskbar.close_menu();
            taskbar.work(|| share::set_apart(!share::is_apart()), |taskbar, ()| taskbar.show_link());
        });
        self.on_button_hold(&self.link, |_| spawn_shell("/usr/local/bin/ashlar-link-window"));
        self.on_click(&self.network, Taskbar::wifi_menu);
        self.on_click(&self.sound, Taskbar::sound_menu);
        let me = self.me.clone();
        volume::follow(move |sound| me.upgrade().inspect(|taskbar| taskbar.show_sound(sound)).is_some());
        // Its card shows what it did.
        self.starts(&self.microphone, "/usr/local/bin/ashlar-ctl microphone toggle");
        let me = self.me.clone();
        volume::follow_microphone(move |now| me.upgrade().inspect(|taskbar| taskbar.show_microphone(now)).is_some());
        self.battery.set_button_child(&gtk::row(4).with(&self.battery_icon).with(&self.battery_text));
        self.on_click(&self.battery, Taskbar::battery_menu);
        let clock = gtk::button_with(&self.clock).class("prism-ql").valign(Align::Center);
        self.on_click(&clock, Taskbar::calendar_menu);
        let tray = tray.with(&self.network).with(&self.microphone).with(&self.sound).with(&self.battery).with(&clock);
        // For a mouse, which cannot swipe in from the edge
        let rail = gtk::button_with(&icon("bar-rail.svg", 18, "▐")).class("prism-ql").valign(Align::Center);
        self.starts(&rail, "/usr/local/bin/ashlar-rail toggle");
        let tray = tray.with(&rail.tooltip("Side Rail (❖ C)"));

        self.show_desktop.set_tooltip("Show desktop (click again to restore windows)");
        self.show_desktop.show(self.config.borrow().show_desktop);
        self.starts(&self.show_desktop, SHOW_DESKTOP);
        self.on_button_hold(&self.show_desktop, Taskbar::customize_menu);

        let bar = gtk::row(0).size(-1, 38).with(&start).with(&self.pins_box).with(&windows).with(&tray);
        self.window.set_child(&bar.with(&self.show_desktop));
        self.window.present();
    }

    /// The button closes the menu and starts this command.
    pub fn starts(&self, button: &Object, command: &str) {
        let command = command.to_string();
        self.on_click(button, move |taskbar| {
            taskbar.close_menu();
            match command.as_str() {
                // The button for Home, and the one for the desktop, while Home is in front
                HOME | SHOW_DESKTOP if home_is_open() => spawn_shell("/usr/local/bin/ashlar-desktop enter"),
                _ => spawn_shell(&command),
            }
        });
    }

    pub fn close_menu(&self) {
        drop(self.menu.take());
    }

    // ---- What changes by itself

    fn tick(&self) {
        let tick = self.ticks.get();
        self.ticks.set(tick.wrapping_add(1));
        self.window.show(!runtime_dir().join("ashlar-gamemode").exists());
        self.clock.set_text(&clock::text("%-I:%M %p\n%-m/%-d/%Y"));
        if tick.is_multiple_of(2) {
            self.show_battery();
            self.show_link();
        }
        // A new connection has its name only some seconds after the device is up.
        let links = network::links();
        if *self.links.borrow() != links {
            self.links.replace(links);
            self.show_network();
            self.later(3000, Taskbar::show_network);
        } else if tick % 20 == 10 {
            self.show_network();
        }
        if tick.is_multiple_of(4) {
            let status = fs::read_to_string("/var/lib/ashlar/update-status.json").ok();
            let status = status.and_then(|text| Json::parse(&text)).unwrap_or(Json::Null);
            self.update.show(status.flag("updates_available", false));
        }
        if tick.is_multiple_of(10) {
            if apps::last_change() != self.installed.borrow().changed {
                self.installed.replace(Installed::read());
                self.show_pins();
            }
            self.read_windows(); // The compositor tells about changes. This is in case one was missed.
        }
    }

    fn show_sound(&self, sound: volume::Sound) {
        self.sound.set_button_icon(volume::symbol(sound));
        self.sound.set_tooltip(&if sound.muted { "Sound off".to_string() } else { format!("Volume {}%", sound.percent) });
    }

    fn show_microphone(&self, now: Option<&Microphone>) {
        self.microphone.show(now.is_some());
        let Some(now) = now else { return };
        self.microphone.set_button_icon(if now.muted { "microphone-disabled-symbolic" } else { "microphone-sensitivity-high-symbolic" });
        self.microphone.set_class("listens", !now.muted && !now.used_by.is_empty());
        self.microphone.set_tooltip(&match (now.muted, &now.used_by[..]) {
            (true, _) => "Microphone off".to_string(),
            (_, []) => "Microphone on. No app is listening.".to_string(),
            (_, apps) => format!("Listening: {}", apps.join(", ")),
        });
    }

    fn show_link(&self) {
        let is_there = !link::devices().is_empty();
        self.link.show(is_there);
        let now = share::together();
        if !is_there || self.linked.replace(Some(now)) == Some(now) {
            return;
        }
        let (file, text) = match now {
            Together::Apart => ("bar-apart.svg", "Your computers are disconnected: the pointer stays here. Click to connect."),
            Together::Ready => ("bar-linked.svg", "Your computers are connected. Click to keep the pointer here."),
            Together::InUse => ("bar-linked.svg", "A pointer is on another computer. Click to send it home."),
        };
        let icon = gtk::icon_or(&format!("/usr/share/ashlar/icons/{file}"), 18, "⇄");
        self.link.set_button_child(&icon);
        self.link.set_tooltip(text);
        self.link.set_class("apart", now == Together::Apart);
        self.link.set_class("in-use", now == Together::InUse);
    }

    fn show_battery(&self) {
        let battery = power::battery();
        if self.last_battery.borrow().as_ref() == Some(&battery) {
            return;
        }
        let percent = battery.percent.map_or("AC".into(), |percent| format!("{percent}%"));
        self.battery_icon.set_icon(&battery.icon);
        self.battery_text.set_text(&percent);
        self.battery.set_tooltip(&format!("Battery {percent} — {}", battery.state));
        self.last_battery.replace(Some(battery));
    }

    pub fn show_network(&self) {
        self.work(network::network, |taskbar, network| {
            taskbar.network.set_button_icon(network.icon());
            taskbar.network.set_tooltip(&match network {
                Network::Wifi(name) => format!("Connected: {name}"),
                Network::Wired => "Connected: Wired network".into(),
                Network::Offline => "Not connected".into(),
            });
        });
    }

    // ---- Windows

    /// Some programs change their title many times a second, so that has time.
    pub fn windows_changed(&self, only_title: bool) {
        let kind = usize::from(!only_title);
        if !self.planned[kind].replace(true) {
            self.later(if only_title { 1000 } else { 60 }, move |taskbar| {
                taskbar.planned[kind].set(false);
                taskbar.read_windows();
            });
        }
    }

    fn read_windows(&self) {
        let round = self.round.get().wrapping_add(1);
        self.round.set(round);
        self.work(windows, move |taskbar, windows| {
            if taskbar.round.get() == round {
                taskbar.show_windows(windows);
            }
        });
    }

    /// Changes the buttons that are there, so that one under a finger stays. Makes new ones when windows
    /// were opened or closed.
    fn show_windows(&self, windows: Vec<Window>) {
        let same = |pills: &[Pill]| {
            let id = |window: &Window| (window.id, window.app_id.clone());
            pills.iter().map(|pill| id(&pill.window)).eq(windows.iter().map(id))
        };
        if !same(&self.pills.borrow()) {
            for pill in self.pills.take() {
                self.windows_box.take_out(&pill.button);
            }
            for window in windows {
                let pill = self.pill(window);
                self.windows_box.clone().with(&pill.button);
                self.pills.borrow_mut().push(pill);
            }
            self.later(80, Taskbar::report_targets);
            return;
        }
        let mut changed = false;
        for (pill, window) in self.pills.borrow_mut().iter_mut().zip(windows) {
            if pill.window != window {
                pill.text.set_text(&short_title(&window));
                pill.button.set_class("prism-task-active", in_front(&window));
                pill.window = window;
                changed = true;
            }
        }
        if changed {
            self.later(80, Taskbar::report_targets);
        }
    }

    /// Sends each window pill's center x and width to Wayfire (`ashlar/taskbar-targets`) so
    /// minimize and restore glide directly to/from the actual button on the taskbar.
    /// Matches compositor view IDs via `open_windows` because `ashlar-toplevel` IDs shift on close.
    fn report_targets(&self) {
        let bar_h = self.height().max(32) as f64;
        let pills: Vec<(String, String, f64, f64)> = self
            .pills
            .borrow()
            .iter()
            .map(|pill| {
                let w = pill.button.width().max(1) as f64;
                let x = pill.button.middle_in(&self.window) as f64;
                (pill.window.app_id.clone(), pill.window.title.clone(), x, w)
            })
            .filter(|(_, _, x, w)| *x > 0.0 && *w > 1.0)
            .collect();
        self.work(
            move || {
                let mut wf = Wayfire::default();
                let Some(wf_views) = open_windows(&mut wf) else {
                    return;
                };
                let matched = match_taskbar_targets(&pills, &wf_views);
                let items: Vec<Json> = matched
                    .into_iter()
                    .map(|(id, x, w)| object([("id", (id as f64).into()), ("x", x.into()), ("w", w.into())]))
                    .collect();
                let _ = wf.call(
                    "ashlar/taskbar-targets",
                    object([("bar_height", bar_h.into()), ("targets", Json::List(items))]),
                );
            },
            |_, ()| {},
        );
    }

    fn pill(&self, window: Window) -> Pill {
        let icon = self.installed.borrow().icons.of(&window.app_id, &window.title);
        let text = gtk::label(&short_title(&window)).cut_off();
        let button = gtk::button_with(&gtk::row(6).with(&app_icon(&icon, 16)).with(&text)).class("prism-task");
        button.set_class("prism-task-active", in_front(&window));
        let id = window.id;
        self.on_click(&button, move |taskbar| {
            taskbar.close_menu();
            let active = taskbar.window_with(id).is_some_and(|window| in_front(&window));
            let toplevel = "/usr/local/bin/ashlar-toplevel";
            spawn_shell(&if home_is_open() {
                format!("/usr/local/bin/ashlar-desktop enter {toplevel} activate {id}") // Home is in front of it.
            } else {
                format!("{toplevel} {} {id}", if active { "minimize" } else { "activate" })
            });
        });
        self.on_button_hold(&button, move |taskbar| {
            let button = taskbar.pills.borrow().iter().find(|pill| pill.window.id == id).map(|pill| pill.button.clone());
            if let Some((window, button)) = taskbar.window_with(id).zip(button) {
                taskbar.window_menu(&window, &button);
            }
        });
        Pill { window, button, text }
    }

    fn window_with(&self, id: u64) -> Option<Window> {
        self.pills.borrow().iter().find(|pill| pill.window.id == id).map(|pill| pill.window.clone())
    }

    // ---- Pinned apps

    pub fn pin_icon(&self, pin: &Json) -> String {
        let known = || self.installed.borrow().icons.of_command(pin.text("id"), pin.text("title"), pin.text("cmd"));
        Some(pin.text("icon")).filter(|icon| !icon.is_empty()).map_or_else(known, String::from)
    }

    /// Without apps that were removed in the App Store. They come back when they are installed again.
    fn show_pins(&self) {
        for old in self.pins.take() {
            self.pins_box.take_out(&old);
        }
        for (i, pin) in self.config.borrow().pins.iter().enumerate() {
            if !launchable(pin.text("cmd"), &self.installed.borrow().removed) {
                continue;
            }
            let button = gtk::button_with(&app_icon(&self.pin_icon(pin), 20)).class("prism-ql").valign(Align::Center);
            button.set_tooltip(pin_title(pin));
            self.starts(&button, pin.text("cmd"));
            let place = self.pins.borrow().len();
            self.on_button_hold(&button, move |taskbar| {
                let button = taskbar.pins.borrow().get(place).cloned();
                if let Some(button) = button {
                    taskbar.pin_menu(i, &button);
                }
            });
            self.pins_box.clone().with(&button);
            self.pins.borrow_mut().push(button);
        }
    }

    /// Start has changed what is pinned, and has written that already.
    pub fn read_pins(&self) {
        self.config.replace(Config::load());
        self.show_pins();
    }

    /// Changes what is pinned, saves it and shows it.
    pub fn change(&self, change: impl FnOnce(&mut Config)) {
        change(&mut self.config.borrow_mut());
        if let Err(error) = self.config.borrow().save() {
            eprintln!("taskbar.json: {error}");
        }
        self.show_desktop.show(self.config.borrow().show_desktop);
        self.keyboard.show(self.config.borrow().keyboard);
        self.show_pins();
    }
}

impl Drop for Taskbar {
    fn drop(&mut self) {
        self.close_menu();
        self.window.destroy();
    }
}

pub fn app_icon(name: &str, size: i32) -> Object {
    gtk::icon(name, size).unwrap_or_else(|| gtk::icon_or("application-x-executable", size, "▪"))
}

pub fn pin_title(pin: &Json) -> &str {
    [pin.text("title"), pin.text("id")].into_iter().find(|name| !name.is_empty()).unwrap_or("App")
}

pub fn window_title(window: &Window) -> &str {
    [&window.title, &window.app_id].into_iter().find(|name| !name.is_empty()).map_or("Window", |name| name)
}

fn short_title(window: &Window) -> String {
    window_title(window).chars().take(22).collect()
}

fn home_is_open() -> bool {
    runtime_dir().join("ashlar-home.open").exists()
}

fn in_front(window: &Window) -> bool {
    window.activated && !window.minimized
}

/// Matches taskbar pills `(app_id, title, center_x, width)` to compositor `Window` IDs.
/// Prefers exact `(app_id, title)` matches, then falls back to unused `app_id` matches.
fn match_taskbar_targets(pills: &[(String, String, f64, f64)], wf_views: &[Window]) -> Vec<(u64, f64, f64)> {
    let mut used = vec![false; wf_views.len()];
    let mut out = Vec::with_capacity(pills.len());
    for (app_id, title, x, w) in pills {
        let exact = wf_views
            .iter()
            .enumerate()
            .position(|(i, v)| !used[i] && v.app_id == *app_id && v.title == *title);
        let fallback = exact.or_else(|| {
            wf_views
                .iter()
                .enumerate()
                .position(|(i, v)| !used[i] && v.app_id == *app_id)
        });
        if let Some(i) = fallback {
            used[i] = true;
            out.push((wf_views[i].id, *x, *w));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: u64, app_id: &str, title: &str) -> Window {
        Window {
            id,
            app_id: app_id.into(),
            title: title.into(),
            activated: false,
            minimized: false,
        }
    }

    #[test]
    fn matches_exact_then_app_id_without_reusing_views() {
        let pills = vec![
            ("foot".into(), "second".into(), 300.0, 120.0),
            ("foot".into(), "first".into(), 150.0, 120.0),
            ("brave".into(), "Web - updated".into(), 450.0, 120.0),
        ];
        let wf = vec![
            win(10, "foot", "first"),
            win(11, "foot", "second"),
            win(12, "brave", "Web"),
        ];
        assert_eq!(
            match_taskbar_targets(&pills, &wf),
            vec![(11, 300.0, 120.0), (10, 150.0, 120.0), (12, 450.0, 120.0)]
        );
    }
}
