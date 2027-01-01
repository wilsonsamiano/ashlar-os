//! ashlar-pkg-install <file> — installs an app from Downloads without a terminal. How is in ../../downloads.rs.
//!
//! Brave and Files open it for the files it knows. Without a file it opens the App Store.
//!
//!   ashlar-pkg-install --windows               lets the user choose a program for Windows
//!   ashlar-pkg-install --start <id> <number>   starts one that is installed (../../windows.rs)

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;

use ashlar_native::downloads::{Kind, install, name_of};
use ashlar_native::{spawn, spawn_shell, windows};
use std::cell::{Cell, RefCell};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::rc::Rc;

const ID: &str = "com.ashlar.PkgInstall";
const STORE: &str = "/usr/local/bin/ashlar-store";

/// Ends the program a moment later, so that what it just started gets going.
fn leave() {
    gtk::once_after(200, || std::process::exit(0));
}

fn show(file: PathBuf) -> Result<(), String> {
    // Another file gets a window of its own, and the same one does not.
    let mut number = DefaultHasher::new();
    file.hash(&mut number);
    let Some(listener) = app::only_one(&format!("{ID} {:x}", number.finish()), &[]) else { return Ok(()) };
    gtk::app::name_program(ID);
    if !gtk::start() {
        return Err("there is no screen to draw on".into());
    }
    app::follow_theme();
    let (kind, name) = (Kind::of(&file), name_of(&file));
    let is_windows = kind == Kind::Windows;
    let needs_wine = is_windows && windows::version().is_none();
    let can_install = !needs_wine && !matches!(kind, Kind::Foreign | Kind::Unknown);
    let window = gtk::app::window("Ashlar App Installer", 560, 380).size(360, 300);
    let file_name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let title = app::title(&if can_install || needs_wine { format!("Install {name}?") } else { "This file can't be installed here".into() });
    let pin = gtk::check_box("Add a tile to Home", true);
    pin.show(can_install);
    let bar = gtk::wait_bar();
    bar.show(false);
    let state = app::text(match kind {
        Kind::Foreign => "Look for the app in the App Store, or download it as an AppImage.",
        Kind::Unknown => "Apps end in .AppImage, .flatpakref, .pkg.tar.zst, .tar.gz or .zip. The App Store has many more.",
        Kind::Windows if needs_wine => "It was made for Windows. Get Windows Programs from the App Store first, then open this file again.",
        Kind::Windows => "Only install files from a place you trust. Its own installer opens now: follow its steps. A program that \
                          needs no installer just opens: close it, and it is in Start. Not every program works.",
        _ => "Only install files from a place you trust.",
    });

    let start = Rc::new(RefCell::new(None::<String>));
    let command = start.clone();
    let open = app::main_button("Open", move || {
        if let Some(command) = &*command.borrow() {
            spawn_shell(command);
        }
        leave();
    });
    open.show(false);
    let store = app::main_button(if needs_wine { "Get Windows Programs" } else { "Open the App Store" }, move || {
        if needs_wine { spawn(&[STORE, "--show", windows::STORE_ID]) } else { spawn(&[STORE]) }
        leave();
    });
    store.show(!can_install);
    let button = gtk::button("Install").class("suggested-action");
    button.show(can_install);
    let busy = Rc::new(Cell::new(false));
    let parts = (title.clone(), button.clone(), open.clone(), pin.clone(), bar.clone(), state.clone());
    let button = app::on_click(button, move || {
        if busy.replace(true) {
            return;
        }
        let (title, button, open, pin, bar, state) = parts.clone();
        app::set_busy(true);
        for part in [&button, &pin] {
            part.enable(false);
        }
        bar.show(true);
        state.set_text(&match is_windows {
            true => format!("Setting up {name}. Its window opens in a moment…"),
            false => format!("Installing {name}…"),
        });
        bar.spin(true);
        let (file, wanted, busy, start) = (file.clone(), pin.is_checked(), busy.clone(), start.clone());
        gtk::in_background(move || install(&file, wanted), move |done| {
            busy.set(false);
            bar.show(false);
            match done {
                Ok(app) => {
                    let hint = if app.command.is_some() { "" } else { " You find it in Start." };
                    state.set_text(&format!("✓ {} is installed.{hint}", app.name));
                    title.set_text(&app.name);
                    button.show(false);
                    pin.show(false);
                    open.show(app.command.is_some());
                    *start.borrow_mut() = app.command;
                }
                Err(why) => {
                    state.set_text(&why);
                    for part in [&button, &pin] {
                        part.enable(true);
                    }
                }
            }
            app::set_busy(false); // the end of the program, if its window was closed in the meantime
        });
    });

    let closing = window.clone();
    let close = app::button("Close", move || app::close(&closing));
    let buttons = gtk::app::wrapping_row(10).wrap(&close).wrap(&store).wrap(&button).wrap(&open);
    let page = gtk::column(14)
        .with(&title)
        .with(&app::note(&format!("{file_name}\n{}", kind.text())))
        .with(&pin)
        .with(&bar)
        .with(&state)
        .with(&buttons)
        .margins(22, 24, 22);
    let whole = gtk::column(0).with(&gtk::app::header_bar(&gtk::label("Ashlar App Installer").class("heading")));
    window.set_content(&whole.with(&gtk::scroller(&page, false).class("ashlar-body").vexpand()));
    app::ends_with(&window);
    window.present();
    app::when_asked(listener, move |_| {
        app::show(&window);
        app::bring_forward(ID);
    });
    gtk::run_main_loop();
    Ok(())
}

