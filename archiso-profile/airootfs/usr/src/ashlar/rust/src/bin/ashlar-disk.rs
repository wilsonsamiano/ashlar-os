//! ashlar-disk — the encrypted drive, only for root
//!
//!   seal           Ties the key of the drive to Secure Boot, if that is on (ashlar-disk.service, at every start)
//!   recovery-key   Makes a new recovery key and prints it. The old one stops working
//!   status         Whether the drive is encrypted and Secure Boot is on

use ashlar_native::disk;
use std::process::ExitCode;

fn main() -> ExitCode {
    let yes = |is| if is { "yes" } else { "no" };
    let done = match std::env::args().nth(1).as_deref() {
        Some("seal") => disk::seal().map(str::to_string),
        Some("recovery-key") => disk::new_recovery_key(),
        Some("status") => Ok(format!(
            "encrypted: {}\nsecure boot: {}\ntied to secure boot: {}",
            yes(disk::is_encrypted()),
            yes(disk::secure_boot() == Some(true)),
            yes(disk::is_sealed())
        )),
        _ => Err("use seal, recovery-key or status".into()),
    };
    match done {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("ashlar-disk: {why}");
            ExitCode::FAILURE
        }
    }
}
