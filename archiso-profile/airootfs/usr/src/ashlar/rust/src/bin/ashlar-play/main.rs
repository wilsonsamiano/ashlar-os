//! ashlar-play <solitaire|tic-tac-toe> — Wilson's small games, made for this tablet
//!
//! The rules are in ../../solitaire.rs and ../../tictactoe.rs. What is saved is in ~/.local/share/ashlar-play.

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;
mod solitaire;
mod sound;
mod tictactoe;

use ashlar_native::home;
use ashlar_native::json::Json;
use gtk::Object;
use std::path::PathBuf;
use std::process::ExitCode;

const F11: u32 = 0xffc8;

fn file(game: &str) -> PathBuf {
    home(".local/share/ashlar-play").join(format!("{game}.json"))
}

fn saved(game: &str) -> Json {
    std::fs::read_to_string(file(game)).ok().and_then(|text| Json::parse(&text)).unwrap_or(Json::Null)
}

/// Writes it next to the old one first, so that an empty battery never costs a game.
fn save(game: &str, what: &Json) {
    let (file, new) = (file(game), file(game).with_extension("new"));
    let folder = file.parent().map_or(Ok(()), std::fs::create_dir_all);
    if let Err(error) = folder.and_then(|()| std::fs::write(&new, what.to_string())).and_then(|()| std::fs::rename(&new, &file)) {
        eprintln!("ashlar-play: {}: {error}", file.display());
    }
}

/// The looks both games have besides their own: the colors of AshlarOS
const THEME: (&str, &str) = ("theme", "AshlarOS");

/// Opens the window of a game. `fill` puts everything into it.
fn open(id: &'static str, title: &str, size: (i32, i32), fill: impl FnOnce(&Object) -> Object) -> Result<(), String> {
    let Some(listener) = app::only_one(id, &[]) else { return Ok(()) };
    gtk::app::name_program(id);
    if !gtk::start() {
        return Err("there is no screen to draw on".into());
    }
    app::follow_theme();
    gtk::Style::new(810).load(include_str!("play.css"));
    let window = gtk::app::window(title, size.0, size.1).size(360, 300);
    let bar = gtk::app::header_bar(&gtk::label(title).class("title"));
    let whole = gtk::app::below_bar(&bar, &fill(&window));
    window.set_content(&whole);
    let (keys, full) = (gtk::key_controller(), window.clone());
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
    app::ends_with(&window);
    window.fills_upright_screen();
    window.present();
    app::when_asked(listener, move |_| {
        app::show(&window);
        app::bring_forward(id);
    });
    gtk::run_main_loop();
    Ok(())
}

fn main() -> ExitCode {
    let launcher = match std::env::args().nth(1).as_deref() {
        Some("solitaire") => "io.github.wilsonsamiano.feltsolitaire",
        _ => "io.github.wilsonsamiano.tictactoe",
    };
    if !ashlar_native::guard::may_start(launcher) {
        return ExitCode::FAILURE;
    }
    let result = match std::env::args().nth(1).as_deref() {
        Some("solitaire") => solitaire::run(),
        Some("tic-tac-toe") => tictactoe::run(),
        _ => Err("Usage: ashlar-play <solitaire|tic-tac-toe>".into()),
    };
    if let Err(error) = result {
        eprintln!("ashlar-play: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
