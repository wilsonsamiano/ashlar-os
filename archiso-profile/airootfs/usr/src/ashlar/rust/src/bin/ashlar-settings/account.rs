//! The page with the name and the picture of the account, and for an administrator everybody else who uses this device

use crate::app::{Pick, button, fact, group, line, line_unfolds, line_with, main_button, note, on_click, switch, title};
use crate::gtk::{self, Object, app as window};
use crate::pages::page;
use ashlar_native::accounts::{ANIMALS, Apps, FIRST, Kind, PICTURES, Person, picture_file, user_of};
use ashlar_native::approve::Safe;
use ashlar_native::{guard, settings};
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::process::{Command, Stdio};
use std::rc::Rc;

/// Has `ashlar-account` do something, which an administrator has to allow: this waits for the PIN. The answer is a
/// sentence when it did not work.
fn change(words: &[&str], input: &str) -> Result<(), String> {
    let program = Command::new("sudo").arg("/usr/local/bin/ashlar-account").args(words).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn();
    let mut program = program.map_err(|error| error.to_string())?;
    if let Some(mut to) = program.stdin.take() {
        let _ = to.write_all(input.as_bytes());
    }
    let done = program.wait_with_output().map_err(|error| error.to_string())?;
    let says = String::from_utf8_lossy(&done.stderr);
    match says.lines().last() {
        _ if done.status.success() => Ok(()),
        // What `sudo` says is not for everybody.
        Some(line) if !line.starts_with("sudo") => Err(line.into()),
        _ => Err("Nothing was changed.".into()),
    }
}

/// One thing at a time, with a line of text that tells how it goes
#[derive(Clone)]
struct Work {
    state: Object,
    busy: Rc<Cell<bool>>,
}

impl Work {
    fn new(text: &str) -> Work {
        Work { state: note(text), busy: Rc::default() }
    }

    /// `then` is called only if it worked.
    fn start(&self, words: Vec<String>, input: String, done: &'static str, then: impl Fn() + 'static) {
        if self.busy.replace(true) {
            return;
        }
        self.state.set_text("Waiting for the PIN or face of an administrator…");
        let this = self.clone();
        gtk::in_background(move || change(&words.iter().map(String::as_str).collect::<Vec<_>>(), &input), move |result| {
            this.busy.set(false);
            this.state.set_text(result.as_ref().map_or_else(|error| error.as_str(), |()| done));
            if result.is_ok() {
                then();
            }
        });
    }
}

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

