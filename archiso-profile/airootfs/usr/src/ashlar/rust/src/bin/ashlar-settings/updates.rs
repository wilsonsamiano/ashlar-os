//! The updater: AshlarOS itself, packages of Arch, Brave, the games and Flathub apps

use crate::app::{self, button, group, line_unfolds, line_with, main_button, note};
use crate::gtk::{self, Line, Object, app as window};
use crate::update_list;
use ashlar_native::recipes::there_is;
use ashlar_native::updates::{self, Found};
use ashlar_native::{each_line, spawn};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::thread;

/// What the thread that works has to say
enum News {
    Line(String),
    /// What it works on now
    Step(&'static str),
    Checked(Found),
    /// Files were changed here and on GitHub, and the user has to say which stay.
    Asks { only_os: bool },
    Finished(bool),
}

struct Updater {
    state: Object,
    bar: Object,
    log: Object,
    confirm: Object,
    restart: Object,
    /// Only there once it is known what is new
    os: Object,
    all: Object,
    details: Object,
    /// Where the list of updates goes, and the list
    found: Object,
    shown: RefCell<Option<Object>>,
    busy: Cell<bool>,
    /// What to do after "Confirm"
    only_os: Cell<bool>,
    news: RefCell<Option<Line<News>>>,
}

/// Installs updates, and tells every line that is printed meanwhile.
fn install(only_os: bool, ask: bool, tell: &Line<News>) -> News {
    let mut os = vec!["sudo", "/usr/local/sbin/ashlar-updater", "os"];
    os.extend(ask.then_some("--ask"));
    let mut steps = vec![("AshlarOS", "Updating AshlarOS…", os)];
    if !only_os {
        steps.push(("the system and apps", "Updating the system and apps…", vec!["sudo", "/usr/local/sbin/ashlar-updater", "apply"]));
        if there_is("flatpak") {
            steps.push(("apps from Flathub", "Updating apps from Flathub…", vec!["flatpak", "update", "--user", "-y"]));
        }
    }
    let mut all_worked = true;
    for (name, says, words) in steps {
        tell.send(News::Step(says));
        tell.send(News::Line(format!("==> Updating {name}…")));
        let code = each_line(&words, |line| tell.send(News::Line(line.to_string())));
        match code {
            Ok(Some(4)) if name == "AshlarOS" => return News::Asks { only_os },
            Ok(code) => all_worked &= code == Some(0),
            Err(error) => {
                all_worked = false;
                tell.send(News::Line(format!("[warn] {name}: {error}")));
            }
        }
    }
    News::Finished(all_worked)
}

impl Updater {
    fn log(&self, line: &str) {
        self.log.add_line(line, line.starts_with('✓'));
    }

    /// Shows these updates in the place of those from before.
    fn list(&self, found: Option<&Found>) {
        if let Some(old) = self.shown.take() {
            self.found.take_out(&old);
        }
        let list = found.filter(|found| !found.is_empty()).map(update_list::list);
        self.found.show(list.is_some());
        self.shown.replace(list.inspect(|list| drop(self.found.clone().with(list))));
    }

    fn set_busy(self: &Rc<Self>, busy: bool, says: &str) {
        self.busy.set(busy);
        app::set_busy(busy);
        self.state.set_text(says);
        self.state.set_class("update-done", says.starts_with('✓'));
        self.confirm.show(false);
        self.bar.show(busy);
        self.details.show(true);
        if busy {
            self.os.show(false);
            self.all.show(false);
        }
        self.bar.spin(busy);
    }

    /// Does the work on another thread, unless there is some already.
    fn start(self: &Rc<Self>, says: &str, first: &str, work: impl FnOnce(&Line<News>) -> News + Send + 'static) {
        let Some(tell) = self.news.borrow().clone().filter(|_| !self.busy.get()) else { return };
        self.log(first);
        self.set_busy(true, says);
        thread::spawn(move || {
            let result = work(&tell);
            tell.send(result);
        });
    }

    fn update(self: &Rc<Self>, only_os: bool, ask: bool) {
        let says = if only_os { "Updating AshlarOS…" } else { "Installing all updates…" };
        self.start(says, "→ Starting the update…", move |tell| install(only_os, ask, tell));
    }

    fn hear(self: &Rc<Self>, news: News) {
        match news {
            News::Line(line) => self.log(&line),
            News::Step(says) => self.state.set_text(says),
            News::Checked(found) => {
                self.list(Some(&found));
                if found.is_from_here {
                    self.log("✓ AshlarOS: the newest version is what was made on this device.");
                }
                self.log(&found.summary());
                let missing = if found.failed { " Not everything could be checked. Is the Wi-Fi on?" } else { "" };
                if !found.is_empty() {
                    self.set_busy(false, &format!("{}.{missing}", found.summary()));
                    self.os.show(found.os.is_some() && !(found.apps.is_empty() && found.system.is_empty()));
                    self.all.show(true);
                } else if found.failed {
                    self.set_busy(false, "Could not look for updates. Check the Wi-Fi, then try again.");
                } else {
                    self.set_busy(false, "✓ Everything is up to date.");
                }
            }
            News::Asks { only_os } => {
                self.set_busy(
                    false,
                    "Some files were changed here and on GitHub. Confirm to use the GitHub version. A copy of yours is saved in Downloads.",
                );
                self.only_os.set(only_os);
                self.confirm.show(true);
            }
            News::Finished(worked) => {
                let says = if worked { "✓ Updated. Restart the device to finish." } else { "Something did not update. See Technical Details." };
                self.log(says);
                self.restart.show(worked);
                if worked {
                    self.list(None);
                }
                self.set_busy(false, says);
            }
        }
    }
}

pub fn part() -> Object {
    let updater = Rc::new(Updater {
        state: note("Your files and your own changes to AshlarOS are kept."),
        bar: gtk::wait_bar(),
        log: gtk::text_view().as_log(),
        os: gtk::button("Only AshlarOS"),
        all: gtk::button("Update Everything").class("suggested-action"),
        details: gtk::column(0),
        found: gtk::column(0),
        shown: RefCell::new(None),
        confirm: gtk::button("Confirm").class("suggested-action"),
        restart: main_button("Restart now", || spawn(&["systemctl", "reboot"])),
        busy: Cell::new(false),
        only_os: Cell::new(true),
        news: RefCell::new(None),
    });
    let all = updater.clone();
    let line = gtk::line(move |news| {
        all.hear(news);
        true
    });
    updater.news.replace(line.ok());
    for hidden in [&updater.bar, &updater.confirm, &updater.restart, &updater.os, &updater.all, &updater.details, &updater.found] {
        hidden.show(false);
    }
    let all = updater.clone();
    app::on_click(updater.confirm.clone(), move || all.update(all.only_os.get(), false));
    let all = updater.clone();
    app::on_click(updater.os.clone(), move || all.update(true, true));
    let all = updater.clone();
    app::on_click(updater.all.clone(), move || all.update(false, true));
    let all = updater.clone();
    let look = button("Check Now", move || all.start("Checking for updates…", "→ Checking for available updates…", |_| News::Checked(updates::look())));
    let log = gtk::scroller(&updater.log, false).at_least(150);
    updater.details.clone().with(&group(&[&line_unfolds("Technical Details", "What the updater is doing, word for word", &log)]));
    gtk::column(12)
        .with(&group(&[&line_with("AshlarOS, apps and games", Some(&updater.state), &look)]))
        .with(&updater.bar)
        .with(&window::wrapping_row(8).wrap(&updater.all).wrap(&updater.os).wrap(&updater.confirm).wrap(&updater.restart))
        .with(&updater.found)
        .with(&updater.details)
}
