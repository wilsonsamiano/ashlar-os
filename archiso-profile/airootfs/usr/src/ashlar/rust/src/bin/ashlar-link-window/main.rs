//! ashlar-link-window — Ashlar Link: the user's own computers, what they can do for each other, and adding one.
//! What is behind it is in ../../link.rs. It works through that itself; only being reached needs `ashlar-link run`.

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;
mod pairing;

use app::{button, group, line, line_with, main_button, note, switch, text, title};
use ashlar_native::json::Json;
use ashlar_native::link::{self, Device};
use ashlar_native::link_sync::{self, Deleted, Failed, How, Side};
use ashlar_native::{clock, output, settings, share, spawn};
use gtk::{Object, app as window};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

const ID: &str = "com.ashlar.Link";

/// A page with a way back
pub fn page(back: Object, name: &str) -> Object {
    let top = gtk::row(12).with(&back).with(&title(name).hexpand());
    gtk::column(14).class("settings-content").margins(16, 18, 22).with(&top)
}

pub struct Link {
    window: Object,
    stack: Object,
    /// The paired computers, made anew whenever there is something else to show
    list: Object,
    rows: RefCell<Vec<Object>>,
    /// The page of one computer, or the one for adding one
    other: RefCell<Option<Object>>,
    first: Object,
    looks: Cell<bool>,
}

impl Link {
    pub fn show_first(self: &Rc<Self>) {
        self.stack.show_page(&self.first);
        if let Some(page) = self.other.take() {
            // Not before it has faded out
            let stack = self.stack.clone();
            gtk::once_after(300, move || stack.remove_page(&page));
        }
        self.look();
    }

    pub fn show_other(&self, page: &Object) {
        let page = gtk::scroller(page, false).keeps_typing_in_sight();
        self.stack.add_page(&page);
        self.stack.show_page(&page);
        if let Some(before) = self.other.replace(Some(page)) {
            self.stack.remove_page(&before);
        }
    }

    pub fn back(self: &Rc<Self>) -> Object {
        let link = Rc::downgrade(self);
        button("‹ Back", move || {
            if let Some(link) = link.upgrade() {
                link.show_first();
            }
        })
    }

    fn fill(self: &Rc<Self>, says: impl Fn(&Device) -> &'static str) {
        for row in self.rows.take() {
            self.list.take_out(&row);
        }
        let devices = link::devices();
        if devices.is_empty() {
            let row = note("None yet. Open Ashlar Link on both computers and tap Add a Computer on both.").margins(12, 14, 12);
            self.list.clone().with(&row);
            self.rows.borrow_mut().push(row);
        }
        for device in devices {
            let link = Rc::downgrade(self);
            let (name, says) = (device.card.name.clone(), says(&device));
            let open = button("Open", move || {
                if let Some(link) = link.upgrade() {
                    let page = computer(&link, &device);
                    link.show_other(&page);
                }
            });
            let row = line(&name, says, &open);
            self.list.clone().with(&row);
            self.rows.borrow_mut().push(row);
        }
    }

    /// Looks which computers are there.
    fn look(self: &Rc<Self>) {
        if self.looks.replace(true) {
            return;
        }
        self.fill(|_| "Looking for it…");
        let link = self.clone();
        gtk::in_background(|| link::find(Duration::from_millis(1500)), move |found| {
            link.looks.set(false);
            let found = found.unwrap_or_default();
            link.fill(|device| if found.iter().any(|found| found.id == device.id()) { "There ✓" } else { "Not there, asleep, or Ashlar Link is off" });
        });
    }
}

/// How another computer is, in a few words
fn state_text(status: &Json) -> String {
    let mut parts = vec![if status.flag("locked", false) { "Locked".to_string() } else { "Unlocked".into() }];
    if let Some(percent) = status.number("battery") {
        parts.push(format!("Battery {percent} %, {}", status.text("power").to_lowercase()));
    }
    parts.push(format!("AshlarOS {}", status.text("version")));
    parts.join("  ·  ")
}

