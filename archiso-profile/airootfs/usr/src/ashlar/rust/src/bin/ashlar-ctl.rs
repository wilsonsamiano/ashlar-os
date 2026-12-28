//! ashlar-ctl — operates AshlarOS from the command line: for shortcuts, AIs, SSH and Tailscale. What it can do is in
//! ../ctl.rs.

use ashlar_native::ctl::{USAGE, command, join_desktop};
use std::process::ExitCode;

fn main() -> ExitCode {
    // SAFETY: this program has started no thread yet.
    unsafe { join_desktop() };
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let [name, words @ ..] = &words[..] else {
        println!("{USAGE}");
        return ExitCode::FAILURE;
    };
    match command(name, words) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("ashlar-ctl: {error}");
            ExitCode::FAILURE
        }
    }
}
