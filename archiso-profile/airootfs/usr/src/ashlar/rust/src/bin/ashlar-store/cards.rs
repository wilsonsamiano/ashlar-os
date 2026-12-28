//! The card of an app: its icon, what it is, and its buttons or what is happening to it

use crate::gtk::{self, Align, Object, Screen, app as adw};
use crate::window::Store;
use ashlar_native::json::Json;
use ashlar_native::spawn_shell;
use ashlar_native::store::{self, Action};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Waiting,
    Running,
    /// The text says why.
    Failed,
    Done,
}

/// What is happening to an app
#[derive(Clone)]
pub struct Job {
    pub state: State,
    pub text: String,
}

pub struct Card {
    pub item: Json,
    pub installed: Cell<bool>,
    pub widget: Object,
    /// Says what the app is, or why something did not work
    about: Object,
    /// Buttons, progress and results take turns here.
    turns: Object,
    now: RefCell<Option<Object>>,
    /// The state that is shown, and the text that changes while the job goes on
    state: Cell<Option<State>>,
    doing: RefCell<Option<Object>>,
    /// "Install"
    main: RefCell<Option<Object>>,
}

/// Shows a press on a button, long enough to see even on a quick tap.
pub fn press_effect(button: Object) -> Object {
    // A button takes the finger for itself, so this has to see it first.
    watch_press(&button, gtk::first(gtk::click_gesture()), None);
    button
}

fn watch_press(widget: &Object, click: Object, on_tap: Option<Box<dyn Fn()>>) {
    let widget = widget.clone().class("press");
    let down = Rc::new(Cell::new(Instant::now()));
    let place = Rc::new(Cell::new((0.0, 0.0)));
    let up = {
        let (weak, down) = (widget.clone(), down.clone());
        move || {
            let (widget, down, since) = (weak.clone(), down.clone(), down.get());
            let left = 110u128.saturating_sub(since.elapsed().as_millis()).max(1) as u32;
            gtk::once_after(left, move || {
                if down.get() == since {
                    widget.set_class("pressed", false);
                }
            });
        }
    };
    let is_card = on_tap.is_some();
    let (pressed, started) = (widget.clone(), place.clone());
    click.on("pressed", move |values| {
        // A button on the card reacts by itself.
        if is_card && pressed.has_button_at(values[2].double(), values[3].double()) {
            values[0].object().leave();
        } else {
            down.set(Instant::now());
            started.set((values[2].double(), values[3].double()));
            pressed.set_class("pressed", true);
        }
        true
    });
    for signal in ["stopped", "cancel"] {
        let up = up.clone();
        click.on(signal, move |_| {
            up();
            true
        });
    }
    click.on("released", move |values| {
        up();
        // The list only takes swipes up and down for itself, and a swipe to the side is no tap either.
        let (x, y) = place.get();
        let moved = (values[2].double() - x).hypot(values[3].double() - y);
        if moved < 16.0 && let Some(call) = &on_tap {
            call();
        }
        true
    });
    widget.add_controller(click);
}

impl Card {
    pub fn new(store: &Store, item: &Json, installed: bool) -> Rc<Card> {
        let id = item.text("id").to_string();
        let or = |key: &str, otherwise: &str| if item.text(key).is_empty() { otherwise.to_string() } else { item.text(key).to_string() };
        let icon = gtk::icon(item.text("icon_name"), 42).unwrap_or_else(|| gtk::label(&or("glyph", "📦")).class("title-1"));
        let icon = icon.margins(10, 0, 10).left_margin(14);
        let from = match store::backend(item) {
            "flatpak" => "Flathub",
            "ai" => "Official",
            "web" => "By Wilson",
            "builtin" => "AshlarOS",
            _ => "Arch",
        };
        let badge = gtk::label(&format!("{} · {from}", or("category", "App"))).class("store-badge");
        let name = gtk::label(&or("name", &id)).class("heading").left().cut_off();
        let about = gtk::label("").class("dim-label").left().wrapped();
        let words = gtk::column(3).hexpand().size(230, -1).valign(Align::Center).margins(10, 0, 10);
        let words = words.with(&gtk::row(8).with(&name).with(&badge)).with(&about);
        let turns = gtk::stack(180).grows_smoothly().valign(Align::Center).right_margin(14);
        adw::fade(&turns);
        // The buttons go below when there is no room beside the words.
        let widget = adw::wrapping_row(4).class("card").wrap(&gtk::row(14).hexpand().with(&icon).with(&words)).wrap(&turns);
        let me = store.me().clone();
        let tapped = move || {
            if let Some(store) = me.upgrade() {
                store.card_tapped(&id);
            }
        };
        watch_press(&widget, gtk::click_gesture(), Some(Box::new(tapped)));
        Rc::new(Card {
            item: item.clone(),
            installed: Cell::new(installed),
            widget,
            about,
            turns,
            now: RefCell::default(),
            state: Cell::default(),
            doing: RefCell::default(),
            main: RefCell::default(),
        })
    }
}

