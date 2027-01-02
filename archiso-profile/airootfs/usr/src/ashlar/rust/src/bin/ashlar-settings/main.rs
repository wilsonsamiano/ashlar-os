//! ashlar-settings — everything there is to set in AshlarOS, for fingers
//!
//!   --look      Day and Night Mode, color themes, how clear the glass is, the angle of upright games
//!   --display   Night eye protection, brightness, turning the screen, a second screen
//!   --keyboard  The top row and the shortcuts of the Type Cover, steps of the brightness keys
//!   --audio     Where the sound is played, volume, equalizer, microphone, how loud each app is
//!   --wifi      Wi-Fi, Bluetooth, LocalSend
//!   --power     Battery and power profiles
//!   --account   The name and the picture of whoever uses this device
//!   --security  Face unlock, the PIN, encryption, Secure Boot, the firewall, who is administrator
//!   --backup    Copies of the files on the user's Umbrel, and bringing them back
//!   --apps      App Store, Airborne and the AI agents
//!   --system    Updates, memory, time zone, changes made on this tablet, support
//!
//! Each setting is one line with a switch, a list or a slider (`line` in `app.rs`). A button only starts something, and
//! nothing is here that the Start menu, the side rail or a key already does.
//!
//! There is only one Settings window. Started again, it shows the page that was asked for.

#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;
#[path = "../ashlar-shell-host/wifi.rs"]
mod wifi;

#[allow(dead_code)] // The games use the rest of it.
mod app;
mod account;
mod backups;
mod changes;
mod cursors;
mod face;
mod finger;
mod pages;
mod sounds;
mod update_list;
mod updates;

use ashlar_native::settings;
use gtk::{Object, Style};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const ID: &str = "com.ashlar.Settings";

/// The pages in the order of `settings::PAGES`: icon, name, and what makes it
type Page = (&'static str, &'static str, fn() -> Object);
const PAGES: [Page; 12] = [
    ("set-look.svg", "Appearance", pages::look),
    ("set-cursor.svg", "Cursor", cursors::page),
    ("set-display.svg", "Display", pages::display),
    ("set-keyboard.svg", "Keyboard", pages::keyboard),
    ("set-audio.svg", "Sound", sounds::page),
    ("set-wifi.svg", "Network", pages::wifi),
    ("set-battery.svg", "Battery", pages::power),
    ("set-account.svg", "Account", account::account),
    ("set-face.svg", "Security & PIN", pages::security),
    ("set-backup.svg", "Backup", backups::page),
    ("set-apps.svg", "Apps & AI", pages::apps),
    ("set-system.svg", "System & Updates", pages::system),
];

