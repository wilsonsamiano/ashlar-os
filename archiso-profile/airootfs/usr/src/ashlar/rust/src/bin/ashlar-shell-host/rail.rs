//! The side rail at the right edge: search, Airborne, Home or Desktop, controls and settings. A card with
//! the time, network and battery comes with it.

use crate::gtk::{self, Align, Layer, Object, Screen, Style};
use crate::panel::{CLOSED_AFTER_MS, EdgePanel};
use ashlar_native::accounts::Person;
use ashlar_native::network::{self, Network};
use ashlar_native::{apps, clock, link, link_sync, power, runtime_dir, spawn_shell, used_memory, volume};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::process::Command;
use std::rc::{Rc, Weak};

const BUTTONS_WIDTH: f64 = 109.0;
const CONTROLS_WIDTH: f64 = 357.0;
/// Between the card with the clock, the edge of the screen and the taskbar
const EDGE: i32 = 12;
const ESCAPE: u32 = 0xff1b;

#[derive(PartialEq)]
pub enum Start {
    Buttons,
    Controls,
    /// Out of sight, for a finger that pulls it in
    Finger,
}

pub struct Rail {
    me: Weak<Rail>,
    window: Object,
    card: Object,
    pages: Object,
    buttons: Object,
    buttons_page: Object,
    controls: RefCell<Option<Object>>,
    panel: EdgePanel,
    /// A finger is pulling it in, so that is no tap on a button.
    pulled: Cell<bool>,
    closing: Cell<bool>,
    /// Before a button starts something
    on_start: Box<dyn Fn()>,
    on_closed: Box<dyn Fn()>,
}

thread_local!(static STYLE: Style = {
    let style = Style::new(600);
    style.load(include_str!("rail.css"));
    style
});

impl Screen for Rail {
    fn me(&self) -> &Weak<Rail> {
        &self.me
    }
}

impl Rail {
    /// `bar` is how high the taskbar is. Everything ends above it.
    pub fn open(start: Start, home_is_open: bool, bar: i32, on_start: impl Fn() + 'static, on_closed: impl Fn() + 'static) -> Rc<Rail> {
        STYLE.with(|_| ());
        let pages = gtk::stack(240).class("rail-bar").halign(Align::End).margins(0, 0, bar);
        let buttons = gtk::column(6).valign(Align::Center).margins(16, 6, 16);
        let rail = Rc::new_cyclic(|me| Rail {
            me: me.clone(),
            window: gtk::screen_window("Ashlar Side Rail", "ashlar-rail", Layer::Overlay).class("rail-transparent"),
            card: gtk::column(2).class("rail-hud").halign(Align::Start).valign(Align::End).margins(0, EDGE, bar + EDGE),
            buttons_page: gtk::column_scroller(&buttons).vexpand(),
            buttons,
            controls: RefCell::default(),
            panel: EdgePanel::new(&pages, "ashlar-rail-panel", 1.0, BUTTONS_WIDTH),
            pages,
            pulled: Cell::new(start == Start::Finger),
            closing: Cell::new(false),
            on_start: Box::new(on_start),
            on_closed: Box::new(on_closed),
        });
        rail.build(home_is_open);
        if start == Start::Controls {
            rail.show_controls();
        }
        rail.window.present();
        if start != Start::Finger {
            // It glides in only when it has been out of sight before.
            rail.later(1, |rail| {
                rail.panel.open();
                rail.card.set_class("rail-hud-in", true);
            });
        }
        rail
    }

    fn build(&self, home_is_open: bool) {
        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| {
            let escape = values[1].uint() == ESCAPE;
            if let Some(rail) = me.upgrade().filter(|_| escape) {
                rail.leave("");
            }
            escape
        });
        self.window.add_controller(keys);

        // The window is as big as the screen, so that a tap anywhere else closes the rail.
        let outside = gtk::column(0);
        let tap = gtk::click_gesture();
        tap.on("released", self.handler(|rail, _| rail.leave("")));
        outside.add_controller(tap);

