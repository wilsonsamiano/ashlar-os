//! A window of the terminal: its tabs, its menu, and what fingers and keys do

use crate::gtk::terminal::{Color, Terminal};
use crate::gtk::{self, Object, Screen, Style, app as window};
use ashlar_native::terminal::{self, ADDRESS, Asked, LETTERS, USUAL_LETTERS, in_order, word_at};
use ashlar_native::{app_look, settings, theme};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

// In settings.json
const SAVED_LETTERS: &str = "terminal_letters";
/// The room around the text, as in terminal.css
const ROOM: (f64, f64) = (12.0, 8.0);

const SHIFT: u32 = 1;
const CTRL: u32 = 4;
const ALT: u32 = 8;

thread_local! {
    static WINDOWS: RefCell<Vec<Rc<Window>>> = const { RefCell::new(Vec::new()) };
    static LOOK: RefCell<Option<Rc<Look>>> = const { RefCell::new(None) };
}

/// What all windows have in common
struct Look {
    letters: Cell<f64>,
    solid: Cell<f64>,
    style: Style,
    _watching: Option<Object>,
}

/// Reads how it should look, and follows Night Mode.
pub fn get_ready() {
    let saved = settings::load();
    let letters = saved.number(SAVED_LETTERS).unwrap_or(USUAL_LETTERS).clamp(*LETTERS.start(), *LETTERS.end());
    let style = Style::new(811);
    // The theme makes windows solid below the bar. This one is glass all over, with the same light in its strip.
    style.load(&format!(
        "window.csd.term {{ background-image: {}, linear-gradient(transparent, transparent); }} \
         window.csd.term.maximized, window.csd.term.fullscreen {{ background-image: linear-gradient(transparent, transparent); }} \
         vte-terminal.turned {{ filter: invert(1) hue-rotate(180deg); }}",
        theme::lights()
    ));
    let planned = Rc::new(Cell::new(false));
    let watching = window::watch(&ashlar_native::home(".config/gtk-4.0/gtk.css"), move || {
        if !planned.replace(true) {
            let planned = planned.clone();
            gtk::once_after(120, move || {
                planned.set(false);
                follow_glass();
                follow_mode();
            });
        }
    });
    LOOK.set(Some(Rc::new(Look {
        letters: Cell::new(letters),
        solid: Cell::new(theme::windows_solid(&saved)),
        style,
        _watching: watching,
    })));
}

fn look() -> Rc<Look> {
    LOOK.with_borrow(Clone::clone).expect("get_ready comes first")
}

fn each_tab(call: impl Fn(&Tab)) {
    let windows = WINDOWS.with_borrow(Clone::clone);
    windows.iter().flat_map(|window| window.tabs.borrow().clone()).for_each(|tab| call(&tab));
}

/// The glass of all windows is one number, which can also be changed in Settings.
fn follow_glass() {
    let solid = theme::windows_solid(&settings::load());
    if look().solid.replace(solid) != solid {
        each_tab(Tab::color);
    }
}

/// Everything follows Night Mode at once. A shell gets the other colors. An AI chat or another program goes on writing in
/// those it began with, so its picture is turned over instead: light becomes dark, and every hue stays. That ends with the
/// program.
fn follow_mode() {
    thread_local!(static WAITS: Cell<bool> = const { Cell::new(false) });
    let day = !settings::is_night();
    let behind = Cell::new(false);
    each_tab(|tab| {
        if tab.day.get() == day {
            tab.terminal.0.set_class("turned", false);
            return;
        }
        if app_look::only_shells(tab.shell.get()) {
            tab.day.set(day);
            tab.color();
            tab.terminal.0.set_class("turned", false);
        } else {
            tab.terminal.0.set_class("turned", true);
            behind.set(true);
        }
    });
    if behind.get() && !WAITS.replace(true) {
        gtk::once_after(3000, || {
            WAITS.set(false);
            follow_mode();
        });
    }
}

fn set_letters(letters: f64) {
    look().letters.set(letters.clamp(*LETTERS.start(), *LETTERS.end()));
    each_tab(Tab::size);
}

fn keep_letters() {
    settings::save(SAVED_LETTERS, look().letters.get());
}

pub fn open(asked: Asked) {
    let window = Window::new();
    WINDOWS.with_borrow_mut(|all| all.push(window.clone()));
    window.build();
    window.add_tab(asked);
    window.window.present();
}

