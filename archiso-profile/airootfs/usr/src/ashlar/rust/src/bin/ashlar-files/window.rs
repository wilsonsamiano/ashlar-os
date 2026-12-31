//! The window of Files

use crate::gtk::app::{self as gtk_app, Cells, Spot, Use};
use crate::gtk::{self, Object, Screen};
use crate::pictures::{Reader, Small};
use crate::{ID, app};
use ashlar_native::files::{self, Clash, Entry, Outcome, Sort, Undo, Work};
use ashlar_native::home;
use ashlar_native::json::{Json, object};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

const SORTS: [(Sort, &str); 4] = [(Sort::Name, "Name"), (Sort::Newest, "Newest first"), (Sort::Largest, "Largest first"), (Sort::Kind, "Kind")];
/// As many as somebody looks through
const MOST_FOUND: usize = 500;
/// Small pictures that are kept, about 60 KB each
const MOST_PICTURES: usize = 300;

#[derive(Clone, PartialEq, Debug)]
enum Place {
    Folder(PathBuf),
    Trash,
    /// What was found below a folder
    Found(PathBuf, String),
}

/// What is in a cell
struct Look {
    whole: Object,
    image: Object,
    name: Object,
    more: Object,
    path: PathBuf,
}

struct Window {
    me: Weak<Window>,
    window: Object,
    title: Object,
    split: Object,
    side: Object,
    path_bar: Object,
    tools: Object,
    trash_tools: Object,
    options: Object,
    search_bar: Object,
    search: Object,
    /// Questions and names, with the row that is in it now
    ask: Object,
    asked: RefCell<Option<Object>>,
    cells: Cells,
    empty: Object,
    about: Object,
    toasts: Object,
    work_bar: Object,
    work_text: Object,
    meter: Object,

    copy: Object,
    cut: Object,
    paste: Object,
    rename: Object,
    open_with: Object,
    trash: Object,
    new_folder: Object,
    restore: Object,
    delete: Object,
    empty_trash: Object,

    place: RefCell<Place>,
    before: RefCell<Vec<Place>>,
    entries: RefCell<Vec<Entry>>,
    looks: RefCell<HashMap<usize, Look>>,
    pictures: RefCell<HashMap<PathBuf, (Option<SystemTime>, Object)>>,
    reader: Reader,
    /// What has been cut, and is shown pale
    pale: RefCell<HashSet<PathBuf>>,
    watched: RefCell<Option<Object>>,
    /// Every listing has a number, so that a late one is not shown
    listing: Cell<u32>,
    listing_soon: Cell<bool>,
    stop_search: RefCell<Arc<AtomicBool>>,
    /// To be chosen as soon as it is listed
    find: RefCell<Vec<PathBuf>>,
    clipboard: Object,
    working: RefCell<Option<Arc<Work>>>,
    undo: RefCell<Vec<Undo>>,
    drives: RefCell<String>,
    grid: Cell<bool>,
    hidden: Cell<bool>,
    sort: Cell<Sort>,
}

impl Screen for Window {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

fn settings_file() -> PathBuf {
    home(".local/share/ashlar-files.json")
}

fn many(count: usize) -> String {
    format!("{count} {}", if count == 1 { "item" } else { "items" })
}

impl Window {
    fn new() -> Rc<Window> {
        let saved = std::fs::read_to_string(settings_file()).ok().and_then(|text| Json::parse(&text)).unwrap_or(Json::Null);
        let button = |text: &str, about: &str| gtk::button(text).hexpand().never_focused().tooltip(about);
        let title = gtk::label("Files").class("title").cut_off();
        let toasts = gtk::column(0);
        Rc::new_cyclic(|me: &Weak<Window>| {
            let shown = me.clone();
            Window {
                me: me.clone(),
                window: gtk_app::window("Files", 940, 640).size(360, 300),
                split: gtk_app::split_view(&gtk::label(""), &gtk::label(""), (190.0, 215.0)).vexpand(),
                title,
                side: gtk::column(2).class("files-side"),
                path_bar: gtk::column(0).class("files-path"),
                tools: gtk_app::wrapping_row(6).class("files-bar"),
                trash_tools: gtk_app::wrapping_row(6).class("files-bar"),
                options: gtk_app::wrapping_row(6).class("files-bar"),
                search_bar: gtk::row(8).class("files-bar"),
                search: gtk::search_field("Search in this folder…").hexpand(),
                ask: gtk::column(0),
                asked: RefCell::default(),
                cells: Cells::new(),
                empty: gtk::label("").class("files-empty").wrapped().lines_centered().centered().pass_through(),
                about: gtk::label("").class("files-about").cut_off(),
                toasts: gtk_app::toasts(&toasts),
                work_bar: gtk::row(10).class("files-work"),
                work_text: gtk::label("").cut_off().hexpand(),
                meter: gtk::progress_bar().hexpand().valign(gtk::Align::Center),
                copy: button("Copy", "Ctrl+C"),
                cut: button("Cut", "Ctrl+X"),
                paste: button("Paste", "Ctrl+V"),
                rename: button("Rename", "F2"),
                open_with: button("Open with", "Choose the app"),
                trash: button("Trash", "Delete").class("ends"),
                new_folder: button("New folder", "Ctrl+Shift+N"),
                restore: button("Restore", "Put it back where it was"),
                delete: button("Delete forever", "Delete").class("ends"),
                empty_trash: button("Empty the trash", "Delete everything in it").class("ends"),
                place: RefCell::new(Place::Folder(home(""))),
                before: RefCell::default(),
                entries: RefCell::default(),
                looks: RefCell::default(),
                pictures: RefCell::default(),
                reader: Reader::new(move |small| {
                    if let Some(window) = shown.upgrade() {
                        window.show_picture(&small);
                    }
                }),
                pale: RefCell::default(),
                watched: RefCell::default(),
                listing: Cell::new(0),
                listing_soon: Cell::new(false),
                stop_search: RefCell::default(),
                find: RefCell::default(),
                clipboard: gtk_app::clipboard(),
                working: RefCell::default(),
                undo: RefCell::default(),
                drives: RefCell::default(),
                grid: Cell::new(saved.text("view") != "list"),
                hidden: Cell::new(saved.get("hidden") == Some(&Json::Bool(true))),
                sort: Cell::new(SORTS.iter().find(|(_, name)| *name == saved.text("sort")).map_or(Sort::Name, |(sort, _)| *sort)),
            }
        })
    }

