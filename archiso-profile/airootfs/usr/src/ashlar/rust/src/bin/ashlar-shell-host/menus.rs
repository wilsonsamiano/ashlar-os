//! The menus of the taskbar: Wi-Fi, sound, battery, calendar, and what a long press on it opens

use crate::gtk::{self, Align, Object, Screen};
use crate::taskbar::{Menu, Taskbar, app_icon, pin_title, window_title};
use crate::volume;
use crate::wifi::WifiPanel;
use ashlar_native::taskbar::{Config, Pinnable, app_of_window, pinnable};
use ashlar_native::wayfire::Window;
use ashlar_native::{clock, power, sound, spawn_shell};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

const ESCAPE: u32 = 0xff1b;

/// Widgets of a menu that its buttons change
struct Parts {
    me: Weak<Parts>,
    widgets: Vec<Object>,
}

impl Parts {
    fn new(widgets: Vec<Object>) -> Rc<Parts> {
        Rc::new_cyclic(|me| Parts { me: me.clone(), widgets })
    }
}

impl Screen for Parts {
    fn me(&self) -> &Weak<Parts> {
        &self.me
    }
}

/// Volume, where it is played, and the microphone
struct SoundPanel {
    me: Weak<SoundPanel>,
    mute: Object,
    slider: Object,
    percent: Object,
    devices: Object,
    microphone: Object,
    microphone_text: Object,
    /// While the panel itself moves the slider
    quiet: Cell<bool>,
    planned: Cell<bool>,
    moved: Cell<Option<Instant>>,
    speaks: Cell<bool>,
}

impl Screen for SoundPanel {
    fn me(&self) -> &Weak<SoundPanel> {
        &self.me
    }
}

impl SoundPanel {
    fn new() -> Rc<SoundPanel> {
        let words = gtk::label("Microphone");
        let panel = Rc::new_cyclic(|me| SoundPanel {
            me: me.clone(),
            mute: gtk::icon_button("audio-volume-medium-symbolic").class("prism-ql").valign(Align::Center),
            slider: gtk::slider(0.0, 100.0, 5.0, 50.0).hexpand(),
            percent: gtk::label("").class("prism-bat-pct").valign(Align::Center),
            devices: gtk::column(4),
            microphone: gtk::button_with(&words),
            microphone_text: words,
            quiet: Cell::new(false),
            planned: Cell::new(false),
            moved: Cell::new(None),
            speaks: Cell::new(false),
        });
        let me = panel.me.clone();
        volume::follow(move |now| me.upgrade().inspect(|panel| panel.show(now)).is_some());
        panel.on_click(&panel.mute, |panel| {
            let muted = !panel.speaks.get();
            std::thread::spawn(move || sound::mute(sound::Kind::Output, !muted));
        });
        panel.slider.on("value-changed", panel.handler(|panel, _| {
            if panel.quiet.get() {
                return;
            }
            panel.moved.set(Some(Instant::now()));
            panel.percent.set_text(&format!("{}%", panel.slider.slider_value().round()));
            if !panel.planned.replace(true) {
                panel.later(60, |panel| {
                    panel.planned.set(false);
                    let percent = panel.slider.slider_value();
                    std::thread::spawn(move || sound::set_volume(percent));
                });
            }
        }));
        panel.on_click(&panel.microphone, |panel| {
            panel.work(
                || {
                    let muted = sound::level_of(sound::Kind::Input)?.muted;
                    sound::mute(sound::Kind::Input, !muted);
                    Some(!muted)
                },
                SoundPanel::show_microphone,
            );
        });
        panel.work(|| sound::level_of(sound::Kind::Input).map(|now| now.muted), SoundPanel::show_microphone);
        panel.list_devices();
        panel
    }

    fn show(&self, now: volume::Sound) {
        self.speaks.set(!now.muted);
        self.mute.set_button_icon(volume::symbol(now));
        self.mute.set_tooltip(if now.muted { "Sound on" } else { "Mute" });
        // What comes back from the finger's own movement is older than where the finger is.
        if self.moved.get().is_some_and(|moved| moved.elapsed() < Duration::from_millis(700)) {
            return;
        }
        self.quiet.set(true);
        self.slider.set_slider(now.percent.into());
        self.quiet.set(false);
        self.percent.set_text(&format!("{}%", now.percent));
    }