/// What a finger has selected: rows and columns from the first line that can be scrolled to
type Chosen = ((i64, i64), (i64, i64));

struct Tab {
    page: Object,
    scroller: Object,
    terminal: Terminal,
    marks: Object,
    chosen: Rc<Cell<Option<Chosen>>>,
    /// The number that VTE gives the first row
    first: Cell<i64>,
    button: Object,
    name: Object,
    /// Its name from the beginning, which a program may not change
    title: String,
    shell: Cell<u32>,
    /// Whether it has the colors of Day Mode
    day: Cell<bool>,
}

impl Tab {
    fn size(&self) {
        self.terminal.set_font(&format!("DejaVu Sans Mono {:.1}", look().letters.get()));
    }

    fn color(&self) {
        let colors = if self.day.get() { terminal::DAY } else { terminal::NIGHT };
        let color = |text: &str, solid: f64| {
            let [red, green, blue] = terminal::parts(text);
            Color([red, green, blue, solid as f32])
        };
        let ground = color(colors.ground, look().solid.get() / 100.0);
        self.terminal.set_colors(color(colors.text, 1.0), ground, &colors.all.map(|one| color(one, 1.0)), color(colors.chosen, 1.0));
    }

    /// The row and column below this point
    fn place(&self, (x, y): (f64, f64)) -> (i64, i64) {
        let (width, height) = self.terminal.letter();
        let column = ((x - ROOM.0) / width).floor().clamp(0.0, (self.terminal.columns() - 1).max(0) as f64);
        (((y - ROOM.1 + self.scroller.scrolled().0) / height).floor().max(0.0) as i64, column as i64)
    }

    fn mark(&self, chosen: Option<Chosen>) {
        self.chosen.set(chosen);
        self.marks.redraw();
    }

    fn count_rows(&self) {
        let ((now, most), height) = (self.scroller.scrolled(), self.terminal.letter().1);
        self.first.set(self.terminal.first_row((now / height).floor() as i64, ((most - now) / height).ceil() as i64));
    }

    fn text(&self, from: (i64, i64), to: (i64, i64)) -> String {
        let first = self.first.get();
        self.terminal.text((first + from.0, from.1), (first + to.0, to.1))
    }

    fn chosen_text(&self) -> Option<String> {
        let (from, to) = self.chosen.get()?;
        Some(self.text(from, to)).filter(|text| !text.trim().is_empty())
    }

    /// The program that would end with this tab, if it is more than a shell that waits
    fn works(&self) -> Option<String> {
        let shell = self.shell.get();
        terminal::in_front(shell).filter(|(front, name)| shell != 0 && (*front != shell || terminal::is_chat(name))).map(|(_, name)| name)
    }

    fn title(&self) -> String {
        if !self.title.is_empty() {
            return self.title.clone();
        }
        Some(terminal::short_title(&self.terminal.title())).filter(|title| !title.is_empty()).unwrap_or_else(|| "Terminal".into())
    }
}

pub struct Window {
    me: Weak<Window>,
    window: Object,
    title: Object,
    stack: Object,
    tabs_bar: Object,
    tabs_row: Object,
    tabs: RefCell<Vec<Rc<Tab>>>,
    shown: Cell<usize>,
    find_bar: Object,
    find_field: Object,
    ask: Object,
    ask_text: Object,
    /// What a yes does
    asked: RefCell<Option<Box<dyn Fn(&Window)>>>,
    menu: Object,
    /// How large the letters were when two fingers came down
    pinched: Cell<f64>,
    closing: Cell<bool>,
}

impl Screen for Window {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

impl Window {
    fn new() -> Rc<Window> {
        let stack = gtk::stack(0).hexpand().vexpand();
        Rc::new_cyclic(|me| Window {
            me: me.clone(),
            window: window::window("Terminal", 900, 580).size(360, 240).class("term"),
            title: gtk::label("Terminal").class("title").cut_off(),
            menu: window::menu_popover(&stack),
            stack,
            tabs_bar: gtk::row(6).class("term-bar"),
            tabs_row: gtk::row(6),
            tabs: RefCell::default(),
            shown: Cell::new(0),
            find_bar: gtk::row(6).class("term-bar"),
            find_field: gtk::search_field("Find…").hexpand(),
            ask: window::wrapping_row(8).class("term-bar"),
            ask_text: gtk::label("").wrapped().left().hexpand(),
            asked: RefCell::default(),
            pinched: Cell::new(USUAL_LETTERS),
            closing: Cell::new(false),
        })
    }

