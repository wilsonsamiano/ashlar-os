//! ashlar-open — opens and closes the screens of the shell
//!
//!   ashlar-open <screen> [open|close|toggle]
//!
//! It is also there under the names that the screens had when each was a program of its own: ashlar-home,
//! ashlar-rail, ashlar-switcher, ashlar-cascade, ashlar-prism-bar, ashlar-start, ashlar-search,
//! ashlar-clipboard, ashlar-blackout and airborne-voice.

use ashlar_native::{apps, backlight, guard, running, runtime_dir, screen_locked, tell_shell};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

/// The shell takes several seconds to start from a USB stick. This waits for it, as long as it is on its way.
fn wait_for_shell() {
    let start = Instant::now();
    while !runtime_dir().join("ashlar-shell.sock").exists()
        && running("ashlar-shell.pid").is_some()
        && start.elapsed() < Duration::from_secs(20)
    {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn blackout(action: &str) -> bool {
    let is_on = running(backlight::PID_FILE).is_some();
    match action {
        "off" | "wake" | "close" => {}
        "toggle" if is_on => {}
        _ if is_on => return true,
        _ if screen_locked() => {
            // Nothing can cover the lock screen, so only the backlight changes.
            if backlight::is_off() { backlight::turn_on() } else { backlight::turn_off() }
            return true;
        }
        _ => return tell_shell("blackout", "open"),
    }
    if is_on {
        tell_shell("blackout", "close");
    }
    backlight::turn_on(); // also when the shell crashed in the meantime
    true
}

fn main() -> ExitCode {
    let mut words = std::env::args();
    let called = words.next().unwrap_or_default();
    let name = called.rsplit('/').next().unwrap_or_default().to_string();
    let screen = match name.as_str() {
        "ashlar-open" => words.next().unwrap_or_default(),
        "airborne-voice" => "airborne".into(),
        name => name.trim_start_matches("ashlar-").into(),
    };
    if screen.is_empty() || screen.starts_with('-') {
        eprintln!("Usage: ashlar-open <home|rail|switcher|cascade|prism-bar|start|search|clipboard|airborne|blackout|touchpad> [open|close|toggle]");
        return ExitCode::FAILURE;
    }
    let action = words.next().unwrap_or(if screen == "prism-bar" { "open" } else { "toggle" }.into());
    if screen == "airborne" && action != "close" && apps::removed_apps().iter().any(|app| app == "airborne") {
        let _ = Command::new("notify-send").args(["Airborne is removed", "You can install it again in the App Store."]).status();
        return ExitCode::SUCCESS;
    }
    if screen == "airborne" && action != "close" && !guard::may_start("ashlar-airborne") {
        return ExitCode::FAILURE;
    }
    wait_for_shell();
    let done = if screen == "blackout" { blackout(&action) } else { tell_shell(&screen, &action) };
    if done {
        return ExitCode::SUCCESS;
    }
    eprintln!("{name}: the shell did not answer. `ashlar-ctl reload shell` starts it again.");
    ExitCode::FAILURE
}