/// Everything one computer can be asked for
fn computer(link: &Rc<Link>, device: &Device) -> Object {
    let (state, said) = (note("Asking…"), text(""));
    said.show(false);
    let tell = {
        let said = said.clone();
        move |words: &str| {
            said.show(true);
            said.set_text(words);
        }
    };
    // Asks for something, and says how it went.
    let ask = {
        let (tell, device) = (tell.clone(), device.clone());
        move |request: String, first: &str| {
            let (tell, device) = (tell.clone(), device.clone());
            tell(first);
            gtk::in_background(move || link::ask_simply(&device, &request), move |answer| tell(&answer.unwrap_or_else(|error| error)));
        }
    };
    let simple = |name: &str, request: &'static str| {
        let ask = ask.clone();
        button(name, move || ask(request.into(), "Asking…"))
    };

    // Sending
    let field = gtk::text_field("Text or a link").hexpand();
    let send = {
        let (field, tell, device) = (field.clone(), tell.clone(), device.clone());
        Rc::new(move |words: String| {
            if words.trim().is_empty() {
                return tell("There is nothing to send.");
            }
            let (field, tell, device) = (field.clone(), tell.clone(), device.clone());
            tell("Sending…");
            gtk::in_background(move || link::send_text(&device, &words), move |answer| {
                if answer.is_ok() {
                    field.clear_typed();
                }
                tell(&answer.unwrap_or_else(|error| error));
            });
        })
    };
    let (typed, enter) = (field.clone(), send.clone());
    field.on("activate", move |_| {
        enter(typed.typed());
        true
    });
    let (typed, tap) = (field.clone(), send.clone());
    let send_typed = main_button("Send", move || tap(typed.typed()));
    let own_clipboard = button("Send Mine", move || {
        let send = send.clone();
        gtk::in_background(|| output(3, &["wl-paste", "--no-newline", "--type", "text"]).1, move |words| send(words));
    });
    let others_clipboard = {
        let (tell, device) = (tell.clone(), device.clone());
        button("Get Its", move || {
            let (tell, device) = (tell.clone(), device.clone());
            gtk::in_background(move || link::ask_simply(&device, "clipboard"), move |answer| match answer {
                Ok(words) if words.is_empty() => tell("There is no text on its clipboard."),
                Ok(words) => {
                    window::copy(&words);
                    tell("Ready to paste here.");
                }
                Err(error) => tell(&error),
            });
        })
    };
    let bar = gtk::progress_bar();
    bar.show(false);
    let progress = {
        let bar = bar.clone();
        gtk::line(move |part: f64| {
            bar.set_meter(part);
            true
        })
    };
    let file = {
        let (tell, said, device, bar, window) = (tell.clone(), said.clone(), device.clone(), bar.clone(), link.window.clone());
        let progress = Rc::new(progress.ok());
        button("Choose…", move || {
            let (tell, said, device, bar, progress) = (tell.clone(), said.clone(), device.clone(), bar.clone(), progress.clone());
            window::pick_file(&window, "Send a file", move |path: PathBuf| {
                tell(&format!("Sending {}…", path.file_name().unwrap_or_default().to_string_lossy()));
                said.set_class("wait-text", false);
                bar.set_meter(0.0);
                bar.show(true);
                app::set_busy(true);
                let line = progress.as_ref().clone();
                let work = move || {
                    let last = std::sync::atomic::AtomicU64::new(0);
                    let last = std::sync::Arc::new(last);
                    link::send_file(&device, &path, move |part| {
                        // Not for every little piece
                        let percent = (part * 100.0) as u64;
                        if last.swap(percent, std::sync::atomic::Ordering::Relaxed) != percent && let Some(line) = &line {
                            line.send(part);
                        }
                    })
                };
                gtk::in_background(work, move |answer| {
                    bar.show(false);
                    tell(&answer.unwrap_or_else(|error| error));
                    app::set_busy(false);
                });
            });
        })
    };

    // Using it
    let volume = gtk::slider(0.0, 100.0, 5.0, 50.0).size(220, -1);
    let place = gtk::row(8);
    let place_of_apps = place.clone();
    let get_apps = {
        let (tell, ask, device) = (tell.clone(), ask.clone(), device.clone());
        let me: Rc<RefCell<Option<Object>>> = Rc::default();
        let itself = me.clone();
        let show = button("Show Apps", move || {
            let (tell, ask, device, place, me) = (tell.clone(), ask.clone(), device.clone(), place.clone(), me.clone());
            gtk::in_background(move || link::ask_simply(&device, "apps"), move |answer| {
                let list = match answer.map(|text| Json::parse(&text)) {
                    Ok(Some(list)) => list,
                    Ok(None) => return tell("It answered something wrong."),
                    Err(error) => return tell(&error),
                };
                let titles: Vec<String> = list.list().iter().map(|app| app.text("title").to_string()).collect();
                let ids: Vec<String> = list.list().iter().map(|app| app.text("id").to_string()).collect();
                let choice = gtk::choice(&titles, 0).searchable();
                let chosen = choice.clone();
                let open = button("Open", move || {
                    if let Some(id) = ids.get(chosen.chosen()) {
                        ask(format!("open {id}"), "Asking…");
                    }
                });
                if let Some(button) = me.take() {
                    place.take_out(&button);
                    place.clone().with(&choice).with(&open);
                }
            });
        });
        itself.replace(Some(show.clone()));
        show
    };
    let place_of_apps = place_of_apps.with(&get_apps);

    // Its keyboard, mouse and touchpad
    let (used, slow) = (device.id(), device.clone());
    let take_over = button("Start", move || spawn(&[link::PROGRAM, "use", &used]));
    let own = settings::load();
    let chosen = if own.text(share::EDGE_TO) == device.id() { share::Edge::read(own.text(share::EDGE)) } else { None };
    let place = chosen.map_or(0, |edge| if edge == share::Edge::Left { 1 } else { 2 });
    let edge = gtk::choice(&["Off", "Left edge", "Right edge"].map(String::from), place);
    let (list, id) = (edge.clone(), device.id());
    edge.on("notify::selected", move |_| {
        settings::save(share::EDGE, ["", "left", "right"][list.chosen().min(2)]);
        settings::save(share::EDGE_TO, id.as_str());
        gtk::in_background(share::apply, |()| ());
        true
    });
    let tell_delay = tell.clone();
    let delay = button("Test", move || {
        let (tell, device) = (tell_delay.clone(), slow.clone());
        tell("Measuring for five seconds…");
        gtk::in_background(move || share::measure(&device), move |answer| tell(&answer.unwrap_or_else(|error| error)));
    });

    // What cannot be taken back is asked once more.
    let twice = |name: &str, sure: &'static str, call: Rc<dyn Fn()>| {
        let asked = Rc::new(Cell::new(false));
        let me: Rc<RefCell<Option<Object>>> = Rc::default();
        let (itself, first) = (me.clone(), name.to_string());
        let button = button(name, move || {
            let Some(button) = me.borrow().clone() else { return };
            if asked.replace(!asked.get()) {
                button.set_button_text(&first);
                button.set_class("destructive-action", false);
                return call();
            }
            button.set_button_text(sure);
            button.set_class("destructive-action", true);
            let (asked, first) = (asked.clone(), first.clone());
            gtk::once_after(4000, move || {
                if asked.replace(false) {
                    button.set_button_text(&first);
                    button.set_class("destructive-action", false);
                }
            });
        });
        itself.replace(Some(button.clone()));
        button
    };
    let again = ask.clone();
    let restart = twice("Restart", "Restart Now?", Rc::new(move || again("restart".into(), "Asking…")));
    let (id, main) = (device.id(), Rc::downgrade(link));
    let remove = twice("Remove", "Remove It?", Rc::new(move || {
        let _ = link::remove(&id);
        if let Some(link) = main.upgrade() {
            link.show_first();
        }
    })).class("ends");

    let (asked, ask_volume) = (device.clone(), ask.clone());
    let (shown, level) = (state.clone(), volume.clone());
    gtk::in_background(move || link::ask_simply(&asked, "status"), move |answer| {
        let status = answer.map(|text| Json::parse(&text).unwrap_or(Json::Null));
        shown.set_text(&status.as_ref().map_or_else(Clone::clone, state_text));
        if let Some(percent) = status.ok().and_then(|status| status.number("volume")) {
            level.set_slider(percent);
        }
        // Only from now on: showing the volume must not change it.
        let (moves, moved) = (Rc::new(Cell::new(0_u32)), level.clone());
        level.on("value-changed", move |_| {
            moves.set(moves.get() + 1);
            let (moves, this, ask, moved) = (moves.clone(), moves.get(), ask_volume.clone(), moved.clone());
            gtk::once_after(250, move || {
                if moves.get() == this {
                    ask(format!("volume {}", moved.slider_value().round()), "Asking…");
                }
            });
            true
        });
    });

    page(link.back(), &device.card.name)
        .with(&state)
        .with(&said)
        .with(&title("Continue There"))
        .with(&carry_on(device))
        .with(&title("Send"))
        .with(&window::wrapping_row(8).wrap(&field).wrap(&send_typed))
        .with(&group(&[
            &line("File", "Into the Downloads there", &file),
            &line("Clipboard", "Send what you copied here, or get what was copied there", &window::wrapping_row(8).wrap(&own_clipboard).wrap(&others_clipboard)),
        ]))
        .with(&bar)
        .with(&title("Keyboard, Mouse and Touchpad"))
        .with(&group(&[
            &line("Work there with this keyboard and pointer", "Ctrl + Alt + Esc or a tap on this screen brings them back", &take_over),
            &line("Go there past the edge", "Push the pointer against that side of the screen, as if the other one stood there", &edge),
            &line("Delay", "How fast movements get there", &delay),
        ]))
        .with(&title("Use"))
        .with(&group(&[
            &line("Open an app there", "", &place_of_apps),
            &line("Volume", "", &volume),
            &line("Lock the screen", "", &simple("Lock", "lock")),
            &line("Update AshlarOS", "It may ask for the PIN or the face there", &simple("Update", "update")),
            &line("Restart", "What is not saved there is lost", &restart),
        ]))
        .with(&title("Trust"))
        .with(&group(&[&line("Remove this computer", "It can then no longer reach this one. Remove this one there, too.", &remove)]))
}