        self.fill_card();
        self.fill_buttons(home_is_open);
        self.pages.add_page(&self.buttons_page);
        let whole = gtk::overlay(&outside).clipped();
        whole.add_overlay(&self.card);
        whole.add_overlay(&self.pages);
        self.window.set_child(&whole);
    }

    fn fill_card(&self) {
        let battery = power::rail_line(&power::battery());
        let memory = used_memory().map(|mb| format!("RAM {mb} MB")).unwrap_or_default();
        let icon = gtk::icon_or(Network::Offline.icon(), 16, "");
        let name = gtk::label("Checking Wi-Fi…").left();
        self.card
            .clone()
            .with(&gtk::label(&clock::text("%-I:%M")).class("hud-time").left())
            .with(&gtk::label(&clock::text("%A, %B %-d")).class("hud-date").left())
            .with(&gtk::row(8).class("hud-net").with(&icon).with(&name))
            .with(&gtk::label(&format!("{battery}   •   {memory}")).class("hud-meta").left());
        self.work(network::network, move |_, network| {
            icon.set_icon(network.icon());
            name.set_text(&match network {
                Network::Wifi(name) => format!("Connected to {name}"),
                Network::Wired => "Wired network".into(),
                Network::Offline => "Not connected".into(),
            });
        });
    }

    fn fill_buttons(&self, home_is_open: bool) {
        let button = |file: &str, otherwise: &str, name: &str| {
            let icon = gtk::icon_or(&format!("/usr/share/ashlar/icons/{file}"), 30, otherwise).class("rail-icon");
            let name = gtk::label(name).class("rail-text");
            let button = gtk::button_with(&gtk::column(6).valign(Align::Center).with(&icon).with(&name));
            let button = button.class("rail-btn");
            self.buttons.clone().with(&button);
            button
        };
        let starts = |button: Object, command: &'static str| {
            self.on_click(&button, move |rail| {
                if !rail.pulled.get() {
                    rail.leave(command);
                }
            });
        };
        // Who has only approved apps finds them on Home.
        let rules = Person::me().rules;
        starts(button("rail-search.svg", "⌕", "Search"), "/usr/local/bin/ashlar-home search");
        if rules.allows("ashlar-airborne") && !apps::removed_apps().iter().any(|app| app == "airborne") {
            starts(button("app-airborne.svg", "◉", "Airborne"), "/usr/local/bin/airborne-voice open");
        }
        if home_is_open {
            starts(button("app-desktop.svg", "◫", "Desktop"), "/usr/local/bin/ashlar-desktop enter");
        } else {
            starts(button("ashlar-logo.svg", "▤", "Home"), "/usr/local/bin/ashlar-desktop exit");
        }
        starts(button("rail-touchpad.svg", "▭", "Touchpad"), "/usr/local/bin/ashlar-open touchpad toggle");
        starts(button("rail-clipboard.svg", "▣", "Clipboard"), "/usr/local/bin/ashlar-open clipboard open");
        // With a paired computer: this keyboard and pointer work there.
        if !link::devices().is_empty() {
            starts(button("rail-share.svg", "⇄", "Other PC"), "/usr/local/bin/ashlar-link use");
            // Files and chats go there, to carry on at that one.
            if link_sync::Side::own().is_on() {
                starts(button("rail-continue.svg", "⇥", "Continue"), "/usr/local/bin/ashlar-link continue");
            }
        }
        self.on_click(&button("rail-controls.svg", "≡", "Controls"), |rail| {
            if !rail.pulled.get() {
                rail.show_controls();
            }
        });
        if rules.allows("ashlar-settings") {
            starts(button("app-settings.svg", "⬡", "Settings"), "/usr/local/bin/ashlar-settings");
        }
        // More than seven do not fit in landscape at their full height.
        self.buttons.set_class("rail-many", !link::devices().is_empty());
    }

    pub fn is_closing(&self) -> bool {
        self.closing.get()
    }

    /// Glides out of sight, and starts this command if there is one.
    fn leave(&self, command: &str) {
        if self.closing.replace(true) {
            return;
        }
        if !command.is_empty() {
            (self.on_start)();
            spawn_shell(command);
        }
        self.card.set_class("rail-hud-in", false);
        self.panel.close();
        self.later(CLOSED_AFTER_MS, |rail| (rail.on_closed)());
    }

    /// Where the finger is: how far from the edge, in screen widths
    pub fn drag(&self, lifted: bool, distance: f64, speed: f64) {
        if self.closing.get() {
            return;
        }
        if !lifted {
            self.pulled.set(true);
            let width = self.window.width();
            self.panel.drag_to(distance * f64::from(if width > 0 { width } else { 1280 }));
            return;
        }
        self.later(120, |rail| rail.pulled.set(false));
        if self.panel.release(speed) {
            self.card.set_class("rail-hud-in", true);
        } else {
            self.leave("");
        }
    }

    // ---- Controls

    fn show_controls(&self) {
        let page = self.controls.borrow().clone();
        let page = page.unwrap_or_else(|| {
            let page = self.controls_page();
            self.pages.add_page(&page);
            self.controls.replace(Some(page.clone()));
            page
        });
        self.panel.set_width(CONTROLS_WIDTH);
        self.panel.open();
        // Much is written here, so it is on the frosted glass of the menus. The rail itself is clear.
        self.pages.set_class("rail-panel", true);
        self.pages.show_page(&page);
    }

    fn show_buttons(&self) {
        self.pages.set_class("rail-panel", false);
        self.pages.show_page(&self.buttons_page);
    }

    fn quick(&self, text: &str, command: &'static str) -> Object {
        let button = gtk::button(text).class("quick-btn");
        self.on_click(&button, move |rail| rail.leave(command));
        button
    }

    fn controls_page(&self) -> Object {
        let back = gtk::button("◀ Side Rail").class("quick-btn");
        self.on_click(&back, |rail| rail.show_buttons());
        let title = gtk::label("Devices & Quick Settings").left().hexpand();
        let top = gtk::row(8).with(&back).with(&title).with(&self.quick("✕", "").class("ends"));

        let sound = gtk::slider(0.0, 100.0, 5.0, 50.0);
        let slider = sound.clone();
        let read = || Command::new("wpctl").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]).output();
        // It must not change the volume before it shows the real one.
        self.work(read, move |rail, printed| {
            if let Some(volume) = printed.ok().and_then(|printed| volume(&String::from_utf8_lossy(&printed.stdout))) {
                slider.set_slider(volume);
            }
            rail.on_slide(&slider, |percent| {
                format!("/usr/local/bin/ashlar-ctl volume set {percent}")
            });
        });
        let light = gtk::slider(1.0, 100.0, 5.0, power::brightness());
        self.on_slide(&light, |percent| format!("brightnessctl set {percent}%"));

        let runs = |button: &Object, command: &'static str| self.on_click(button, move |_| spawn_shell(command));
        let rotate = gtk::button("↻ Rotate 90°").class("quick-btn");
        runs(&rotate, "/usr/local/bin/ashlar-autorotate rotate");
        let game = gtk::toggle_button("🎮 Portrait Game").class("quick-btn");
        game.turn(runtime_dir().join("ashlar-gamemode").exists());
        game.on("clicked", |values| {
            let what = if values[0].object().is_on() { "enter" } else { "exit" };
            spawn_shell(&format!("/usr/local/bin/ashlar-autorotate game-portrait-{what}"));
            true
        });
        let pair = |left: &Object, right: &Object| {
            gtk::row(8).even().with(&left.clone().hexpand()).with(&right.clone().hexpand())
        };
        let grid = gtk::column(8)
            .with(&pair(&rotation_lock(), &rotate))
            .with(&pair(&game, &self.quick("🌙 Screen Off", "/usr/local/bin/ashlar-blackout")))
            .with(&pair(
                &self.quick("⌨ Keyboard", "/usr/local/bin/keyboardpop toggle"),
                &self.quick("📶 Wi-Fi / BT", "/usr/local/bin/ashlar-settings --wifi"),
            ));

        let bed = gtk::toggle_button("🛏 Bed Mode (extra dark)").class("quick-btn");
        bed.turn(ashlar_native::nightlight::Wanted::load().is_bed());
        self.on_click(&bed, |_| spawn_shell("/usr/local/bin/ashlar-nightlight bed toggle"));

        let mut page = gtk::column(12)
            .size(320, -1)
            .margins(24, 18, 24)
            .with(&top)
            .with(&gtk::label("🔊 Volume").left())
            .with(&sound)
            .with(&gtk::label("☀ Brightness").left())
            .with(&light)
            .with(&bed)
            .with(&grid);
        if Path::new("/run/archiso").exists() {
            let install = self.quick("⬇ Install AshlarOS", "/usr/local/bin/ashlar-installer");
            page = page.with(&install.class("install-btn"));
        }
        let off = self.quick("⏻ Power Off", "systemctl poweroff").class("danger-btn").class("ends");
        let power = gtk::row(8)
            .margins(12, 0, 0)
            .with(&self.quick("🔒 Lock", "/usr/local/bin/ashlar-lock").hexpand())
            .with(&self.quick("↻ Reboot", "systemctl reboot").hexpand())
            .with(&off.hexpand());
        page.with(&power)
    }

    fn on_slide(&self, slider: &Object, command: impl Fn(i32) -> String + 'static) {
        slider.on("value-changed", move |values| {
            spawn_shell(&command(values[0].object().slider_value() as i32));
            true
        });
    }
}

fn rotation_lock() -> Object {
    let text = |locked| if locked { "🔒 Rotation Lock" } else { "🔓 Auto Rotate" };
    let state = std::env::var_os("XDG_STATE_HOME").map_or(ashlar_native::home(".local/state"), Into::into);
    let locked = state.join("autorotate/locked").exists();
    let button = gtk::toggle_button(text(locked)).class("quick-btn");
    button.turn(locked);
    button.on("clicked", move |values| {
        spawn_shell("/usr/local/bin/ashlar-autorotate lock"); // It unlocks when it was locked.
        values[0].object().set_button_text(text(values[0].object().is_on()));
        true
    });
    button
}

impl Drop for Rail {
    fn drop(&mut self) {
        self.window.destroy();
    }
}
