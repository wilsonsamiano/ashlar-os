//! The updater: AshlarOS itself, packages of Arch, Brave, the games and Flathub apps

use crate::app::{self, button, main_button, note, text, title};
use crate::gtk::{self, Line, Object, app as window};
use ashlar_native::{output, spawn};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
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
    busy: Cell<bool>,
    /// What to do after "Confirm"
    only_os: Cell<bool>,
    news: RefCell<Option<Line<News>>>,
}

fn there_is(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|folder| folder.join(program).is_file()))
}

/// Looks for updates.
fn check() -> News {
    let mut found = Vec::new();
    let answer = output(90, &["/usr/local/sbin/ashlar-self-update", "--check"]).1;
    let answer = answer.lines().last().unwrap_or_default().trim();
    if answer == "update" {
        found.push("[AshlarOS] New version — tap Update AshlarOS".to_string());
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
        // One pipe for everything it prints, in the order in which it does
        let child = Command::new("/bin/bash")
            .args(["-c", "exec \"$@\" 2>&1", "bash"])
            .args(&words)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn();
        let code = child.and_then(|mut child| {
            let printed = child.stdout.take().map(BufReader::new);
            for line in printed.into_iter().flat_map(|printed| printed.split(b'\n')).map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line);
                // A progress meter writes over its own line.
                let line = line.trim_end().rsplit('\r').next().unwrap_or_default();
                if !line.trim().is_empty() {
                    tell.send(News::Line(line.to_string()));
                }
            }
            Ok(child.wait()?.code())
        });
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
                if !found.is_empty() {
                    let updates = if found.len() == 1 { "update" } else { "updates" };
                    self.set_busy(false, &format!("{} {updates} available.", found.len()));
                } else if failed {
                    self.log("✗ Could not reach the package servers.");
                    self.set_busy(false, "Update check failed. Check Wi-Fi, then try again.");
                } else {
                    self.log("✓ Nothing to update.");
                    self.set_busy(false, "✓ Everything is up to date. Update All can still refresh Brave and the games.");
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
        state: text("Tap Check Updates to see what is new."),
        bar: gtk::meter(),
        log: gtk::text_view().as_log(),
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
    for hidden in [&updater.bar, &updater.confirm, &updater.restart] {
        hidden.show(false);
    }
    updater.log.add_line("Updater ready.", false);
    let all = updater.clone();
    app::on_click(updater.confirm.clone(), move || all.update(all.only_os.get(), false));
    let all = updater.clone();
    let os = main_button("⬇ Update AshlarOS", move || all.update(true, true));
    let all = updater.clone();
    let look = button("🔍 Check Updates", move || all.start("Checking for updates…", "→ Checking for available updates…", |_| check()));
    let all = updater.clone();
    let everything = button("⬇ Update All", move || all.update(false, true));
    let store = button("🛒 Store Updates", || spawn(&["/usr/local/bin/ashlar-store", "--updates"]));
    gtk::column(12)
        .with(&title("Graphical System & App Updates"))
        .with(&note(
            "Update AshlarOS brings in the newest fixes. It is a small download. Your files, and changes you made to \
             AshlarOS on this tablet, are kept. Update All also updates every app and system package, which can be a \
             large download.",
        ))
        .with(&os)
        .with(&window::wrapping_row(8).wrap(&look.hexpand()).wrap(&everything.hexpand()).wrap(&store))
        .with(&updater.bar)
        .with(&updater.state)
        .with(&updater.confirm)
        .with(&updater.restart)
        .with(&gtk::scroller(&updater.log, false).at_least(150))
}