    fn show_microphone(&self, muted: Option<bool>) {
        self.microphone.enable(muted.is_some());
        self.microphone.set_class("suggested-action", muted == Some(false));
        self.microphone_text.set_text(match muted {
            Some(false) => "Microphone is on",
            Some(true) => "Microphone is off",
            None => "No microphone",
        });
    }

    fn list_devices(&self) {
        self.work(|| sound::devices(sound::Kind::Output), |panel, devices| {
            panel.devices.empty_box();
            if devices.is_empty() {
                panel.devices.clone().with(&note("Nothing to play on"));
            }
            for device in devices {
                let button = gtk::button_with(&gtk::label(&device.label).cut_off()).hexpand();
                button.set_class("suggested-action", device.used);
                panel.on_click(&button, move |panel| {
                    let device = device.clone();
                    panel.work(move || sound::choose(sound::Kind::Output, &device), |panel, _| panel.list_devices());
                });
                panel.devices.clone().with(&button);
            }
        });
    }
}

fn title(text: &str) -> Object {
    gtk::label(text).class("flyout-title").cut_off().hexpand()
}

fn section(text: &str) -> Object {
    gtk::label(text).class("flyout-section").left()
}

fn note(text: &str) -> Object {
    gtk::label(text).class("flyout-sub").left()
}

impl Taskbar {
    /// Shows a menu, or closes it when it was open already. A tap outside or Escape closes it too.
    fn show_menu(&self, name: &str, content: Object, align: Align, sides: i32, parts: Option<Rc<dyn Any>>) {
        self.show_menu_at(name, content, align, sides, None, parts);
    }

    /// Above this button of the taskbar
    fn show_menu_above(&self, button: &Object, name: &str, content: Object) {
        self.show_menu_at(name, content, Align::Start, 10, Some(button.middle_in(&self.window)), None);
    }

