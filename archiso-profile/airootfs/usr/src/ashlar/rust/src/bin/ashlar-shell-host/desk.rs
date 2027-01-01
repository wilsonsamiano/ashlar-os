//! The menu of the desktop itself: a right click on it, or a finger that stays there. ashlar-wallpaper tells where.

use crate::gtk::{self, Align, Object, Screen, Style};
use ashlar_native::{quote_word, settings, spawn_shell};
use std::rc::{Rc, Weak};

const ESCAPE: u32 = 0xff1b;
const WIDTH: i32 = 236;
/// How high the menu is, about. Before it was drawn nobody knows.
const HEIGHT: i32 = 420;

thread_local!(static STYLE: Style = {
    let style = Style::new(600);
    style.load(include_str!("taskbar.css"));
    style
});

pub struct DeskMenu {
    me: Weak<DeskMenu>,
    window: Object,
    on_closed: Box<dyn Fn()>,
}

impl Screen for DeskMenu {
    fn me(&self) -> &Weak<DeskMenu> {
        &self.me
    }
}

/// The place in "open 120 340"
pub fn place(action: &str) -> Option<(i32, i32)> {
    let mut words = action.strip_prefix("open ")?.split(' ').map(str::parse);
    Some((words.next()?.ok()?, words.next()?.ok()?))
}

/// Where the menu begins, so that all of it is on the screen
fn begin(at: i32, size: i32, screen: i32) -> i32 {
    let before = at - size;
    if at + size <= screen { at } else if before >= 0 { before } else { (screen - size).max(0) }
}

impl DeskMenu {
    pub fn open((x, y): (i32, i32), on_closed: Box<dyn Fn()>) -> Rc<DeskMenu> {
        STYLE.with(|_| ());
        let window = gtk::menu_window("Ashlar Desktop Menu", "ashlar-flyout-desktop").class("prism-flyout-win");
        let menu = Rc::new_cyclic(|me| DeskMenu { me: me.clone(), window, on_closed });
        let (width, height) = gtk::monitor().map_or((1280, 853), |monitor| gtk::size(&monitor));
        let left = begin(x, WIDTH + 16, width);
        // The taskbar keeps its place below the menu.
        let top = begin(y, HEIGHT, height - 40);
        let card = menu.rows().class("prism-flyout-card").class("desk-menu").halign(Align::Start).valign(Align::Start);
        let card = card.margins(top, 0, 0).left_margin(left);

        let outside = gtk::column(0);
        for tap in [gtk::click_gesture(), gtk::right_click_gesture()] {
            tap.on("released", menu.handler(|menu, _| (menu.on_closed)()));
            outside.add_controller(tap);
        }
        let keys = gtk::key_controller();
        let me = menu.me.clone();
        keys.on("key-pressed", move |values| {
            let escape = values[1].uint() == ESCAPE;
            if let Some(menu) = me.upgrade().filter(|_| escape) {
                (menu.on_closed)();
            }
            escape
        });
        menu.window.add_controller(keys);
        let whole = gtk::overlay(&outside);
        whole.add_overlay(&card);
        menu.window.set_child(&whole);
        menu.window.present();
        menu
    }

    fn rows(&self) -> Object {
        let row = |icon: &str, text: &str, command: String| {
            let words = gtk::row(12).with(&gtk::icon_or(icon, 18, "")).with(&gtk::label(text).left().hexpand());
            let button = gtk::button_with(&words).class("flyout-link").class("desk-row");
            self.on_click(&button, move |menu| {
                (menu.on_closed)();
                spawn_shell(&command);
            });
            button
        };
        let settings = |page: &str| format!("/usr/local/bin/ashlar-settings --{page}");
        let saved = settings::load();
        let theme = if saved.text("theme").is_empty() { "crystal" } else { saved.text("theme") };
        let (mode, other) = if settings::is_night() { ("Day Mode", "day") } else { ("Night Mode", "night") };
        let sky = if other == "day" { "weather-clear-symbolic" } else { "weather-clear-night-symbolic" };
        gtk::column(2)
            .size(WIDTH, -1)
            .with(&row("/usr/share/ashlar/icons/app-files.svg", "Open Files", "/usr/local/bin/ashlar-files".into()))
            .with(&row("utilities-terminal", "Open Terminal", "/usr/local/bin/ashlar-terminal".into()))
            .with(&gtk::separator().margins(4, 6, 4))
            .with(&row("view-app-grid-symbolic", "Show Open Windows", "/usr/local/bin/ashlar-cascade open".into()))
            // Not before the menu is gone, or it would be in the picture.
            .with(&row("camera-photo-symbolic", "Take a Screenshot", "sleep 0.6; /usr/local/bin/ashlar-ctl screenshot save".into()))
            .with(&gtk::separator().margins(4, 6, 4))
            .with(&row(sky, mode, format!("/usr/local/bin/ashlar-theme apply {} {other}", quote_word(theme))))
            .with(&row("preferences-desktop-wallpaper-symbolic", "Change Background", settings("look")))
            .with(&row("video-display-symbolic", "Display Settings", settings("display")))
            .with(&gtk::separator().margins(4, 6, 4)).with(&row("emblem-system-symbolic", "All Settings", "/usr/local/bin/ashlar-settings".into()))
    }
}

impl Drop for DeskMenu {
    fn drop(&mut self) {
        self.window.destroy();
    }
}
