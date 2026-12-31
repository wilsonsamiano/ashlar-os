//! ashlar-files — the file manager of AshlarOS
//!
//!   ashlar-files [--new] [folder or file]
//!   ashlar-files --show <file or folder>   chooses it in the folder where it is
//!   ashlar-files --search <words>          in the home folder
//!
//! What it does with files is in ../../files.rs, and its window in window.rs.

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;
mod inspector;
mod menus;
mod pictures;
mod window;

use std::process::ExitCode;

const ID: &str = "com.ashlar.Files";

fn main() -> ExitCode {
    let mut words: Vec<String> = std::env::args().skip(1).collect();
    let new = words.first().is_some_and(|word| word == "--new");
    if new {
        words.remove(0);
    }
    // The running one gets a whole path, as it may be in another folder.
    if words.first().is_none_or(|word| word != "--search") {
        for word in words.iter_mut().filter(|word| *word != "--show") {
            *word = ashlar_native::files::from_address(word).to_string_lossy().into_owned();
        }
    }
    let listener = if new { None } else { app::only_one(ID, &words) };
    if !new && listener.is_none() {
        return ExitCode::SUCCESS;
    }
    gtk::app::name_program(ID);
    if !gtk::start() {
        eprintln!("ashlar-files: there is no screen to draw on.");
        return ExitCode::FAILURE;
    }
    app::follow_theme();
    gtk::Style::new(810).load(include_str!("files.css"));
    window::run(&words, listener);
    ExitCode::SUCCESS
}