    fn show_menu_at(&self, name: &str, content: Object, align: Align, sides: i32, middle: Option<i32>, parts: Option<Rc<dyn Any>>) {
        let was_open = self.is_open(name);
        self.close_menu();
        if was_open {
            return;
        }
        let window = gtk::menu_window(&format!("Ashlar {name}"), &format!("ashlar-flyout-{name}"));
        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| {
            let escape = values[1].uint() == ESCAPE;
            if let Some(taskbar) = me.upgrade().filter(|_| escape) {
                taskbar.close_menu();
            }
            escape
        });
        window.add_controller(keys);
        let outside = gtk::column(0);
        let tap = gtk::click_gesture();
        tap.on("released", self.handler(|taskbar, _| taskbar.close_menu()));
        outside.add_controller(tap);
        let card = gtk::column(0).class("prism-flyout-card").halign(align).valign(Align::End).margins(6, sides, 6);
        let whole = gtk::overlay(&outside);
        let card = card.with(&content);
        whole.add_overlay(&card);
        let window = window.class("prism-flyout-win");
        window.set_child(&whole);
        if let Some(middle) = middle {
            card.centered_at(middle, self.window.width(), sides);
        }
        window.present();
        self.menu.replace(Some(Menu { name: name.into(), window, _parts: parts }));
    }

    fn is_open(&self, name: &str) -> bool {
        self.menu.borrow().as_ref().is_some_and(|menu| menu.name == name)
    }

    fn close_button(&self) -> Object {
        let close = gtk::button("✕").class("ends").valign(Align::Start);
        self.on_click(&close, Taskbar::close_menu);
        close
    }

    fn link(&self, text: &str, command: &str) -> Object {
        let link = gtk::button(text).class("flyout-link");
        self.starts(&link, command);
        link
    }

    /// A button that closes the menu and does something
    fn action(&self, text: &str, act: impl Fn(&Taskbar) + 'static) -> Object {
        let button = gtk::button(text);
        self.on_click(&button, move |taskbar| {
            taskbar.close_menu();
            act(taskbar);
        });
        button
    }

    // ---- Pinned apps and windows

    pub fn pin_menu(&self, i: usize, button: &Object) {
        let (name, count) = {
            let pins = &self.config.borrow().pins;
            let Some(pin) = pins.get(i) else { return };
            (pin_title(pin).to_string(), pins.len())
        };
        let left = self.action("◀ Move Left", move |taskbar| taskbar.change(|config| swap(config, i.wrapping_sub(1))));
        left.enable(i > 0);
        let right = self.action("Move Right ▶", move |taskbar| taskbar.change(|config| swap(config, i)));
        right.enable(i + 1 < count);
        let content = gtk::column(6)
            .size(210, -1)
            .with(&title(&name))
            .with(&gtk::row(6).with(&left.hexpand()).with(&right.hexpand()))
            .with(&self.action("✕ Unpin from Taskbar", move |taskbar| taskbar.change(|config| unpin(config, i))).class("ends"))
            .with(&self.action("⚙ Customize Taskbar…", Taskbar::customize_menu));
        self.show_menu_above(button, &format!("pin-{i}"), content);
    }

    pub fn window_menu(&self, window: &Window, button: &Object) {
        let (id, name) = (window.id, window_title(window).to_string());
        let snap = |text: &str, side: &str| {
            let button = gtk::button(text).hexpand();
            self.starts(&button, &format!("/usr/local/bin/ashlar-toplevel snap-pair {id} {side}"));
            button
        };
        let snaps = gtk::row(6).with(&snap("◧ Snap Left", "left")).with(&snap("◨ Snap Right", "right"));
        let pin = match self.config.borrow().find(&window.app_id, "") {
            Some(i) => self.action("✕ Unpin from Taskbar", move |taskbar| taskbar.change(|config| unpin(config, i))).class("ends"),
            None => {
                let (app_id, name) = (window.app_id.clone(), name.clone());
                self.action("📌 Pin to Taskbar", move |taskbar| {
                    let app = {
                        let installed = taskbar.installed.borrow();
                        app_of_window(&app_id, &name, &installed.apps, &installed.icons)
                    };
                    taskbar.change(|config| config.pin(&app));
                })
            }
        };
        let close = gtk::button("✕ Close Window").class("ends");
        self.starts(&close, &format!("/usr/local/bin/ashlar-toplevel close {id}"));
        let content = gtk::column(6)
            .size(230, -1)
            .with(&title(&name.chars().take(28).collect::<String>()))
            .with(&snaps)
            .with(&pin)
            .with(&self.action("⚙ Customize Taskbar…", Taskbar::customize_menu))
            .with(&close);
        self.show_menu_above(button, &format!("win-{id}"), content);
    }

    pub fn customize_menu(&self) {
        let list = Customize::new(self);
        self.close_menu();
        self.show_menu("customize", list.content.clone(), Align::Center, 10, Some(list));
    }

    // ---- Wi-Fi, battery, calendar

    pub fn wifi_menu(&self) {
        if self.is_open("wifi") {
            return self.close_menu();
        }
        let me = self.me.clone();
        let panel = WifiPanel::new(Some(290), move || {
            if let Some(taskbar) = me.upgrade() {
                taskbar.show_network();
            }
        });
        let content = gtk::column(8)
            .size(350, -1)
            .with(&gtk::row(8).with(&title("Wi-Fi")).with(&self.close_button()))
            .with(&panel.widget)
            .with(&gtk::separator())
            .with(&self.link("Network & Bluetooth Settings…", "/usr/local/bin/ashlar-settings --wifi"));
        self.show_menu("wifi", content, Align::End, 14, Some(panel));
    }

    pub fn sound_menu(&self) {
        if self.is_open("sound") {
            return self.close_menu();
        }
        let panel = SoundPanel::new();
        let content = gtk::column(10)
            .size(320, -1)
            .with(&gtk::row(8).with(&title("Sound")).with(&self.close_button()))
            .with(&gtk::row(8).with(&panel.mute).with(&panel.slider).with(&panel.percent))
            .with(&section("Play On"))
            .with(&panel.devices)
            .with(&gtk::separator())
            .with(&panel.microphone)
            .with(&gtk::separator())
            .with(&self.link("Equalizer & Sound Settings…", "/usr/local/bin/ashlar-settings --audio"));
        self.show_menu("sound", content, Align::End, 14, Some(panel));
    }

    pub fn battery_menu(&self) {
        if self.is_open("battery") {
            return self.close_menu();
        }
        let battery = power::battery();
        let percent = battery.percent.map_or("AC Power".into(), |percent| format!("{percent}%"));
        let mut words = gtk::column(1).hexpand().with(&gtk::label(&percent).class("flyout-big").left());
        words = words.with(&note(&battery.state));
        if !battery.health.is_empty() {
            words = words.with(&note(&battery.health));
        }
        let top = gtk::row(12).with(&gtk::icon_or(&battery.icon, 36, "")).with(&words).with(&self.close_button());

        let modes = [("battery", "Saver"), ("balanced", "Balanced"), ("performance", "Performance")];
        let chosen = power::mode();
        let light = gtk::slider(1.0, 100.0, 5.0, power::brightness());
        let parts = modes.iter().map(|(_, name)| gtk::button(name).hexpand()).chain([light.clone()]).collect();
        let parts = Parts::new(parts);
        for (i, (mode, _)) in modes.into_iter().enumerate() {
            parts.widgets[i].set_class("suggested-action", mode == chosen);
            parts.on_click(&parts.widgets[i], move |parts| {
                spawn_shell(&format!("sudo -n /usr/local/sbin/ashlar-power {mode}"));
                for (other, button) in parts.widgets[..3].iter().enumerate() {
                    button.set_class("suggested-action", other == i);
                }
            });
        }
        light.on("value-changed", parts.handler(|parts, _| {
            spawn_shell(&format!("brightnessctl set {}%", parts.widgets[3].slider_value() as i32));
        }));
        let buttons = parts.widgets[..3].iter().fold(gtk::row(6), |row, button| row.with(button));
        let content = gtk::column(10)
            .size(320, -1)
            .with(&top)
            .with(&gtk::separator())
            .with(&section("Power Mode"))
            .with(&buttons)
            .with(&section("Screen Brightness"))
            .with(&light)
            .with(&gtk::separator())
            .with(&self.link("Battery & Power Settings…", "/usr/local/bin/ashlar-settings --power"));
        self.show_menu("battery", content, Align::End, 14, Some(parts));
    }

    pub fn calendar_menu(&self) {
        if self.is_open("calendar") {
            return self.close_menu();
        }
        let time = gtk::label(&clock::text("%-I:%M %p")).class("flyout-big").left();
        let day = note(&clock::text("%A, %B %-d, %Y"));
        let calendar = gtk::calendar().class("flyout-cal");
        calendar.select_day(clock::today());
        let today = gtk::button("Today").valign(Align::Center);
        let parts = Parts::new(vec![calendar.clone()]);
        parts.on_click(&today, |parts| parts.widgets[0].select_day(clock::today()));
        let words = gtk::column(1).hexpand().with(&time).with(&day);
        let content = gtk::column(8)
            .size(310, -1)
            .with(&gtk::row(8).with(&words).with(&today).with(&self.close_button().valign(Align::Center)))
            .with(&calendar)
            .with(&gtk::separator())
            .with(&self.link("Date & Time Settings…", "/usr/local/bin/ashlar-settings --system"));
        self.show_menu("calendar", content, Align::End, 10, Some(parts));
    }
}

