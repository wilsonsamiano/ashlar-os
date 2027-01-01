//! Which files of AshlarOS were edited on this tablet, and the chosen ones saved as one file to send

use crate::app::{button, group, line, main_button, note, text};
use crate::gtk::{self, Object, app as window};
use crate::pages::{at_top, has};
use ashlar_native::json::Json;
use ashlar_native::{home, output, spawn};
use std::cell::RefCell;
use std::process::{Command, Stdio};
use std::rc::Rc;

const TOOL: &str = "/usr/local/bin/ashlar-changes";
const FAILED: &str = "That did not work. Try again.";

struct Changes {
    show: Object,
    rows: Object,
    shown: RefCell<Vec<Object>>,
    save: Object,
    folder: Object,
    state: Object,
    /// The path of every file that can be sent, and its box to tick
    ticks: RefCell<Vec<(String, Object)>>,
}

/// What the tool printed; as an error, the last thing it complained about
fn list() -> Result<Json, String> {
    let done = Command::new("timeout").args(["180", TOOL, "--json"]).stdin(Stdio::null()).output().map_err(|_| FAILED.to_string())?;
    if done.status.success() {
        return Json::parse(&String::from_utf8_lossy(&done.stdout)).ok_or(FAILED.into());
    }
    let complaint = String::from_utf8_lossy(&done.stderr).trim().lines().last().map(str::to_string);
    Err(complaint.unwrap_or(FAILED.into()))
}

impl Changes {
    fn add(&self, row: Object) {
        self.rows.clone().with(&row);
        self.shown.borrow_mut().push(row);
    }

    fn update_save(&self) {
        self.save.enable(self.ticks.borrow().iter().any(|(_, tick)| tick.is_checked()));
    }

    fn compare(self: &Rc<Self>) {
        for row in self.shown.take() {
            self.rows.take_out(&row);
        }
        self.ticks.take();
        self.save.show(false);
        self.folder.show(false);
        self.show.enable(false);
        self.rows.show(true);
        self.state.show(true);
        self.state.set_class("update-done", false);
        self.state.set_text("Comparing with the original AshlarOS files…");
        let all = self.clone();
        gtk::in_background(list, move |found| {
            all.show.enable(true);
            match found {
                Ok(found) => all.list(&found),
                Err(why) => all.state.set_text(&why),
            }
        });
    }

    fn list(self: &Rc<Self>, found: &Json) {
        let changes = found.get("changes").map(Json::list).unwrap_or_default();
        let sent: Vec<_> = changes.iter().filter(|change| has(change, "uploaded")).collect();
        let to_send: Vec<_> = changes.iter().filter(|change| !has(change, "uploaded") && !has(change, "skipped")).collect();
        for change in &sent {
            self.add(text(&format!("✓ /{} is on GitHub", change.text("path"))).class("update-done"));
        }
        for change in &to_send {
            self.add(self.row(change));
        }
        for change in changes.iter().filter(|change| !has(change, "uploaded") && has(change, "skipped")) {
            self.add(note(&format!("Left out: /{}, because {}.", change.text("path"), change.text("skipped"))));
        }
        let packages: Vec<String> = found.get("packages").map(Json::list).unwrap_or_default().iter().filter_map(|name| match name {
            Json::Text(name) => Some(name.clone()),
            _ => None,
        }).collect();
        if !packages.is_empty() && !to_send.is_empty() {
            self.add(note(&format!("The names of these added packages are included: {}", packages.join(", "))));
        }
        self.save.show(!to_send.is_empty());
        self.update_save();
        self.state.set_class("update-done", to_send.is_empty() && !sent.is_empty());
        self.state.set_text(match (to_send.is_empty(), sent.is_empty()) {
            (false, _) => "Untick what you don't want to send. Tap a name to see the exact text.",
            (true, false) => "✓ All your changes are on GitHub.",
            (true, true) => "No changes to send.",
        });
    }

    /// A box to tick, and the name of the file, which unfolds the text below it
    fn row(self: &Rc<Self>, change: &Json) -> Object {
        let tick = at_top(gtk::check_box("", true));
        let all = Rc::downgrade(self);
        tick.on("toggled", move |_| {
            if let Some(all) = all.upgrade() {
                all.update_save();
            }
            true
        });
        self.ticks.borrow_mut().push((change.text("path").to_string(), tick.clone()));

        // Not GTK's own expander: it only keeps room for one line of the name, and the next ones cover the text below.
        let arrow = at_top(gtk::icon_or("pan-end-symbolic", 16, "›"));
        let name = text(&format!("/{} ({})", change.text("path"), change.text("kind")));
        let opener = window::toggle_button_with(&gtk::row(6).with(&arrow).with(&name)).class("flat");
        let below = gtk::column(6).hexpand().with(&opener);
        // The text is made only when somebody wants to see it.
        let (diff, place, made, open) = (change.text("diff").to_string(), below.clone(), RefCell::new(None), opener.clone());
        opener.on("toggled", move |_| {
            let on = open.is_on();
            arrow.set_icon(if on { "pan-down-symbolic" } else { "pan-end-symbolic" });
            let mut made = made.borrow_mut();
            made.get_or_insert_with(|| {
                let view = gtk::text_view().as_log();
                view.show_end_of(&diff);
                let scroller = gtk::scroller(&view, false).at_least(220);
                place.clone().with(&scroller);
                scroller
            })
            .show(on);
            true
        });
        gtk::row(8).with(&tick).with(&below)
    }

    fn save(self: &Rc<Self>) {
        let mut words = vec![TOOL.to_string(), "--save".into()];
        words.extend(self.ticks.borrow().iter().filter(|(_, tick)| tick.is_checked()).map(|(path, _)| path.clone()));
        self.save.enable(false);
        let work = move || output(180, &words.iter().map(String::as_str).collect::<Vec<_>>());
        let all = self.clone();
        gtk::in_background(work, move |(worked, printed)| {
            all.update_save();
            all.folder.show(worked);
            all.state.set_text(&match worked {
                true => format!("Saved in Downloads as {printed}. Attach it in the Claude chat."),
                false => "Could not save the file. Try again.".into(),
            });
        });
    }
}

pub fn part() -> Object {
    let changes = Rc::new_cyclic(|me: &std::rc::Weak<Changes>| {
        let on = |call: fn(&Rc<Changes>)| {
            let me = me.clone();
            move || {
                if let Some(changes) = me.upgrade() {
                    call(&changes);
                }
            }
        };
        Changes {
            show: button("Show", on(Changes::compare)),
            rows: gtk::column(6),
            shown: RefCell::default(),
            save: main_button("Save to Downloads", on(Changes::save)),
            folder: button("Open Downloads", || spawn(&["gio", "open", &home("Downloads").to_string_lossy()])),
            state: text(""),
            ticks: RefCell::default(),
        }
    });
    changes.save.show(false);
    changes.folder.show(false);
    // Empty ones would leave gaps.
    changes.rows.show(false);
    changes.state.show(false);
    let part = gtk::column(10)
        .with(&group(&[&line(
            "Your changes to AshlarOS",
            "Save them as one file for the Claude chat. You see everything first. Passwords, Wi-Fi details, sign-ins and personal files \
             are left out.",
            &changes.show,
        )]))
        .with(&changes.rows)
        .with(&changes.save)
        .with(&changes.state)
        .with(&changes.folder);
    std::mem::forget(changes); // for as long as the program runs
    part
}