    fn build(&self) {
        let sections = gtk::toggle_button("").tooltip("Places").never_focused();
        sections.set_button_icon("sidebar-show-symbolic");
        let head = |icon: &str, about: &str, call: fn(&Window)| {
            let button = gtk::icon_button(icon).tooltip(about).never_focused();
            self.on_click(&button, call);
            button
        };
        let bar = gtk_app::header_bar(&self.title);
        bar.at_start(&sections);
        bar.at_start(&head("go-previous-symbolic", "Back", Window::go_back));
        bar.at_end(&head("view-grid-symbolic", "How files are shown", |window| window.options.show(!window.options.is_visible())));
        bar.at_end(&head("system-search-symbolic", "Search (Ctrl+F)", |window| window.show_search(!window.search_bar.is_visible())));

        for (button, call) in [
            (&self.new_folder, Window::ask_new_folder as fn(&Window)),
            (&self.copy, |window| window.take(false)),
            (&self.cut, |window| window.take(true)),
            (&self.paste, Window::paste),
            (&self.rename, Window::ask_name),
            (&self.open_with, Window::ask_app),
            (&self.trash, Window::to_trash),
        ] {
            self.on_click(button, call);
            let _ = self.tools.clone().wrap(button);
        }
        for (button, call) in [
            (&self.restore, Window::put_back as fn(&Window)),
            (&self.delete, |window| window.ask_delete(false)),
            (&self.empty_trash, |window| window.ask_delete(true)),
        ] {
            self.on_click(button, call);
            let _ = self.trash_tools.clone().wrap(button);
        }

        let names: Vec<String> = SORTS.iter().map(|(_, name)| name.to_string()).collect();
        let sort = gtk::choice(&names, SORTS.iter().position(|(sort, _)| *sort == self.sort.get()).unwrap_or(0)).hexpand();
        sort.on("notify::selected", self.handler(|window, values| {
            window.sort.set(SORTS[values[0].object().chosen().min(SORTS.len() - 1)].0);
            window.keep_settings();
            window.list();
        }));
        let hidden = gtk::toggle_button("Hidden files").hexpand().never_focused().tooltip("Ctrl+H");
        hidden.turn(self.hidden.get());
        hidden.on("toggled", self.handler(|window, values| {
            window.hidden.set(values[0].object().is_on());
            window.keep_settings();
            window.list();
        }));
        let list = gtk::toggle_button("As a list").hexpand().never_focused();
        list.turn(!self.grid.get());
        list.on("toggled", self.handler(|window, values| {
            window.grid.set(!values[0].object().is_on());
            window.keep_settings();
            window.make_cells();
        }));
        let all = gtk::button("Select all").hexpand().never_focused().tooltip("Ctrl+A");
        self.on_click(&all, |window| window.cells.choose_all(window.chosen().len() < window.entries.borrow().len()));
        let another = gtk::button("New window").hexpand().never_focused().tooltip("Ctrl+N");
        self.on_click(&another, Window::open_another);
        let _ = self.options.clone().wrap(&sort).wrap(&list).wrap(&hidden).wrap(&all).wrap(&another);
        self.options.show(false);

        self.search.on("search-changed", self.handler(|window, _| window.search_now()));
        let _ = self.search_bar.clone().with(&self.search);
        self.search_bar.show(false);

        let stop = gtk::button("Stop").class("ends").never_focused();
        self.on_click(&stop, |window| {
            if let Some(work) = &*window.working.borrow() {
                work.stop.store(true, Ordering::Relaxed);
            }
        });
        let _ = self.work_bar.clone().with(&gtk::column(4).hexpand().with(&self.work_text).with(&self.meter)).with(&stop);
        self.work_bar.show(false);

        self.cells.chosen.on("selection-changed", self.handler(|window, _| window.show_choice()));
        self.cells.view.on("activate", self.handler(|window, values| window.open_at(values[1].uint() as usize)));
        self.make_cells();
        let inside = gtk::overlay(&gtk::scroller(&self.cells.view, false).hexpand().vexpand());
        inside.add_overlay(&self.empty);
        let content = gtk::column(0).class("files").with(&self.path_bar).with(&self.search_bar).with(&self.options).with(&self.tools);
        let content = content.with(&self.trash_tools).with(&self.ask).with(&inside.vexpand()).with(&self.work_bar).with(&self.about);
        self.toasts.set_toast_child(&content);

        let side = gtk::scroller(&self.side, false).class("sidebar-pane");
        self.split.set_parts(&side, &self.toasts);
        self.split.ties("show-sidebar", &sections, "active", true);
        self.split.ties("collapsed", &sections, "visible", false);
        self.window.while_window("max-width: 740sp", &self.split, "collapsed", true);
        self.window.set_content(&gtk_app::below_bar(&bar, &self.split));
        self.window.fills_upright_screen();

        self.clipboard.on("changed", self.handler(|window, _| {
            window.read_cut();
            window.show_choice();
        }));
        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| me.upgrade().is_some_and(|window| window.pressed(values[1].uint(), values[3].flags())));
        self.window.add_controller(keys);
        self.look_for_drives();
        self.every(2000, |window| {
            if window.window.is_active() {
                window.look_for_drives();
            }
        });
    }

