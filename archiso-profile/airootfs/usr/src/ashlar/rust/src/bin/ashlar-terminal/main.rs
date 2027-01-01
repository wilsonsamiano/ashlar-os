//! ashlar-terminal [-D folder] [--title text] [-e program …] — the terminal of AshlarOS, one pane of frosted glass
//!
//! Settings has a choice of terminals. With `--default`, or with a program to run in it, this opens the chosen one.
//!
//! It is started with the same words as foot. All its windows are one program, so that each costs little. What a terminal
//! has to understand is done by VTE (../ashlar-shell-host/terminal.rs); what this program knows by itself is in
//! ../../terminal.rs. Without VTE (package vte4) it starts foot.

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;
mod window;

use ashlar_native::apps::removed_apps;
use ashlar_native::{defaults, home};
use ashlar_native::terminal::{Asked, SENT_BY_OURS};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

const ID: &str = "com.ashlar.Terminal";

fn main() -> ExitCode {
    let mut words: Vec<String> = std::env::args().skip(1).collect();
    let any = words.first().is_some_and(|word| word == "--default");
    if any {
        words.remove(0);
    }
    let folder = std::env::current_dir().map_or_else(|_| home(""), |folder| folder).to_string_lossy().into_owned();
    let asked = Asked::read(&words, &folder);
    if (any || !asked.program.is_empty()) && std::env::var_os(SENT_BY_OURS).is_none() {
        if let Some((command, before_program)) = defaults::other_terminal() {
            let other = asked.for_another(&command, before_program.as_deref());
            if let Some((program, words)) = other.split_first() {
                // Comes back only when it is not there. foot's script leads here when foot is gone.
                let error = Command::new(program).args(words).current_dir(&asked.folder).env(SENT_BY_OURS, "1").exec();
                eprintln!("{program}: {error}");
            }
        }
    }
    // Shortcuts and other programs start it by its name, also when it was removed in the App Store.
    if !gtk::terminal::is_there() || removed_apps().iter().any(|app| app == "ashlar-terminal") {
        let error = Command::new("/usr/local/bin/foot").env(SENT_BY_OURS, "1").args(&words).exec();
        eprintln!("ashlar-terminal: neither VTE nor foot is installed ({error})");
        return ExitCode::FAILURE;
    }
    // The first line is the folder, as the program that runs already is in another one.
    let mut line = vec![folder];
    line.extend(words.iter().map(|word| word.replace('\\', "\\\\").replace('\n', "\\n")));
    let Some(listener) = app::only_one(ID, &line) else { return ExitCode::SUCCESS };

    // Another terminal may have started this one. SAFETY: there is no other thread yet.
    unsafe {
        std::env::set_var("TERM", "xterm-256color");
        std::env::set_var("COLORTERM", "truecolor");
    }
    gtk::app::name_program(ID);
    if !gtk::start() {
        eprintln!("ashlar-terminal: there is no screen to draw on");
        return ExitCode::FAILURE;
    }
    app::follow_theme();
    gtk::Style::new(810).load(include_str!("terminal.css"));
    window::get_ready();
    let open = |line: Vec<String>| {
        let Some((folder, words)) = line.split_first() else { return };
        let words: Vec<String> = words.iter().map(|word| unpacked(word)).collect();
        window::open(Asked::read(&words, folder));
    };
    open(line);
    app::when_asked(listener, open);
    gtk::run_main_loop();
    ExitCode::SUCCESS
}

/// A word as it was before it went over the line, where a new line ends each
fn unpacked(word: &str) -> String {
    let mut letters = word.chars();
    let mut out = String::new();
    while let Some(letter) = letters.next() {
        match letter {
            '\\' => out.push(if letters.next() == Some('n') { '\n' } else { '\\' }),
            letter => out.push(letter),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn words_arrive_as_they_were() {
        for word in ["a\nb", "a\\nb", "\\", "plain"] {
            assert_eq!(super::unpacked(&word.replace('\\', "\\\\").replace('\n', "\\n")), word);
        }
    }
}