fn swap(config: &mut Config, i: usize) {
    if i.checked_add(1).is_some_and(|next| next < config.pins.len()) {
        config.pins.swap(i, i + 1);
    }
}

fn unpin(config: &mut Config, i: usize) {
    if i < config.pins.len() {
        config.pins.remove(i);
    }
}

// ---- Customize Taskbar

/// An app in the lower list
struct Offer {
    app: Pinnable,
    widget: Object,
    pin: Object,
}

struct Customize {
    me: Weak<Customize>,
    taskbar: Weak<Taskbar>,
    content: Object,
    show_desktop: Object,
    keyboard: Object,
    pinned: Object,
    search: Object,
    /// What is in the upper list now
    shown: RefCell<Vec<Object>>,
    offers: RefCell<Vec<Offer>>,
}

impl Screen for Customize {
    fn me(&self) -> &Weak<Customize> {
        &self.me
    }
}

impl Customize {
    fn new(taskbar: &Taskbar) -> Rc<Customize> {
        let list = Rc::new_cyclic(|me| Customize {
            me: me.clone(),
            taskbar: taskbar.me.clone(),
            content: gtk::column(8).size(380, -1),
            show_desktop: gtk::switch(taskbar.config.borrow().show_desktop),
            keyboard: gtk::switch(taskbar.config.borrow().keyboard),
            pinned: gtk::column(4),
            search: gtk::search_field("Search apps to pin…"),
            shown: RefCell::default(),
            offers: RefCell::default(),
        });
        let reset = gtk::button("Reset").tooltip("Restore default pinned apps & buttons");
        list.on_click(&reset, |list| {
            list.change(|config| *config = Config::default());
            list.show_desktop.switch_to(true);
            list.keyboard.switch_to(true);
        });
        list.show_desktop.on("notify::active", list.handler(|list, _| {
            let on = list.show_desktop.is_switched_on();
            list.change(|config| config.show_desktop = on);
        }));
        list.keyboard.on("notify::active", list.handler(|list, _| {
            let on = list.keyboard.is_switched_on();
            list.change(|config| config.keyboard = on);
        }));
        list.search.on("search-changed", list.handler(|list, _| list.filter()));

        let offered = gtk::column(4);
        let installed = taskbar.installed.borrow();
        for (i, app) in pinnable(&installed.apps, &installed.icons).into_iter().enumerate() {
            let pin = gtk::button("");
            list.on_click(&pin, move |list| list.turn(i));
            let name = gtk::label(&app.title).cut_off().hexpand();
            let widget = gtk::row(8).with(&app_icon(&app.icon, 20)).with(&name).with(&pin);
            offered.clone().with(&widget);
            list.offers.borrow_mut().push(Offer { app, widget, pin });
        }
        let switch = |name: &str, switch: &Object| gtk::row(10).with(&gtk::label(name).left().hexpand()).with(switch);
        list.content
            .clone()
            .with(&gtk::row(8).with(&title("Customize Taskbar")).with(&reset).with(&taskbar.close_button()))
            .with(&switch("Show Desktop corner button", &list.show_desktop))
            .with(&switch("Keyboard button", &list.keyboard))
            .with(&gtk::separator())
            .with(&section("Pinned on Taskbar"))
            .with(&gtk::list_scroller(&list.pinned, 160))
            .with(&gtk::separator())
            .with(&section("Add Apps to Taskbar"))
            .with(&list.search)
            .with(&gtk::list_scroller(&offered, 190));
        list.show();
        list
    }