    fn keep_settings(&self) {
        let sort = SORTS.iter().find(|(sort, _)| *sort == self.sort.get()).map_or("Name", |(_, name)| name);
        let view = if self.grid.get() { "grid" } else { "list" };
        let _ = std::fs::write(settings_file(), object([("view", view.into()), ("sort", sort.into()), ("hidden", self.hidden.get().into())]).to_string());
    }

    /// Returns whether it was one of our shortcuts.
    fn pressed(&self, key: u32, held: u32) -> bool {
        const SHIFT: u32 = 1;
        const CONTROL: u32 = 4;
        const ALT: u32 = 8;
        let (shift, control, alt) = (held & SHIFT != 0, held & CONTROL != 0, held & ALT != 0);
        if key == 0xff1b {
            if self.asked.borrow().is_some() {
                self.end_question();
            } else if self.search_bar.is_visible() {
                self.show_search(false);
            } else {
                self.cells.choose_all(false);
            }
            return true;
        }
        if control && key == u32::from('f') {
            self.show_search(true);
            return true;
        }
        // Letters and Delete are for the text then.
        if self.window.is_typing() {
            return false;
        }
        let in_trash = *self.place.borrow() == Place::Trash;
        match key {
            0xffff if in_trash => self.ask_delete(false),
            0xffff => self.to_trash(),
            0xffbf => self.ask_name(),
            0xffc2 => self.list(),
            0xff08 => self.go_up(),
            0xff51 if alt => self.go_back(),
            0xff52 if alt => self.go_up(),
            _ if !control => return false,
            _ => match char::from_u32(key).map(|key| key.to_ascii_lowercase()) {
                Some('c') => self.take(false),
                Some('x') => self.take(true),
                Some('v') => self.paste(),
                Some('z') => self.take_back(),
                Some('n') if shift => self.ask_new_folder(),
                Some('n') => self.open_another(),
                Some('h') => {
                    self.hidden.set(!self.hidden.get());
                    self.keep_settings();
                    self.list();
                }
                _ => return false,
            },
        }
        true
    }

    // ---- Going somewhere

    fn go(&self, place: Place) {
        let old = self.place.borrow().clone();
        if old == place {
            return self.list();
        }
        // Every letter of a search makes another place, and nobody goes back to those.
        if !matches!(old, Place::Found(..)) {
            self.before.borrow_mut().push(old);
        }
        self.show_place(place);
    }

    fn go_to(&self, folder: &Path) {
        self.go(Place::Folder(folder.to_path_buf()));
    }

    fn go_back(&self) {
        let before = self.before.borrow_mut().pop();
        if let Some(place) = before {
            self.show_place(place);
        }
    }

    fn go_up(&self) {
        let place = self.place.borrow().clone();
        match place {
            Place::Folder(folder) => {
                if let Some(up) = folder.parent() {
                    self.find.replace(vec![folder.clone()]);
                    self.go_to(up);
                }
            }
            Place::Found(folder, _) => self.go_to(&folder),
            Place::Trash => self.go_to(&home("")),
        }
    }

    fn show_place(&self, place: Place) {
        self.end_question();
        if !matches!(place, Place::Found(..)) && self.search_bar.is_visible() {
            self.search_bar.show(false);
            self.search.clear_typed();
        }
        let me = self.me.clone();
        let watch = |folder: &Path| {
            gtk_app::watch_folder(folder, move || {
                if let Some(window) = me.upgrade() {
                    window.list_soon();
                }
            })
        };
        self.watched.replace(match &place {
            Place::Folder(folder) => watch(folder),
            Place::Trash => watch(&home(".local/share/Trash/files")),
            Place::Found(..) => None,
        });
        let old = self.place.replace(place.clone());
        // Another place begins empty and at its top.
        if old != place {
            self.show_entries(Vec::new());
            self.empty.set_text("");
        }
        let in_trash = place == Place::Trash;
        self.tools.show(!in_trash);
        self.trash_tools.show(in_trash);
        let name = match &place {
            Place::Folder(folder) if *folder == home("") => "Home".into(),
            Place::Folder(folder) => files::name_of(folder),
            Place::Trash => "Trash".into(),
            Place::Found(..) => "Search".into(),
        };
        self.title.set_text(&name);
        self.window.set_title(&format!("{name} — Files"));
        self.show_path(&place);
        self.show_side();
        self.list();
    }

    /// The folders on the way here, as buttons
    fn show_path(&self, place: &Place) {
        let mut row = gtk::row(4);
        let folder = match place {
            Place::Folder(folder) | Place::Found(folder, _) => folder.clone(),
            Place::Trash => {
                let text = "What is here can be put back until it is deleted forever.";
                self.swap(&self.path_bar, &row.with(&gtk::label(text).class("dim-label").wrapped().left()));
                return;
            }
        };
        let own = home("");
        let own: PathBuf = own.components().collect();
        let mut steps: Vec<PathBuf> = folder.ancestors().map(Path::to_path_buf).collect();
        if folder.starts_with(&own) {
            steps.retain(|step| step.starts_with(&own));
        } else if folder.starts_with("/run/media") {
            // /run/media/user/name of the drive
            steps.retain(|step| step.components().count() > 4);
        }
        let left_out = steps.len().saturating_sub(4);
        steps.truncate(4);
        if left_out > 0 {
            steps.push(steps[3].parent().unwrap_or(Path::new("/")).to_path_buf());
        }
        let last = steps.len() - 1;
        for (at, step) in steps.into_iter().rev().enumerate() {
            let name = if at == 0 && left_out > 0 {
                "…".into()
            } else if step == own {
                "Home".into()
            } else {
                files::name_of(&step)
            };
            let button = gtk::button_with(&gtk::label(&name).cut_off()).never_focused();
            if at < last {
                self.on_click(&button, move |window| window.go_to(&step));
                row = row.with(&button).with(&gtk::label("›").class("dim-label"));
            } else {
                self.on_click(&button, move |window| window.go_to(&step));
                row = row.with(&button.class("suggested-action"));
            }
        }
        self.swap(&self.path_bar, &row);
    }

