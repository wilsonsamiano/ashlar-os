//! ashlar-finger — unlocks with a finger (HP EliteBook x360 1030 G2). How is in ../finger.rs. Runs as root.
//!
//!   ashlar-finger enroll    saves a finger: put it on the sensor again and again until it is done
//!   ashlar-finger verify    waits for a finger and ends with 0 when it is a saved one, or with 1 after five wrong ones
//!   ashlar-finger list      what the reader has saved
//!   ashlar-finger remove    deletes the fingers that were saved here, and no others
//!
//! For another program each line starts with a word: `touch <how often it worked>`, `again <why>`, `wrong`, `done`, and
//! `wait` all the time, so that it is noticed when nobody reads them anymore.

use ashlar_native::finger::{Reader, SAVED, Trouble, is_saved};
use std::ffi::c_int;
use std::fs::{self, File};
use std::io::{ErrorKind, IsTerminal, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

const CALIBRATION: &str = "/var/lib/ashlar/finger-calibration";
const MOST_WRONG: usize = 5;
/// Saving one ends by itself, or the sensor would wait for a finger for as long as Settings is open.
const ENROLL_FOR: Duration = Duration::from_secs(120);
/// As many as Windows has numbers for without naming the finger
const FINGERS: std::ops::RangeInclusive<u16> = 0xf5..=0xfe;

static ENOUGH: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    safe fn geteuid() -> u32;
    safe fn getppid() -> c_int;
    fn signal(number: c_int, handler: extern "C" fn(c_int)) -> usize;
}

extern "C" fn enough(_: c_int) {
    ENOUGH.store(true, Relaxed);
}

fn say(text: &str) {
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{text}").and_then(|()| out.flush()).is_err() {
        ENOUGH.store(true, Relaxed);
    }
}

fn run(command: &str) -> Result<bool, Trouble> {
    let is_read = !std::io::stdout().is_terminal();
    let parent = getppid();
    let stop = || {
        if is_read {
            say("wait");
        }
        ENOUGH.load(Relaxed) || getppid() != parent
    };
    let saved = |is_saved: bool| {
        let done = if is_saved { fs::write(SAVED, "") } else { fs::remove_file(SAVED) };
        match done {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(Trouble::Other(format!("{SAVED}: {error}"))),
            _ => Ok(()),
        }
    };
    // One at a time. Only root can open the file, or others could keep it.
    let turn = File::options().write(true).create(true).truncate(false).mode(0o600).open("/run/ashlar-finger.lock");
    turn.as_ref().map_err(ToString::to_string).and_then(|file| file.lock().map_err(|error| error.to_string())).map_err(Trouble::Other)?;

    let mut reader = Reader::open()?;
    match command {
        "list" => {
            for owner in reader.owners()? {
                let who = if owner.is_us { "AshlarOS" } else { "another system" };
                say(&format!("{who} ({}): {} finger(s)", owner.record, owner.prints.len()));
            }
        }
        "enroll" => {
            say("calibrating");
            reader.calibrate(Path::new(CALIBRATION), !is_saved())?;
            let used: Vec<u16> = reader.owners()?.iter().filter(|owner| owner.is_us).flat_map(|owner| &owner.prints).map(|print| print.finger).collect();
            let free = FINGERS.into_iter().find(|finger| !used.contains(finger));
            let free = free.ok_or_else(|| Trouble::Other("there is no room for another finger".into()))?;
            say("touch 0");
            let end = Instant::now() + ENROLL_FOR;
            reader.enroll(free, &|| stop() || Instant::now() > end, &mut |step| match step {
                Ok(count) => say(&format!("touch {count}")),
                Err(text) => say(&format!("again {text}")),
            })?;
            saved(true)?;
            say("done");
        }
        "verify" => {
            reader.calibrate(Path::new(CALIBRATION), false)?;
            let mut wrong = 0;
            while wrong < MOST_WRONG {
                if stop() {
                    return Err(Trouble::Stopped);
                }
                match reader.is_known(&stop) {
                    Ok(true) => {
                        say("done");
                        return Ok(true);
                    }
                    Ok(false) => {
                        wrong += 1;
                        say("wrong");
                        // One finger that stays there must not count five times.
                        std::thread::sleep(Duration::from_secs(1));
                    }
                    Err(Trouble::Finger(text)) => {
                        say(&format!("again {text}"));
                        // The finger may still be lying there.
                        std::thread::sleep(Duration::from_millis(300));
                    }
                    Err(error) => return Err(error),
                }
            }
            return Ok(false);
        }
        _ => {
            reader.forget()?;
            saved(false)?;
            say("done");
        }
    }
    Ok(true)
}

fn main() -> ExitCode {
    let command = std::env::args().nth(1).unwrap_or_default();
    if !["list", "enroll", "verify", "remove"].contains(&command.as_str()) {
        println!("Usage: ashlar-finger enroll | verify | list | remove");
        return ExitCode::FAILURE;
    }
    if geteuid() != 0 {
        eprintln!("Run this as root: sudo ashlar-finger {command}");
        return ExitCode::FAILURE;
    }
    // The reader has to be told when nobody waits for it anymore.
    for number in [1, 2, 15] {
        // SAFETY: the handler only sets a flag.
        unsafe { signal(number, enough) };
    }
    match run(&command) {
        Ok(yes) => ExitCode::from(u8::from(!yes)),
        Err(error) => {
            eprintln!("ashlar-finger {command}: {error}.");
            ExitCode::from(2)
        }
    }
}
