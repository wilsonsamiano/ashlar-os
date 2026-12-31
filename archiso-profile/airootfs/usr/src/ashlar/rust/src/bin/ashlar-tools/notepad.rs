//! The window of Notepad. Each file has a window, and a program, of its own.

use crate::app;
use crate::gtk::app::{pick_file, pick_place};
use crate::gtk::{self, Object, Screen, Style};
use ashlar_native::home;
use ashlar_native::json::{Json, object};
use ashlar_native::notes::{self, Opened};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::SystemTime;

const ID: &str = "com.ashlar.Notepad";
const LETTERS: std::ops::RangeInclusive<i32> = 11..=40;

/// What to do once the text is saved, or need not be
#[derive(Clone, Copy, PartialEq)]
enum Then {
    Stay,
    Close,
    New,
    Open,
}

struct Window {
    me: Weak<Window>,
    window: RefCell<Option<Object>>,
    title: Object,
    paper: Object,
    text: Object,
    path: RefCell<Option<PathBuf>>,
    style: Cell<notes::Style>,
    changed: Cell<Option<SystemTime>>,
    /// The question above the text, and what its buttons do
    ask: Object,
    ask_text: Object,
    ask_yes: Object,
    ask_no: Object,
    asked: Cell<Option<(Question, Then)>>,
    find_bar: Object,
    find_field: Object,
    count: Object,
    /// Whether the words are counted again soon
    counting: Cell<bool>,
    letters: Cell<i32>,
    size: Style,
    toasts: Object,
    may_close: Cell<bool>,
}

#[derive(Clone, Copy, PartialEq)]
enum Question {
    Save,
    /// Another program has changed the file.
    Overwrite,
}

impl Screen for Window {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

fn settings_file() -> PathBuf {
    home(".local/share/ashlar-notepad.json")
}

impl Window {
    fn new() -> Rc<Window> {
        let saved = std::fs::read_to_string(settings_file()).ok().and_then(|text| Json::parse(&text)).unwrap_or(Json::Null);
        let paper = gtk::text_view().editable(18).class("paper").hexpand().vexpand();
        Rc::new_cyclic(|me| Window {
            me: me.clone(),
            window: RefCell::default(),
            title: gtk::label("").class("title").cut_off(),
            text: paper.text_buffer(),
            path: RefCell::default(),
            style: Cell::default(),
            changed: Cell::new(None),
            ask: gtk::app::wrapping_row(8).class("notes-ask"),
            ask_text: gtk::label("").wrapped().left().hexpand(),
            ask_yes: gtk::button("").class("suggested-action"),
            ask_no: gtk::button(""),
            asked: Cell::new(None),
            find_bar: gtk::row(8).class("notes-bar"),
            find_field: gtk::search_field("Find…").hexpand(),
            count: gtk::label("").class("notes-count").left().cut_off(),
            counting: Cell::new(false),
            letters: Cell::new((saved.number("letters").unwrap_or(17.0) as i32).clamp(*LETTERS.start(), *LETTERS.end())),
            size: Style::new(811),
            toasts: gtk::app::toasts(&gtk::column(0).class("notes-page").with(&gtk::column_scroller(&paper).vexpand())),
            paper,
            may_close: Cell::new(false),
        })
    }