/// How it went the last time, and what the user has to look at
fn last_text(id: &str) -> (String, bool) {
    let side = Side::own();
    if !side.is_on() {
        return ("Switch on below My Computers what should be the same, on both computers.".into(), false);
    }
    let Some(last) = side.last(id) else { return ("They have not met yet.".into(), false) };
    let when = clock::text_at(last.when as i64, "%d %b, %H:%M");
    let problems: Vec<&str> = last.problems.lines().collect();
    let more = if problems.len() > 6 { format!("\nand {} more", problems.len() - 6) } else { String::new() };
    (format!("Last time {when}: {}.\n{}{more}", last.text, problems[..problems.len().min(6)].join("\n")).trim_end().into(), last.asks)
}

/// Files and chats go there, and come from there.
fn carry_on(device: &Device) -> Object {
    let (text, asks) = last_text(&device.id());
    let (state, bar) = (note(&text), gtk::progress_bar());
    bar.show(false);
    let decide = window::wrapping_row(8);
    let meter = {
        let bar = bar.clone();
        gtk::line(move |part: f64| {
            bar.set_meter(part);
            true
        })
        .ok()
    };
    let start = {
        let (state, bar, decide, device) = (state.clone(), bar.clone(), decide.clone(), device.clone());
        Rc::new(move |deleted: Deleted| {
            let (state, bar, decide, device, id) = (state.clone(), bar.clone(), decide.clone(), device.clone(), device.id());
            state.set_text("Looking at both computers…");
            state.set_class("wait-text", false);
            bar.set_meter(0.0);
            bar.show(true);
            app::set_busy(true);
            let line = meter.clone();
            let work = move || {
                let last = Cell::new(0);
                let progress = |part: f64| {
                    let percent = (part * 100.0) as u64;
                    if last.replace(percent) != percent && let Some(line) = &line {
                        line.send(part);
                    }
                };
                link_sync::meet(&device, &How { carry_on: true, wait: true, only_clipboard: false, deleted }, &progress).map_err(|(Failed::Away(why) | Failed::Busy(why) | Failed::Other(why))| why)
            };
            gtk::in_background(work, move |answer| {
                bar.show(false);
                let (text, asks) = last_text(&id);
                state.set_text(&answer.map_or_else(|why| why, |_| format!("Carry on there. {text}")));
                decide.show(asks);
                app::set_busy(false);
            });
        })
    };
    let (go, too, back) = (start.clone(), start.clone(), start);
    let go = main_button("Continue There", move || go(Deleted::Ask));
    let decide = decide
        .wrap(&button("Delete Them on Both", move || too(Deleted::Agree)).class("ends"))
        .wrap(&button("Bring Them Back", move || back(Deleted::Undo)));
    decide.show(asks);
    gtk::column(10).with(&state).with(&bar).with(&decide).with(&window::wrapping_row(8).wrap(&go))
}

