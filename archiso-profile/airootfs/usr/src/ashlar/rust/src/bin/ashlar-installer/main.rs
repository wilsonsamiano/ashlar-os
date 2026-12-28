//! ashlar-installer — installs AshlarOS from the USB drive, or upgrades it. The work is done by
//! /usr/local/sbin/ashlar-install-backend; which drives there are is in ../../drives.rs.

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;

use ashlar_native::drives::{Drive, Kind, Step, drives, step};
use ashlar_native::{each_line, spawn};
use gtk::Object;
use std::cell::{Cell, RefCell};
use std::process::ExitCode;
use std::rc::Rc;

const ID: &str = "com.ashlar.Installer";
const BACKEND: &str = "/usr/local/sbin/ashlar-install-backend";

struct Installer {
    drives: Vec<Drive>,
    list: Object,
    keep: Object,
    /// The page with the choices, and the one that asks once more
    choices: Object,
    question: Object,
    heading: Object,
    details: Object,
    sure: Object,
    install: Object,
    upgrade: Object,
    reboot: Object,
    bar: Object,
    state: Object,
    /// The drive that was asked about, and whether it is only upgraded
    asked: RefCell<Option<(Drive, bool)>>,
    works: Cell<bool>,
}

impl Installer {
    fn new() -> Rc<Installer> {
        let drives = drives();
        let has = !drives.is_empty();
        let texts = if has { drives.iter().map(Drive::text).collect() } else { vec!["No drive to install on was found".to_string()] };
        let list = gtk::choice(&texts, 0);
        list.enable(has);
        let install = gtk::button("Erase the drive and install").class("destructive-action");
        install.enable(has);
        let upgrade = gtk::button("Upgrade and keep my files");
        upgrade.show(drives.iter().any(|drive| drive.has_ashlar));
        let reboot = app::main_button("Restart now", || spawn(&["systemctl", "reboot"]));
        let bar = gtk::meter();
        for hidden in [&reboot, &bar] {
            hidden.show(false);
        }
        let installer = Rc::new(Installer {
            list,
            keep: gtk::check_box("Copy the sign-ins of this USB session", true),
            choices: gtk::column(14),
            question: gtk::column(14),
            heading: app::title(""),
            details: app::text(""),
            sure: gtk::button(""),
            install,
            upgrade,
            reboot,
            bar,
            state: app::text(""),
            asked: RefCell::default(),
            works: Cell::new(false),
            drives,
        });
        installer.fill();
        installer
    }

    /// The window lives as long as the program, so its buttons may hold on to all of this.
    fn fill(self: &Rc<Self>) {
        let me = self.clone();
        let install = app::on_click(self.install.clone(), move || me.ask(false));
        let me = self.clone();
        let upgrade = app::on_click(self.upgrade.clone(), move || me.ask(true));
        self.choices
            .clone()
            .with(&app::text(
                "This copies AshlarOS from the USB drive to the built-in storage. It takes about 5 to 15 minutes. Keep the Surface \
                 plugged in and the USB drive connected.",
            ))
            .with(&app::text("1.  Choose where to install").class("heading"))
            .with(&self.list)
            .with(&app::text("2.  Choose what to keep").class("heading"))
            .with(&self.keep)
            .with(&app::note("Wi-Fi, Brave and Tailscale. An upgrade keeps those that are on the drive."))
            .with(&app::text("3.  Install").class("heading"))
            .with(&gtk::app::wrapping_row(10).wrap(&install).wrap(&upgrade));
        let me = self.clone();
        let back = app::button("Cancel", move || me.show_question(false));
        let me = self.clone();
        let sure = app::on_click(self.sure.clone(), move || me.start());
        self.question
            .clone()
            .with(&self.heading)
            .with(&self.details)
            .with(&gtk::app::wrapping_row(10).wrap(&back).wrap(&sure))
            .show(false);
    }

    fn show_question(&self, show: bool) {
        self.question.show(show);
        self.choices.show(!show);
        self.state.set_text("");
    }

