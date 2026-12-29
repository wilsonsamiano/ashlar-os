//! ashlar-sync-repo — tests, commits and publishes the edits made on this tablet. How is in ../sync_repo.rs.
//!
//!   ashlar-sync-repo [--no-push] "Short summary"
//!
//! It ends with 0 when everything is on GitHub, 2 when commits are only local, 3 when files were left out, and 1 when
//! something went wrong before. On the tablet that has the key, it also signs the new version, or tablets would not get it
//! (`ashlar-sign`, asks for the PIN or the face). When that fails, it ends with 4.

use ashlar_native::signed;
use ashlar_native::sync_repo::{End, Sync};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut words: Vec<String> = std::env::args().skip(1).collect();
    let all = words.len();
    words.retain(|word| word != "--no-push");
    let push = words.len() == all;
    if words.first().is_some_and(|word| word.starts_with('-')) {
        println!("Usage: ashlar-sync-repo [--no-push] \"Short summary\"");
        return if ["-h", "--help"].contains(&words[0].as_str()) { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    let summary = words.join(" ");
    let summary = if summary.trim().is_empty() { "Sync AshlarOS tablet changes" } else { summary.trim() };
    let done = Sync::default().run(summary, push);
    let is_on_github = push && matches!(done, Ok(End::Finished | End::LeftOut(_)));
    let has_key = std::path::Path::new(&format!("{}.pub", signed::KEY)).exists();
    let is_signed = !is_on_github || !has_key || {
        println!("==> Signing it for the tablets…");
        std::process::Command::new("/usr/local/bin/ashlar-sign").arg("publish").status().is_ok_and(|status| status.success())
    };
    match done {
        Ok(End::Finished) if !is_signed => {
            println!("==> NOT finished. It is on GitHub, but not signed, so no tablet installs it. Run: ashlar-sign publish");
            ExitCode::from(4)
        }
        Ok(End::Finished) => ExitCode::SUCCESS,
        Ok(End::NotPushed) => ExitCode::from(2),
        Ok(End::LeftOut(_)) => ExitCode::from(3),
        Err(error) => {
            eprintln!("ERROR: {error}.");
            ExitCode::FAILURE
        }
    }
}