pub(crate) fn launch(item: &Json) {
    spawn_shell(if item.text("cmd").is_empty() { item.text("id") } else { item.text("cmd") });
}

impl Store {
    /// Opens the full-spread details page for the tapped app.
    fn card_tapped(&self, id: &str) {
        let Some(card) = self.cards.borrow().get(id).cloned() else { return };
        self.open_detail(&card.item);
    }

    pub fn button(&self, text: &str, style: &str, item: &Json, call: fn(&Store, &Json)) -> Object {
        let button = press_effect(gtk::button(text).class("touch-act"));
        if !style.is_empty() {
            button.set_class(style, true);
        }
        let item = item.clone();
        self.on_click(&button, move |store| {
            // The press is seen before the button makes way for the progress.
            let item = item.clone();
            store.later(170, move |store| call(store, &item));
        });
        button
    }

    /// Fills the right side of a card: its buttons, or what is happening to the app.
    pub fn show_actions(&self, id: &str) {
        if self.detail.item.borrow().as_ref().is_some_and(|item| item.text("id") == id) {
            self.refresh_detail_actions();
        }
        let Some(card) = self.cards.borrow().get(id).cloned() else { return };
        let job = self.jobs.borrow().get(id).cloned();
        let state = job.as_ref().map(|job| job.state);
        let text = job.map(|job| job.text).unwrap_or_default();
        if matches!(state, Some(State::Waiting | State::Running))
            && card.state.get() == state
            && let Some(doing) = &*card.doing.borrow()
        {
            return doing.set_text(&text); // The bar keeps moving smoothly.
        }
        card.state.set(state);
        let failed = state == Some(State::Failed);
        card.about.set_text(if failed { &text } else { card.item.text("desc") });
        card.about.set_class("store-error", failed);
        card.about.set_class("dim-label", !failed);
        card.main.take();
        card.doing.take();

        let install: fn(&Store, &Json) = |store, item| store.start_job(item, Action::Install);
        let item = &card.item;
        let turn = match state {
            Some(State::Waiting | State::Running) => {
                let doing = gtk::label(&text).class("store-job-label");
                let bar = gtk::row(0).class("store-bar");
                bar.set_class("running", state == Some(State::Running));
                card.doing.replace(Some(doing.clone()));
                gtk::column(6).class("store-job").with(&doing).with(&bar)
            }
            Some(State::Done) => gtk::row(6).with(&gtk::label(&text).class("store-done")),
            _ if card.installed.get() => gtk::row(6)
                .with(&self.button("Launch", "suggested-action", item, |_, item| launch(item)))
                .with(&self.button("Pin", "", item, |store, item| {
                    store::pin(item);
                    if store.jobs.borrow().get(item.text("id")).is_none_or(|job| job.state == State::Failed) {
                        store.show_done(item.text("id"), "✓ On Home");
                    }
                }))
                .with(&self.button("Remove", "destructive-action", item, |store, item| store.start_job(item, Action::Remove))),
            _ => {
                let main = self.button(if failed { "Try again" } else { "Install" }, "suggested-action", item, install);
                card.main.replace(Some(main.clone()));
                gtk::row(6).with(&main)
            }
        };
        let turn = turn.halign(Align::End).valign(Align::Center);
        card.turns.add_page(&turn);
        card.turns.show_page(&turn);
        if let Some(old) = card.now.replace(Some(turn)) {
            let turns = card.turns.clone();
            gtk::once_after(250, move || turns.remove_page(&old));
        }
    }
}