/// A window with only the question which file it is
fn choose() -> Result<(), String> {
    gtk::app::name_program(ID);
    if !gtk::start() {
        return Err("there is no screen to draw on".into());
    }
    app::follow_theme();
    let window = gtk::app::window("Windows Programs", 560, 320).size(360, 260);
    let of = window.clone();
    let button = app::main_button("Choose a File", move || {
        gtk::app::pick_file(&of, "Choose a Program for Windows", |file| {
            spawn(&["/usr/local/bin/ashlar-pkg-install", &file.to_string_lossy()]);
            leave();
        });
    });
    let closing = window.clone();
    let close = app::button("Close", move || app::close(&closing));
    let page = gtk::column(14)
        .with(&app::title("Install a Windows program"))
        .with(&app::text("Choose its .exe or .msi file. You can also tap such a file in Files or in your browser's downloads. Installed programs are in Start."))
        .with(&app::note("Windows programs see none of your files but the folder Windows in Documents. Put what they should open there."))
        .with(&gtk::app::wrapping_row(10).wrap(&close).wrap(&button))
        .margins(22, 24, 22);
    let whole = gtk::column(0).with(&gtk::app::header_bar(&gtk::label("Windows Programs").class("heading")));
    window.set_content(&whole.with(&gtk::scroller(&page, false).class("ashlar-body").vexpand()));
    app::ends_with(&window);
    window.present();
    gtk::run_main_loop();
    Ok(())
}

/// Becomes the program. One that is open already comes to the front.
fn start(id: &str, number: &str) -> ExitCode {
    let mut why = String::new();
    // Wine needs about 4 seconds to end after its window was closed.
    for _ in 0..30 {
        let Err((open, reason)) = windows::Places::default().start(id, number.parse().unwrap_or(0));
        why = reason;
        let Some(class) = open else { break };
        if ashlar_native::output(5, &["/usr/local/bin/ashlar-toplevel", "activate", &class]).0 {
            ashlar_native::tell_shell("home", "close");
            return ExitCode::SUCCESS;
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
    spawn(&["notify-send", "-a", "Windows Programs", "It could not be opened", &why]);
    if windows::version().is_none() {
        spawn(&[STORE, "--show", windows::STORE_ID]);
    }
    eprintln!("ashlar-pkg-install: {why}");
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--start", id, number] => return start(id, number),
        ["--windows"] => {
            return choose().map_or_else(
                |error| {
                    eprintln!("ashlar-pkg-install: {error}");
                    ExitCode::FAILURE
                },
                |()| ExitCode::SUCCESS,
            );
        }
        _ => {}
    }
    let Some(file) = std::env::args_os().nth(1) else {
        eprintln!("ashlar-pkg-install: {}", Command::new(STORE).exec());
        return ExitCode::FAILURE;
    };
    let shown = match Path::new(&file).canonicalize() {
        Ok(path) if path.is_file() => show(path),
        _ => Err(format!("there is no file {}", file.to_string_lossy())),
    };
    if let Err(error) = shown {
        eprintln!("ashlar-pkg-install: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