    fn build(&self) {
        let bar = window::header_bar(&self.title);
        let new = gtk::icon_button("tab-new-symbolic").tooltip("New tab (Ctrl+Shift+T)").never_focused();
        self.on_click(&new, Window::another_tab);
        bar.at_start(&new);
        let menu = gtk::icon_button("open-menu-symbolic").tooltip("Menu").never_focused();
        self.on_click(&menu, |window| window.open_menu((f64::from(window.stack.width()) - 20.0, 4.0), None));
        bar.at_end(&menu);

        let _ = self.tabs_bar.clone().with(&gtk::row_scroller(&self.tabs_row).hexpand());
        self.tabs_bar.show(false);

        let (up, down, close) = (gtk::icon_button("go-up-symbolic"), gtk::icon_button("go-down-symbolic"), gtk::icon_button("window-close-symbolic").class("ends"));
        self.on_click(&up, |window| window.find(true));
        self.on_click(&down, |window| window.find(false));
        self.on_click(&close, |window| window.show_find(false));
        self.find_field.on("search-changed", self.handler(|window, _| {
            if let Some(tab) = window.tab() {
                tab.terminal.look_for(&window.find_field.typed());
                window.find(true);
            }
        }));
        self.find_field.on("activate", self.handler(|window, _| window.find(true)));
        self.find_field.on("stop-search", self.handler(|window, _| window.show_find(false)));
        let _ = self.find_bar.clone().with(&self.find_field).with(&up.never_focused()).with(&down.never_focused()).with(&close.never_focused());
        self.find_bar.show(false);

        let (yes, no) = (gtk::button("Close Anyway").class("destructive-action").never_focused(), gtk::button("Cancel").never_focused());
        self.on_click(&yes, |window| {
            let asked = window.asked.take();
            window.ask.show(false);
            if let Some(asked) = asked {
                asked(window);
            }
        });
        self.on_click(&no, |window| {
            window.asked.take();
            window.ask.show(false);
            window.focus();
        });
        let _ = self.ask.clone().wrap(&self.ask_text).wrap(&yes).wrap(&no);
        self.ask.show(false);

        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| me.upgrade().is_some_and(|window| window.key(values[1].uint(), values[3].flags())));
        self.window.add_controller(keys);
        self.menu.on("closed", self.handler(|window, _| {
            if let Some(tab) = window.tab() {
                tab.mark(None);
            }
            window.focus();
        }));

        let pinch = window::pinch_gesture();
        pinch.on("begin", self.handler(|window, _| window.pinched.set(look().letters.get())));
        pinch.on("scale-changed", self.handler(|window, values| {
            let letters = (window.pinched.get() * values[1].double() * 2.0).round() / 2.0;
            if letters != look().letters.get() {
                set_letters(letters);
            }
        }));
        pinch.on("end", self.handler(|_, _| keep_letters()));
        self.stack.add_controller(gtk::first(pinch));

        self.window.on("notify::is-active", self.handler(|window, _| window.tell_keyboard()));
        let me = self.me.clone();
        self.window.on("close-request", move |_| me.upgrade().is_some_and(|window| !window.may_close()));

        let content = gtk::column(0).class("term-body").with(&self.tabs_bar).with(&self.ask).with(&self.find_bar).with(&self.stack);
        self.window.set_content(&window::below_bar(&bar, &content));
        self.window.fills_upright_screen();
    }

    fn tab(&self) -> Option<Rc<Tab>> {
        self.tabs.borrow().get(self.shown.get()).cloned()
    }

    fn focus(&self) {
        if let Some(tab) = self.tab() {
            tab.terminal.0.focus();
        }
    }

    // ---- Tabs

    fn another_tab(&self) {
        let folder = self.tab().and_then(|tab| terminal::folder_of(tab.shell.get())).unwrap_or_default();
        self.add_tab(Asked::read(&[], &folder));
    }

