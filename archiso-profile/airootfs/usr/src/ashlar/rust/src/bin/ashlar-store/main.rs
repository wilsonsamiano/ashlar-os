//! ashlar-store — the App Store of AshlarOS, for fingers: apps of Arch, Flathub, their makers and Wilson, and updates
//!
//!   ashlar-store [--updates]
//!   ashlar-store --category <name>  shows its apps, e.g. "AI Apps"
//!   ashlar-store --show <id>        shows the page of this app
//!   ashlar-store --install <id>
//!
//! For AI agents, which can change the catalog (~/.config/ashlar/store-catalog.json) while the Store is open:
//!
//!   ashlar-store --add '{"id":"...","name":"...","category":"...","desc":"...","backend":"pacman|flatpak|ai|web",
//!                        "pkg":"...","cmd":"...","glyph":"...","color":"#...","icon_name":"..."}'
//!   ashlar-store --remove <id>      takes an app out of the catalog
//!   ashlar-store --list-catalog
//!
//! The backend "ai" is for the apps in ../../ai_apps.rs ("pkg" is the id there; they start with `ashlar-ai run <id>`),
//! and "web" is for Wilson's own in ../../web_apps.rs (`ashlar-webapp run <id>`).
//!
//! The Store itself uses `ashlar-store --own install|remove <id>` for the apps AshlarOS came with.

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;

#[path = "../ashlar-settings/update_list.rs"]
mod update_list;

mod cards;
mod details;
mod updates;
mod window;

use ashlar_native::json::{Json, object};
use ashlar_native::store::{self, Installed};
use std::process::ExitCode;

const ID: &str = "com.ashlar.Store";

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let said = match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--add", entry, ..] => store::add(entry),
        ["--remove", id, ..] => store::forget(id),
        ["--own", "install", id] => store::install_own(id).map(|()| String::new()),
        ["--own", "remove", id] => store::remove_own(id).map(|()| String::new()),
        ["--add" | "--remove" | "--own" | "--install", ..] if words.len() < 2 => Err(format!("{} needs an app", words[0])),
        ["--list-catalog", ..] => {
            let apps = store::catalog();
            Ok(object([("count", (apps.len() as f64).into()), ("apps", Json::List(apps))]).pretty().trim_end().to_string())
        }
        _ => return open(&words),
    };
    match said {
        Ok(text) => {
            if !text.is_empty() {
                println!("{text}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("ashlar-store: {error}");
            ExitCode::FAILURE
        }
    }
}

fn open(words: &[String]) -> ExitCode {
    let Some(listener) = app::only_one(ID, words) else { return ExitCode::SUCCESS };
    // This takes about as long as GTK needs to start.
    let installed = std::thread::spawn(Installed::read);
    gtk::app::name_program(ID);
    if !gtk::start() {
        eprintln!("ashlar-store: there is no screen to draw on.");
        return ExitCode::FAILURE;
    }
    let style = gtk::Style::new(600);
    style.load(include_str!("store.css"));
    app::follow_theme();
    let store = window::Store::open(installed.join().unwrap_or_default(), words);
    let shown = store.clone();
    app::when_asked(listener, move |words| shown.asked(&words, true));
    gtk::run_main_loop();
    ExitCode::SUCCESS
}
