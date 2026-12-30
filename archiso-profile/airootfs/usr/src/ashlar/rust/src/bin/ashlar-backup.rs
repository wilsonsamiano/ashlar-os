//! ashlar-backup — copies the user's files to their Umbrel. How is in ../backup.rs, and the window is Settings → Backup.
//!
//!   ashlar-backup find                                     the Umbrels in this network
//!   ashlar-backup connect <address>                        reads the Umbrel's password on its input
//!   ashlar-backup now | list | disconnect
//!   ashlar-backup restore <name> <missing | all | folder>
//!   ashlar-backup auto                                     what ashlar-backup.timer starts
//!
//! Lines "progress 45" tell how far it is.

use ashlar_native::backup::{ASKS, Backup, How, answer_ssh, find};
use ashlar_native::output;
use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::var_os(ASKS).is_some() {
        answer_ssh();
        return ExitCode::SUCCESS;
    }
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let backup = Backup::default();
    let mut tell = |percent: u32| println!("progress {percent}");
    let result = match words[..] {
        ["connect", address] => {
            let mut password = String::new();
            let _ = std::io::stdin().read_line(&mut password);
            let connected = backup.connect(address, password.trim_end_matches(['\n', '\r']));
            connected.map(|machine| format!("Connected ✓ {machine}").trim().to_string())
        }
        ["find"] => {
            find(|umbrel| println!("{}  {}  {}", umbrel.address, umbrel.ip, umbrel.maker));
            return ExitCode::SUCCESS;
        }
        ["now"] => backup.make(&mut tell),
        ["list"] => backup.list().map(|names| names.join("\n")),
        ["restore", name, how] if How::named(how).is_some() => backup.restore(name, How::named(how).unwrap_or(How::Folder), &mut tell),
        ["disconnect"] => backup.switch(false).and_then(|()| backup.disconnect()).map(|()| "Disconnected".into()),
        ["auto"] => {
            if let Some(text) = backup.by_itself() {
                output(10, &["notify-send", "-a", "Backup", "Backup", &text]);
            }
            return ExitCode::SUCCESS;
        }
        _ => {
            println!("Usage: ashlar-backup <find | connect <address> | now | list | restore <name> <missing | all | folder> | disconnect>");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(text) => {
            println!("{text}");
            ExitCode::FAILURE
        }
    }
}
