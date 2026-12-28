//! ashlar-timesync — sets the clock and the time zone, as root. How is in ../timesync.rs.
//!
//!   ashlar-timesync sync | set-tz <Region/City> | auto-tz | status

use ashlar_native::timesync::{find_zone, set_zone, status, sync};
use std::process::ExitCode;

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let result = match words[..] {
        ["sync"] => sync(),
        ["set-tz", zone] => set_zone(zone),
        ["auto-tz"] => find_zone(),
        ["status"] => {
            print!("{}", status().pretty());
            Ok(())
        }
        _ => {
            println!("Usage: ashlar-timesync <sync | set-tz <Region/City> | auto-tz | status>");
            return ExitCode::from(2);
        }
    };
    if let Err(error) = result {
        eprintln!("ashlar-timesync: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