/// The pictures to choose from. `call` gets the one that was tapped, and a function that marks it.
fn pictures(chosen: &str, call: impl Fn(&'static str, Rc<dyn Fn(&str)>) + 'static) -> Object {
    let call = Rc::new(call);
    let tiles: Rc<RefCell<Vec<(&'static str, Object)>>> = Rc::default();
    let (weak, whole) = (Rc::downgrade(&tiles), gtk::column(10));
    let mark: Rc<dyn Fn(&str)> = Rc::new(move |chosen| {
        if let Some(tiles) = weak.upgrade() {
            tiles.borrow().iter().for_each(|(id, tile)| tile.set_class("chosen", *id == chosen));
        }
    });
    for (name, list) in [("", &PICTURES[..]), ("For children", &ANIMALS[..])] {
        let grid = window::grid(4, 8, 8);
        for (id, title) in list {
            let Some(picture) = picture_file(id).and_then(|file| gtk::icon(&file.to_string_lossy(), 56)) else { continue };
            let tile = gtk::button_with(&picture).class("flat").class("person").tooltip(title).centered();
            let (call, mark, keep) = (call.clone(), mark.clone(), tiles.clone());
            let tile = on_click(tile, move || {
                let _ = &keep; // The marks need the list for as long as there is a tile.
                call(id, mark.clone());
            });
            grid.clone().cell(&tile);
            tiles.borrow_mut().push((id, tile));
        }
        if !name.is_empty() {
            whole.clone().with(&note(name));
        }
        whole.clone().with(&grid);
    }
    mark(chosen);
    whole
}

fn picture_id(person: &Person) -> String {
    person.picture.as_ref().and_then(|file| file.file_stem()).map(|id| id.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Two fields for a new PIN. The PIN, or why it is none
fn pin_fields() -> (Object, impl Fn() -> Result<String, &'static str> + Clone + 'static) {
    let (pin, again) = (gtk::password_field("PIN (4–12 digits)").hexpand(), gtk::password_field("The same PIN again").hexpand());
    let fields = gtk::column(8).with(&pin).with(&again);
    let read = move || {
        let typed = pin.typed().trim().to_string();
        match () {
            () if !settings::is_pin(&typed) => Err("A PIN has 4 to 12 digits, and nothing else."),
            () if typed != again.typed().trim() => Err("The two PINs are not the same."),
            () => {
                pin.clear_typed();
                again.clear_typed();
                Ok(typed)
            }
        }
    };
    (fields, read)
}

fn mine(me: &Person, user: &str) -> Object {
    let work = Work::new("Shown on Home, in Start and on the lock screen");
    let name = gtk::text_field("Your name").hexpand();
    name.type_in(&me.name);
    let set = {
        let (name, work, user) = (name.clone(), work.clone(), user.to_string());
        Rc::new(move || work.start(words(&["name", &user, &name.typed()]), String::new(), "Saved ✓", || ()))
    };
    let enter = set.clone();
    name.on("activate", move |_| {
        enter();
        true
    });
    let names = gtk::row(8).with(&name).with(&main_button("Save", move || set()));
    let (save, user) = (work.clone(), user.to_string());
    let grid = pictures(&picture_id(me), move |id, mark| save.start(words(&["picture", &user, id]), String::new(), "Saved ✓", move || mark(id)));
    group(&[&fact("Name", &gtk::column(8).with(&work.state).with(&names)), &fact("Picture", &grid), &fact(me.kind.title(), &note(me.kind.about()))])
}

// ---- Everybody else

/// The times to choose from, and the one that is set now, should it be another
fn with_own(mut options: Vec<(&'static str, String)>, own: &str, title: String) -> Vec<(&'static str, String)> {
    if !options.iter().any(|(id, _)| *id == own) {
        options.push((own.to_string().leak(), title));
    }
    options
}

fn pick(options: &[(&'static str, String)], chosen: &str) -> (Object, Rc<Cell<&'static str>>) {
    let now = Rc::new(Cell::new(options.iter().find(|(id, _)| *id == chosen).map_or("none", |(id, _)| *id)));
    let set = now.clone();
    let options: Vec<_> = options.iter().map(|(id, title)| (*id, title.as_str())).collect();
    (Pick::new(&options, chosen, move |id| set.set(id)).list.clone(), now)
}

fn minutes_text(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} minutes"),
        (1, 0) => "1 hour".into(),
        (hours, 0) => format!("{hours} hours"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// Which apps somebody may use, and for how long
fn limits(person: &Person, user: String) -> Object {
    let rules = person.rules.clone();
    let work = Work::new("");

    // The switches show what is on one of two lists: what is approved, or what is taken away.
    let (approved, hidden) = (Rc::new(RefCell::new(rules.approved.clone())), Rc::new(RefCell::new(rules.hidden_apps.clone())));
    let list = gtk::column(0);
    let mode = Rc::new(Cell::new(if rules.apps == Apps::Chosen { "chosen" } else { "ask" }));
    let apps = Rc::new(guard::to_choose_from());
    let fill = {
        let (list, approved, hidden, apps) = (list.clone(), approved.clone(), hidden.clone(), apps.clone());
        move |mode: &str| {
            list.empty_box();
            let only_approved = mode == "chosen";
            for app in apps.iter() {
                let names = if only_approved { approved.clone() } else { hidden.clone() };
                let id = app.id.clone();
                let on = names.borrow().contains(&id) == only_approved;
                let turned = switch(on, move |on| {
                    let mut names = names.borrow_mut();
                    names.retain(|name| *name != id);
                    if on == only_approved {
                        names.push(id.clone());
                    }
                });
                let about = match () {
                    () if app.categories.contains("WebBrowser") => "Opens every website: they cannot be limited yet",
                    () if app.id == "ashlar-airborne" => "An AI to talk to",
                    () => "",
                };
                let icon = gtk::icon(&app.icon, 28).or_else(|| gtk::icon("application-x-executable", 28));
                let row = icon.iter().fold(gtk::row(0), |row, icon| row.with(&icon.clone().margins(8, 0, 0)));
                list.clone().with(&row.with(&line(&app.title, about, &turned).hexpand()));
            }
        }
    };
    fill(mode.get());
    let chosen_mode = mode.clone();
    let which = Pick::new(&[("chosen", "Only approved apps"), ("ask", "All installed apps")], mode.get(), move |id| {
        chosen_mode.set(id);
        fill(id);
    });

    let times = |now: Option<u32>| {
        let mut options: Vec<(&'static str, String)> = [("30", 30), ("45", 45), ("60", 60), ("90", 90), ("120", 120), ("180", 180), ("240", 240)].map(|(id, minutes)| (id, minutes_text(minutes))).to_vec();
        options.push(("none", "No limit".into()));
        let own = now.map_or("none".to_string(), |now| now.to_string());
        pick(&with_own(options, &own, minutes_text(now.unwrap_or(0))), &own)
    };
    let (weekday, on_weekday) = times(rules.minutes[0]);
    let (weekend, on_weekend) = times(rules.minutes[1]);
    let clock = |now: Option<u32>, from: u32, to: u32, none: bool| {
        let id = |minute: u32| format!("{:02}:{:02}", minute / 60, minute % 60);
        let mut options: Vec<(&'static str, String)> = (from..=to).step_by(30).map(|minute| (&*id(minute).leak(), guard::time_text(minute))).collect();
        if none {
            options.push(("none", "No bedtime".into()));
        }
        let own = now.map_or("none".to_string(), id);
        pick(&with_own(options, &own, guard::time_text(now.unwrap_or(0))), &own)
    };
    let (from, sleeps) = clock(rules.bedtime.map(|(from, _)| from), 17 * 60, 23 * 60 + 30, true);
    let (to, wakes) = clock(Some(rules.bedtime.map_or(7 * 60, |(_, to)| to)), 5 * 60, 10 * 60, false);

    let saves = work.clone();
    let save = main_button("Save Limits", move || {
        let bedtime = if sleeps.get() == "none" { "none".into() } else { format!("{}-{}", sleeps.get(), wakes.get()) };
        let limits = [
            format!("apps={}", mode.get()),
            format!("approved={}", approved.borrow().join(",")),
            format!("hidden={}", hidden.borrow().join(",")),
            format!("weekday={}", on_weekday.get()),
            format!("weekend={}", on_weekend.get()),
            format!("bedtime={bedtime}"),
        ];
        let words = [words(&["limits", &user]), limits.to_vec()].concat();
        saves.start(words, String::new(), "Saved ✓", || ());
    });
    let used = guard::Used::load(person.uid).minutes(&guard::Now::read());
    gtk::column(0)
        .with(&line("Apps", "What starts in this account", &which.list))
        .with(&line_unfolds("Choose Apps", "Turn on what may be used. Apps from Flathub that you installed are only in your own account.", &list))
        .with(&line("Monday to Friday", &format!("Used today: {}", minutes_text(used)), &weekday))
        .with(&line("Weekend", "", &weekend))
        .with(&line("Bedtime", "The screen stays locked. Your PIN opens it for 30 minutes.", &from))
        .with(&line("Until", "", &to))
        .with(&gtk::column(8).margins(8, 0, 10).with(&work.state).with(&window::wrapping_row(8).wrap(&save)))
}

/// A new PIN for somebody who forgot theirs, and deleting the account
fn manage(person: &Person, user: String, changed: Rc<dyn Fn()>) -> Object {
    let work = Work::new("");
    let (fields, read) = pin_fields();
    let (saves, name) = (work.clone(), user.clone());
    let save = button("Save New PIN", move || match read() {
        Ok(pin) => saves.start(words(&["pin", &name]), pin, "Saved ✓", || ()),
        Err(text) => saves.state.set_text(text),
    });
    let sure = gtk::folded();
    let warning = format!("All files, apps and settings of {} are deleted for good. They cannot be brought back.", person.name);
    let deletes = work.clone();
    let delete = button("Delete for Good", move || {
        let changed = changed.clone();
        deletes.start(words(&["remove", &user]), String::new(), "Deleted", move || changed());
    }).class("ends");
    sure.set_folded(&gtk::column(8).with(&note(&warning)).with(&window::wrapping_row(8).wrap(&delete)));
    let unfold = sure.clone();
    let ask = button("Delete Account…", move || unfold.unfold(!unfold.is_unfolded())).class("ends");
    let parts = gtk::column(10).margins(4, 14, 14).with(&work.state);
    // The first one changes the PIN alone, and stays.
    if person.uid == FIRST {
        return parts.with(&note("This account was there first. Only whoever uses it can change its PIN, and it cannot be deleted."));
    }
    let parts = if person.kind.is_minor() { parts.with(&limits(person, user_of(person.uid).unwrap_or_default())) } else { parts };
    parts.with(&note("A new PIN for this account")).with(&fields).with(&window::wrapping_row(8).wrap(&save).wrap(&ask)).with(&sure)
}

fn row_of(person: &Person, changed: Rc<dyn Fn()>) -> Option<Object> {
    let more = manage(person, user_of(person.uid)?, changed);
    let place = gtk::folded();
    place.set_folded(&gtk::column(0).class("folded").with(&more));
    let (folded, shown) = (place.clone(), Rc::new(Cell::new(false)));
    let show = button(if person.kind.is_minor() { "Limits & PIN" } else { "Change" }, move || folded.unfold(!shown.replace(!shown.get())));
    let row = line(&person.name, person.kind.title(), &show);
    let picture = person.picture.as_ref().and_then(|file| gtk::icon(&file.to_string_lossy(), 40));
    let row = picture.iter().fold(gtk::row(0), |all, picture| all.with(&picture.clone().margins(10, 14, 0))).with(&row.hexpand());
    Some(gtk::column(0).with(&row).with(&place))
}

fn new_account(changed: Rc<dyn Fn()>, close: impl Fn() + 'static) -> Object {
    let work = Work::new("");
    let name = gtk::text_field("Name").hexpand();
    let born = gtk::text_field("Year-month-day, such as 2018-05-31").hexpand();
    let birth = fact("Date of birth", &gtk::column(8).with(&note("The rules for a child follow from the age.")).with(&born));
    let about = note("");
    let not_yet = note("You choose the apps, the time each day and bedtime afterwards, with the button Limits & PIN next to the name. Websites cannot be limited yet: whoever may use a browser can open every page.");
    let kind = Rc::new(Cell::new("child"));
    let show = {
        let (kind, birth, about, not_yet) = (kind.clone(), birth.clone(), about.clone(), not_yet.clone());
        move |id: &'static str| {
            kind.set(id);
            birth.show(id == "child");
            not_yet.show(id == "child");
            about.set_text(Kind::read(id).map_or("", Kind::about));
        }
    };
    show("child");
    let who = Pick::new(&[("child", "A child or teen"), ("standard", "An adult"), ("administrator", "An administrator")], "child", show);
    let (pins, read) = pin_fields();
    let picture = Rc::new(Cell::new("moon"));
    let chosen = picture.clone();
    let grid = pictures("moon", move |id, mark| {
        chosen.set(id);
        mark(id);
    });
    let (making, close) = (work.clone(), Rc::new(close));
    let (typed_name, typed_born) = (name.clone(), born.clone());
    let make = main_button("Create Account", move || {
        if typed_name.typed().trim().is_empty() {
            return making.state.set_text("Enter a name.");
        }
        let pin = match read() {
            Ok(pin) => pin,
            Err(text) => return making.state.set_text(text),
        };
        let day = if kind.get() == "child" { typed_born.typed() } else { "-".into() };
        let (changed, close, name, born) = (changed.clone(), close.clone(), typed_name.clone(), typed_born.clone());
        making.start(words(&["add", kind.get(), day.trim(), picture.get(), &typed_name.typed()]), pin, "", move || {
            name.clear_typed();
            born.clear_typed();
            changed();
            close();
        });
    });
    gtk::column(0)
        .with(&line_with("Who is it for?", Some(&about), &who.list))
        .with(&fact("Name", &name))
        .with(&birth)
        .with(&fact("PIN", &gtk::column(8).with(&note("Opens this account on the lock screen")).with(&pins)))
        .with(&fact("Picture", &grid))
        .with(&gtk::column(10).margins(8, 14, 14).with(&not_yet).with(&work.state).with(&window::wrapping_row(8).wrap(&make)))
}

fn others() -> Object {
    let list = gtk::column(0).class("group");
    let state = note("");
    let show: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let (rows, text, again) = (list.clone(), state.clone(), Rc::downgrade(&show));
    let fill: Rc<dyn Fn()> = Rc::new(move || {
        rows.empty_box();
        let Some(changed) = again.upgrade().and_then(|show| show.borrow().clone()) else { return };
        let people = Person::all();
        people[1..].iter().filter_map(|person| row_of(person, changed.clone())).for_each(|row| drop(rows.clone().with(&row)));
        rows.show(people.len() > 1);
        text.set_text(if people.len() > 1 { "To change accounts, tap Switch Account in Start, or somebody's name on the lock screen." } else { "Everybody gets a desktop, files, settings and a PIN of their own." });
    });
    *show.borrow_mut() = Some(fill.clone());
    fill();

    let form = gtk::folded();
    let closes = form.clone();
    form.set_folded(&new_account(fill, move || closes.unfold(false)).class("group"));
    let (opens, hint) = (form.clone(), state.clone());
    let add = main_button("Add Account", move || {
        if Safe::default().is_set() {
            opens.unfold(!opens.is_unfolded());
        } else {
            hint.set_text("Set a PIN for your own account first, in Security & PIN. Without one, everybody could open it.");
        }
    });
    let whole = gtk::column(12).with(&title("Other Accounts")).with(&state).with(&list).with(&window::wrapping_row(8).wrap(&add)).with(&form);
    // The list needs the function that fills it for as long as it is there.
    list.on("destroy", move |_| {
        show.borrow_mut().take();
        true
    });
    whole
}

pub fn account() -> Object {
    let me = Person::me();
    let user = user_of(me.uid).unwrap_or_default();
    let whole = page().with(&title("Your Account")).with(&mine(&me, &user));
    if me.kind == Kind::Administrator { whole.with(&others()) } else { whole }
}
