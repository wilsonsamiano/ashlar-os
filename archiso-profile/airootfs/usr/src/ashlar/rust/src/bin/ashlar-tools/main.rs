//! ashlar-tools <calculator [graph] | notepad [file]> — the small apps that every computer needs
//!
//! What Calculator works out is in ../../calc.rs, and how Notepad reads and writes files in ../../notes.rs.

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
mod calculator;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;
mod notepad;

use ashlar_native::guard::may_start;
use gtk::Object;
use std::process::ExitCode;

/// Gets GTK ready for the window of the program with this name.
fn begin(id: &str) -> Result<(), String> {
    gtk::app::name_program(id);
    if !gtk::start() {
        return Err("there is no screen to draw on".into());
    }
    app::follow_theme();
    gtk::Style::new(810).load(include_str!("tools.css"));
    Ok(())
}

/// A window with this title and these buttons in its bar
fn window(title: &Object, name: &str, size: (i32, i32), buttons: (&[&Object], &[&Object]), content: &Object) -> Object {
    let window = gtk::app::window(name, size.0, size.1).size(360, 300);
    let bar = gtk::app::header_bar(title);
    buttons.0.iter().for_each(|button| bar.at_start(button));
    buttons.1.iter().for_each(|button| bar.at_end(button));
    window.set_content(&gtk::app::below_bar(&bar, content));
    window.fills_upright_screen();
    window
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if let Some(app @ ("calculator" | "notepad")) = words.first().map(String::as_str) && !may_start(&format!("ashlar-{app}")) {
        return ExitCode::FAILURE;
    }
    let result = match words.first().map(String::as_str) {
        Some("calculator") => calculator::run(words.get(1).is_some_and(|word| word == "graph")),
        Some("notepad") => notepad::run(words.get(1).map(String::as_str)),
        _ => Err("Usage: ashlar-tools <calculator [graph] | notepad [file]>".into()),
    };
    if let Err(error) = result {
        eprintln!("ashlar-tools: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
