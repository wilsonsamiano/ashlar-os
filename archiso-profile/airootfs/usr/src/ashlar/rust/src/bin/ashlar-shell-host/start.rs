//! The Start menu of the glass desktop: programs with search on the left, places and settings on the right,
//! and power and lock at the bottom. Typing searches, and Enter opens the first program.
//! Holding a program, or a right click on it, uninstalls it.

use crate::gtk::{self, Align, Layer, Object, Screen, Style};
use crate::taskbar::app_icon;
use crate::uninstall::Uninstaller;
use ashlar_native::apps::{self, App, Icons};
use ashlar_native::json::Json;
use ashlar_native::{home, spawn_shell};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::rc::{Rc, Weak};

const ALWAYS: [&str; 6] = ["ashlar-brave", "ashlar-files", "ashlar-store", "ashlar-settings", "ashlar-airborne", "ashlar-terminal"];
/// The programs that were opened last, newest first
const RECENT_FILE: &str = ".local/state/ashlar/start-recent.json";
const MOST_RECENT: usize = 5;

const LIST_WIDTH: i32 = 300;
/// The whole menu also fits above the on-screen keyboard, so its size never changes.
const LIST_HEIGHT: i32 = 385;
const ESCAPE: u32 = 0xff1b;

/// None is a line between them.
const PLACES: [Option<(&str, &str)>; 10] = [
    Some(("ashlar", "gio open ~")),
    Some(("Documents", "mkdir -p ~/Documents; gio open ~/Documents")),
    Some(("Pictures", "mkdir -p ~/Pictures; gio open ~/Pictures")),
    Some(("Music", "mkdir -p ~/Music; gio open ~/Music")),
    Some(("Downloads", "mkdir -p ~/Downloads; gio open ~/Downloads")),
    None,
    Some(("Computer", "gio open /")),
    Some(("Network", "/usr/local/bin/ashlar-settings --wifi")),
    Some(("Control Panel", "/usr/local/bin/ashlar-settings")),
    Some(("Home", "/usr/local/bin/ashlar-desktop exit")),
];

pub struct Start {
    me: Weak<Start>,
    window: Object,
    list: Object,
    scroller: Object,
    places: Object,
    all: Object,
    search: Object,
    apps: Vec<App>,
    /// The ids of those that were uninstalled since Start is open
    gone: RefCell<HashSet<String>>,
    uninstaller: Rc<Uninstaller>,
    icons: Icons,
    rows: RefCell<Vec<Object>>,
    showing_all: Cell<bool>,
    on_closed: Box<dyn Fn()>,
}

thread_local!(static STYLE: Style = {
    let style = Style::new(600);
    style.load(include_str!("start.css"));
    style
});

impl Screen for Start {
    fn me(&self) -> &Weak<Start> {
        &self.me
    }
}

fn recent() -> Vec<String> {
    let read = fs::read_to_string(home(RECENT_FILE)).ok().and_then(|text| Json::parse(&text));
    let ids = read.iter().flat_map(Json::list).filter_map(|id| match id {
        Json::Text(id) => Some(id.clone()),
        _ => None,
    });
    ids.take(MOST_RECENT).collect()
}

fn remember(app: &str) {
    let ids = [app.to_string()].into_iter().chain(recent().into_iter().filter(|id| id != app)).take(MOST_RECENT);
    let ids = Json::List(ids.map(|id| id.as_str().into()).collect());
    let file = home(RECENT_FILE);
    let _ = file.parent().map(fs::create_dir_all);
    if let Err(error) = fs::write(&file, ids.to_string()) {
        eprintln!("{}: {error}", file.display());
    }
}

impl Start {
    pub fn open(on_closed: impl Fn() + 'static) -> Rc<Start> {
        STYLE.with(|_| ());
        let apps = apps::installed_apps();
        let list = gtk::column(0);
        let start = Rc::new_cyclic(|me| Start {
            me: me.clone(),
            window: gtk::screen_window("Start", "ashlar-start", Layer::Top).above_taskbar().class("start-window"),
            scroller: gtk::scroller(&list, false).vexpand().size(LIST_WIDTH, LIST_HEIGHT),
            list,
            places: gtk::column(2),
            all: gtk::button("").class("start-row").class("start-all"),
            search: gtk::search_field("Start Search").class("start-search"),
            icons: Icons::of_apps(&apps),
            apps,
            gone: RefCell::default(),
            uninstaller: {
                let me = me.clone();
                Uninstaller::new(move || {
                    if let Some(start) = me.upgrade() {
                        start.app_uninstalled();
                    }
                })
            },
            rows: RefCell::default(),
            showing_all: Cell::new(false),
            on_closed: Box::new(on_closed),
        });
        start.build();
        start.fill();
        start.window.present();
        // Typing goes to the search field, but that gets the focus only then or when it is tapped: the focus
        // opens the on-screen keyboard, which pushes the menu off the top of the screen.
        start.search.takes_keys_of(&start.window);
        start.window.focus_nothing();
        start
    }