/// The number of the page that was asked for on the command line
fn asked_page(words: &[String]) -> usize {
    let page = settings::page_of(words.first().map_or("", |word| word));
    settings::PAGES.iter().position(|name| *name == page).unwrap_or(0)
}

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let Some(listener) = app::only_one(ID, &words) else { return };
    gtk::app::name_program(ID);
    if !gtk::start() {
        eprintln!("ashlar-settings: there is no screen to draw on.");
        std::process::exit(1);
    }
    let style = Style::new(600);
    style.load(concat!(include_str!("settings.css"), include_str!("../ashlar-shell-host/wifi.css")));
    app::follow_theme();

    let window = gtk::app::window("Ashlar Settings", 940, 640).size(360, 420);
    let sections = gtk::toggle_button("").tooltip("Toggle Settings Sections");
    sections.set_button_icon("open-menu-symbolic");
    let header = gtk::app::header_bar(&gtk::label("Ashlar OS Settings").class("heading"));
    header.at_start(&sections);

    let mut names = gtk::app::list().class("navigation-sidebar");
    let mut items: Vec<(Object, Object, &'static str)> = Vec::with_capacity(PAGES.len());
    for (icon, name, _) in PAGES {
        let row = gtk::row(10).class("page-row");
        let row = match gtk::icon(&format!("/usr/share/ashlar/icons/{icon}"), 18) {
            Some(icon) => row.with(&icon.class("page-icon")),
            None => row,
        };
        let label = gtk::label(name).left();
        let row = row.with(&label);
        names = names.list_row(&row);
        items.push((row, label, name));
    }
    let items = Rc::new(items);
    let stack = gtk::stack(160).hexpand().vexpand();
    gtk::app::fade(&stack);
    let side = gtk::scroller(&names, false).class("sidebar-pane");
    let split = gtk::app::split_view(&side, &stack, (205.0, 225.0)).class("ashlar-body").vexpand();
    split.ties("show-sidebar", &sections, "active", true);
    split.ties("collapsed", &sections, "visible", false);
    // When skinny, shrink the sidebar to icons first; only collapse into the menu drawer when even skinnier.
    window.while_window_sidebar("max-width: 740sp", &split, (56.0, 56.0));
    window.while_window("max-width: 520sp", &split, "collapsed", true);
    // Keep icon-only rows centered with tooltips, and narrow the page controls when there is less room.
    let update_sidebar = {
        let (split, side, pages, items) = (split.clone(), side.clone(), stack.clone(), Rc::clone(&items));
        Rc::new(move || {
            let collapsed = split.is_drawer();
            let icons_only = !collapsed && split.sidebar_min_width() < 100.0;
            side.set_class("icons-only", icons_only);
            pages.set_class("narrow", collapsed || icons_only);
            for (row, label, name) in items.iter() {
                label.show(!icons_only);
                row.set_halign(if icons_only { gtk::Align::Center } else { gtk::Align::Fill });
                row.set_tooltip(if icons_only { name } else { "" });
            }
        })
    };
    // Just after the sidebar has changed, GTK moves the focus on by one row, and another page would open by itself.
    let asked = asked_page(&words);
    let (shown, changed) = (Rc::new(Cell::new(asked)), Rc::new(Cell::new(None::<Instant>)));
    let update_sidebar = {
        let changed = changed.clone();
        Rc::new(move || {
            changed.set(Some(Instant::now()));
            update_sidebar();
        })
    };
    let on_collapsed = Rc::clone(&update_sidebar);
    split.on("notify::collapsed", move |_| {
        on_collapsed();
        true
    });
    let on_width = Rc::clone(&update_sidebar);
    split.on("notify::min-sidebar-width", move |_| {
        on_width();
        true
    });

    let whole = gtk::column(0).with(&header).with(&split);
    // A page is made when it is shown for the first time.
    let made: Rc<[Cell<Option<Object>>; 12]> = Rc::default();
    let list = names.clone();
    names.on("row-selected", move |_| {
        let Some(chosen) = list.selected_row() else { return true };
        if chosen != shown.get() && changed.get().is_some_and(|when| when.elapsed() < Duration::from_millis(400)) {
            let (list, shown) = (list.clone(), shown.clone());
            gtk::once_after(0, move || list.select_row(shown.get()));
            return true;
        }
        shown.set(chosen);
        let page = made[chosen].take().unwrap_or_else(|| {
            let page = gtk::scroller(&(PAGES[chosen].2)(), false).keeps_typing_in_sight();
            stack.add_page(&page);
            page
        });
        stack.show_page(&page);
        made[chosen].set(Some(page));
        if split.is_drawer() {
            split.show_drawer(false);
        }
        true
    });
    names.select_row(asked);

    window.set_content(&whole);
    app::keep_window(&window);
    let this = window.clone();
    window.on("notify::is-active", move |_| {
        if this.is_active() {
            app::is_back();
        }
        true
    });
    app::ends_with(&window);
    window.fills_upright_screen();
    window.present();
    app::when_asked(listener, move |words| {
        if !words.is_empty() {
            names.select_row(asked_page(&words));
        }
        app::show(&window);
        app::bring_forward(ID);
    });
    gtk::run_main_loop();
}
