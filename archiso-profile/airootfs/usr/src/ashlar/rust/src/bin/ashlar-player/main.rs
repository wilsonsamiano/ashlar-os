//! ashlar-player [song, video, playlist, station or folder] — plays music, videos and internet radio
//!
//! It is the Music and Videos of Ember OS, made anew for AshlarOS. What is in the folders and what comes next is in
//! ../../player.rs, the window in window.rs, what plays is ../../engine.rs, and the room for films is ../ashlar-shell-host/film_view.rs.

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
mod covers;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;
mod mpris;
mod window;

use std::process::ExitCode;

const ID: &str = "com.ashlar.Player";

fn main() -> ExitCode {
    // From the folder it was started in, as the one that runs already may be in another.
    let here = std::env::current_dir().unwrap_or_default();
    let whole = |word: String| here.join(ashlar_native::files::from_address(&word)).to_string_lossy().into_owned();
    let web = |word: &str| word.starts_with("http://") || word.starts_with("https://");
    let asked: Vec<String> = std::env::args().skip(1).map(|word| if web(&word) { word } else { whole(word) }).collect();
    let Some(line) = app::only_one(ID, &asked) else {
        app::bring_forward(ID);
        // The other thread tells the desktop.
        std::thread::sleep(std::time::Duration::from_millis(400));
        return ExitCode::SUCCESS;
    };
    gtk::app::name_program(ID);
    if !gtk::start() {
        eprintln!("ashlar-player: there is no screen to draw on.");
        return ExitCode::FAILURE;
    }
    app::follow_theme();
    gtk::Style::new(810).load(include_str!("player.css"));
    window::run(line, asked);
    ExitCode::SUCCESS
}
