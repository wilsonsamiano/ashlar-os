//! ashlar-webapp — Wilson's own apps from github.com/wilsonsamiano, each in its own themed window
//!
//!   ashlar-webapp install|remove|run <app>
//!   ashlar-webapp update | list
//!
//! The apps are web pages. They run in GTK's web engine, so they get the same top bar as every other window, the touch
//! keyboard, and far less memory use than a browser copy per app. The recipes are in ../../web_apps.rs.

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;

use ashlar_native::home;
use ashlar_native::web_apps::{self, APPS, REBUILT, SCHEME, WebApp};
use gtk::web::{self, Answer, Trip};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

const F11: u32 = 0xffc8;

/// Links to other places open in the browser, not inside the app.
fn decide(trip: &Trip, start: &str) -> Answer {
    let begins = |starts: &[&str]| starts.iter().any(|start| trip.address.starts_with(start));
    if !trip.new_window && (begins(&[start, "about:", "blob:"]) || !trip.by_user) {
        return Answer::Go;
    }
    if begins(&["http:", "https:", "mailto:", "tel:"]) && !begins(&[start]) {
        gtk::app::open_address(&trip.address);
    } else if trip.new_window && begins(&[start, "blob:"]) {
        return Answer::GoHere;
    }
    Answer::Stay
}

/// A new file in Downloads with this name, or one like it
fn place_for(suggested: &str) -> PathBuf {
    let folder = home("Downloads");
    let _ = std::fs::create_dir_all(&folder);
    let name = Path::new(suggested).file_name().map_or("download".into(), PathBuf::from);
    let part = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    let (stem, end) = (part(name.file_stem()), part(name.extension()));
    let end = if end.is_empty() { end } else { format!(".{end}") };
    let others = (1..).map(|number| folder.join(format!("{stem} ({number}){end}")));
    let mut places = std::iter::once(folder.join(&name)).chain(others);
    places.find(|place| !place.exists()).unwrap_or_default()
}

fn run(app: &'static WebApp) -> Result<(), String> {
    if !web_apps::get_ready(app) {
        return Err(format!("{} is not installed yet", app.id));
    }
    let id: &'static str = app.window_id().leak();
    let Some(listener) = app::only_one(id, &[]) else { return Ok(()) };
    gtk::app::name_program(id);
    if !gtk::start() {
        return Err("there is no screen to draw on".into());
    }
    app::follow_theme();
    let folder = app.folder();
    let view = web::view(SCHEME, [&folder.join("data"), &folder.join("cache")], |path| app.file(path));
    let view = view.ok_or("the web engine is missing. Remove the app in the App Store, and install it again")?;
    let view_part = gtk::app::toasts(&view.widget);
    let bar = gtk::app::header_bar(&gtk::label(app.name).class("title"));
    let whole = gtk::app::below_bar(&bar, &view_part);
    let window = gtk::app::window(app.name, app.size.0, app.size.1);
    window.set_content(&whole);

    let start = app.address();
    let first = start.clone();
    view.on_trip(move |trip| decide(trip, &start));
    let says = Rc::new(move |text: &str| view_part.add_toast(text));
    let say = says.clone();
    view.on_download(place_for, move |file| match file.and_then(Path::file_name) {
        Some(name) => say(&format!("Saved to Downloads: {}", name.to_string_lossy())),
        None => say("The file could not be saved."),
    });
    view.widget.on("web-process-terminated", move |_| {
        says("The app stopped. Open it again.");
        true
    });
    for (signal, show) in [("enter-fullscreen", false), ("leave-fullscreen", true)] {
        let whole = whole.clone();
        view.widget.on(signal, move |_| {
            whole.show_bar(show);
            false
        });
    }
    let keys = gtk::key_controller();
    let full = window.clone();
    keys.on("key-pressed", move |values| {
        let is_it = values[1].uint() == F11;
        if is_it {
            let on = !full.is_fullscreen();
            full.set_fullscreen(on);
            whole.show_bar(!on);
        }
        is_it
    });
    window.add_controller(keys);

    // The page may save something when it is closed, so the program ends a little after the window.
    let (page, hidden) = (view.clone(), window.clone());
    window.on("close-request", move |_| {
        hidden.show(false);
        page.close();
        gtk::once_after(3000, || std::process::exit(0)); // for a page that does not answer
        true
    });
    view.widget.on("close", |_| {
        gtk::once_after(300, || std::process::exit(0));
        true
    });
    window.fills_upright_screen();
    view.load(&first);
    window.present();
    app::when_asked(listener, move |_| {
        app::show(&window);
        app::bring_forward(id);
    });
    gtk::run_main_loop();
    Ok(())
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    // Each of them has a launcher of its own.
    if let ["run", app, ..] = words[..]
        && let Ok(known) = web_apps::app(app)
        && !ashlar_native::guard::may_start(&known.window_id().to_lowercase())
    {
        return ExitCode::FAILURE;
    }
    let result = match words[..] {
        ["run", app, ..] if let Some((_, game)) = REBUILT.iter().find(|(old, _)| *old == app) => {
            Err(std::process::Command::new("/usr/local/bin/ashlar-play").arg(game).exec().to_string())
        }
        ["install", app, ..] => web_apps::install(app),
        ["remove", app, ..] => web_apps::remove(app),
        ["run", app, ..] => web_apps::app(app).and_then(run),
        ["update", ..] => return if web_apps::update_all() { ExitCode::SUCCESS } else { ExitCode::FAILURE },
        ["list", ..] => {
            for app in &APPS {
                println!("{}\t{}\t{}", app.id, if app.installed() { "installed" } else { "-" }, app.name);
            }
            Ok(())
        }
        _ => {
            println!("Usage: ashlar-webapp <install|remove|run> <app> | update | list");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = result {
        eprintln!("ashlar-webapp: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