    /// Puts something into a column in place of what was there.
    fn swap(&self, column: &Object, new: &Object) {
        column.empty_box();
        let _ = column.clone().with(new);
    }

    // ---- The side

    fn look_for_drives(&self) {
        let mark = files::drives_mark();
        if *self.drives.borrow() != mark {
            self.drives.replace(mark);
            self.show_side();
        }
    }

    fn show_side(&self) {
        // The drives are looked up in the background, and everything is shown at once.
        self.work(files::drives, |window, drives| {
            window.side.empty_box();
            let here = window.place.borrow().clone();
            let add = |icon: &str, name: &str, place: Option<Place>, call: Box<dyn Fn(&Window)>| {
                let row = gtk::row(10).with(&gtk::icon_or(icon, 20, "")).with(&gtk::label(name).cut_off().hexpand());
                let button = gtk::button_with(&row).class("flat").hexpand().never_focused();
                button.set_class("here", place.is_some_and(|place| place == here));
                window.on_click(&button, move |window| {
                    if window.split.is_drawer() {
                        window.split.show_drawer(false);
                    }
                    call(window);
                });
                button
            };
            for (name, icon, folder) in files::places() {
                let place = Place::Folder(folder);
                let button = add(icon, &name, Some(place.clone()), Box::new(move |window| window.go(place.clone())));
                let _ = window.side.clone().with(&button);
            }
            let trash = add("user-trash", "Trash", Some(Place::Trash), Box::new(|window| window.go(Place::Trash)));
            let _ = window.side.clone().with(&trash);
            if !drives.is_empty() {
                let _ = window.side.clone().with(&gtk::label("Drives").class("part").left());
            }
            for drive in drives {
                let place = drive.place.clone().map(Place::Folder);
                let open = drive.clone();
                let button = add("drive-removable-media", &drive.name, place, Box::new(move |window| window.open_drive(&open)));
                let row = gtk::row(4).with(&button);
                let row = if drive.place.is_some() {
                    let eject = gtk::icon_button("media-eject-symbolic").tooltip("Eject").never_focused();
                    window.on_click(&eject, move |window| window.eject(&drive));
                    row.with(&eject)
                } else {
                    row
                };
                let _ = window.side.clone().with(&row);
            }
        });
    }

    fn open_drive(&self, drive: &files::Drive) {
        if let Some(place) = &drive.place {
            return self.go_to(place);
        }
        let device = drive.device.clone();
        self.work(move || files::mount(&device), |window, folder| match folder {
            Ok(folder) => window.go_to(&folder),
            Err(error) => window.toasts.add_toast(&error),
        });
    }

    fn eject(&self, drive: &files::Drive) {
        if self.is_working() {
            return;
        }
        // It could not go while it is watched.
        let is_here = drive.place.as_ref().is_some_and(|top| matches!(&*self.place.borrow(), Place::Folder(here) | Place::Found(here, _) if here.starts_with(top)));
        if is_here {
            self.go_to(&home(""));
        }
        let (device, name) = (drive.device.clone(), drive.name.clone());
        self.toasts.add_toast(&format!("Writing the last files to {name}…"));
        self.work(move || files::eject(&device), move |window, done| match done {
            Ok(()) => window.toasts.add_toast(&format!("You can take {name} out now.")),
            Err(error) => window.toasts.add_toast(&error),
        });
    }

    // ---- What is in the folder

    fn list_soon(&self) {
        // A copy changes the folder many times a second.
        if !self.listing_soon.replace(true) {
            self.later(400, |window| {
                window.listing_soon.set(false);
                window.list();
            });
        }
    }

    fn list(&self) {
        let number = self.listing.get().wrapping_add(1);
        self.listing.set(number);
        self.stop_search.borrow().store(true, Ordering::Relaxed);
        let (place, hidden, sort) = (self.place.borrow().clone(), self.hidden.get(), self.sort.get());
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_search.replace(stop.clone());
        if matches!(place, Place::Found(..)) {
            self.empty.set_text("Searching…");
        }
        let listed = move || match place {
            Place::Folder(folder) => files::list(&folder, hidden, sort),
            Place::Trash => Ok(files::trash()),
            Place::Found(folder, words) => {
                let mut found = files::search(&folder, &words, hidden, MOST_FOUND, &stop);
                files::sort(&mut found, sort);
                Ok(found)
            }
        };
        self.work(listed, move |window, listed| {
            if window.listing.get() != number {
                return;
            }
            let none = match (&listed, &*window.place.borrow()) {
                (Err(error), _) => format!("This folder cannot be shown: {error}."),
                (_, Place::Folder(_)) => "Nothing is in here yet.".into(),
                (_, Place::Trash) => "The trash is empty.".into(),
                (_, Place::Found(..)) => "Nothing was found.".into(),
            };
            let entries = listed.unwrap_or_default();
            window.empty.set_text(if entries.is_empty() { &none } else { "" });
            window.show_entries(entries);
            let find = window.find.take();
            if !find.is_empty() {
                window.choose(&find);
            }
            window.show_choice();
        });
    }

