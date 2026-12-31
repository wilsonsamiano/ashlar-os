//! The clipboard history (Super+V): what was copied, and the favorites. A tap puts it into the app in front. What there is
//! and how it is kept is in the library, clipboard.rs.

use crate::gtk::{self, Align, Fit, Layer, Object, Screen, Style, app};
use ashlar_native::clipboard::{self, Kind, Shown, Store};
use ashlar_native::{files, settings, spawn};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::{Rc, Weak};

const WIDTH: i32 = 540;
const LIST_HEIGHT: i32 = 500;
/// More would take a while to draw, and nobody looks through them. The search looks at all.
const MOST: usize = 60;
const ESCAPE: u32 = 0xff1b;
const UP: u32 = 0xff52;
const DOWN: u32 = 0xff54;
const DELETE: u32 = 0xffff;

pub struct ClipboardScreen {
    me: Weak<ClipboardScreen>,
    window: Object,
    field: Object,
    list: Object,
    scroller: Object,
    /// The two lists to choose from
    tabs: [Object; 2],
    clear: Object,
    says: Object,
    favorites: Cell<bool>,
    /// What was typed for the rows that are shown
    typed: RefCell<String>,
    all: RefCell<Rc<Vec<Shown>>>,
    /// Which of them are shown, and their rows
    rows: RefCell<Vec<(usize, Object)>>,
    /// "Nothing yet"
    empty: RefCell<Option<Object>>,
    selected: Cell<usize>,
    /// Clear was tapped once.
    sure: Cell<bool>,
    /// Tells when another computer sent something
    watches: RefCell<Vec<Object>>,
    on_closed: Box<dyn Fn()>,
}

thread_local!(static STYLE: Style = {
    let style = Style::new(600);
    style.load(concat!(include_str!("search.css"), include_str!("clipboard.css")));
    style
});

impl Screen for ClipboardScreen {
    fn me(&self) -> &Weak<ClipboardScreen> {
        &self.me
    }
}

