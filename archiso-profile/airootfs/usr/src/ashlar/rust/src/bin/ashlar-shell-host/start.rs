//! The Start menu of the glass desktop: programs with search on the left, places and settings on the right,
//! and power and lock at the bottom. Typing searches, and Enter opens the first program.
//! Holding a program or a place, or a right click on it, opens its menu: new windows, pinning, the App Store, uninstalling.

use crate::gtk::{self, Align, Layer, Object, Screen, Style};
use crate::row_menu::{Line, RowMenu};
use crate::taskbar::app_icon;
use crate::uninstall::Uninstaller;
use ashlar_native::accounts::{Apps, Person};
use ashlar_native::apps::{self, App, Icons};
use ashlar_native::json::Json;
use ashlar_native::taskbar::{Config, Pinnable};
use ashlar_native::{home, quote_word, spawn_shell, tell_shell, tiles};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::rc::{Rc, Weak};

const ALWAYS: [&str; 6] = ["ashlar-brave", "ashlar-files", "ashlar-store", "ashlar-settings", "ashlar-airborne", "ashlar-terminal"];
/// The programs that were opened last, newest first
const RECENT_FILE: &str = ".local/state/ashlar/start-recent.json";
const MOST_RECENT: usize = 5;
/// Those that the user keeps at the top
const PINNED_FILE: &str = ".config/ashlar/start-pinned.json";

const LIST_WIDTH: i32 = 300;
/// The whole menu also fits above the on-screen keyboard, so its size never changes.
const LIST_HEIGHT: i32 = 385;
const ESCAPE: u32 = 0xff1b;

/// None is a line between them. The first one, the home folder, has the name of the account.
const PLACES: [Option<(&str, &str)>; 10] = [
    Some(("", "gio open ~")),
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
    menu: Rc<RowMenu>,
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
    ids_in(RECENT_FILE).into_iter().take(MOST_RECENT).collect()
}

fn ids_in(file: &str) -> Vec<String> {
    let read = fs::read_to_string(home(file)).ok().and_then(|text| Json::parse(&text));
    let ids = read.iter().flat_map(Json::list).filter_map(|id| match id {
        Json::Text(id) => Some(id.clone()),
        _ => None,
    });
    ids.collect()
}

fn remember(app: &str) {
    let ids = [app.to_string()].into_iter().chain(recent().into_iter().filter(|id| id != app)).take(MOST_RECENT);
    write_ids(RECENT_FILE, ids.collect());
}

