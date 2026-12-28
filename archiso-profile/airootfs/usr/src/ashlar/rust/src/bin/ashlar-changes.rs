//! ashlar-changes — shows the AshlarOS files that were edited on this tablet, and saves them as one file to send
//!
//!   ashlar-changes                 list the edited files
//!   ashlar-changes --json          the same for Settings, with the exact text of every change
//!   ashlar-changes --save [FILE…]  save all of them, or only these, in Downloads
//!   ashlar-changes --text FILE     one edited file as it can be sent, without the theme's color and the rotation
//!
//! Passwords, Wi-Fi details, sign-ins and personal files are left out. Nothing is sent anywhere. How is in
//! ../os_changes.rs. An update runs `--save` with another ASHLAR_ROOT_DIR while it is tested.

use ashlar_native::os_changes::Changes;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

const USAGE: &str = "Usage: ashlar-changes [--json | --save [FILE…] | --text FILE]";

unsafe extern "C" {
    safe fn geteuid() -> u32;
}

fn show(root: &PathBuf, words: &[String]) -> Result<bool, String> {
    let found = Changes::find(root, &std::env::var("ASHLAR_HISTORY").unwrap_or_default())?;
    match words.first().map(String::as_str) {
        Some("--json") => println!("{}", found.json()?),
        Some("--save") => println!("{}", found.save(&words[1..])?),
        Some(_) => {
            let wanted = words.get(1).map(|path| path.trim_start_matches('/'));
            let one = found.all.iter().find(|change| change.skipped.is_none() && Some(change.path.as_str()) == wanted);
            return Ok(one.is_some_and(|change| std::io::stdout().write_all(&change.new).is_ok()));
        }
        None => {
            for change in &found.all {
                let about = match &change.skipped {
                    _ if change.uploaded => "  (on GitHub)".into(),
                    Some(why) => format!("  (left out: {why})"),
                    None => String::new(),
                };
                println!("{:8} /{}{about}", change.kind.name(), change.path);
            }
            if found.all.is_empty() {
                println!("No AshlarOS files were changed on this tablet.");
            }
        }
    }
    Ok(true)
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words.first().is_some_and(|word| !["--json", "--save", "--text"].contains(&word.as_str())) {
        println!("{USAGE}");
        return if ["-h", "--help"].contains(&words[0].as_str()) { ExitCode::SUCCESS } else { ExitCode::from(2) };
    }
    let root = std::env::var_os("ASHLAR_ROOT_DIR").filter(|root| !root.is_empty()).map_or(PathBuf::from("/"), PathBuf::from);
    if geteuid() != 0 && root.as_os_str() == "/" {
        // Only root can read some of the system's files.
        let me = std::env::current_exe().unwrap_or("/usr/local/bin/ashlar-changes".into());
        eprintln!("sudo: {}", Command::new("sudo").arg(me).args(words).exec());
        return ExitCode::FAILURE;
    }
    match show(&root, &words) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
