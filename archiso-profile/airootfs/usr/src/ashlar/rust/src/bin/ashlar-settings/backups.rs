//! Settings → Backup: the user's files on their own Umbrel. The work is done by `ashlar-backup` (../../backup.rs).

use crate::app::{self, Pick, button, group, line, line_with, main_button, note, switch, title};
use crate::gtk::{self, Align, Line, Object};
use ashlar_native::backup::{self, Backup, PROGRAM, Umbrel};
use ashlar_native::{clock, each_line_after};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
enum Task {
    Connect,
    Copy,
    List,
    Restore,
    Disconnect,
}

enum News {
    Percent(u32),
    /// Whether it worked, and what was printed
    Done(Task, bool, Vec<String>),
    Found(Umbrel),
    /// No more will be found
    Searched,
}

/// An Umbrel in the list. The line for an address that the user types has none.
struct Place {
    address: Option<String>,
    line: Object,
    button: Object,
}

struct Page {
    /// Shown until an Umbrel is connected, and after that
    before: Object,
    after: Object,
    umbrel: Object,
    last: Object,
    daily: Object,
    state: Object,
    bar: Object,
    /// The Umbrels to choose from, the line for another address, and what is asked for once one is chosen
    umbrels: Object,
    places: RefCell<Vec<Place>>,
    chosen: Cell<Option<usize>>,
    searching: Cell<bool>,
    search: Object,
    address: Object,
    typing: Object,
    whose: Object,
    signing_in: Object,
    password: Object,
    restoring: Object,
    /// The list of dates is made anew each time.
    dates: Object,
    list: RefCell<Option<Object>>,
    names: RefCell<Vec<String>>,
    how: Cell<&'static str>,
    busy: Cell<bool>,
    news: RefCell<Option<Line<News>>>,
}

fn last_one(backup: &Backup) -> String {
    let state = backup.state();
    let mut text = match backup.last() {
        Some(time) => format!("Last one: {}. {}", clock::text_at(time, "%A, %B %-d, %-I:%M %p"), state.text("note")),
        None => "There is none yet.".into(),
    };
    if !state.text("problem").is_empty() {
        text = format!("{} The try after that did not work: {}", text.trim(), state.text("problem"));
    }
    text.trim().into()
}

impl Page {
    fn say(&self, text: &str) {
        self.state.set_text(text);
        self.state.show(!text.is_empty());
    }

    /// Shows what is so now.
    fn look(&self) {
        let backup = Backup::default();
        let on = backup.is_connected();
        self.before.show(!on);
        self.after.show(on);
        let state = backup.state();
        let machine = state.text("machine");
        let about = if machine.is_empty() { String::new() } else { format!(" ({machine})") };
        self.umbrel.set_text(&format!("Connected ✓  {}{about}", state.text("address")));
        self.last.set_text(&last_one(&backup));
    }

    /// Looks for the Umbrels in this network.
    fn seek(self: &Rc<Self>) {
        let Some(tell) = self.news.borrow().clone().filter(|_| !self.searching.replace(true)) else { return };
        for place in self.places.take() {
            self.umbrels.take_out(&place.line);
        }
        self.choose(None);
        self.offer(None);
        self.search.set_text("Looking for Umbrels in your network…");
        std::thread::spawn(move || {
            backup::find(|umbrel| tell.send(News::Found(umbrel)));
            tell.send(News::Searched);
        });
    }

    /// Adds a line to the list, or the last one, for an address to type.
    fn offer(self: &Rc<Self>, umbrel: Option<Umbrel>) {
        let at = self.places.borrow().len();
        let page = Rc::downgrade(self);
        let button = button("Choose", move || {
            if let Some(page) = page.upgrade() {
                page.choose(Some(at));
            }
        });
        let line = match &umbrel {
            Some(umbrel) => {
                let name = if umbrel.maker.is_empty() { "Umbrel" } else { &umbrel.maker };
                line(name, &format!("{} · {}", umbrel.address, umbrel.ip), &button)
            }
            None => line("Another address", "Type its name or IP address", &button),
        };
        self.umbrels.clone().with(&line);
        self.places.borrow_mut().push(Place { address: umbrel.map(|umbrel| umbrel.address), line, button });
        // Always in the same order, whoever answers first, and the line for another address is the last one.
        let places = self.places.borrow();
        let mut order: Vec<&Place> = places.iter().collect();
        order.sort_by_key(|place| place.address.as_ref().map_or((true, 0, ""), |name| (false, name.len(), name.as_str())));
        for place in order {
            self.umbrels.take_out(&place.line);
            self.umbrels.clone().with(&place.line);
        }
    }

