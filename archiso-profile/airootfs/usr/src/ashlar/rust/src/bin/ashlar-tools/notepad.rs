//! The window of Notepad: one window with a tab for each text. Nothing has to be saved to be there the next time: what
//! was written is kept a moment later (`Keeper` in ../../notes.rs). A file of the user's own is only changed by Save.

use crate::app;
use crate::gtk::app::{menu_popover, pick_file, pick_place};
use crate::gtk::{self, Object, Screen, Style};
use ashlar_native::json::{Json, object};
use ashlar_native::notes::{self, Keeper, Kept, Opened};
use ashlar_native::{clock, home};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::SystemTime;

const ID: &str = "com.ashlar.Notepad";
const LETTERS: std::ops::RangeInclusive<i32> = 11..=40;
/// How long after the last letter everything is kept
const KEEP_MS: u32 = 700;
const MOST_RECENT: usize = 8;

/// One text
struct Tab {
    id: u64,
    page: Object,
    paper: Object,
    text: Object,
    button: Object,
    name: Object,
    path: RefCell<Option<PathBuf>>,
    style: Cell<notes::Style>,
    changed: Cell<Option<SystemTime>>,
    /// Written since it was kept the last time
    fresh: Cell<bool>,
}

impl Tab {
    fn name(&self) -> String {
        let path = self.path.borrow();
        let name = path.as_ref().and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned());
        name.unwrap_or_else(|| notes::tab_name(&self.text.whole_text()))
    }

    /// Nothing that anybody would miss
    fn is_blank(&self) -> bool {
        self.path.borrow().is_none() && self.text.whole_text().trim().is_empty()
    }

    fn kept(&self) -> Kept {
        Kept {
            id: self.id,
            path: self.path.borrow().clone(),
            draft: self.text.is_modified().then(|| self.text.whole_text()),
            style: self.style.get(),
            changed: self.changed.get(),
            cursor: self.text.selection().1,
        }
    }
}