/// Being found by others, and its name
fn this_computer() -> Object {
    let state = note(if link::is_running() { "On ✓" } else { "Off. Your other computers cannot reach this one." });
    let shown = state.clone();
    let on = switch(settings::load().flag(link::ON, false), move |on| {
        settings::save(link::ON, on);
        let shown = shown.clone();
        let work = move || {
            link::apply();
            std::thread::sleep(Duration::from_millis(900)); // The first time it makes its keys.
            link::is_running()
        };
        gtk::in_background(work, move |runs| {
            shown.set_text(match (on, runs) {
                (true, true) => "On ✓",
                (true, false) => "It did not start. Try again.",
                _ => "Off. Your other computers cannot reach this one.",
            });
        });
    });
    let name = gtk::text_field("Name").characters(16, 40);
    name.type_in(&link::own_name());
    let typed = name.clone();
    name.on("changed", move |_| {
        settings::save(link::NAME, link::clean_name(&typed.typed()).as_str());
        true
    });

    let lent = switch(settings::load().flag(share::ALLOWED, false), |on| settings::save(share::ALLOWED, on));

    let files = switch(settings::load().flag(link_sync::WITH_FILES, false), |on| settings::save(link_sync::WITH_FILES, on));
    let chats = switch(settings::load().flag(link_sync::WITH_CHATS, false), |on| settings::save(link_sync::WITH_CHATS, on));

    let copied = switch(settings::load().flag(link_sync::WITH_CLIPBOARD, false), |on| settings::save(link_sync::WITH_CLIPBOARD, on));

    // From outside the home network it needs Tailscale.
    let (away, sign_in) = (note("…"), button("Set Up", || {
        let set_up = "sudo systemctl enable --now tailscaled && sudo tailscale up; echo; read -rp 'Press Enter to close.'";
        ashlar_native::spawn(&["ashlar-terminal", "-e", "bash", "-c", set_up]);
    }));
    sign_in.show(false);
    let look = {
        let (away, sign_in) = (away.clone(), sign_in.clone());
        move || {
            let (away, sign_in) = (away.clone(), sign_in.clone());
            gtk::in_background(link::tailscale, move |status| {
                let runs = status.text("BackendState") == "Running";
                away.set_text(if runs { "Works through Tailscale ✓" } else { "Needs Tailscale, a free private network, on both computers" });
                sign_in.show(!runs);
            });
        }
    };
    look();
    group(&[
        &line_with("My computers can reach this one", Some(&state), &on),
        &line("Its name", "", &name),
        &line("Use this one with their keyboard and pointer", "Not while it is locked", &lent),
        &line("Keep my files the same", "Documents, Desktop, Pictures, Music, Videos and Projects. Both computers need this on", &files),
        &line("Keep my AI chats the same", "Claude Code, agy and Codex, without their sign-ins. Both computers need this on", &chats),
        &line("Keep my clipboard history the same", "What you copied, and your favorites (❖ V). Both computers need this on", &copied),
        &line_with("Away from home", Some(&away), &sign_in),
    ])
}