    fn build(&self) -> Object {
        let button = |text: &str, about: &str, call: fn(&Window)| {
            let button = gtk::button(text).hexpand().never_focused().tooltip(about);
            self.on_click(&button, call);
            button
        };
        let tools = gtk::app::wrapping_row(6).class("notes-bar");
        let tools = tools.wrap(&button("New", "Ctrl+N", |window| window.leave_text(Then::New)));
        let tools = tools.wrap(&button("Open", "Ctrl+O", |window| window.leave_text(Then::Open)));
        let tools = tools.wrap(&button("Save", "Ctrl+S", |window| window.save(Then::Stay)));
        let tools = tools.wrap(&button("Save as", "Ctrl+Shift+S", |window| window.save_as(Then::Stay)));
        let tools = tools.wrap(&button("Undo", "Ctrl+Z", |window| window.text.undo()));
        let tools = tools.wrap(&button("Redo", "Ctrl+Shift+Z", |window| window.text.redo()));
        let tools = tools.wrap(&button("Find", "Ctrl+F", |window| window.show_find(!window.find_bar.is_visible())));
        let tools = tools.wrap(&button("A−", "Smaller letters", |window| window.resize(-1)));
        let tools = tools.wrap(&button("A+", "Larger letters", |window| window.resize(1)));

        let cancel = gtk::button("Cancel");
        self.on_click(&cancel, |window| window.answer(None));
        self.on_click(&self.ask_yes, |window| window.answer(Some(true)));
        self.on_click(&self.ask_no, |window| window.answer(Some(false)));
        let _ = self.ask.clone().wrap(&self.ask_text).wrap(&self.ask_yes).wrap(&self.ask_no).wrap(&cancel);
        self.ask.show(false);

        let (back, on, close) = (gtk::button("▲").never_focused(), gtk::button("▼").never_focused(), gtk::button("✕").class("ends").never_focused());
        self.on_click(&back, |window| window.find(true, false));
        self.on_click(&on, |window| window.find(false, false));
        self.on_click(&close, |window| window.show_find(false));
        self.find_field.on("search-changed", self.handler(|window, _| window.find(false, true)));
        self.find_field.on("activate", self.handler(|window, _| window.find(false, false)));
        let _ = self.find_bar.clone().with(&self.find_field).with(&back).with(&on).with(&close);
        self.find_bar.show(false);

        self.text.on("changed", self.handler(|window, _| {
            if !window.counting.replace(true) {
                window.later(300, Window::count_words);
            }
        }));
        self.text.on("modified-changed", self.handler(|window, _| window.show_title()));
        self.resize(0);
        self.count_words();
        self.show_title();
        gtk::column(0).with(&tools).with(&self.ask).with(&self.find_bar).with(&self.toasts.clone().vexpand()).with(&self.count)
    }

    fn listen(&self, window: &Object) {
        self.window.replace(Some(window.clone()));
        let me = self.me.clone();
        window.on("close-request", move |_| {
            // True keeps it open.
            me.upgrade().is_some_and(|window| {
                if window.may_close.get() || !window.text.is_modified() {
                    return false;
                }
                window.leave_text(Then::Close);
                true
            })
        });
        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| me.upgrade().is_some_and(|window| window.pressed(values[1].uint())));
        window.add_controller(keys);
    }

    /// Returns whether it was one of our shortcuts.
    fn pressed(&self, key: u32) -> bool {
        const SHIFT: u32 = 1;
        const CONTROL: u32 = 4;
        let held = gtk::modifiers();
        if key == 0xff1b && self.find_bar.is_visible() {
            self.show_find(false);
            return true;
        }
        if held & CONTROL == 0 {
            return false;
        }
        match char::from_u32(key).map(|key| key.to_ascii_lowercase()) {
            Some('n') => self.leave_text(Then::New),
            Some('o') => self.leave_text(Then::Open),
            Some('s') if held & SHIFT != 0 => self.save_as(Then::Stay),
            Some('s') => self.save(Then::Stay),
            Some('f') => self.show_find(true),
            Some('+' | '=') => self.resize(1),
            Some('-') => self.resize(-1),
            _ => return false,
        }
        true
    }

    // ---- What is shown

    fn show_title(&self) {
        let path = self.path.borrow();
        let name = path.as_ref().and_then(|path| path.file_name()).map_or_else(|| "Untitled".into(), |name| name.to_string_lossy().into_owned());
        let title = format!("{}{name} — Notepad", if self.text.is_modified() { "• " } else { "" });
        self.title.set_text(&title);
        if let Some(window) = &*self.window.borrow() {
            window.set_title(&title);
        }
    }

    fn count_words(&self) {
        self.counting.set(false);
        self.count.set_text(&notes::count(&self.text.whole_text()));
    }

    fn resize(&self, by: i32) {
        self.letters.set((self.letters.get() + by).clamp(*LETTERS.start(), *LETTERS.end()));
        self.size.load(&format!(".paper {{ font-size: {}px; }}", self.letters.get()));
        if by != 0 {
            let _ = std::fs::write(settings_file(), object([("letters", f64::from(self.letters.get()).into())]).to_string());
        }
    }

    fn show_find(&self, show: bool) {
        self.find_bar.show(show);
        if show { self.find_field.focus() } else { self.paper.focus() }
    }

    /// `typing`: the words are still being typed, so what is found now stays when it fits.
    fn find(&self, back: bool, typing: bool) {
        let (from, to) = self.text.selection();
        let words = self.find_field.typed();
        match notes::find(&self.text.whole_text(), &words, if back || typing { from } else { to }, back) {
            Some(found) => self.paper.select_text(found),
            None if !words.is_empty() && !typing => self.toasts.add_toast("Not found"),
            None => {}
        }
    }

    // ---- Files