struct Window {
    me: Weak<Window>,
    window: RefCell<Option<Object>>,
    title: Object,
    stack: Object,
    tabs_row: Object,
    tabs: RefCell<Vec<Rc<Tab>>>,
    shown: Cell<usize>,
    next_id: Cell<u64>,
    /// The question above the text, and which tab it is about
    ask: Object,
    asked: RefCell<Weak<Tab>>,
    find_bar: Object,
    find_field: Object,
    with_field: Object,
    count: Object,
    menu: Object,
    /// Whether everything is kept, and the words are counted again soon
    planned: Cell<bool>,
    letters: Cell<i32>,
    wrapped: Cell<bool>,
    same_width: Cell<bool>,
    recent: RefCell<Vec<String>>,
    size: Style,
    toasts: Object,
    keeper: Keeper,
    /// The tabs from the last time are opened right now.
    begins: Cell<bool>,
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
        let recent = saved.get("recent").map(Json::list).unwrap_or_default();
        let recent = recent.iter().filter_map(|path| if let Json::Text(path) = path { Some(path.clone()) } else { None }).collect();
        let stack = gtk::stack(0).hexpand().vexpand();
        Rc::new_cyclic(|me| Window {
            me: me.clone(),
            window: RefCell::default(),
            title: gtk::label("").class("title").cut_off(),
            menu: menu_popover(&stack),
            toasts: gtk::app::toasts(&stack),
            stack,
            tabs_row: gtk::row(6),
            tabs: RefCell::default(),
            shown: Cell::new(0),
            next_id: Cell::new(1),
            ask: gtk::app::wrapping_row(8).class("notes-ask"),
            asked: RefCell::default(),
            find_bar: gtk::app::wrapping_row(8).class("notes-bar"),
            find_field: gtk::search_field("Find…").hexpand(),
            with_field: gtk::text_field("Replace with…").hexpand(),
            count: gtk::label("").class("notes-count").left().cut_off(),
            planned: Cell::new(false),
            letters: Cell::new((saved.number("letters").unwrap_or(17.0) as i32).clamp(*LETTERS.start(), *LETTERS.end())),
            wrapped: Cell::new(saved.flag("wrapped", true)),
            same_width: Cell::new(saved.flag("same_width", false)),
            recent: RefCell::new(recent),
            size: Style::new(811),
            keeper: Keeper::new(home(".local/share/ashlar-notepad")),
            begins: Cell::new(true),
        })
    }

    fn build(&self) -> Object {
        let add = gtk::icon_button("tab-new-symbolic").class("notes-add").tooltip("New note (Ctrl+N)").never_focused();
        self.on_click(&add, Window::new_tab);
        let tabs = gtk::row(6).class("notes-tabs").with(&gtk::row_scroller(&self.tabs_row).hexpand()).with(&add);

        let button = |text: &str, about: &str, call: fn(&Window)| {
            let button = gtk::button(text).hexpand().never_focused().tooltip(about);
            self.on_click(&button, call);
            button
        };
        let more = gtk::icon_button("open-menu-symbolic").hexpand().never_focused().tooltip("More");
        self.on_click(&more, Window::open_menu);
        let tools = gtk::app::wrapping_row(6)
            .class("notes-bar")
            .wrap(&button("Open", "Ctrl+O", Window::ask_file))
            .wrap(&button("Save", "Ctrl+S", Window::save))
            .wrap(&button("Undo", "Ctrl+Z", |window| window.with_text(Object::undo)))
            .wrap(&button("Redo", "Ctrl+Shift+Z", |window| window.with_text(Object::redo)))
            .wrap(&button("☑ List", "Lines to tick off (Ctrl+L)", Window::tick))
            .wrap(&button("Find", "Ctrl+F", |window| window.show_find(!window.find_bar.is_visible())))
            .wrap(&button("A−", "Smaller letters (Ctrl+−)", |window| window.resize(-1)))
            .wrap(&button("A+", "Larger letters (Ctrl++)", |window| window.resize(1)))
            .wrap(&more);

        let (mine, another, cancel) = (gtk::button("Save Mine Anyway").class("suggested-action"), gtk::button("Save As…"), gtk::button("Cancel"));
        self.on_click(&mine, |window| {
            if let Some(tab) = window.answered() {
                window.write(&tab);
            }
        });
        self.on_click(&another, |window| {
            if let Some(tab) = window.answered() {
                window.save_as(&tab);
            }
        });
        self.on_click(&cancel, |window| drop(window.answered()));
        let words = gtk::label("Another program has changed this file since you opened it.").wrapped().left().hexpand();
        let _ = self.ask.clone().wrap(&words).wrap(&mine).wrap(&another).wrap(&cancel);
        self.ask.show(false);

        let (back, on, close) = (gtk::button("▲").never_focused(), gtk::button("▼").never_focused(), gtk::button("✕").class("ends").never_focused());
        let (one, all) = (gtk::button("Replace").never_focused(), gtk::button("All").never_focused().tooltip("Replace all"));
        self.on_click(&back, |window| window.find(true, false));
        self.on_click(&on, |window| window.find(false, false));
        self.on_click(&close, |window| window.show_find(false));
        self.on_click(&one, Window::replace);
        self.on_click(&all, Window::replace_all);
        self.find_field.on("search-changed", self.handler(|window, _| window.find(false, true)));
        self.find_field.on("activate", self.handler(|window, _| window.find(false, false)));
        self.with_field.on("activate", self.handler(|window, _| window.replace()));
        let (first, second) = (gtk::row(8).hexpand(), gtk::row(8).hexpand());
        let first = first.with(&self.find_field).with(&back).with(&on);
        let second = second.with(&self.with_field).with(&one).with(&all).with(&close);
        let _ = self.find_bar.clone().wrap(&first).wrap(&second);
        self.find_bar.show(false);

        self.resize(0);
        gtk::column(0).with(&tabs).with(&tools).with(&self.ask).with(&self.find_bar).with(&self.toasts.clone().vexpand()).with(&self.count)
    }

    fn listen(&self, window: &Object) {
        self.window.replace(Some(window.clone()));
        let me = self.me.clone();
        let this = window.clone();
        window.on("close-request", move |_| {
            // Nothing is asked: all of it is there again the next time.
            let kept = me.upgrade().is_none_or(|window| window.keep());
            if kept {
                app::close(&this);
            }
            true
        });
        window.on("notify::is-active", self.handler(|window, _| {
            window.keep();
        }));
        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| me.upgrade().is_some_and(|window| window.pressed(values[1].uint())));
        window.add_controller(gtk::first(keys));
        gtk::app::drop_files(window, {
            let me = self.me.clone();
            move |files, _| {
                if let Some(window) = me.upgrade() {
                    files.iter().for_each(|file| window.open(file));
                }
            }
        });
    }

    /// Returns whether it was one of our shortcuts.
    fn pressed(&self, key: u32) -> bool {
        const SHIFT: u32 = 1;
        const CONTROL: u32 = 4;
        const ALT: u32 = 8;
        const F5: u32 = 0xffc2;
        const TAB: u32 = 0xff09;
        const SHIFT_TAB: u32 = 0xfe20;
        let held = gtk::modifiers();
        if key == 0xff1b && self.find_bar.is_visible() {
            self.show_find(false);
            return true;
        }
        if key == F5 {
            self.write_time();
            return true;
        }
        let (count, shown) = (self.tabs.borrow().len().max(1), self.shown.get());
        let letter = char::from_u32(key).map(|key| key.to_ascii_lowercase());
        if held & ALT != 0 && let Some(number @ '1'..='9') = letter {
            self.show_tab(number as usize - '1' as usize);
            return true;
        }
        if held & CONTROL == 0 {
            return false;
        }
        match letter {
            _ if key == SHIFT_TAB => self.show_tab((shown + count - 1) % count),
            _ if key == TAB => self.show_tab((shown + 1) % count),
            Some('n' | 't') => self.new_tab(),
            Some('w') => self.close_tab(shown),
            Some('o') => self.ask_file(),
            Some('s') if held & SHIFT != 0 => self.with_tab(Window::save_as),
            Some('s') => self.save(),
            Some('f' | 'h') => self.show_find(true),
            Some('l') => self.tick(),
            Some('+' | '=') => self.resize(1),
            Some('-') => self.resize(-1),
            _ => return false,
        }
        true
    }

    // ---- Tabs

    fn tab(&self) -> Option<Rc<Tab>> {
        self.tabs.borrow().get(self.shown.get()).cloned()
    }

    fn with_tab(&self, call: impl FnOnce(&Window, &Rc<Tab>)) {
        if let Some(tab) = self.tab() {
            call(self, &tab);
        }
    }

    fn with_text(&self, call: impl FnOnce(&Object)) {
        self.with_tab(|_, tab| call(&tab.text));
    }

    fn place(&self, tab: &Weak<Tab>) -> Option<usize> {
        let tab = tab.upgrade()?;
        self.tabs.borrow().iter().position(|other| Rc::ptr_eq(other, &tab))
    }

    /// A tab with this text. `fresh`: it is not the same as in its file, or has none.
    fn add_tab(&self, id: u64, path: Option<PathBuf>, opened: &Opened, fresh: bool, at: usize) -> Rc<Tab> {
        let paper = gtk::text_view().editable(18).class("paper").hexpand().vexpand();
        paper.writes_like(self.wrapped.get(), self.same_width.get());
        let page = gtk::scroller(&paper, !self.wrapped.get()).hexpand().vexpand();
        let name = gtk::label("").cut_off().at_most(24);
        let show = gtk::button_with(&name).never_focused();
        let close = gtk::icon_button("window-close-symbolic").class("notes-close").class("ends").tooltip("Close (Ctrl+W)").never_focused();
        let button = gtk::row(0).class("notes-tab").with(&show).with(&close);
        let tab = Rc::new(Tab {
            id,
            text: paper.text_buffer(),
            page,
            paper,
            button,
            name,
            path: RefCell::new(path),
            style: Cell::new(opened.style),
            changed: Cell::new(opened.changed),
            fresh: Cell::new(false),
        });
        self.next_id.set(self.next_id.get().max(id + 1));
        tab.text.begin_text(&opened.text);
        tab.text.set_modified(fresh);
        let this = Rc::downgrade(&tab);
        self.on_click(&show, move |window| {
            if let Some(at) = window.place(&this) {
                window.show_tab(at);
            }
        });
        let this = Rc::downgrade(&tab);
        self.on_click(&close, move |window| {
            if let Some(at) = window.place(&this) {
                window.close_tab(at);
            }
        });
        let this = Rc::downgrade(&tab);
        tab.text.on("changed", self.handler(move |window, _| {
            if let Some(tab) = this.upgrade() {
                tab.fresh.set(true);
            }
            window.plan();
        }));
        tab.text.on("modified-changed", self.handler(|window, _| {
            window.show_names();
            window.plan();
        }));
        self.stack.add_page(&tab.page);
        let at = at.min(self.tabs.borrow().len());
        self.tabs.borrow_mut().insert(at, tab.clone());
        self.line_up();
        tab
    }

    /// Puts the buttons of the tabs in the order of the tabs.
    fn line_up(&self) {
        self.tabs_row.empty_box();
        for tab in self.tabs.borrow().iter() {
            let _ = self.tabs_row.clone().with(&tab.button);
        }
    }

    fn new_tab(&self) {
        // One that is still empty is as good as a new one.
        let blank = self.tabs.borrow().iter().position(|tab| tab.is_blank());
        let at = blank.unwrap_or_else(|| {
            self.add_tab(self.next_id.get(), None, &Opened { text: String::new(), style: notes::Style::default(), changed: None }, false, usize::MAX);
            self.tabs.borrow().len() - 1
        });
        self.show_tab(at);
    }

    fn show_tab(&self, at: usize) {
        let tabs = self.tabs.borrow().clone();
        let Some(tab) = tabs.get(at) else { return };
        self.shown.set(at);
        self.stack.show_page(&tab.page);
        tabs.iter().enumerate().for_each(|(i, tab)| tab.button.set_class("here", i == at));
        self.show_names();
        self.count_words();
        tab.button.scroll_into_view();
        tab.paper.focus();
        self.plan();
    }

    /// What was only in this tab is deleted with it. For some seconds it can be taken back.
    fn close_tab(&self, at: usize) {
        let Some(tab) = self.tabs.borrow().get(at).cloned() else { return };
        let (kept, text, lost) = (tab.kept(), tab.text.whole_text(), tab.text.is_modified() && !tab.is_blank());
        self.tabs.borrow_mut().remove(at);
        self.tabs_row.take_out(&tab.button);
        self.stack.remove_page(&tab.page);
        if self.asked.borrow().upgrade().is_some_and(|asked| Rc::ptr_eq(&asked, &tab)) {
            self.ask.show(false);
        }
        let (count, shown) = (self.tabs.borrow().len(), self.shown.get());
        if count == 0 {
            self.new_tab();
        } else {
            self.show_tab(if at < shown { shown - 1 } else { shown.min(count - 1) });
        }
        if lost {
            let me = self.me.clone();
            let words = if kept.path.is_some() { "Closed without saving the changes" } else { "Note deleted" };
            self.toasts.clear_toasts();
            self.toasts.add_toast_with(words, "Undo", move || {
                if let Some(window) = me.upgrade() {
                    let opened = Opened { text: text.clone(), style: kept.style, changed: kept.changed };
                    let tab = window.add_tab(window.next_id.get(), kept.path.clone(), &opened, true, at);
                    tab.fresh.set(true);
                    window.show_tab(at);
                }
            });
        }
    }

    // ---- What is kept

    fn plan(&self) {
        if !self.begins.get() && !self.planned.replace(true) {
            self.later(KEEP_MS, |window| {
                window.planned.set(false);
                window.show_names();
                window.count_words();
                window.keep();
            });
        }
    }

    /// Keeps all tabs as they are now. False when that did not work.
    fn keep(&self) -> bool {
        if self.begins.get() {
            return true;
        }
        let tabs = self.tabs.borrow().clone();
        let mut result = Ok(());
        let mut list = Vec::with_capacity(tabs.len());
        for tab in &tabs {
            let kept = tab.kept();
            if tab.is_blank() {
                continue;
            }
            if let Some(text) = kept.draft.as_ref().filter(|_| tab.fresh.get()) {
                match self.keeper.write_draft(tab.id, text) {
                    Ok(()) => tab.fresh.set(false),
                    Err(error) => result = Err(error),
                }
            }
            list.push(kept);
        }
        let front = self.tab().map(|tab| tab.id);
        let shown = list.iter().position(|kept| Some(kept.id) == front).unwrap_or(0);
        // With a text that could not be written, the list stays as it was, or older texts would be deleted.
        let result = result.and_then(|()| self.keeper.write_list(&list, shown));
        if let Err(error) = &result {
            self.toasts.clear_toasts();
            self.toasts.add_toast(&format!("Your notes could not be kept: {error}. Save them as files."));
        }
        result.is_ok()
    }

    /// The tabs from the last time
    fn begin(&self) {
        let (tabs, shown) = self.keeper.load();
        let mut front = 0;
        for (i, kept) in tabs.into_iter().enumerate() {
            let in_file = kept.path.as_ref().map(|path| notes::open(path));
            let tab = match (kept.draft, in_file) {
                (Some(text), _) => self.add_tab(kept.id, kept.path, &Opened { text, style: kept.style, changed: kept.changed }, true, usize::MAX),
                (None, Some(Ok(opened))) => self.add_tab(kept.id, kept.path, &opened, false, usize::MAX),
                _ => continue, // a saved file that is gone
            };
            tab.text.move_cursor(kept.cursor);
            if i == shown {
                front = self.tabs.borrow().len() - 1;
            }
        }
        self.begins.set(false);
        if self.tabs.borrow().is_empty() { self.new_tab() } else { self.show_tab(front) }
    }

    // ---- What is shown

    fn show_names(&self) {
        for tab in self.tabs.borrow().iter() {
            let unsaved = tab.path.borrow().is_some() && tab.text.is_modified();
            tab.name.set_text(&format!("{}{}", if unsaved { "• " } else { "" }, tab.name()));
        }
        let Some(tab) = self.tab() else { return };
        let title = format!("{} — Notepad", tab.name());
        self.title.set_text(&title);
        if let Some(window) = &*self.window.borrow() {
            window.set_title(&title);
        }
    }

    fn count_words(&self) {
        self.with_tab(|window, tab| {
            let state = match (tab.path.borrow().is_some(), tab.text.is_modified()) {
                (true, false) => "Saved",
                (true, true) => "Kept here, not saved in the file yet",
                (false, _) => "Kept automatically",
            };
            window.count.set_text(&format!("{} · {state}", notes::count(&tab.text.whole_text())));
        });
    }

    fn resize(&self, by: i32) {
        self.letters.set((self.letters.get() + by).clamp(*LETTERS.start(), *LETTERS.end()));
        self.size.load(&format!(".paper {{ font-size: {}px; }}", self.letters.get()));
        if by != 0 {
            self.keep_settings();
        }
    }

    fn keep_settings(&self) {
        let recent = self.recent.borrow().iter().map(|path| path.as_str().into()).collect();
        let settings = object([
            ("letters", f64::from(self.letters.get()).into()),
            ("wrapped", self.wrapped.get().into()),
            ("same_width", self.same_width.get().into()),
            ("recent", Json::List(recent)),
        ]);
        let _ = std::fs::write(settings_file(), settings.pretty());
    }

    fn change_lines(&self) {
        for tab in self.tabs.borrow().iter() {
            tab.paper.writes_like(self.wrapped.get(), self.same_width.get());
            tab.page.scrolls_across(!self.wrapped.get());
        }
        self.keep_settings();
    }

    fn open_menu(&self) {
        let content = gtk::column(2).class("notes-menu");
        let row = |name: &str, key: &str, call: Box<dyn Fn(&Window)>| {
            let words = gtk::row(12).with(&gtk::label(name).left().cut_off().hexpand()).with(&gtk::label(key).class("notes-key"));
            let button = gtk::button_with(&words).class("flat").never_focused();
            self.on_click(&button, move |window| {
                window.menu.popdown();
                call(window);
            });
            let _ = content.clone().with(&button);
        };
        row("New Note", "Ctrl+N", Box::new(Window::new_tab));
        row("Save As…", "Ctrl+Shift+S", Box::new(|window| window.with_tab(Window::save_as)));
        row("Find and Replace…", "Ctrl+H", Box::new(|window| window.show_find(true)));
        row("Write Date and Time", "F5", Box::new(Window::write_time));
        let _ = content.clone().with(&gtk::separator());
        for (name, value, which) in [("Long lines go on below", self.wrapped.get(), 0), ("Letters of the same width", self.same_width.get(), 1)] {
            let words = gtk::row(12).with(&gtk::label(name).left().hexpand()).with(&gtk::label(if value { "✓" } else { "" }));
            let button = gtk::button_with(&words).class("flat").never_focused();
            self.on_click(&button, move |window| {
                window.menu.popdown();
                let setting = if which == 0 { &window.wrapped } else { &window.same_width };
                setting.set(!setting.get());
                window.change_lines();
            });
            let _ = content.clone().with(&button);
        }
        let recent: Vec<String> = self.recent.borrow().iter().filter(|path| Path::new(path).exists()).cloned().collect();
        if !recent.is_empty() {
            let _ = content.clone().with(&gtk::separator()).with(&gtk::label("Opened lately").class("notes-part").left());
        }
        for path in recent {
            let name = Path::new(&path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            row(&name, "", Box::new(move |window| window.open(Path::new(&path))));
        }
        self.menu.popup_at(&content, self.stack.width() - 24, 2);
    }

    // ---- Writing

    fn write_time(&self) {
        self.with_text(|text| text.put_text(text.selection(), &clock::text("%A, %B %-d, %Y, %-I:%M %p")));
    }

    /// Makes the selected lines, or that of the cursor, a list to tick off.
    fn tick(&self) {
        self.with_text(|text| {
            let (from, to) = text.selection();
            let all: Vec<char> = text.whole_text().chars().collect();
            let start = all[..from.min(all.len())].iter().rposition(|c| *c == '\n').map_or(0, |at| at + 1);
            let end = all[to.min(all.len())..].iter().position(|c| *c == '\n').map_or(all.len(), |at| to + at);
            let lines: String = all[start..end].iter().collect();
            text.put_text((start, end), &notes::tick(&lines));
        });
        self.with_tab(|_, tab| tab.paper.focus());
    }

    fn show_find(&self, show: bool) {
        self.find_bar.show(show);
        if show { self.find_field.focus() } else { self.with_tab(|_, tab| tab.paper.focus()) }
    }

    /// `typing`: the words are still being typed, so what is found now stays when it fits.
    fn find(&self, back: bool, typing: bool) {
        let Some(tab) = self.tab() else { return };
        let (from, to) = tab.text.selection();
        let words = self.find_field.typed();
        match notes::find(&tab.text.whole_text(), &words, if back || typing { from } else { to }, back) {
            Some(found) => tab.paper.select_text(found),
            None if !words.is_empty() && !typing => self.toasts.add_toast("Not found"),
            None => {}
        }
    }

    /// Replaces what was found, and goes on to the next one.
    fn replace(&self) {
        let Some(tab) = self.tab() else { return };
        let (words, (from, to)) = (self.find_field.typed(), tab.text.selection());
        if !words.is_empty() && from != to && notes::find(&tab.text.whole_text(), &words, from, false) == Some((from, to)) {
            tab.text.put_text((from, to), &self.with_field.typed());
        }
        self.find(false, false);
    }

    fn replace_all(&self) {
        let Some(tab) = self.tab() else { return };
        let before = tab.text.whole_text();
        let (after, count) = notes::replace_all(&before, &self.find_field.typed(), &self.with_field.typed());
        if count > 0 {
            tab.text.put_text((0, before.chars().count()), &after);
        }
        self.toasts.add_toast(&if count == 0 { "Not found".to_string() } else { format!("{count} replaced") });
    }

    // ---- Files

    fn ask_file(&self) {
        let me = self.me.clone();
        if let Some(window) = &*self.window.borrow() {
            pick_file(window, "Open", move |path| {
                if let Some(window) = me.upgrade() {
                    window.open(&path);
                }
            });
        }
    }

    fn remember(&self, path: &Path) {
        let path = path.to_string_lossy().into_owned();
        let mut recent = self.recent.borrow_mut();
        recent.retain(|other| *other != path);
        recent.insert(0, path);
        recent.truncate(MOST_RECENT);
        drop(recent);
        self.keep_settings();
    }

    fn open(&self, path: &Path) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let there = self.tabs.borrow().iter().position(|tab| tab.path.borrow().as_deref() == Some(&*path));
        if let Some(at) = there {
            return self.show_tab(at);
        }
        // `ashlar-tools notepad new.txt` begins it.
        let opened = if path.exists() { notes::open(&path) } else { Ok(Opened { text: String::new(), style: notes::Style::default(), changed: None }) };
        match opened {
            Ok(opened) => {
                let blank = self.tab().filter(|tab| tab.is_blank());
                self.remember(&path);
                self.add_tab(self.next_id.get(), Some(path), &opened, false, usize::MAX);
                self.show_tab(self.tabs.borrow().len() - 1);
                if let Some(at) = blank.and_then(|tab| self.place(&Rc::downgrade(&tab))) {
                    self.close_tab(at);
                }
            }
            Err(error) => self.toasts.add_toast(&format!("Could not open this: {error}.")),
        }
    }

    /// The tab that was asked about
    fn answered(&self) -> Option<Rc<Tab>> {
        self.ask.show(false);
        self.asked.take().upgrade()
    }

    fn save(&self) {
        let Some(tab) = self.tab() else { return };
        let path = tab.path.borrow().clone();
        match path {
            None => self.save_as(&tab),
            Some(path) if tab.changed.get().is_some() && notes::changed(&path).is_some_and(|now| Some(now) != tab.changed.get()) => {
                self.asked.replace(Rc::downgrade(&tab));
                self.ask.show(true);
            }
            Some(_) => self.write(&tab),
        }
    }

    fn save_as(&self, tab: &Rc<Tab>) {
        let name = tab.path.borrow().as_ref().and_then(|path| Some(path.file_name()?.to_string_lossy().into_owned()));
        let name = name.unwrap_or_else(|| notes::name_for(&tab.text.whole_text()));
        let (me, tab) = (self.me.clone(), Rc::downgrade(tab));
        if let Some(window) = &*self.window.borrow() {
            pick_place(window, "Save as", &name, move |path| {
                if let (Some(window), Some(tab)) = (me.upgrade(), tab.upgrade()) {
                    let before = (tab.path.replace(Some(notes::with_ending(path))), tab.changed.replace(None));
                    if !window.write_tab(&tab) {
                        tab.path.replace(before.0);
                        tab.changed.set(before.1);
                        window.show_names();
                    }
                }
            });
        }
    }

    fn write(&self, tab: &Rc<Tab>) {
        self.write_tab(tab);
    }

    fn write_tab(&self, tab: &Rc<Tab>) -> bool {
        let Some(path) = tab.path.borrow().clone() else { return false };
        if let Err(error) = notes::save(&path, &tab.text.whole_text(), tab.style.get()) {
            self.toasts.add_toast(&format!("Not saved: {error}."));
            return false;
        }
        tab.changed.set(notes::changed(&path));
        tab.text.set_modified(false);
        self.remember(&path);
        self.show_names();
        self.count_words();
        self.keep();
        self.toasts.clear_toasts();
        self.toasts.add_toast("Saved");
        true
    }
}

pub fn run(file: Option<&str>) -> Result<(), String> {
    // One window for all notes: two would keep their tabs over each other.
    let asked: Vec<String> = file.map(|file| std::path::absolute(file).map_or_else(|_| file.to_string(), |path| path.to_string_lossy().into_owned())).into_iter().collect();
    let Some(listener) = app::only_one(ID, &asked) else { return Ok(()) };
    crate::begin(ID)?;
    let notepad = Window::new();
    let content = notepad.build();
    let window = crate::window(&notepad.title, "Notepad", (820, 620), (&[], &[]), &content);
    notepad.listen(&window);
    notepad.begin();
    asked.iter().for_each(|file| notepad.open(Path::new(file)));
    window.present();
    notepad.with_tab(|_, tab| tab.paper.focus());
    app::when_asked(listener, move |files| {
        files.iter().filter(|file| !file.is_empty()).for_each(|file| notepad.open(Path::new(file)));
        window.present();
        app::bring_forward(ID);
    });
    gtk::run_main_loop();
    Ok(())
}