    fn choose(&self, chosen: Option<usize>) {
        self.chosen.set(chosen);
        let places = self.places.borrow();
        for (at, place) in places.iter().enumerate() {
            let on = chosen == Some(at);
            place.button.set_button_text(if on { "Chosen ✓" } else { "Choose" });
            place.button.set_class("suggested-action", on);
        }
        let place = chosen.and_then(|at| places.get(at));
        let types = place.is_some_and(|place| place.address.is_none());
        self.typing.unfold(types);
        self.signing_in.unfold(place.is_some());
        let Some(place) = place else { return };
        self.say("");
        self.whose.set_text(&match &place.address {
            Some(address) => format!("The password of {address}, as on its web page"),
            None => "Its password, as on its web page".into(),
        });
        if types { &self.address } else { &self.password }.focus();
    }

    fn connect(&self) {
        let address = match self.chosen.get().and_then(|at| self.places.borrow().get(at).map(|place| place.address.clone())) {
            Some(Some(address)) => address,
            Some(None) => self.address.typed(),
            None => return,
        };
        let password = self.password.typed();
        self.password.clear_typed();
        self.start(Task::Connect, "Connecting…", &["connect", address.trim()], format!("{password}\n"));
    }

    /// Runs `ashlar-backup` with these words, unless it is at work already.
    fn start(&self, task: Task, says: &str, words: &[&str], input: String) {
        let Some(tell) = self.news.borrow().clone().filter(|_| !self.busy.replace(true)) else { return };
        // A backup goes on when the window is closed.
        app::set_busy(true);
        self.say(says);
        let show_bar = matches!(task, Task::Copy | Task::Restore);
        if show_bar {
            self.state.set_class("wait-text", false);
        }
        self.bar.set_meter(0.0);
        self.bar.show(show_bar);
        let words: Vec<String> = [PROGRAM].iter().chain(words).map(|word| word.to_string()).collect();
        std::thread::spawn(move || {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            let mut printed = Vec::new();
            let code = each_line_after(&words, &input, |line| match line.strip_prefix("progress ").and_then(|percent| percent.parse().ok()) {
                Some(percent) => tell.send(News::Percent(percent)),
                None => printed.push(line.to_string()),
            });
            tell.send(News::Done(task, code.is_ok_and(|code| code == Some(0)), printed));
        });
    }

    fn hear(self: &Rc<Self>, news: News) {
        let (task, worked, printed) = match news {
            News::Percent(percent) => return self.bar.set_meter(f64::from(percent) / 100.0),
            News::Found(umbrel) => return self.offer(Some(umbrel)),
            News::Searched => {
                self.searching.set(false);
                let found = self.places.borrow().iter().filter(|place| place.address.is_some()).count();
                return self.search.set_text(match found {
                    0 => "No Umbrel answered. Is it on, and in the same network as the device?",
                    _ => "Each has the name of the maker of its network adapter. With a USB adapter that is often not the computer's maker.",
                });
            }
            News::Done(task, worked, printed) => (task, worked, printed),
        };
        self.busy.set(false);
        self.bar.show(false);
        self.say(&if worked && matches!(task, Task::List | Task::Connect) { String::new() } else { printed.join(" ") });
        match task {
            // This also starts the timer.
            Task::Connect if worked => self.daily.switch_to(true),
            Task::List if worked => self.show_dates(printed),
            Task::Disconnect => {
                self.daily.switch_to(false);
                self.restoring.unfold(false);
            }
            _ => {}
        }
        self.look();
        app::set_busy(false);
        if task == Task::Disconnect && worked {
            self.seek();
        }
    }

    fn show_dates(&self, names: Vec<String>) {
        let names: Vec<String> = names.into_iter().filter(|name| !name.is_empty()).collect();
        if let Some(old) = self.list.take() {
            self.dates.remove(&old);
        }
        if names.is_empty() {
            self.say("There is no backup of this device on the Umbrel yet.");
            return;
        }
        let texts: Vec<String> = names.iter().map(|name| backup::readable(name)).collect();
        let list = gtk::choice(&texts, 0);
        self.dates.clone().with(&list);
        self.list.replace(Some(list));
        self.names.replace(names);
        self.restoring.unfold(true);
    }

    fn restore(&self) {
        let chosen = self.list.borrow().as_ref().map(|list| list.chosen());
        if let Some(name) = chosen.and_then(|at| self.names.borrow().get(at).cloned()) {
            self.start(Task::Restore, "Bringing the files back…", &["restore", &name, self.how.get()], String::new());
        }
    }
}

/// Saves a choice that takes effect with the next backup.
fn choice(key: &'static str, otherwise: bool) -> Object {
    switch(Backup::default().state().flag(key, otherwise), move |on| {
        let _ = Backup::default().set(key, on.into());
    })
}