    fn add_tab(&self, asked: Asked) {
        let terminal = Terminal::new(ADDRESS);
        let scroller = gtk::scroller(&terminal.0, false).hexpand().vexpand();
        let chosen: Rc<Cell<Option<Chosen>>> = Rc::default();
        let (marked, view, scrolled) = (chosen.clone(), terminal.clone(), scroller.clone());
        let marks = window::drawing(move |pen, _, _| {
            let Some((from, to)) = marked.get() else { return };
            let ((width, height), above) = (view.letter(), scrolled.scrolled().0);
            pen.color([0.45, 0.68, 0.92, 0.38]);
            for row in from.0..=to.0 {
                let left = if row == from.0 { from.1 } else { 0 };
                let right = if row == to.0 { to.1 } else { view.columns() };
                pen.rectangle(ROOM.0 + left as f64 * width, ROOM.1 + row as f64 * height - above, (right - left).max(0) as f64 * width, height);
            }
        });
        let page = gtk::overlay(&scroller);
        page.add_overlay(&marks.clone().pass_through());

        let name = gtk::label("Terminal").cut_off().at_most(22);
        let (show, close) = (gtk::button_with(&name).never_focused(), gtk::icon_button("window-close-symbolic").class("term-close").class("ends").never_focused());
        let button = gtk::row(0).class("term-tab").with(&show).with(&close.clone().tooltip("Close tab (Ctrl+Shift+W)"));
        let tab = Rc::new(Tab { page, scroller, terminal, marks, chosen, first: Cell::new(0), button, name, title: asked.title.clone(), shell: Cell::new(0), day: Cell::new(!settings::is_night()) });
        tab.size();
        tab.color();
        // One of them may have saved its settings since the last change, and would be unreadable.
        app_look::set_up_ais(tab.day.get());
        let this = Rc::downgrade(&tab);
        self.on_click(&show, move |window| window.with(&this, |window, at| window.show_tab(at)));
        let this = Rc::downgrade(&tab);
        self.on_click(&close, move |window| window.with(&this, Window::close_tab));
        let this = Rc::downgrade(&tab);
        tab.terminal.0.on("window-title-changed", self.handler(move |window, _| {
            if let Some(tab) = this.upgrade() {
                tab.name.set_text(&tab.title());
            }
            window.show_title();
        }));
        let this = Rc::downgrade(&tab);
        tab.terminal.0.on("child-exited", self.handler(move |window, _| {
            // Not while VTE is still busy with it
            let this = this.clone();
            window.later(0, move |window| window.with(&this, Window::drop_tab));
        }));
        self.fingers(&tab);

        self.stack.add_page(&tab.page);
        let _ = self.tabs_row.clone().with(&tab.button);
        self.tabs.borrow_mut().push(tab.clone());
        self.show_tab(self.tabs.borrow().len() - 1);

        let words = if asked.program.is_empty() { vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into())] } else { asked.program };
        let (this, program, me) = (Rc::downgrade(&tab), words[0].clone(), self.me.clone());
        tab.terminal.start(&asked.folder, &words, move |started| {
            let Some(tab) = this.upgrade() else { return };
            match started {
                Ok(shell) => {
                    tab.shell.set(shell);
                    if let Some(window) = me.upgrade() {
                        window.tell_keyboard();
                    }
                }
                Err(why) => tab.terminal.say(&format!("\r\n  {program} did not start: {why}\r\n")),
            }
        });
    }

    /// Calls the function with the place of this tab, if it is still there.
    fn with(&self, tab: &Weak<Tab>, call: impl FnOnce(&Window, usize)) {
        let at = tab.upgrade().and_then(|tab| self.tabs.borrow().iter().position(|other| Rc::ptr_eq(other, &tab)));
        if let Some(at) = at {
            call(self, at);
        }
    }

    fn show_tab(&self, at: usize) {
        let tabs = self.tabs.borrow().clone();
        let Some(tab) = tabs.get(at) else { return };
        self.shown.set(at);
        self.stack.show_page(&tab.page);
        tabs.iter().enumerate().for_each(|(i, tab)| tab.button.set_class("here", i == at));
        self.tabs_bar.show(tabs.len() > 1);
        tab.button.scroll_into_view();
        self.show_title();
        self.tell_keyboard();
        tab.terminal.0.focus();
    }

    fn tell_keyboard(&self) {
        if let Some(tab) = self.tab().filter(|_| self.window.is_active()) {
            terminal::show_front(tab.shell.get());
        }
    }

    fn show_title(&self) {
        if let Some(tab) = self.tab() {
            self.title.set_text(&tab.title());
            self.window.set_title(&tab.title());
        }
    }

    fn close_tab(&self, at: usize) {
        let Some(tab) = self.tabs.borrow().get(at).cloned() else { return };
        let this = Rc::downgrade(&tab);
        match tab.works() {
            Some(program) => self.ask_to_close(&format!("{program} is still running in this tab."), move |window| window.with(&this, Window::drop_tab)),
            None => self.drop_tab(at),
        }
    }

    /// Its program gets a hangup when the view is gone.
    fn drop_tab(&self, at: usize) {
        let tab = self.tabs.borrow_mut().remove(at);
        self.tabs_row.take_out(&tab.button);
        self.stack.remove_page(&tab.page);
        let (count, shown) = (self.tabs.borrow().len(), self.shown.get());
        if count == 0 {
            return self.close();
        }
        self.show_tab(if at < shown { shown - 1 } else { shown.min(count - 1) });
    }

    // ---- Closing

    fn ask_to_close(&self, text: &str, yes: impl Fn(&Window) + 'static) {
        self.ask_text.set_text(text);
        self.asked.replace(Some(Box::new(yes)));
        self.ask.show(true);
    }

    fn may_close(&self) -> bool {
        let working: Vec<String> = self.tabs.borrow().iter().filter_map(|tab| tab.works()).collect();
        if !working.is_empty() && !self.closing.get() {
            let are = if working.len() == 1 { "is" } else { "are" };
            self.ask_to_close(&format!("{} {are} still running.", working.join(", ")), Window::close);
            return false;
        }
        self.forget();
        true
    }

    fn close(&self) {
        self.closing.set(true);
        self.forget();
        self.window.destroy();
    }

    /// The program ends with its last window.
    fn forget(&self) {
        let me = self.me.clone();
        gtk::once_after(0, move || {
            let last = WINDOWS.with_borrow_mut(|all| {
                // Dropped after the list is free again
                let gone = all.iter().position(|window| Weak::ptr_eq(&Rc::downgrade(window), &me)).map(|at| all.remove(at));
                (all.is_empty(), gone)
            });
            if last.0 {
                std::process::exit(0);
            }
        });
    }

    // ---- Fingers and the mouse

    fn fingers(&self, tab: &Rc<Tab>) {
        tab.terminal.leave_fingers(&tab.page);
        // A finger that stays takes a word, and more when it moves on then. Without that it scrolls.
        let (hold, drag) = (gtk::long_press_gesture(), gtk::drag_gesture());
        hold.only_fingers();
        drag.only_fingers();
        drag.together_with(&hold);
        let begin: Rc<Cell<(f64, f64)>> = Rc::default();
        let held: Rc<Cell<Option<Chosen>>> = Rc::default();
        let (this, word) = (Rc::downgrade(tab), held.clone());
        hold.on("pressed", move |values| {
            let Some(tab) = this.upgrade() else { return true };
            let at = (values[1].double(), values[2].double());
            values[0].object().claim();
            let (row, column) = tab.place(at);
            tab.count_rows();
            let (from, to) = word_at(&tab.text((row, 0), (row, tab.terminal.columns())), column as usize);
            let chosen = Some(((row, from as i64), (row, to as i64)));
            word.set(chosen);
            tab.terminal.unselect();
            tab.mark(chosen);
            true
        });
        let (start, word) = (begin.clone(), held.clone());
        drag.on("drag-begin", move |values| {
            start.set((values[1].double(), values[2].double()));
            word.set(None);
            true
        });
        let (this, start, word) = (Rc::downgrade(tab), begin.clone(), held.clone());
        drag.on("drag-update", move |values| {
            if let (Some(tab), Some((from, to))) = (this.upgrade(), word.get()) {
                let (x, y) = start.get();
                let now = tab.place((x + values[1].double(), y + values[2].double()));
                // The word from the beginning always stays a part of it.
                let (first, _) = in_order(from, now);
                let (_, last) = in_order(to, (now.0, now.1 + 1));
                tab.mark(Some((first, last)));
            }
            true
        });
        drag.on("drag-end", self.handler(move |window, values| {
            if held.take().is_some() {
                let (x, y) = begin.get();
                window.open_menu((x + values[1].double(), y + values[2].double() + 14.0), None);
            }
        }));
        tab.page.add_controller(gtk::first(hold));
        tab.page.add_controller(gtk::first(drag));

        let right = gtk::right_click_gesture();
        let this = Rc::downgrade(tab);
        right.on("pressed", self.handler(move |window, values| {
            let at = (values[2].double(), values[3].double());
            let address = this.upgrade().and_then(|tab| tab.terminal.address_at(at.0, at.1));
            values[0].object().claim();
            window.open_menu(at, address);
        }));
        tab.page.add_controller(gtk::first(right));

        // An address opens with Ctrl, as in other terminals. A finger has no Ctrl, so it gets a menu.
        let tap = gtk::click_gesture();
        let this = Rc::downgrade(tab);
        tap.on("released", self.handler(move |window, values| {
            let (finger, at) = (values[0].object().is_finger(), (values[2].double(), values[3].double()));
            if finger {
                window.focus();
            }
            let Some(address) = this.upgrade().and_then(|tab| tab.terminal.address_at(at.0, at.1)) else { return };
            if finger {
                window.open_menu(at, Some(address));
            } else if gtk::modifiers() & CTRL != 0 {
                window::open_address(&address);
            }
        }));
        tab.terminal.0.add_controller(tap);
    }

    /// The menu: for an address, for what is selected, and for the window
    fn open_menu(&self, (x, y): (f64, f64), address: Option<String>) {
        let Some(tab) = self.tab() else { return };
        let content = gtk::column(1).class("term-menu");
        let row = |name: &str, key: &str, call: Box<dyn Fn(&Window)>| {
            let words = gtk::row(12).with(&gtk::label(name).left().hexpand()).with(&gtk::label(key).class("term-key"));
            let button = gtk::button_with(&words).class("flat").never_focused();
            self.on_click(&button, move |window| {
                call(window);
                window.menu.popdown();
            });
            let _ = content.clone().with(&button);
        };
        if let Some(address) = address {
            let copied = address.clone();
            row("Open Link", "Ctrl+Click", Box::new(move |_| window::open_address(&address)));
            row("Copy Link", "", Box::new(move |_| window::copy(&copied)));
            let _ = content.clone().with(&gtk::separator());
        }
        if let Some(text) = tab.chosen_text() {
            row("Copy", "", Box::new(move |_| window::copy(&text)));
        } else if tab.terminal.has_selection() {
            row("Copy", "Ctrl+Shift+C", Box::new(Window::copy));
        }
        row("Paste", "Ctrl+V", Box::new(Window::paste));
        row("Select All", "", Box::new(|window| {
            if let Some(tab) = window.tab() {
                tab.terminal.select_all();
            }
        }));
        row("Find…", "Ctrl+Shift+F", Box::new(|window| window.later(60, |window| window.show_find(true))));
        let _ = content.clone().with(&gtk::separator());
        row("New Tab", "Ctrl+Shift+T", Box::new(Window::another_tab));
        row("New Window", "Ctrl+Shift+N", Box::new(Window::another_window));
        let _ = content.clone().with(&gtk::separator());

        let letters = gtk::slider(8.0, 24.0, 1.0, look().letters.get());
        letters.on("value-changed", |values| {
            set_letters(values[0].object().slider_value().round());
            keep_letters();
            true
        });
        let size = gtk::label(&format!("{:.0}", look().letters.get())).class("term-part");
        let shown = size.clone();
        letters.on("value-changed", move |values| {
            shown.set_text(&format!("{:.0}", values[0].object().slider_value()));
            true
        });
        let glass = gtk::slider(*theme::WINDOWS.start(), *theme::WINDOWS.end(), 1.0, look().solid.get());
        let percent = gtk::label(&format!("{:.0} %", look().solid.get())).class("term-part");
        let (shown, moves) = (percent.clone(), Rc::new(Cell::new(0_u32)));
        glass.on("value-changed", move |values| {
            let solid = values[0].object().slider_value().round();
            shown.set_text(&format!("{solid:.0} %"));
            look().solid.set(solid);
            each_tab(Tab::color);
            // This window follows the finger, and all others once it rests.
            moves.set(moves.get() + 1);
            let (moves, this) = (moves.clone(), moves.get());
            gtk::once_after(180, move || {
                if moves.get() == this {
                    ashlar_native::spawn(&["/usr/local/bin/ashlar-theme", "windows", &format!("{solid:.0}")]);
                }
            });
            true
        });
        for (name, value, slider) in [("Text size", &size, &letters), ("All windows, from frosted to solid", &percent, &glass)] {
            let words = gtk::row(8).with(&gtk::label(name).class("term-part").left().hexpand()).with(value);
            let _ = content.clone().with(&words).with(slider);
        }
        self.menu.popup_at(&content, x.round() as i32, y.round() as i32);
    }

    // ---- What keys and the menu do

    fn another_window(&self) {
        let folder = self.tab().and_then(|tab| terminal::folder_of(tab.shell.get())).unwrap_or_default();
        open(Asked::read(&[], &folder));
    }

    fn copy(&self) {
        if let Some(tab) = self.tab().filter(|tab| tab.terminal.has_selection()) {
            tab.terminal.copy();
        }
    }

    fn paste(&self) {
        if let Some(tab) = self.tab() {
            tab.terminal.paste();
        }
    }

    fn show_find(&self, show: bool) {
        self.find_bar.show(show);
        if show {
            self.find_field.focus();
        } else {
            if let Some(tab) = self.tab() {
                tab.terminal.look_for("");
            }
            self.focus();
        }
    }

    fn find(&self, up: bool) {
        if let Some(tab) = self.tab() {
            tab.terminal.find(up);
        }
    }

    fn key(&self, key: u32, state: u32) -> bool {
        const PAGE_UP: u32 = 0xff55;
        const PAGE_DOWN: u32 = 0xff56;
        const TAB: u32 = 0xff09;
        const SHIFT_TAB: u32 = 0xfe20;
        const ENTER: u32 = 0xff0d;
        const KP_ENTER: u32 = 0xff8d;
        const ESCAPE: u32 = 0xff1b;
        let held = state & (SHIFT | CTRL | ALT);
        let letter = char::from_u32(key).unwrap_or_default().to_ascii_lowercase();
        if self.find_bar.is_visible() && self.window.is_typing() && (held == 0 || held == SHIFT) {
            if key == ESCAPE {
                self.show_find(false);
            }
            return key == ESCAPE;
        }
        let (count, shown) = (self.tabs.borrow().len().max(1), self.shown.get());
        match (held, letter) {
            (3.., _) if held == CTRL | SHIFT && matches!(letter, 't' | 'n' | 'w' | 'c' | 'v' | 'f') => match letter {
                't' => self.another_tab(),
                'n' => self.another_window(),
                'w' => self.close_tab(shown),
                'c' => self.copy(),
                'v' => self.paste(),
                _ => self.show_find(true),
            },
            // A picture is left to the program: AI chats take it from the clipboard themselves with this key.
            (CTRL, 'v') if ["text/plain;charset=utf-8", "text/plain"].iter().any(|kind| window::clipboard().holds(kind)) => self.paste(),
            (CTRL, '-') => self.letters(-1.0),
            (CTRL, '0') => self.letters(0.0),
            _ if held & CTRL != 0 && matches!(letter, '+' | '=') => self.letters(1.0),
            (ALT, '1'..='9') if count > 1 => self.show_tab(key as usize - '1' as usize),
            (SHIFT, _) if matches!(key, ENTER | KP_ENTER) => {
                let Some(text) = self.tab().and_then(|tab| tab.shift_enter()) else { return false };
                if let Some(tab) = self.tab() {
                    tab.terminal.type_in(text);
                }
            }
            _ if held & CTRL != 0 && count > 1 && matches!(key, PAGE_UP | SHIFT_TAB) => self.show_tab((shown + count - 1) % count),
            _ if held == CTRL && count > 1 && matches!(key, PAGE_DOWN | TAB) => self.show_tab((shown + 1) % count),
            _ => return false,
        }
        true
    }

    fn letters(&self, step: f64) {
        set_letters(if step == 0.0 { USUAL_LETTERS } else { look().letters.get() + step });
        keep_letters();
    }
}

impl Tab {
    /// What Shift+Enter should type to insert a newline in the foreground program
    fn shift_enter(&self) -> Option<&'static str> {
        terminal::shift_enter(self.shell.get())
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        self.style.remove();
    }
}