    fn build(&self) {
        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| {
            let escape = values[1].uint() == ESCAPE;
            if let Some(start) = me.upgrade().filter(|_| escape)
                && !start.uninstaller.close()
            {
                (start.on_closed)();
            }
            escape
        });
        self.window.add_controller(keys);
        let outside = gtk::column(0);
        let tap = gtk::click_gesture();
        tap.on("released", self.handler(|start, _| (start.on_closed)()));
        outside.add_controller(tap);

        self.on_click(&self.all, |start| {
            start.showing_all.set(!start.showing_all.get());
            start.search.clear_typed();
            start.fill();
            start.scroller.scroll_to_top();
        });
        let programs = gtk::column(0).class("start-left").with(&self.scroller).with(&gtk::separator()).with(&self.all);
        self.search.on("search-started", self.handler(|start, _| start.search.focus()));
        self.search.on("search-changed", self.handler(|start, _| start.fill()));
        self.search.on("activate", self.handler(|start, _| {
            let first = start.wanted().first().copied().filter(|_| !start.typed().is_empty());
            if let Some(i) = first {
                start.open_app(i);
            }
        }));

        for place in PLACES {
            let Some((name, command)) = place else {
                self.places.clone().with(&gtk::separator());
                continue;
            };
            let button = gtk::button_with(&gtk::label(name).left()).class("start-place");
            self.on_click(&button, move |start| start.launch(command));
            self.places.clone().with(&button);
        }
        let power = |icon: &str, name: &str, command: &'static str| {
            let button = gtk::icon_button(icon).tooltip(name).hexpand().class("start-power");
            self.on_click(&button, move |start| start.launch(command));
            button
        };
        let power = gtk::row(6)
            .with(&power("system-shutdown-symbolic", "Shut down", "systemctl poweroff").class("ends"))
            .with(&power("system-reboot-symbolic", "Restart", "systemctl reboot"))
            .with(&power("system-lock-screen-symbolic", "Lock", "/usr/local/bin/ashlar-lock"));

        let left = gtk::column(8).with(&programs).with(&self.search);
        let places = gtk::column(0).class("start-right").vexpand().with(&self.places);
        let right = gtk::column(8).size(180, -1).with(&places).with(&power);
        let menu = gtk::row(8).class("start-menu").halign(Align::Start).valign(Align::End).with(&left).with(&right);
        let whole = gtk::overlay(&outside);
        whole.add_overlay(&menu);
        whole.add_overlay(&self.uninstaller.layer);
        self.window.set_child(&whole);
    }

    fn typed(&self) -> String {
        self.search.typed().trim().to_lowercase()
    }

    /// The programs to show now, as places in `apps`
    fn wanted(&self) -> Vec<usize> {
        let gone = self.gone.borrow();
        self.matching().into_iter().filter(|&i| !gone.contains(&self.apps[i].id)).collect()
    }

    fn app_uninstalled(&self) {
        self.work(apps::installed_apps, |start, now| {
            let now: HashSet<_> = now.into_iter().map(|app| app.id).collect();
            start.gone.replace(start.apps.iter().map(|app| app.id.clone()).filter(|id| !now.contains(id)).collect());
            start.fill();
        });
    }

    fn matching(&self) -> Vec<usize> {
        let typed = self.typed();
        let place = |app: &App| self.apps.iter().position(|other| other.id == app.id);
        if !typed.is_empty() {
            return apps::matching(&self.apps, &typed).into_iter().filter_map(place).collect();
        }
        if self.showing_all.get() {
            return (0..self.apps.len()).collect();
        }
        let mut ids: Vec<String> = ALWAYS.map(String::from).into();
        ids.extend(self.apps.iter().filter(|app| app.is_ai_tool()).map(|app| app.id.clone()));
        ids.extend(recent().into_iter().filter(|id| !ids.contains(id)).collect::<Vec<_>>());
        ids.iter().filter_map(|id| self.apps.iter().position(|app| app.id == *id)).collect()
    }

    fn fill(&self) {
        for row in self.rows.take() {
            self.list.take_out(&row);
        }
        let all = if self.showing_all.get() { "◂  Back" } else { "All Programs  ▸" };
        self.all.set_button_child(&gtk::label(all).left());
        let mut rows: Vec<_> = self.wanted().into_iter().map(|i| self.row(i)).collect();
        if rows.is_empty() {
            rows.push(gtk::label("No programs match your search.").margins(16, 0, 0));
        }
        for row in &rows {
            self.list.clone().with(row);
        }
        self.rows.replace(rows);
    }

    fn row(&self, i: usize) -> Object {
        let app = &self.apps[i];
        let row = gtk::row(10).with(&app_icon(&self.icons.of_app(app), 28)).with(&gtk::label(&app.title).cut_off());
        let row = gtk::button_with(&row).class("start-row");
        self.on_click(&row, move |start| start.open_app(i));
        self.on_button_hold(&row, move |start| {
            let app = &start.apps[i];
            start.uninstaller.ask(&app.id, &app.title, &app.command);
        });
        row
    }

    fn open_app(&self, i: usize) {
        remember(&self.apps[i].id);
        self.launch(&self.apps[i].command);
    }

    fn launch(&self, command: &str) {
        spawn_shell(command);
        (self.on_closed)();
    }
}

impl Drop for Start {
    fn drop(&mut self) {
        self.window.destroy();
    }
}
