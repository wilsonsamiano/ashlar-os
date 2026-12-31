//! ashlar-pictures [picture or folder] — looks at pictures, with fingers, a mouse or keys
//!
//! Without a word it shows the newest one in Pictures. Where a picture is on the screen and what fingers mean is in
//! ../../pictures.rs, the window in window.rs, and what reads the files in reader.rs.

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;
mod reader;
mod window;

use std::process::ExitCode;

fn main() -> ExitCode {
    let asked = std::env::args().nth(1).map(|word| ashlar_native::files::from_address(&word));
    gtk::app::name_program("com.ashlar.Pictures");
    if !gtk::start() {
        eprintln!("ashlar-pictures: there is no screen to draw on.");
        return ExitCode::FAILURE;
    }
    app::follow_theme();
    gtk::Style::new(810).load(include_str!("pictures.css"));
    window::run(asked);
    ExitCode::SUCCESS
}
