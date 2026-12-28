//! ashlar-agents — the AI assistants for the terminal, and Airborne's voice engine. How is in ../agents.rs.
//!
//!   ashlar-agents install|signin|start|stop <assistant>     start: lets it work for a phone, in the background
//!   ashlar-agents setup-voice [folder]
//!   ashlar-agents start-web | stop-web                      Airborne's page for the phone
//!   ashlar-agents status

use ashlar_native::agents::{install, set_up_voice, sign_in, start, start_web, status, stop, stop_web};
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let result = match words[..] {
        ["status"] => {
            println!("{}", status().pretty());
            Ok(())
        }
        ["install", agent] => install(agent),
        ["signin", agent] => sign_in(agent),
        ["start", agent] => start(agent),
        ["stop", agent] => stop(agent),
        ["setup-voice"] => set_up_voice(None),
        ["setup-voice", folder] => set_up_voice(Some(Path::new(folder))),
        ["start-web"] => start_web(),
        ["stop-web"] => stop_web(),
        _ => {
            println!("Usage: ashlar-agents <install|signin|start|stop> <assistant> | setup-voice [folder] | start-web | stop-web | status");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = result {
        eprintln!("ashlar-agents: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
