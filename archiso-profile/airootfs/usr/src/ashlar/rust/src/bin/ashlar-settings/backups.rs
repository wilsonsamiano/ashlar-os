//! Settings → Backup: the user's files on their own Umbrel. The work is done by `ashlar-backup` (../../backup.rs).

use crate::app::{self, Pick, button, group, line, line_with, main_button, note, switch, title};
use crate::gtk::{self, Line, Object, app as window};
use ashlar_native::backup::{self, Backup, PROGRAM, USUAL_ADDRESS};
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

    /// Runs `ashlar-backup` with these words, unless it is at work already.
    fn start(&self, task: Task, says: &str, words: &[&str], input: String) {
        let Some(tell) = self.news.borrow().clone().filter(|_| !self.busy.replace(true)) else { return };
        // A backup goes on when the window is closed.
        app::set_busy(true);
        self.say(says);
        self.bar.set_meter(0.0);
        self.bar.show(matches!(task, Task::Copy | Task::Restore));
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

    fn hear(&self, news: News) {
        let (task, worked, printed) = match news {
            News::Percent(percent) => return self.bar.set_meter(f64::from(percent) / 100.0),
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
    }

    fn show_dates(&self, names: Vec<String>) {
        let names: Vec<String> = names.into_iter().filter(|name| !name.is_empty()).collect();
        if let Some(old) = self.list.take() {
            self.dates.remove(&old);
        }
        if names.is_empty() {
            self.say("There is no backup of this tablet on the Umbrel yet.");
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
        bar: gtk::meter(),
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

    let address = gtk::text_field("Address").hexpand();
    address.type_in(USUAL_ADDRESS);
    let (all, typed) = (page.clone(), address.clone());
    let connect = move || {
        let password = all.password.typed();
        all.password.clear_typed();
        all.start(Task::Connect, "Connecting…", &["connect", typed.typed().trim()], format!("{password}\n"));
    };
    let entered = connect.clone();
    page.password.on("activate", move |_| {
        entered();
        true
    });
    page.before
        .clone()
        .with(&note(
            "AshlarOS copies your files to the Umbrel in your home network, once a day while the tablet charges. The password \
             is needed once and is not saved. After that the tablet has a key that opens only its own backup folder.",
        ))
        .with(&address)
        .with(&page.password)
        .with(&window::wrapping_row(8).wrap(&main_button("Connect", connect)));

    let all = page.clone();
    let copy = main_button("Back Up Now", move || all.start(Task::Copy, "Backing up… You can close this window.", &["now"], String::new()));
    let all = page.clone();
    let disconnect = button("Disconnect", move || all.start(Task::Disconnect, "", &["disconnect"], String::new()));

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
            &line("Every day", "While the tablet charges at home", &page.daily),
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
    gtk::column(14)
        .class("settings-content")
        .margins(18, 18, 22)
        .with(&title("Backup to Your Umbrel"))
        .with(&page.before)
        .with(&page.state)
        .with(&page.bar)
        .with(&page.after)
}
