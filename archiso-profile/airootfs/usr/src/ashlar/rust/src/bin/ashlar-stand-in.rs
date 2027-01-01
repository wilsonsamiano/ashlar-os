//! ashlar-stand-in — opens another terminal, file manager or browser when the one AshlarOS came with was removed
//!
//!   ashlar-stand-in <foot|thunar|browser> [its words]
//!   ashlar-stand-in show <file>   chooses it in the file manager from Settings
//!   ashlar-stand-in folders       the service other programs ask for "Show in Folder" (folders.rs)
//!
//! The scripts foot, thunar and ashlar-browser in /usr/local/bin start it. When there is none, the App Store opens.
//! Brave is not in the ISO: unless it was removed, it is downloaded here when it is first opened.

#[path = "ashlar-stand-in/folders.rs"]
mod folders;

use ashlar_native::apps::removed_apps;
use ashlar_native::brave;
use ashlar_native::stand_in::{BROWSER, FILES, TERMINALS, places};
use ashlar_native::terminal::SENT_BY_OURS;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let (kind, words) = words.split_first().map_or(("", &[][..]), |(kind, words)| (kind.as_str(), words));
    let title = match kind {
        "show" => {
            let all: Vec<String> = words.iter().map(|word| ashlar_native::files::address(&ashlar_native::files::from_address(word))).collect();
            folders::show(&all);
            return ExitCode::SUCCESS;
        }
        "folders" => return folders::serve(),
        "foot" => {
            // Ours starts foot where it cannot run itself, and must not come back here then.
            if std::env::var_os(SENT_BY_OURS).is_none() {
                let _ = Command::new("/usr/local/bin/ashlar-terminal").args(words).exec();
            }
            for name in TERMINALS {
                let _ = Command::new(name).args(words).exec(); // comes back only when it is not there
            }
            "terminal"
        }
        "thunar" | "browser" => {
            let kind = if kind == "thunar" { FILES } else { BROWSER };
            let other = kind.find();
            // An address opens in the browser that is there. Whoever opens Brave itself wants Brave.
            let wants_brave = kind.title == BROWSER.title && (other.is_none() || places(words).is_empty());
            if wants_brave && !removed_apps().iter().any(|app| app == "brave") {
                if !brave::first_download() {
                    return ExitCode::FAILURE;
                }
                let error = Command::new("/usr/local/bin/ashlar-browser").args(words).exec();
                eprintln!("ashlar-browser: {error}");
                return ExitCode::FAILURE;
            }
            if let Some(launcher) = other {
                let done = Command::new("gio").arg("launch").arg(launcher).args(places(words)).status();
                return if done.is_ok_and(|status| status.success()) { ExitCode::SUCCESS } else { ExitCode::FAILURE };
            }
            kind.title
        }
        _ => {
            eprintln!("Usage: ashlar-stand-in <foot|thunar|browser|show|folders> [its words]");
            return ExitCode::FAILURE;
        }
    };
    let _ = Command::new("notify-send").args(["-t", "8000", &format!("No {title} is installed"), "Pick one in the App Store."]).status();
    let error = Command::new("/usr/local/bin/ashlar-store").exec();
    eprintln!("ashlar-store: {error}");
    ExitCode::FAILURE
}