    fn ask(&self, question: Question, then: Then) {
        let (text, yes, no) = match question {
            Question::Save => ("Save your changes first?", "Save", "Don't save"),
            Question::Overwrite => ("Another program has changed this file since you opened it.", "Save mine anyway", "Save as…"),
        };
        self.ask_text.set_text(text);
        self.ask_yes.set_button_text(yes);
        self.ask_no.set_button_text(no);
        self.asked.set(Some((question, then)));
        self.ask.show(true);
    }

    fn answer(&self, yes: Option<bool>) {
        self.ask.show(false);
        let (Some((question, then)), Some(yes)) = (self.asked.take(), yes) else { return };
        match (question, yes) {
            (Question::Save, true) => self.save(then),
            (Question::Save, false) => self.go_on(then),
            (Question::Overwrite, true) => drop(self.write(then)),
            (Question::Overwrite, false) => self.save_as(then),
        }
    }

    /// For whatever takes the text away: asks first when it is not saved.
    fn leave_text(&self, then: Then) {
        if self.text.is_modified() { self.ask(Question::Save, then) } else { self.go_on(then) }
    }

    fn go_on(&self, then: Then) {
        match then {
            Then::Stay => {}
            Then::Close => {
                self.may_close.set(true);
                if let Some(window) = &*self.window.borrow() {
                    app::close(window);
                }
            }
            Then::New => self.show_file(None, Opened { text: String::new(), style: notes::Style::default(), changed: None }),
            Then::Open => {
                let me = self.me.clone();
                if let Some(window) = &*self.window.borrow() {
                    pick_file(window, "Open", move |path| {
                        if let Some(window) = me.upgrade() {
                            window.open(&path);
                        }
                    });
                }
            }
        }
    }

    fn show_file(&self, path: Option<PathBuf>, opened: Opened) {
        self.path.replace(path);
        self.style.set(opened.style);
        self.changed.set(opened.changed);
        self.text.begin_text(&opened.text);
        self.show_title();
        self.paper.focus();
    }

    fn open(&self, path: &Path) {
        match notes::open(path) {
            Ok(opened) => self.show_file(Some(path.to_path_buf()), opened),
            Err(error) => self.toasts.add_toast(&format!("Could not open this: {error}.")),
        }
    }

    fn save(&self, then: Then) {
        let path = self.path.borrow().clone();
        match path {
            None => self.save_as(then),
            Some(path) if self.changed.get().is_some() && notes::changed(&path).is_some_and(|now| Some(now) != self.changed.get()) => {
                self.ask(Question::Overwrite, then);
            }
            Some(_) => drop(self.write(then)),
        }
    }

    fn save_as(&self, then: Then) {
        let name = self.path.borrow().as_ref().and_then(|path| Some(path.file_name()?.to_string_lossy().into_owned()));
        let name = name.unwrap_or_else(|| notes::name_for(&self.text.whole_text()));
        let me = self.me.clone();
        if let Some(window) = &*self.window.borrow() {
            pick_place(window, "Save as", &name, move |path| {
                if let Some(window) = me.upgrade() {
                    let before = window.path.replace(Some(notes::with_ending(path)));
                    if !window.write(then) {
                        window.path.replace(before);
                        window.show_title();
                    }
                }
            });
        }
    }

    fn write(&self, then: Then) -> bool {
        let Some(path) = self.path.borrow().clone() else { return false };
        if let Err(error) = notes::save(&path, &self.text.whole_text(), self.style.get()) {
            self.toasts.add_toast(&format!("Not saved: {error}."));
            return false;
        }
        self.changed.set(notes::changed(&path));
        self.text.set_modified(false);
        self.show_title();
        if then == Then::Stay {
            self.toasts.add_toast("Saved");
        }
        self.go_on(then);
        true
    }
}

pub fn run(file: Option<&str>) -> Result<(), String> {
    crate::begin(ID)?;
    let notepad = Window::new();
    let content = notepad.build();
    let window = crate::window(&notepad.title, "Notepad", (820, 600), (&[], &[]), &content);
    notepad.listen(&window);
    app::ends_with(&window);
    if let Some(file) = file {
        let path = std::path::absolute(file).unwrap_or_else(|_| file.into());
        if path.exists() {
            notepad.open(&path);
        } else {
            // `ashlar-tools notepad new.txt` begins it.
            notepad.path.replace(Some(path));
        }
    }
    notepad.show_title();
    window.present();
    notepad.paper.focus();
    gtk::run_main_loop();
    Ok(())
}