    /// Only what is different is made anew, so that nothing jumps.
    fn show_entries(&self, new: Vec<Entry>) {
        let chosen: HashSet<PathBuf> = self.chosen().into_iter().map(|entry| entry.path).collect();
        let old = self.entries.borrow().clone();
        let start = old.iter().zip(&new).take_while(|(old, new)| old == new).count();
        let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(old, new)| old == new).count();
        let (away, names) = (old.len() - start - end, new[start..new.len() - end].iter().map(|entry| entry.name.clone()).collect::<Vec<_>>());
        // GTK asks for the new ones while the list changes.
        self.entries.replace(new);
        if away + names.len() == 0 {
            return;
        }
        self.cells.change(start, away, &names);
        let again: Vec<usize> = (start..start + names.len()).filter(|at| chosen.contains(&self.entries.borrow()[*at].path)).collect();
        again.into_iter().for_each(|at| self.cells.choose(at, false));
    }

    fn make_cells(&self) {
        self.looks.borrow_mut().clear();
        let me = self.me.clone();
        let grid = self.grid.get();
        self.cells.make(if grid { 12 } else { 1 }, move |now, cell| {
            let Some(window) = me.upgrade() else { return };
            match now {
                Use::New => window.new_cell(cell, grid),
                Use::Shown => window.fill_cell(cell, grid),
                Use::Hidden => {
                    if let Some(look) = window.looks.borrow_mut().get_mut(&cell.id()) {
                        window.reader.forget(&look.path);
                        look.path = PathBuf::new();
                    }
                }
                Use::Gone => drop(window.looks.borrow_mut().remove(&cell.id())),
            }
        });
    }

    fn new_cell(&self, cell: &Spot, grid: bool) {
        let image = gtk_app::image(if grid { 72 } else { 32 });
        let (name, more) = (gtk::label(""), gtk::label("").class("more"));
        let whole = if grid {
            let name = name.clone().anywhere().lines_centered().lines_at_most(2).at_most(13);
            gtk::column(6).class("cell").size(112, 128).with(&image).with(&name)
        } else {
            let words = gtk::column(0).hexpand().valign(gtk::Align::Center).with(&name.clone().cut_off()).with(&more.clone().cut_off());
            gtk::row(12).class("line").with(&image).with(&words)
        };
        // A finger opens with one tap. A mouse chooses with one click and opens with two, which GTK does.
        let tap = gtk::click_gesture();
        let at = cell.finder();
        tap.on("released", self.handler(move |window, values| {
            let gesture = values[0].object();
            if gesture.is_finger() && let Some(at) = at() {
                gesture.claim();
                window.tapped(at);
            }
        }));
        whole.add_controller(tap);
        let hold = gtk::long_press_gesture();
        hold.only_fingers();
        let at = cell.finder();
        hold.on("pressed", self.handler(move |window, values| {
            if let Some(at) = at() {
                values[0].object().claim();
                window.turn_choice(at);
            }
        }));
        whole.add_controller(hold);
        let right = gtk::right_click_gesture();
        let at = cell.finder();
        right.on("pressed", self.handler(move |window, _| {
            if let Some(at) = at().filter(|at| !window.cells.is_chosen(*at)) {
                window.cells.choose(at, true);
            }
        }));
        whole.add_controller(right);
        cell.set_child(&whole);
        self.looks.borrow_mut().insert(cell.id(), Look { whole, image, name, more, path: PathBuf::new() });
    }

    fn fill_cell(&self, cell: &Spot, grid: bool) {
        let entries = self.entries.borrow();
        let Some(entry) = cell.position().and_then(|at| entries.get(at)) else { return };
        let mut looks = self.looks.borrow_mut();
        let Some(look) = looks.get_mut(&cell.id()) else { return };
        look.path = entry.path.clone();
        look.name.set_text(&entry.name);
        look.whole.set_class("cut", self.pale.borrow().contains(&entry.path));
        look.whole.set_tooltip(&entry.name);
        if !grid {
            let size = if entry.folder { "Folder".into() } else { files::size_text(entry.size) };
            let folder = entry.from.as_deref().or(matches!(*self.place.borrow(), Place::Found(..)).then_some(&entry.path)).and_then(Path::parent);
            let place = folder.map(|folder| format!("  ·  in {}", files::name_of(folder))).unwrap_or_default();
            look.more.set_text(&format!("{size}  ·  {}{place}", entry.changed_text()));
        }
        match self.pictures.borrow().get(&entry.path).filter(|(changed, _)| *changed == entry.changed) {
            Some((_, picture)) => look.image.set_small_picture(picture),
            None => {
                look.image.set_file_icon(&entry.name, entry.folder);
                if entry.is_picture() {
                    self.reader.want(entry);
                }
            }
        }
    }

    fn show_picture(&self, small: &Small) {
        let Some(texture) = gtk::texture_from_pixels(small.width, small.height, &small.pixels) else { return };
        for look in self.looks.borrow().values().filter(|look| look.path == small.path) {
            look.image.set_small_picture(&texture);
        }
        let mut pictures = self.pictures.borrow_mut();
        if pictures.len() >= MOST_PICTURES {
            pictures.clear();
        }
        pictures.insert(small.path.clone(), (small.changed, texture));
    }

    // ---- Choosing and opening

    fn chosen(&self) -> Vec<Entry> {
        let entries = self.entries.borrow();
        self.cells.all_chosen().into_iter().filter_map(|at| entries.get(at).cloned()).collect()
    }

    fn chosen_paths(&self) -> Vec<PathBuf> {
        self.chosen().into_iter().map(|entry| entry.path).collect()
    }

    fn choose(&self, paths: &[PathBuf]) {
        let all: Vec<usize> = self.entries.borrow().iter().enumerate().filter(|(_, entry)| paths.contains(&entry.path)).map(|(at, _)| at).collect();
        if let Some(first) = all.first() {
            self.cells.choose_all(false);
            all.iter().for_each(|at| self.cells.choose(*at, false));
            self.cells.go_to(*first);
        }
    }

    fn turn_choice(&self, at: usize) {
        if self.cells.is_chosen(at) { self.cells.unchoose(at) } else { self.cells.choose(at, false) }
    }

    fn tapped(&self, at: usize) {
        // Once something is chosen, a tap chooses more.
        if self.cells.all_chosen().is_empty() { self.open_at(at) } else { self.turn_choice(at) }
    }

    fn open_at(&self, at: usize) {
        let Some(entry) = self.entries.borrow().get(at).cloned() else { return };
        if *self.place.borrow() == Place::Trash {
            self.cells.choose(at, true);
            self.toasts.add_toast("Restore it first, then it can be opened.");
        } else if entry.folder {
            self.go_to(&entry.path);
        } else if gtk_app::apps_for(&entry.name).is_empty() {
            self.toasts.add_toast(&format!("No app here opens {}.", entry.name));
        } else {
            gtk_app::open_address(&files::address(&entry.path));
        }
    }

    fn show_choice(&self) {
        let chosen = self.chosen();
        let (some, one) = (!chosen.is_empty(), chosen.len() == 1);
        for button in [&self.copy, &self.cut, &self.trash, &self.restore, &self.delete] {
            button.enable(some);
        }
        let in_folder = matches!(*self.place.borrow(), Place::Folder(_));
        self.rename.enable(one);
        self.open_with.enable(one && (!chosen[0].folder || !in_folder));
        self.new_folder.enable(in_folder);
        self.paste.enable(in_folder && self.clipboard.holds(files::CLIPBOARD));
        self.empty_trash.enable(!self.entries.borrow().is_empty());

        let size = || files::size_text(chosen.iter().map(|entry| entry.size).sum());
        let text = match &chosen[..] {
            [] => {
                let all = many(self.entries.borrow().len());
                let folder = if let Place::Folder(folder) = &*self.place.borrow() { files::free_room(folder) } else { None };
                folder.map_or(all.clone(), |room| format!("{all}  ·  {} free", files::size_text(room)))
            }
            [entry] if entry.folder => format!("{}  ·  Folder  ·  {}", entry.name, entry.changed_text()),
            [entry] => format!("{}  ·  {}  ·  {}  ·  {}", entry.name, size(), gtk_app::kind_of_file(&entry.name), entry.changed_text()),
            several if several.iter().any(|entry| entry.folder) => format!("{} selected", several.len()),
            several => format!("{} selected  ·  {}", several.len(), size()),
        };
        self.about.set_text(&text);
    }

    // ---- Search

    fn show_search(&self, show: bool) {
        if show {
            if *self.place.borrow() == Place::Trash {
                return;
            }
            self.search_bar.show(true);
            self.search.focus();
            return;
        }
        self.search.clear_typed();
        self.search_bar.show(false);
        let folder = if let Place::Found(folder, _) = &*self.place.borrow() { Some(folder.clone()) } else { None };
        if let Some(folder) = folder {
            self.before.borrow_mut().pop_if(|before| *before == Place::Folder(folder.clone()));
            self.show_place(Place::Folder(folder));
        }
        self.cells.view.focus();
    }

    fn search_now(&self) {
        let words = self.search.typed().trim().to_string();
        let place = self.place.borrow().clone();
        let folder = match place {
            Place::Folder(folder) if !words.is_empty() => folder,
            Place::Found(folder, before) if before != words => folder,
            _ => return,
        };
        if words.is_empty() {
            self.before.borrow_mut().pop_if(|before| *before == Place::Folder(folder.clone()));
            self.place.replace(Place::Folder(folder.clone()));
            return self.show_place(Place::Folder(folder));
        }
        self.go(Place::Found(folder, words));
    }

    // ---- Questions

    /// Asks something above the files. Each answer is a button.
    fn question(&self, text: &str, field: Option<&Object>, answers: Vec<(String, &str, Box<dyn Fn(&Window)>)>) {
        let row = gtk_app::wrapping_row(8).class("files-ask").wrap(&gtk::label(text).wrapped().left().hexpand());
        let mut row = if let Some(field) = field { row.wrap(field) } else { row };
        for (name, class, call) in answers {
            let button = gtk::button(&name).class(class).hexpand();
            self.on_click(&button, move |window| {
                window.end_question();
                call(window);
            });
            row = row.wrap(&button);
        }
        let cancel = gtk::button("Cancel").hexpand();
        self.on_click(&cancel, Window::end_question);
        let row = row.wrap(&cancel);
        self.swap(&self.ask, &row);
        self.asked.replace(Some(row));
    }

    fn end_question(&self) {
        if self.asked.take().is_some() {
            self.ask.empty_box();
            self.cells.view.focus();
        }
    }

    /// Asks for a name, and goes on with it when it is a good one.
    fn question_name(&self, text: &str, name: &str, chosen: usize, button: &str, call: impl Fn(&Window, &str) -> Result<(), String> + 'static) {
        let field = gtk::text_field("Name").hexpand();
        field.type_in(name);
        let typed = field.clone();
        let call = Rc::new(move |window: &Window| {
            // The question stays when the name is not possible.
            if let Err(error) = call(window, typed.typed().trim()) {
                window.toasts.add_toast(&error);
            } else {
                window.end_question();
            }
        });
        let row = gtk_app::wrapping_row(8).class("files-ask").wrap(&gtk::label(text).wrapped().left()).wrap(&field);
        let done = gtk::button(button).class("suggested-action").hexpand();
        let now = call.clone();
        self.on_click(&done, move |window| now(window));
        field.on("activate", self.handler(move |window, _| call(window)));
        let cancel = gtk::button("Cancel").hexpand();
        self.on_click(&cancel, Window::end_question);
        let row = row.wrap(&done).wrap(&cancel);
        self.swap(&self.ask, &row);
        self.asked.replace(Some(row));
        field.focus();
        field.select_first(chosen);
    }

    fn ask_new_folder(&self) {
        let Place::Folder(folder) = self.place.borrow().clone() else { return };
        let name = files::name_of(&files::free_name(&folder.join("New folder")));
        let letters = name.chars().count();
        self.question_name("Name of the new folder", &name, letters, "Create", move |window, name| {
            let made = files::make_folder(&folder, name)?;
            window.undo.replace(vec![Undo::Made(made.clone())]);
            window.find.replace(vec![made]);
            window.list();
            Ok(())
        });
    }

    fn ask_name(&self) {
        let chosen = self.chosen();
        let [entry] = &chosen[..] else { return };
        if *self.place.borrow() == Place::Trash {
            return;
        }
        let stem = if entry.folder { entry.name.len() } else { files::stem_length(&entry.name) };
        let (letters, path) = (entry.name[..stem].chars().count(), entry.path.clone());
        self.question_name("New name", &entry.name, letters, "Rename", move |window, name| {
            let now = files::rename(&path, name)?;
            if now != path {
                window.undo.replace(vec![Undo::Moved(now.clone(), path.clone())]);
            }
            window.find.replace(vec![now]);
            window.list();
            Ok(())
        });
    }

    fn ask_app(&self) {
        let chosen = self.chosen();
        let [entry] = &chosen[..] else { return };
        let mut answers: Vec<(String, &str, Box<dyn Fn(&Window)>)> = Vec::new();
        if let (Place::Found(..), Some(folder)) = (&*self.place.borrow(), entry.path.parent()) {
            let (folder, path) = (folder.to_path_buf(), entry.path.clone());
            answers.push(("Show in its folder".into(), "suggested-action", Box::new(move |window| {
                window.find.replace(vec![path.clone()]);
                window.go_to(&folder);
            })));
        }
        if !entry.folder {
            for (name, app) in gtk_app::apps_for(&entry.name) {
                let (address, shown) = (files::address(&entry.path), name.clone());
                answers.push((name, "app", Box::new(move |window| {
                    if !gtk_app::open_with(&app, std::slice::from_ref(&address)) {
                        window.toasts.add_toast(&format!("{shown} could not be started."));
                    }
                })));
            }
        }
        let text = if answers.is_empty() { "No app here opens this." } else { "Open with" };
        self.question(text, None, answers);
    }

    fn ask_delete(&self, all: bool) {
        let chosen = if all { self.entries.borrow().clone() } else { self.chosen() };
        if chosen.is_empty() || *self.place.borrow() != Place::Trash {
            return;
        }
        let what = if let [entry] = &chosen[..] { entry.name.clone() } else { many(chosen.len()) };
        let paths: Vec<PathBuf> = chosen.into_iter().map(|entry| entry.path).collect();
        let delete = move |window: &Window| {
            let paths = paths.clone();
            window.run("Deleting…", move |_| files::delete_forever(&paths), |window, outcome| {
                window.toasts.add_toast(&format!("Deleted {}", many(outcome.done)));
            });
        };
        self.question(&format!("Delete {what} forever? Nobody can bring this back."), None, vec![("Delete forever".into(), "destructive-action", Box::new(delete))]);
    }

    // ---- Work

    fn is_working(&self) -> bool {
        let working = self.working.borrow().is_some();
        if working {
            self.toasts.add_toast("Something is still being copied, moved or deleted. Please wait for it.");
        }
        working
    }

    /// Does something with files in the background, and shows how far it is.
    fn run(&self, text: &str, job: impl FnOnce(&Work) -> Outcome + Send + 'static, done: impl FnOnce(&Window, &Outcome) + 'static) {
        if self.is_working() {
            return;
        }
        let work = Arc::new(Work::default());
        self.working.replace(Some(work.clone()));
        app::set_busy(true);
        let text = text.to_string();
        // Most of it is done at once, and needs no bar.
        let (me, shown, mut waited) = (self.me.clone(), work.clone(), 0);
        gtk::every(200, move || {
            let Some(window) = me.upgrade().filter(|window| window.working.borrow().as_ref().is_some_and(|now| Arc::ptr_eq(now, &shown))) else { return false };
            waited += 1;
            if waited >= 2 {
                let (all, done) = (shown.all.load(Ordering::Relaxed), shown.done.load(Ordering::Relaxed));
                let far = if all > 0 { format!("  ·  {} of {}", files::size_text(done.min(all)), files::size_text(all)) } else { String::new() };
                let now = shown.now();
                let last = if all > 0 && done >= all { "Finishing…" } else { &now };
                window.work_text.set_text(&format!("{text} {last}{far}"));
                window.meter.set_meter(if all > 0 { done as f64 / all as f64 } else { 0.0 }.min(1.0));
                window.work_bar.show(true);
            }
            true
        });
        self.work(move || job(&work), |window, mut outcome| {
            window.working.replace(None);
            window.work_bar.show(false);
            if !outcome.undo.is_empty() {
                window.undo.replace(std::mem::take(&mut outcome.undo));
            }
            if outcome.done > 0 {
                done(window, &outcome);
            }
            if let Some(error) = outcome.errors.first() {
                let more = if outcome.errors.len() > 1 { format!(" (and {} more)", outcome.errors.len() - 1) } else { String::new() };
                window.toasts.add_toast(&format!("{error}{more}"));
            }
            window.list();
            app::set_busy(false);
        });
    }

    fn told(&self, text: &str) {
        let me = self.me.clone();
        self.toasts.add_toast_with(text, "Undo", move || {
            if let Some(window) = me.upgrade() {
                window.take_back();
            }
        });
    }

    fn take_back(&self) {
        if self.undo.borrow().is_empty() || self.is_working() {
            return;
        }
        let steps = self.undo.take();
        self.run("Undoing…", move |_| files::undo(steps), |window, _| window.toasts.add_toast("Undone"));
    }

    fn to_trash(&self) {
        let paths = self.chosen_paths();
        if paths.is_empty() || *self.place.borrow() == Place::Trash {
            return;
        }
        self.run("Moving to the trash…", move |_| files::trash_all(&paths), |window, outcome| {
            window.told(&format!("Moved {} to the trash", many(outcome.done)));
        });
    }

    fn put_back(&self) {
        let paths = self.chosen_paths();
        if !paths.is_empty() {
            self.run("Restoring…", move |_| files::restore_all(&paths), |window, outcome| {
                window.toasts.add_toast(&format!("Put {} back", many(outcome.done)));
            });
        }
    }

    /// Copies or cuts what is chosen.
    fn take(&self, cut: bool) {
        let paths = self.chosen_paths();
        if paths.is_empty() || *self.place.borrow() == Place::Trash {
            return;
        }
        let addresses: String = paths.iter().map(|path| files::address(path) + "\r\n").collect();
        let names = paths.iter().map(|path| path.to_string_lossy()).collect::<Vec<_>>().join("\n");
        self.clipboard.hold(&[(files::CLIPBOARD, &files::clipboard_text(&paths, cut)), ("text/uri-list", &addresses), ("text/plain;charset=utf-8", &names)]);
        self.show_pale(if cut { paths.iter().cloned().collect() } else { HashSet::new() });
        self.toasts.add_toast(&format!("{} {}. Paste where you want {}.", if cut { "Cut" } else { "Copied" }, many(paths.len()), if paths.len() == 1 { "it" } else { "them" }));
        self.cells.choose_all(false);
        self.show_choice();
    }

    fn show_pale(&self, pale: HashSet<PathBuf>) {
        self.looks.borrow().values().for_each(|look| look.whole.set_class("cut", pale.contains(&look.path)));
        self.pale.replace(pale);
    }

    /// Something else is in the clipboard.
    fn read_cut(&self) {
        if !self.clipboard.holds(files::CLIPBOARD) && !self.pale.borrow().is_empty() {
            self.show_pale(HashSet::new());
        }
    }

    fn paste(&self) {
        let Place::Folder(folder) = self.place.borrow().clone() else { return };
        if !self.clipboard.holds(files::CLIPBOARD) || self.is_working() {
            return;
        }
        let read = || ashlar_native::output(5, &["wl-paste", "--no-newline", "--type", files::CLIPBOARD]).1;
        self.work(read, move |window, text| {
            let Some((paths, cut)) = files::from_clipboard(&text) else { return };
            let clashes = files::clashes(&paths, &folder);
            let bring = |clash: Clash| -> Box<dyn Fn(&Window)> {
                let (paths, folder) = (paths.clone(), folder.clone());
                Box::new(move |window| window.bring(paths.clone(), folder.clone(), cut, clash))
            };
            let text = match &clashes[..] {
                [] => return bring(Clash::KeepBoth)(window),
                [name] => format!("{name} is here already."),
                several => format!("{} of these names are here already.", several.len()),
            };
            let answers = vec![
                ("Keep both".to_string(), "suggested-action", bring(Clash::KeepBoth)),
                ("Replace".into(), "ends", bring(Clash::Replace)),
                ("Skip".into(), "skip", bring(Clash::Skip)),
            ];
            window.question(&text, None, answers);
        });
    }

    fn bring(&self, paths: Vec<PathBuf>, folder: PathBuf, cut: bool, clash: Clash) {
        let job = move |work: &Work| files::bring_all(&paths, &folder, cut, clash, work);
        self.run(if cut { "Moving" } else { "Copying" }, job, move |window, outcome| {
            if cut {
                // They are not where the clipboard says anymore.
                window.clipboard.hold(&[]);
                window.show_pale(HashSet::new());
            }
            let place = |step: &Undo| match step {
                Undo::Moved(now, _) | Undo::Made(now) => Some(now.clone()),
                Undo::Trashed(_) => None,
            };
            window.find.replace(window.undo.borrow().iter().filter_map(place).collect());
            window.told(&format!("{} {}", if cut { "Moved" } else { "Copied" }, many(outcome.done)));
        });
    }

    fn open_another(&self) {
        let folder = if let Place::Folder(folder) | Place::Found(folder, _) = &*self.place.borrow() { folder.clone() } else { home("") };
        ashlar_native::spawn(&["/usr/local/bin/ashlar-files", "--new", &folder.to_string_lossy()]);
    }

    /// What the program was started with, now or again
    fn asked(&self, words: &[String]) {
        match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["--search", words, ..] => {
                self.go_to(&home(""));
                self.search_bar.show(true);
                self.search.type_in(words);
            }
            ["--show", path, ..] => {
                let path = Path::new(path);
                self.find.replace(vec![path.to_path_buf()]);
                self.go_to(path.parent().unwrap_or(path));
            }
            [path, ..] if !path.is_empty() => self.open(Path::new(path)),
            _ => {}
        }
    }

    /// Shows this folder, or the one with this file in it.
    fn open(&self, path: &Path) {
        if path.is_dir() {
            self.go_to(path);
        } else if let Some(folder) = path.parent().filter(|folder| folder.is_dir()) {
            self.find.replace(vec![path.to_path_buf()]);
            self.go_to(folder);
        } else {
            self.toasts.add_toast(&format!("{} is not there.", files::name_of(path)));
        }
    }
}

pub fn run(words: &[String], listener: Option<UnixListener>) {
    let files = Window::new();
    files.build();
    files.show_place(Place::Folder(home("")));
    files.asked(words);
    files.before.borrow_mut().clear();
    app::ends_with(&files.window);
    if let Some(listener) = listener {
        let shown = files.clone();
        app::when_asked(listener, move |words| {
            app::show(&shown.window);
            shown.asked(&words);
            app::bring_forward(ID);
        });
    }
    files.window.present();
    files.cells.view.focus();
    gtk::run_main_loop();
}
