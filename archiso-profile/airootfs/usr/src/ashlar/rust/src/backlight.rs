//! The backlight for "Screen Off": the screen is dark, and everything goes on, such as music.

use crate::runtime_dir;
use std::fs;
use std::process::{Command, Stdio};

/// Holds the id of the shell while its black screen is there. ashlar-gestures looks for it.
pub const PID_FILE: &str = "ashlar-blackout.pid";
const SAVED: &str = "ashlar-saved-brightness";

fn brightness(words: &[&str]) -> Option<String> {
    let mut program = Command::new("brightnessctl");
    let done = program.args(words).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    done.status.success().then(|| String::from_utf8_lossy(&done.stdout).trim().to_string())
}

pub fn is_off() -> bool {
    brightness(&["get"]).as_deref() == Some("0")
}

pub fn turn_off() {
    let before = brightness(&["get"]).and_then(|before| before.parse::<u32>().ok());
    if let Some(before @ 1..) = before {
        let _ = fs::write(runtime_dir().join(SAVED), before.to_string());
    }
    brightness(&["set", "0"]);
}

/// As bright as it was, or half when that is not known
pub fn turn_on() {
    let saved = fs::read_to_string(runtime_dir().join(SAVED)).ok().and_then(|saved| saved.trim().parse::<u32>().ok());
    let wanted = saved.filter(|saved| *saved > 0).map_or("50%".to_string(), |saved| saved.to_string());
    brightness(&["set", &wanted]);
}
