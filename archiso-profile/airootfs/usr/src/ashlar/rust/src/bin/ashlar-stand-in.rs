//! ashlar-stand-in — opens another terminal, file manager or browser when the one AshlarOS came with was removed
//!
//!   ashlar-stand-in <foot|thunar|browser> [its words]
//!
//! The scripts foot, thunar and ashlar-browser in /usr/local/bin start it. When there is none, the App Store opens.

use ashlar_native::stand_in::{BROWSER, FILES, TERMINALS, places};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let (kind, words) = words.split_first().map_or(("", &[][..]), |(kind, words)| (kind.as_str(), words));
    let title = match kind {
        "foot" => {
            for name in TERMINALS {
                let _ = Command::new(name).args(words).exec(); // comes back only when it is not there
            }
            "terminal"
        }
        "thunar" | "browser" => {
            let kind = if kind == "thunar" { FILES } else { BROWSER };
            if let Some(launcher) = kind.find() {
                let done = Command::new("gio").arg("launch").arg(launcher).args(places(words)).status();
                return if done.is_ok_and(|status| status.success()) { ExitCode::SUCCESS } else { ExitCode::FAILURE };
            }
            kind.title
        }
        _ => {
            eprintln!("Usage: ashlar-stand-in <foot|thunar|browser> [its words]");
            return ExitCode::FAILURE;
        }
    };
    let _ = Command::new("notify-send").args(["-t", "8000", &format!("No {title} is installed"), "Pick one in the App Store."]).status();
    let error = Command::new("/usr/local/bin/ashlar-store").exec();
    eprintln!("ashlar-store: {error}");
    ExitCode::FAILURE
}