pub fn page() -> Object {
    let backup = Backup::default();
    let state = note("");
    let shown = state.clone();
    let daily = switch(backup.state().flag("on", false), move |on| {
        let shown = shown.clone();
        // Whoever disconnects has no key anymore, and switches it off that way.
        gtk::in_background(move || if Backup::default().is_connected() || !on { Backup::default().switch(on) } else { Ok(()) }, move |done| {
            if let Err(problem) = done {
                shown.set_text(&problem);
                shown.show(true);
            }
        });
    });
    let page = Rc::new(Page {
        before: gtk::column(12),
        after: gtk::column(14),
        umbrel: note(""),
        last: note(""),
        daily,
        state,
        bar: gtk::progress_bar(),
        umbrels: group(&[]),
        places: RefCell::default(),
        chosen: Cell::new(None),
        searching: Cell::new(false),
        search: note(""),
        address: gtk::text_field("umbrel.local or 192.168.1.20").hexpand(),
        typing: gtk::folded(),
        whose: note(""),
        signing_in: gtk::folded(),
        password: gtk::password_field("Password of the Umbrel"),
        restoring: gtk::folded(),
        dates: gtk::column(0),
        list: RefCell::default(),
        names: RefCell::default(),
        how: Cell::new("missing"),
        busy: Cell::new(false),
        news: RefCell::default(),
    });
    let all = page.clone();
    let news = gtk::line(move |news| {
        all.hear(news);
        true
    });
    page.news.replace(news.ok());
    page.bar.show(false);
    page.say("");

    let all = page.clone();
    let connect = move || all.connect();
    let entered = connect.clone();
    page.password.on("activate", move |_| {
        entered();
        true
    });
    page.before
        .clone()
        .with(&note(
            "AshlarOS copies your files to the Umbrel in your home network, once a day while the device charges. The password \
             is needed once and is not saved. After that the device has a key that opens only its own backup folder.",
        ))
        .with(&page.umbrels)
        .with(&page.search)
        .with(&page.typing)
        .with(&page.signing_in);
    page.typing.set_folded(&page.address);
    let all = page.clone();
    let again = button("Look Again", move || all.seek());
    page.signing_in.set_folded(&gtk::column(12).with(&page.whose).with(&page.password).with(&main_button("Connect", connect).halign(Align::Start)));
    page.before.clone().with(&group(&[&line("Not in the list?", "It has to be on, and in the same network", &again)]));

    let all = page.clone();
    let copy = main_button("Back Up Now", move || all.start(Task::Copy, "Backing up… You can close this window.", &["now"], String::new()));
    let all = page.clone();
    let disconnect = button("Disconnect", move || all.start(Task::Disconnect, "", &["disconnect"], String::new())).class("ends");

    // Each folder has a switch, and new ones are copied, too.
    let folders = backup.folders().into_iter().fold(gtk::column(0), |lines, name| {
        let on = switch(!backup.is_left_out(&name), {
            let name = name.clone();
            move |on| {
                let _ = Backup::default().leave_out(&name, !on);
            }
        });
        lines.with(&line(&name, "", &on))
    });
    let choosing = gtk::folded();
    choosing.set_folded(&folders);
    let opened = choosing.clone();
    let choose = button("Choose", move || opened.unfold(!opened.is_unfolded()));

    let all = page.clone();
    let show = button("Show Backups", move || all.start(Task::List, "Looking at the Umbrel…", &["list"], String::new()));
    let ways = [("missing", "Only what is missing"), ("all", "Everything as it was then"), ("folder", "Into a new folder")];
    let all = page.clone();
    let how = Pick::new(&ways, "missing", move |how| all.how.set(how));
    let all = page.clone();
    let restore = main_button("Restore", move || all.restore());
    page.restoring.set_folded(
        &gtk::column(0)
            .with(&line("From", "", &page.dates))
            .with(&line("Bring back", "", &how.list))
            .with(&line("Replaced files", "Are kept in a hidden folder", &restore)),
    );
    page.after
        .clone()
        .with(&group(&[
            &line_with("Umbrel", Some(&page.umbrel), &disconnect),
            &line("Every day", "While the device charges at home", &page.daily),
            &line_with("Backup", Some(&page.last), &copy),
        ]))
        .with(&title("What Is Copied"))
        .with(&group(&[
            &line("Your folders", "All folders in Files, also new ones", &choose),
            &choosing,
            &line("Settings and saved games", "Home, taskbar, theme, keyboard and games", &choice("settings", true)),
            &line("AI chats", "Claude Code, Codex and Antigravity, without their sign-ins", &choice("chats", false)),
        ]))
        .with(&note(
            "Your files are in the Umbrel's Files app, in the folder AshlarOS-Backup, and whoever can open the Umbrel can read \
             them. Saved passwords, sign-ins and Brave's data are not copied: Brave has its own Sync. Older versions are kept for up \
             to a year.",
        ))
        .with(&title("Bring Files Back"))
        .with(&group(&[&line("Backups on the Umbrel", "", &show), &page.restoring]));
    page.look();
    if !backup.is_connected() {
        page.seek();
    }
    gtk::column(14)
        .class("settings-content")
        .margins(18, 18, 22)
        .with(&title("Backup to Your Umbrel"))
        .with(&page.before)
        .with(&page.state)
        .with(&page.bar)
        .with(&page.after)
}