    fn change(&self, change: impl FnOnce(&mut Config)) {
        if let Some(taskbar) = self.taskbar.upgrade() {
            taskbar.change(change);
            self.show();
        }
    }

    /// Pins the app, or takes it off.
    fn turn(&self, i: usize) {
        let app = self.offers.borrow()[i].app.clone();
        self.change(|config| match config.find(&app.id, &app.command) {
            Some(pinned) => unpin(config, pinned),
            None => config.pin(&app),
        });
    }

    fn show(&self) {
        let Some(taskbar) = self.taskbar.upgrade() else { return };
        for old in self.shown.take() {
            self.pinned.take_out(&old);
        }
        let config = taskbar.config.borrow();
        let mut rows = Vec::new();
        for (i, pin) in config.pins.iter().enumerate() {
            let button = |text: &str, act: fn(&mut Config, usize), at: usize| {
                let button = gtk::button(text);
                self.on_click(&button, move |list| list.change(|config| act(config, at)));
                button
            };
            let left = button("◀", swap, i.wrapping_sub(1));
            left.enable(i > 0);
            let right = button("▶", swap, i);
            right.enable(i + 1 < config.pins.len());
            let name = gtk::label(pin_title(pin)).cut_off().hexpand();
            let row = gtk::row(6).with(&app_icon(&taskbar.pin_icon(pin), 20)).with(&name);
            rows.push(row.with(&left).with(&right).with(&button("✕", unpin, i).class("ends")));
        }
        if rows.is_empty() {
            rows.push(note("No pinned icons. Add any app below."));
        }
        for row in &rows {
            self.pinned.clone().with(row);
        }
        self.shown.replace(rows);
        for offer in self.offers.borrow().iter() {
            let pinned = config.find(&offer.app.id, &offer.app.command).is_some();
            offer.pin.set_button_text(if pinned { "Unpin" } else { "+ Pin" });
            offer.pin.set_class("suggested-action", !pinned);
        }
    }

    fn filter(&self) {
        let wanted = self.search.typed().trim().to_lowercase();
        for offer in self.offers.borrow().iter() {
            offer.widget.show(offer.app.title.to_lowercase().contains(&wanted) || offer.app.id.contains(&wanted));
        }
    }
}