/// Keeps what is copied, for as long as the shell runs.
pub fn listen() {
    std::thread::spawn(|| {
        loop {
            clipboard::listen(&Store::own(), &clipboard::tell_others);
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
    });
}

impl ClipboardScreen {
    pub fn open(on_closed: impl Fn() + 'static) -> Rc<ClipboardScreen> {
        STYLE.with(|_| ());
        let list = gtk::column(4);
        let tab = |text: &str| gtk::button(text).class("clip-key");
        let screen = Rc::new_cyclic(|me| ClipboardScreen {
            me: me.clone(),
            // The desktop blurs what is behind every "ashlar-flyout", and lets it rise.
            window: gtk::screen_window("Ashlar Clipboard", "ashlar-flyout-clipboard", Layer::Overlay).above_taskbar().class("search-win"),
            field: gtk::search_field("Search what you copied…").class("search-input"),
            scroller: gtk::list_scroller(&list, LIST_HEIGHT),
            list,
            tabs: [tab("Recent"), tab("★ Favorites")],
            clear: gtk::button("Clear").class("clip-key").class("ends"),
            says: gtk::label("").class("search-hint").left().wrapped(),
            favorites: Cell::new(false),
            typed: RefCell::default(),
            all: RefCell::default(),
            rows: RefCell::default(),
            empty: RefCell::default(),
            selected: Cell::new(0),
            sure: Cell::new(false),
            watches: RefCell::default(),
            on_closed: Box::new(on_closed),
        });
        screen.build();
        screen.load();
        screen.window.present();
        let _ = Store::own().prepare();
        for favorites in [false, true] {
            let again = screen.handler(|screen, _| screen.load());
            screen.watches.borrow_mut().extend(app::watch_folder(&Store::own().folder(favorites), move || {
                again(&[]);
            }));
        }
        screen.later(1, |screen| screen.field.focus());
        screen
    }

    fn build(&self) {
        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| {
            let Some(screen) = me.upgrade() else { return false };
            match values[1].uint() {
                ESCAPE => (screen.on_closed)(),
                UP => screen.select(-1),
                DOWN => screen.select(1),
                DELETE if screen.field.typed().is_empty() => {
                    let selected = screen.rows.borrow().get(screen.selected.get()).map(|(at, _)| *at);
                    if let Some(at) = selected {
                        screen.delete(at);
                    }
                }
                _ => return false,
            }
            true
        });
        self.window.add_controller(keys);

        let outside = gtk::column(0);
        let tap = gtk::click_gesture();
        tap.on("released", self.handler(|screen, _| (screen.on_closed)()));
        outside.add_controller(tap);

        self.field.on("search-changed", self.handler(|screen, _| screen.fill()));
        self.field.on("activate", self.handler(|screen, _| {
            // Enter may come before the search for the last letters.
            if *screen.typed.borrow() != screen.field.typed() {
                screen.fill();
            }
            screen.take_selected();
        }));
        for (favorites, tab) in self.tabs.iter().enumerate() {
            self.on_click(tab, move |screen| {
                screen.favorites.set(favorites == 1);
                screen.load();
                screen.field.focus();
            });
        }
        self.on_click(&self.clear, |screen| {
            if !screen.sure.replace(true) {
                screen.clear.set_button_text("Clear All?");
                return screen.later(4000, |screen| screen.calm());
            }
            Store::own().clear();
            clipboard::tell_others();
            screen.calm();
            screen.load();
        });
        let top = gtk::row(8).with(&self.tabs[0]).with(&self.tabs[1]).with(&gtk::row(0).hexpand()).with(&self.clear);
        let card = gtk::column(10).class("search-card").size(WIDTH, -1).halign(Align::Center).valign(Align::Center);
        let card = card.with(&top).with(&self.field).with(&self.scroller).with(&self.says);
        let whole = gtk::overlay(&outside);
        whole.add_overlay(&card);
        self.window.set_child(&whole);
        self.calm();
    }

    /// The question about clearing is over.
    fn calm(&self) {
        self.sure.set(false);
        self.clear.set_button_text("Clear");
        let on = settings::load().flag(clipboard::ON, true);
        self.says.set_text(if on { "Tap to paste  •  ★ keeps it for good  •  Del removes it" } else { "Switched off in Settings → Security & PIN. Nothing new is kept." });
    }

    /// Reads the list again. Whoever has moved to a row stays near it.
    fn load(&self) {
        let favorites = self.favorites.get();
        self.work(
            move || Store::own().all(favorites).into_iter().map(|clip| clip.show()).collect::<Vec<_>>(),
            move |screen, all| {
                if screen.favorites.get() == favorites {
                    let selected = screen.selected.get();
                    screen.all.replace(Rc::new(all));
                    screen.fill();
                    let last = screen.rows.borrow().len().saturating_sub(1);
                    screen.mark(selected.min(last));
                }
            },
        );
        self.tabs[0].set_class("clip-on", !favorites);
        self.tabs[1].set_class("clip-on", favorites);
        self.clear.show(!favorites);
    }

    fn fill(&self) {
        for row in self.rows.take().into_iter().map(|(_, row)| row).chain(self.empty.take()) {
            self.list.take_out(&row);
        }
        let (all, typed) = (self.all.borrow().clone(), self.field.typed());
        let rows = all.iter().enumerate().filter(|(_, shown)| shown.fits(&typed)).take(MOST).map(|(at, shown)| {
            let row = self.row(at, shown);
            self.list.clone().with(&row);
            (at, row)
        });
        self.rows.replace(rows.collect());
        if self.rows.borrow().is_empty() {
            let text = match (typed.trim().is_empty(), self.favorites.get()) {
                (false, _) => "Nothing you copied has this in it.",
                (_, true) => "No favorites yet. Tap the star next to something you copied to keep it here for good.",
                _ => "Nothing yet. What you copy appears here: texts, pictures and files.",
            };
            let text = gtk::label(text).class("clip-empty").wrapped();
            self.list.clone().with(&text);
            self.empty.replace(Some(text));
        }
        self.typed.replace(typed);
        self.mark(0);
    }

    fn row(&self, at: usize, shown: &Shown) -> Object {
        let about = gtk::label(&shown.about).class("search-row-sub").cut_off().at_most(30);
        // Without the last two a long line without spaces makes the card as wide as the screen.
        let title = gtk::label(&shown.title).class("search-row-title").left().wrapped().lines_at_most(2).anywhere().at_most(30);
        let words = gtk::column(2).hexpand().valign(Align::Center);
        let content = match shown.clip.kind {
            Kind::Text => gtk::row(12).with(&words.with(&title).with(&about)),
            Kind::Files => {
                // A picture among the files says more than its name.
                let files = shown.clip.files();
                let first = files.first().filter(|path| files::name_of(path).rsplit('.').next().is_some_and(is_picture));
                let icon = first.map_or_else(|| gtk::icon_or("text-x-generic-symbolic", 26, "▤"), |path| self.small(path, 44));
                gtk::row(12).with(&icon).with(&words.with(&title).with(&about))
            }
            Kind::Picture => gtk::row(12).with(&self.small(&shown.clip.path, 84)).with(&words.with(&about)),
        };
        let main = gtk::button_with(&content).class("search-row").hexpand();
        self.on_click(&main, move |screen| screen.take(at));
        let star = gtk::button(if shown.clip.favorite { "★" } else { "☆" }).class("clip-key").class("clip-small").valign(Align::Center);
        star.set_class("clip-star", shown.clip.favorite);
        star.set_tooltip(if shown.clip.favorite { "No longer a favorite" } else { "Keep it as a favorite" });
        self.on_click(&star, move |screen| screen.favor(at));
        let delete = gtk::button("✕").class("clip-key").class("clip-small").class("ends").valign(Align::Center).tooltip("Delete");
        self.on_click(&delete, move |screen| screen.delete(at));
        gtk::row(6).class("clip-row").with(&main).with(&star).with(&delete)
    }

    /// A small picture, which is read while the list is there already
    fn small(&self, path: &Path, height: i32) -> Object {
        let picture = gtk::picture_empty(Fit::Contain).size(height * 3 / 2, height).halign(Align::Start);
        let (path, place) = (path.to_path_buf(), picture.clone());
        self.work(
            move || {
                let read = app::read_picture(&path, height * 3 / 2)?;
                // It has three bytes for each point, and a texture four.
                let pixels: Vec<u8> = read.pixels.as_chunks::<3>().0.iter().flat_map(|&[red, green, blue]| [red, green, blue, 255]).collect();
                Some((read.width, read.height, pixels))
            },
            move |_, read| {
                if let Some(texture) = read.and_then(|(width, height, pixels)| gtk::texture_from_pixels(width, height, &pixels)) {
                    place.set_picture(&texture);
                }
            },
        );
        picture
    }

    fn mark(&self, selected: usize) {
        self.selected.set(selected);
        for (i, (_, row)) in self.rows.borrow().iter().enumerate() {
            row.set_class("clip-sel", i == selected);
        }
    }

    fn select(&self, by: isize) {
        let count = self.rows.borrow().len();
        if count > 0 {
            self.mark((self.selected.get() as isize + by).rem_euclid(count as isize) as usize);
            self.rows.borrow()[self.selected.get()].1.scroll_into_view();
        }
    }

    fn take_selected(&self) {
        let selected = self.rows.borrow().get(self.selected.get()).map(|(at, _)| *at);
        if let Some(at) = selected {
            self.take(at);
        }
    }

    /// Puts it into the clipboard, and into the app in front.
    fn take(&self, at: usize) {
        let all = self.all.borrow().clone();
        let Some(Shown { clip, .. }) = all.get(at) else { return };
        match clip.kind {
            Kind::Text => app::copy(&clip.text(u64::MAX)),
            Kind::Files => {
                let paths: Vec<_> = clip.files().into_iter().filter(|path| path.exists()).collect();
                if paths.is_empty() {
                    return self.says.set_text("These files are not on this computer.");
                }
                let addresses: String = paths.iter().map(|path| files::address(path) + "\r\n").collect();
                let names = paths.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join("\n");
                app::clipboard().hold(&[(files::CLIPBOARD, &files::clipboard_text(&paths, false)), ("text/uri-list", &addresses), ("text/plain;charset=utf-8", &names)]);
            }
            Kind::Picture => {
                spawn(&["sh", "-c", "exec wl-copy --type \"$1\" < \"$2\"", "sh", clip.mime(), &clip.path.display().to_string()]);
            }
        }
        std::thread::spawn(clipboard::paste);
        (self.on_closed)();
    }

    fn favor(&self, at: usize) {
        let all = self.all.borrow().clone();
        let Some(clip) = all.get(at).map(|shown| shown.clip.clone()) else { return };
        // Files are copied, which can take a while.
        self.work(move || Store::own().favor(&clip, !clip.favorite), |screen, done| screen.show_change(done));
    }

    fn delete(&self, at: usize) {
        let all = self.all.borrow().clone();
        if let Some(shown) = all.get(at) {
            self.show_change(Store::own().delete(&shown.clip));
        }
    }

    fn show_change(&self, done: Result<(), String>) {
        match done {
            Ok(()) => {
                clipboard::tell_others();
                self.load();
            }
            Err(why) => self.says.set_text(&why),
        }
    }
}

fn is_picture(end: &str) -> bool {
    ["png", "jpg", "jpeg", "webp", "gif", "bmp", "svg"].contains(&end.to_lowercase().as_str())
}

impl Drop for ClipboardScreen {
    fn drop(&mut self) {
        self.window.destroy();
    }
}
