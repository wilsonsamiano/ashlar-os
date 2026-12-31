//! The card on Start and Home that uninstalls an app: it asks first, and then tells how it goes.

use crate::gtk::{self, Object, Screen, Style};
use ashlar_native::spawn;
use ashlar_native::uninstall::{self, Found};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Mutex;

const WIDTH: i32 = 380;

/// Held while an app is uninstalled, as the package managers do one thing at a time.
static ONE: Mutex<()> = Mutex::new(());

thread_local!(static STYLE: Style = {
    let style = Style::new(600);
    style.load(include_str!("uninstall.css"));
    style
});

pub struct Uninstaller {
    me: Weak<Uninstaller>,
    /// Covers the whole screen. Belongs on top of what the window shows.
    pub layer: Object,
    title: Object,
    text: Object,
    cancel: Object,
    yes: Object,
    found: RefCell<Option<Found>>,
    /// Counts the questions, so that a late answer does not change a newer one
    round: Cell<u32>,
    showing: Cell<bool>,
    on_done: Box<dyn Fn()>,
}

impl Screen for Uninstaller {
    fn me(&self) -> &Weak<Uninstaller> {
        &self.me
    }
}

impl Uninstaller {
    /// `on_done` is called when an app is gone.
    pub fn new(on_done: impl Fn() + 'static) -> Rc<Uninstaller> {
        STYLE.with(|_| ());
        let veil = gtk::column(0).class("uninstall-veil");
        let card = Rc::new_cyclic(|me| Uninstaller {
            me: me.clone(),
            layer: gtk::overlay(&veil),
            title: gtk::label("").class("uninstall-title").left().wrapped(),
            text: gtk::label("").class("uninstall-text").left().wrapped().says(),
            cancel: gtk::button("Cancel").class("clip-key").class("uninstall-btn").hexpand(),
            yes: gtk::button("Uninstall").class("clip-key").class("uninstall-btn").class("ends").hexpand(),
            found: RefCell::default(),
            round: Cell::new(0),
            showing: Cell::new(false),
            on_done: Box::new(on_done),
        });
        let tap = gtk::click_gesture();
        tap.on("released", card.handler(|card, _| {
            card.close();
        }));
        veil.add_controller(tap);
        card.on_click(&card.cancel, |card| {
            card.close();
        });
        card.on_click(&card.yes, Uninstaller::begin);
        let content = gtk::column(12)
            .size(WIDTH, -1)
            .with(&card.title)
            .with(&card.text)
            .with(&gtk::row(10).with(&card.cancel).with(&card.yes));
        let content = content.class("prism-flyout-card").class("uninstall-card");
        // The glass alone would show the names of the apps behind it.
        let content = gtk::column(0).class("uninstall-back").with(&content).centered();
        card.layer.add_overlay(&content);
        card.layer.show(false);
        card
    }

    /// Takes the card away. False if there was none. What has begun goes on.
    pub fn close(&self) -> bool {
        self.round.set(self.round.get().wrapping_add(1));
        self.layer.show(false);
        self.showing.replace(false)
    }

    fn show(&self, title: &str, text: &str, button: &str, may_uninstall: bool) {
        self.title.set_text(title);
        self.text.set_text(text);
        self.cancel.set_button_text(button);
        self.yes.show(may_uninstall);
        self.layer.show(true);
        self.showing.set(true);
        self.cancel.focus();
    }

    /// Asks whether to uninstall the app that has this id, title and command.
    pub fn ask(&self, id: &str, title: &str, command: &str) {
        self.close();
        self.show(title, "Looking at the app…", "Cancel", false);
        let round = self.round.get();
        let (id, name, starts) = (id.to_string(), title.to_string(), command.to_string());
        let (title, command) = (name.clone(), starts.clone());
        self.work(move || uninstall::find(&id, &name, &starts), move |card, found| {
            if card.round.get() != round {
                return;
            }
            match &found {
                Some(app) => {
                    // One package can have several launchers, and then all of them go.
                    let what = if app.name == title { "the app".into() } else { format!("{} ({title})", app.name) };
                    let again = if app.is_download() { "" } else { " You can get it again in the App Store." };
                    card.show(&format!("Uninstall {title}?"), &format!("This removes {what} from this computer.{again}"), "Cancel", true);
                }
                None if uninstall::is_website(&command) => {
                    card.show(&title, "This is a website that was installed in the browser. Open it, and choose Uninstall in its menu.", "OK", false);
                }
                None => card.show(&title, "This belongs to AshlarOS or is only a shortcut, so it can't be uninstalled.", "OK", false),
            }
            card.found.replace(found);
        });
    }

    fn begin(&self) {
        let Some(app) = self.found.take() else { return };
        let name = app.name.clone();
        self.show(&format!("Uninstalling {name}"), "Removing the app…", "Hide", false);
        let (me, round) = (self.me.clone(), self.round.get());
        let work = move || {
            let _one = ONE.lock();
            app.uninstall()
        };
        // Not `work` of the screen: it also has to tell when Start or Home is closed by then.
        gtk::in_background(work, move |result| {
            let card = me.upgrade();
            let watched = card.as_ref().filter(|card| card.showing.get() && card.round.get() == round);
            let failed = format!("Could not uninstall {name}");
            match (&result, watched) {
                (Ok(()), Some(card)) => {
                    card.close();
                }
                (Err(error), Some(card)) => card.show(&failed, error, "OK", false),
                (Ok(()), None) => spawn(&["notify-send", "-a", "App Store", "-t", "4000", &format!("{name} is uninstalled")]),
                (Err(error), None) => spawn(&["notify-send", "-a", "App Store", &failed, error]),
            }
            if let Some(card) = card.filter(|_| result.is_ok()) {
                (card.on_done)();
            }
        });
    }
}