    fn ask(&self, upgrade: bool) {
        let Some(drive) = self.drives.get(self.list.chosen()) else { return };
        if upgrade && !drive.has_ashlar {
            return self.state.set_text("That drive has no AshlarOS to upgrade. Choose another drive, or erase and install.");
        }
        self.show_question(true);
        let outside = if drive.kind == Kind::BuiltIn { "" } else { "This is not the storage inside the tablet.\n\n" };
        if upgrade {
            self.heading.set_text("Upgrade AshlarOS?");
            self.details.set_text(&format!(
                "{}\n\nEverything in your home folder stays: documents, pictures, passwords and settings.\n\nSystem apps you added \
                 yourself may need installing again. They are listed in apps-to-reinstall.txt in your home folder.",
                drive.full_text()
            ));
            self.sure.set_button_text("Upgrade");
        } else {
            self.heading.set_text("Erase everything on this drive?");
            self.details.set_text(&format!(
                "{}\n\n{outside}Every system, app and file on it will be deleted for good. This cannot be undone.",
                drive.full_text()
            ));
            self.sure.set_button_text("Erase and install");
        }
        self.sure.set_class("destructive-action", !upgrade);
        self.sure.set_class("suggested-action", upgrade);
        *self.asked.borrow_mut() = Some((drive.clone(), upgrade));
    }

    fn start(self: &Rc<Self>) {
        // Taken, so that a second tap starts nothing
        let Some((drive, upgrade)) = self.asked.borrow_mut().take() else { return };
        self.show_question(false);
        let me = self.clone();
        let steps = gtk::line(move |(done, text): (f64, String)| {
            me.bar.set_meter(done);
            me.state.set_text(&format!("{:.0} %  —  {text}", done * 100.0));
            true
        });
        let Ok(steps) = steps else { return self.state.set_text("Install failed: too many files are open.") };
        self.set_working(true);
        self.bar.set_meter(0.0);
        self.bar.show(true);
        self.state.set_text("Starting…");
        let mut words = vec!["sudo".to_string(), BACKEND.into(), drive.path];
        if upgrade {
            words.push("--upgrade".into());
        } else if self.keep.is_checked() {
            words.push("--preserve-data".into());
        }
        let work = move || {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            let mut last = String::new();
            let end = each_line(&words, |line| match step(line) {
                Step::At(done, text) => steps.send((done, text)),
                // What the script itself says went wrong counts more than what other programs print after it.
                Step::Other(text) if !last.starts_with("ERROR:") || text.starts_with("ERROR:") => last = text,
                Step::Other(_) => {}
            });
            match end {
                Ok(Some(0)) => Ok(()),
                Ok(_) if last.is_empty() => Err("the installer stopped".to_string()),
                Ok(_) => Err(last.trim_start_matches("ERROR:").trim().to_string()),
                Err(error) => Err(error.to_string()),
            }
        };
        let me = self.clone();
        gtk::in_background(work, move |end| me.finish(end));
    }

    fn set_working(&self, works: bool) {
        self.works.set(works);
        for part in [&self.install, &self.upgrade, &self.list, &self.keep] {
            part.enable(!works);
        }
    }

    fn finish(&self, end: Result<(), String>) {
        match end {
            Ok(()) => {
                // Everything stays switched off: there is nothing left to do but restart.
                self.works.set(false);
                self.bar.set_meter(1.0);
                self.state.set_text("✓ Done! Unplug the USB drive, then tap Restart now.");
                self.reboot.show(true);
            }
            Err(why) => {
                self.set_working(false);
                self.bar.show(false);
                self.state.set_text(&format!("Install failed: {why}"));
            }
        }
    }
}

fn main() -> ExitCode {
    let Some(listener) = app::only_one(ID, &[]) else { return ExitCode::SUCCESS };
    gtk::app::name_program(ID);
    if !gtk::start() {
        eprintln!("ashlar-installer: there is no screen to draw on");
        return ExitCode::FAILURE;
    }
    app::follow_theme();
    let window = gtk::app::window("Install Ashlar OS", 720, 640).size(360, 300);
    let installer = Installer::new();
    let page = gtk::column(14)
        .with(&app::title("Install AshlarOS on this Surface"))
        .with(&installer.choices)
        .with(&installer.question)
        .with(&installer.bar)
        .with(&installer.state)
        .with(&gtk::app::wrapping_row(10).wrap(&installer.reboot))
        .margins(22, 24, 22);
    let whole = gtk::column(0).with(&gtk::app::header_bar(&gtk::label("Install Ashlar OS").class("heading")));
    window.set_content(&whole.with(&gtk::scroller(&page, false).class("ashlar-body").vexpand()));
    // Closed halfway, the drive would be left without a system that starts.
    window.on("close-request", move |_| {
        if !installer.works.get() {
            std::process::exit(0);
        }
        installer.state.set_text("AshlarOS is still being installed. Keep this window open until it is done.");
        true
    });
    window.fills_upright_screen();
    window.present();
    app::when_asked(listener, move |_| {
        window.present();
        app::bring_forward(ID);
    });
    gtk::run_main_loop();
    ExitCode::SUCCESS
}