fn main() {
    let Some(listener) = app::only_one(ID, &[]) else { return };
    gtk::app::name_program(ID);
    if !gtk::start() {
        eprintln!("ashlar-link-window: there is no screen to draw on.");
        std::process::exit(1);
    }
    let style = gtk::Style::new(600);
    style.load(include_str!("../ashlar-settings/settings.css"));
    app::follow_theme();
    let main_window = window::window("Ashlar Link", 760, 640).size(360, 420);
    let stack = gtk::stack(160).hexpand().vexpand();
    window::fade(&stack);
    let link = Rc::new(Link {
        window: main_window.clone(),
        stack: stack.clone(),
        list: gtk::column(0).class("group"),
        rows: RefCell::default(),
        other: RefCell::default(),
        first: gtk::column(0),
        looks: Cell::new(false),
    });
    let (new, again) = (link.clone(), link.clone());
    let add = main_button("Add a Computer", move || new.show_other(&pairing::page_for(&new)));
    let look = button("Look Again", move || again.look());
    let first = gtk::column(14)
        .class("settings-content")
        .margins(16, 18, 22)
        .with(&title("My Computers"))
        .with(&link.list)
        .with(&window::wrapping_row(8).wrap(&add).wrap(&look))
        .with(&title("This Computer"))
        .with(&this_computer())
        .with(&note(
            "Only computers that you added yourself can reach this one, and everything is encrypted. While this one is locked, \
             they can only send files, change the volume, see how it is and keep the same what you chose to keep the same.",
        ));
    link.first.clone().with(&gtk::scroller(&first, false).keeps_typing_in_sight().vexpand());
    stack.add_page(&link.first);
    link.show_first();
    let header = window::header_bar(&gtk::label("Ashlar Link").class("heading"));
    main_window.set_content(&gtk::column(0).with(&header).with(&stack));
    app::ends_with(&main_window);
    main_window.fills_upright_screen();
    main_window.present();
    app::when_asked(listener, move |_| {
        app::show(&main_window);
        app::bring_forward(ID);
    });
    gtk::run_main_loop();
}
