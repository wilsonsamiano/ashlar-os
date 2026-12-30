//! The updater: AshlarOS itself, packages of Arch, Brave, the games and Flathub apps

use crate::app::{self, button, group, line_with, main_button, note};
use crate::gtk::{self, Line, Object, app as window};
use ashlar_native::recipes::there_is;
use ashlar_native::{each_line, output, spawn};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::thread;

/// What the thread that works has to say
enum News {
    Line(String),
    Checked { found: Vec<String>, failed: bool, mine: bool },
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
    busy: Cell<bool>,
    /// What to do after "Confirm"
    only_os: Cell<bool>,
    news: RefCell<Option<Line<News>>>,
}

/// Looks for updates.
fn check() -> News {
    let mut found = Vec::new();
    let answer = output(90, &["/usr/local/sbin/ashlar-self-update", "--check"]).1;
    let answer = answer.lines().last().unwrap_or_default().trim();
    if answer == "update" {
        found.push("[AshlarOS] New version — a small download".to_string());
    }
    let mut failed = answer == "unknown";
    let mut add = |name: &str, printed: &str| {
        found.extend(printed.lines().map(str::trim).filter(|line| !line.is_empty()).map(|line| format!("[{name}] {line}")));
    };
    if there_is("pacman") {
        let (worked, printed) = output(90, &["sudo", "/usr/local/sbin/ashlar-updater", "list"]);
        failed |= !worked;
        if worked {
            add("Arch", &printed);
        }
    }
    if there_is("flatpak") {
        let (worked, printed) = output(25, &["flatpak", "remote-ls", "--updates", "--columns=name,version"]);
        if worked {
            add("Flatpak", &printed);
        }
    }
    News::Checked { found, failed, mine: answer == "mine" }
}

/// Installs updates, and tells every line that is printed meanwhile.
fn install(only_os: bool, ask: bool, tell: &Line<News>) -> News {
    let mut os = vec!["sudo", "/usr/local/sbin/ashlar-updater", "os"];
    os.extend(ask.then_some("--ask"));
    let mut steps = vec![("AshlarOS", os)];
    if !only_os {
        steps.push(("system packages, Brave and games", vec!["sudo", "/usr/local/sbin/ashlar-updater", "apply"]));
        if there_is("flatpak") {
            steps.push(("Flathub App Updates", vec!["flatpak", "update", "--user", "-y"]));
        }
    }
    let mut all_worked = true;
    for (name, words) in steps {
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
        if busy {
            let updater = self.clone();
            gtk::every(120, move || {
                updater.bar.pulse();
                updater.busy.get()
            });
        }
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
            News::Checked { found, failed, mine } => {
                if mine {
                    self.log("✓ AshlarOS: your changes from this tablet are on GitHub, and nothing else is new.");
                }
                for line in found.iter().take(40) {
                    self.log(&format!("  • {line}"));
                }
                let only = found.iter().filter(|line| line.starts_with("[AshlarOS]")).count();
                if !found.is_empty() {
                    let updates = if found.len() == 1 { "update" } else { "updates" };
                    self.set_busy(false, &format!("{} {updates} available.", found.len()));
                    self.os.show(only > 0);
                    self.all.show(true);
                } else if failed {
                    self.log("✗ Could not reach the package servers.");
                    self.set_busy(false, "Update check failed. Check Wi-Fi, then try again.");
                } else {
                    self.log("✓ Nothing to update.");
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
                let says = if worked { "✓ Updated. Restart the tablet to finish." } else { "Something did not update. The details are below." };
                self.log(says);
                self.restart.show(worked);
                self.set_busy(false, says);
            }
        }
    }
}

pub fn part() -> Object {
    let updater = Rc::new(Updater {
        state: note("Your files and your own changes to AshlarOS are kept."),
        bar: gtk::meter(),
        log: gtk::text_view().as_log(),
        os: gtk::button("Only AshlarOS"),
        all: gtk::button("Update Everything").class("suggested-action"),
        details: gtk::column(0),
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
    for hidden in [&updater.bar, &updater.confirm, &updater.restart, &updater.os, &updater.all, &updater.details] {
        hidden.show(false);
    }
    let all = updater.clone();
    app::on_click(updater.confirm.clone(), move || all.update(all.only_os.get(), false));
    let all = updater.clone();
    app::on_click(updater.os.clone(), move || all.update(true, true));
    let all = updater.clone();
    app::on_click(updater.all.clone(), move || all.update(false, true));
    let all = updater.clone();
    let look = button("Check Now", move || all.start("Checking for updates…", "→ Checking for available updates…", |_| check()));
    updater.details.clone().with(&gtk::scroller(&updater.log, false).at_least(150));
    gtk::column(12)
        .with(&group(&[&line_with("AshlarOS, apps and games", Some(&updater.state), &look)]))
        .with(&updater.bar)
        .with(&window::wrapping_row(8).wrap(&updater.all).wrap(&updater.os).wrap(&updater.confirm).wrap(&updater.restart))
        .with(&updater.details)
}
