//! Search (Super+Space): apps, settings, files, the App Store, the web and AI assistants, a calculator and commands.
//! What it finds is in the library, search.rs.

use crate::gtk::{self, Align, Layer, Object, Screen, Style};
use crate::taskbar::app_icon;
use ashlar_native::search::{Hit, More, Search};
use ashlar_native::spawn_shell;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

const WIDTH: i32 = 620;
const LIST_HEIGHT: i32 = 420;
const ESCAPE: u32 = 0xff1b;
const UP: u32 = 0xff52;
const DOWN: u32 = 0xff54;

pub struct SearchScreen {
    me: Weak<SearchScreen>,
    window: Object,
    field: Object,
    list: Object,
    scroller: Object,
    search: RefCell<Search>,
    /// What was typed for the hits that are shown
    typed: RefCell<String>,
    hits: RefCell<Vec<(Hit, Object)>>,
    selected: Cell<usize>,
    on_closed: Box<dyn Fn()>,
}

thread_local!(static STYLE: Style = {
    let style = Style::new(600);
    style.load(include_str!("search.css"));
    style
});

impl Screen for SearchScreen {
    fn me(&self) -> &Weak<SearchScreen> {
        &self.me
    }
}

impl SearchScreen {
    pub fn open(on_closed: impl Fn() + 'static) -> Rc<SearchScreen> {
        STYLE.with(|_| ());
        let list = gtk::column(4);
        let screen = Rc::new_cyclic(|me| SearchScreen {
            me: me.clone(),
            window: gtk::screen_window("Ashlar Search", "ashlar-search", Layer::Overlay).above_taskbar().class("search-win"),
            field: gtk::search_field("Search apps, files, the App Store, settings, the web…").class("search-input"),
            scroller: gtk::list_scroller(&list, LIST_HEIGHT),
            list,
            search: RefCell::new(Search::load()),
            typed: RefCell::default(),
            hits: RefCell::default(),
            selected: Cell::new(0),
            on_closed: Box::new(on_closed),
        });
        screen.build();
        screen.fill();
        screen.window.present();
        screen.work(More::load, |screen, more| {
            screen.search.borrow_mut().learn(more);
            if !screen.field.typed().trim().is_empty() {
                // Whoever has moved to a hit already keeps it.
                let selected = screen.selected.get();
                screen.fill();
                screen.select(selected as isize);
            }
        });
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
            screen.start(screen.selected.get());
        }));
        let hint = gtk::label("↑↓ Navigate  •  Enter Open  •  Hold a file: show its folder  •  > Run command  •  Esc Close").class("search-hint").left();
        let card = gtk::column(10).class("search-card").size(WIDTH, -1).halign(Align::Center).valign(Align::Start);
        let card = card.margins(92, 0, 0).with(&self.field).with(&self.scroller).with(&hint);
        let whole = gtk::overlay(&outside);
        whole.add_overlay(&card);
        self.window.set_child(&whole);
    }

    fn fill(&self) {
        for (_, row) in self.hits.take() {
            self.list.take_out(&row);
        }
        let typed = self.field.typed();
        let hits = self.search.borrow().find(&typed).into_iter().enumerate().map(|(i, hit)| {
            let row = self.row(i, &hit);
            self.list.clone().with(&row);
            (hit, row)
        });
        self.hits.replace(hits.collect());
        self.typed.replace(typed);
        self.selected.set(0);
        self.scroller.scroll_to_top();
        self.select(0);
    }

    fn row(&self, i: usize, hit: &Hit) -> Object {
        let title = gtk::label(&hit.title).class("search-row-title").cut_off();
        let about = gtk::label(&hit.about).class("search-row-sub").cut_off();
        let kind = gtk::label(hit.kind).class("search-badge").valign(Align::Center);
        let row = gtk::row(12)
            .with(&app_icon(&hit.icon, 26))
            .with(&gtk::column(1).hexpand().with(&title).with(&about))
            .with(&kind);
        let row = gtk::button_with(&row).class("search-row");
        self.on_click(&row, move |screen| screen.start(i));
        if let Some(place) = hit.place.clone() {
            // A long press or a right click shows a file in its folder.
            self.on_button_hold(&row, move |screen| {
                spawn_shell(&place);
                (screen.on_closed)();
            });
        }
        row
    }

    /// Goes up or down by this many, and from one end to the other.
    fn select(&self, by: isize) {
        let hits = self.hits.borrow();
        if hits.is_empty() {
            return;
        }
        let selected = (self.selected.get() as isize + by).rem_euclid(hits.len() as isize) as usize;
        self.selected.set(selected);
        for (i, (_, row)) in hits.iter().enumerate() {
            row.set_class("search-row-sel", i == selected);
        }
        if by != 0 {
            hits[selected].1.scroll_into_view();
        }
    }

    fn start(&self, i: usize) {
        if let Some((hit, _)) = self.hits.borrow().get(i) {
            spawn_shell(&hit.command);
            (self.on_closed)();
        }
    }
}

impl Drop for SearchScreen {
    fn drop(&mut self) {
        self.window.destroy();
    }
}