fn write_ids(file: &str, ids: Vec<String>) {
    let ids = Json::List(ids.iter().map(|id| id.as_str().into()).collect());
    let file = home(file);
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
            menu: RowMenu::new(),
            rows: RefCell::default(),
            // A few approved apps need no second list.
            showing_all: Cell::new(Person::me().rules.apps == Apps::Chosen),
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
                && !start.menu.close()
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
        self.all.show(!self.showing_all.get());
        let programs = gtk::column(0).class("start-left").with(&self.scroller).with(&gtk::separator()).with(&self.all);
        self.search.on("search-started", self.handler(|start, _| start.search.focus()));
        self.search.on("search-changed", self.handler(|start, _| start.fill()));
        self.search.on("activate", self.handler(|start, _| {
            let first = start.wanted().first().copied().filter(|_| !start.typed().is_empty());
            if let Some(i) = first {
                start.open_app(i);
            }
        }));

        let rules = Person::me().rules;
        let is_open = |command: &str| match command {
            command if command.contains("gio open") => rules.allows("ashlar-files"),
            command if command.contains("ashlar-settings") => rules.allows("ashlar-settings"),
            _ => true,
        };
        let mut places: Vec<_> = PLACES.into_iter().filter(|place| place.is_none_or(|(_, command)| is_open(command))).collect();
        places.dedup();
        for place in places.into_iter().skip_while(Option::is_none) {
            let Some((name, command)) = place else {
                self.places.clone().with(&gtk::separator());
                continue;
            };
            let (label, name) = if name.is_empty() {
                let me = Person::me();
                let picture = me.picture.and_then(|file| gtk::icon(&file.to_string_lossy(), 26));
                let label = picture.iter().fold(gtk::row(8), |row, picture| row.with(picture));
                (label.with(&gtk::label(&me.name).left()), me.name)
            } else {
                (gtk::label(name).left(), name.to_string())
            };
            let button = gtk::button_with(&label).class("start-place");
            self.on_click(&button, move |start| start.launch(command));
            let row = button.clone();
            self.on_button_hold(&button, move |start| start.place_menu(&name, command, &row));
            self.places.clone().with(&button);
        }
        let power = |icon: &str, name: &str, command: &'static str| {
            let button = gtk::icon_button(icon).tooltip(name).hexpand().class("start-power");
            self.on_click(&button, move |start| start.launch(command));
            button
        };
        let power_row = gtk::row(6)
            .with(&power("system-shutdown-symbolic", "Shut down", "systemctl poweroff").class("ends"))
            .with(&power("system-reboot-symbolic", "Restart", "systemctl reboot"))
            .with(&power("system-lock-screen-symbolic", "Lock", "/usr/local/bin/ashlar-lock"));

        // Only where there is somebody to change to
        let switch = power("system-users-symbolic", "Switch account", "env ASHLAR_LOCK_SWITCH=1 /usr/local/bin/ashlar-lock");
        let power = if Person::all().len() > 1 { power_row.with(&switch) } else { power_row };

        let left = gtk::column(8).with(&programs).with(&self.search);
        let places = gtk::column(0).class("start-right").vexpand().with(&self.places);
        let right = gtk::column(8).size(180, -1).with(&places).with(&power);
        let menu = gtk::row(8).class("start-menu").halign(Align::Start).valign(Align::End).with(&left).with(&right);
        let whole = gtk::overlay(&outside);
        whole.add_overlay(&menu);
        whole.add_overlay(&self.menu.layer);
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
        let mut ids = ids_in(PINNED_FILE);
        ids.extend(ALWAYS.map(String::from).into_iter().filter(|id| !ids.contains(id)).collect::<Vec<_>>());
        ids.extend(self.apps.iter().filter(|app| app.is_ai_tool() && !ids.contains(&app.id)).map(|app| app.id.clone()).collect::<Vec<_>>());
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
            rows.push(gtk::label(if self.typed().is_empty() { "No apps yet. An administrator can allow some." } else { "No programs match your search." }).margins(16, 0, 0));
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
        let held = row.clone();
        self.on_button_hold(&row, move |start| start.app_menu(i, &held));
        row
    }

    /// A line of a menu that does something with Start
    fn line(&self, icon: &'static str, text: &str, call: impl Fn(&Start) + 'static) -> Line {
        let me = self.me.clone();
        let call = move || {
            if let Some(start) = me.upgrade() {
                call(&start);
            }
        };
        Some((icon, text.to_string(), Box::new(call)))
    }

    fn show_menu(&self, name: &str, lines: Vec<Line>, row: &Object) {
        let layer = &self.window;
        let (x, y) = layer.from_window(row, (f64::from(row.width()) * 0.45, 8.0));
        self.menu.open(name, lines, (x as i32, y as i32), (layer.width(), layer.height()));
    }

    fn app_menu(&self, i: usize, row: &Object) {
        let app = &self.apps[i];
        let icon = self.icons.of_app(app);
        let mut lines = vec![self.line("document-open-symbolic", "Open", move |start| start.open_app(i))];
        for (name, command) in apps::actions(&app.id).into_iter().take(5) {
            lines.push(self.line("tab-new-symbolic", &name, move |start| start.launch(&command)));
        }
        lines.push(None);
        let on_taskbar = Config::load().find(&app.id, &app.command).is_some();
        let pin = Pinnable::of(app, &self.icons);
        lines.push(self.line("view-pin-symbolic", if on_taskbar { "Unpin from Taskbar" } else { "Pin to Taskbar" }, move |_| {
            let mut config = Config::load();
            match config.find(&pin.id, &pin.command) {
                Some(at) => drop(config.pins.remove(at)),
                None => config.pin(&pin),
            }
            if let Err(error) = config.save() {
                eprintln!("taskbar.json: {error}");
            }
            // The answer comes from this very thread, so it must not wait for it.
            std::thread::spawn(|| tell_shell("prism-bar", "pins"));
        }));
        let on_home = tiles::find(&tiles::load(&[]), app).is_some();
        let pinned = app.clone();
        lines.push(self.line("view-app-grid-symbolic", if on_home { "Remove from Home" } else { "Add to Home" }, move |_| {
            if let Err(error) = tiles::turn(&pinned, &icon) {
                eprintln!("tiles.json: {error}");
            }
            std::thread::spawn(|| tell_shell("home", "tiles"));
        }));
        let id = app.id.clone();
        let on_top = ids_in(PINNED_FILE).contains(&id);
        lines.push(self.line("go-top-symbolic", if on_top { "Don't Keep at the Top" } else { "Keep at the Top of Start" }, move |start| {
            let mut ids = ids_in(PINNED_FILE);
            match ids.iter().position(|other| *other == id) {
                Some(at) => drop(ids.remove(at)),
                None => ids.push(id.clone()),
            }
            write_ids(PINNED_FILE, ids);
            start.fill();
        }));
        let id = app.id.clone();
        if recent().contains(&id) {
            lines.push(self.line("edit-clear-history-symbolic", "Forget It Was Opened", move |start| {
                write_ids(RECENT_FILE, recent().into_iter().filter(|other| *other != id).collect());
                start.fill();
            }));
        }
        lines.push(None);
        if let Some(file) = apps::launcher_file(&app.id) {
            let show = format!("/usr/local/bin/ashlar-stand-in show {}", quote_word(&file.to_string_lossy()));
            lines.push(self.line("folder-open-symbolic", "Show in Files", move |start| start.launch(&show)));
        }
        lines.push(self.line("user-trash-symbolic", "Uninstall…", move |start| {
            let app = &start.apps[i];
            start.uninstaller.ask(&app.id, &app.title, &app.command);
        }));
        self.show_menu(&app.title, lines, row);
    }

    /// The menu of Documents, Settings and the others on the right
    fn place_menu(&self, name: &str, command: &'static str, row: &Object) {
        let mut lines = vec![self.line("document-open-symbolic", "Open", move |start| start.launch(command))];
        if let Some((before, folder)) = command.rsplit_once("gio open ") {
            let (window, terminal) = (format!("{before}ashlar-files --new {folder}"), format!("{before}cd {folder} && /usr/local/bin/xdg-terminal-exec"));
            lines.push(self.line("tab-new-symbolic", "Open in New Window", move |start| start.launch(&window)));
            lines.push(self.line("utilities-terminal", "Open Terminal Here", move |start| start.launch(&terminal)));
        }
        self.show_menu(name, lines, row);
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
