//! ashlar-ai — installs, starts, updates and removes AI apps. The recipes are in ../ai_apps.rs.
//!
//!   ashlar-ai install|remove|run <app>
//!   ashlar-ai update | list
//!   ashlar-ai check       asks the makers for their newest versions, and installs nothing

use ashlar_native::ai_apps::{all, command_of, install, installed, newest_versions, remove, start, update_all};
use std::process::ExitCode;

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let result = match words[..] {
        ["install", app, ..] => install(app),
        ["remove", app, ..] => remove(app),
        ["run", app, ..] => Err(start(app)),
        ["update", ..] => return if update_all() { ExitCode::SUCCESS } else { ExitCode::FAILURE },
        ["list", ..] => {
            for app in all() {
                println!("{app}\t{}\t{}", if installed(app) { "installed" } else { "-" }, command_of(app));
            }
            Ok(())
        }
        ["check", ..] => {
            for (app, newest) in newest_versions() {
                match newest {
                    Ok(found) => println!("{app}\t{}\t{}\t{}", found.name, found.address, found.checksum),
                    Err(error) => println!("{app}\tERR {error}"),
                }
            }
            Ok(())
        }
        _ => {
            println!("Usage: ashlar-ai <install|remove|run> <app> | update | list | check");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = result {
        eprintln!("ashlar-ai: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
