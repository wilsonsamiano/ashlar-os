//! ashlar-account — names and pictures of the accounts on this device. What an account is: ../accounts.rs
//!
//!   ashlar-account list
//!   sudo ashlar-account name <user> <name>
//!   sudo ashlar-account picture <user> <picture>
//!
//! It is not in /etc/sudoers.d/ashlar, so `sudo` asks an administrator for the PIN or the face.

use ashlar_native::accounts::{Accounts, PICTURES, Person};
use std::path::Path;
use std::process::ExitCode;

fn change(user: &str, name: Option<&str>, picture: Option<&str>) -> Result<(), String> {
    let file = Accounts::file();
    // Without this, two at once would lose what one of them changed.
    let lock = std::fs::File::create(file.with_extension("lock")).map_err(|error| format!("{}: {error}", file.display()))?;
    lock.lock().map_err(|error| error.to_string())?;
    let mut accounts = Accounts::load(&file).ok_or("The list of accounts is damaged, so nothing was changed.")?;
    accounts.change(user, name, picture)?;
    accounts.save(&file)?;
    accounts.show_people(Path::new(Person::FILE)).map_err(|error| format!("It could not be saved: {error}"))
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let result = match words[..] {
        ["list"] => {
            println!("{}", std::fs::read_to_string(Person::FILE).unwrap_or_else(|_| "[]".into()).trim_end());
            Ok(())
        }
        ["name", user, name] => change(user, Some(name), None),
        ["picture", user, picture] => change(user, None, Some(picture)),
        _ => {
            let pictures: Vec<&str> = PICTURES.iter().map(|(id, _)| *id).collect();
            println!("Usage: ashlar-account <list | name <user> <name> | picture <user> <picture>>\nPictures: {}", pictures.join(", "));
            return ExitCode::from(2);
        }
    };
    if let Err(error) = result {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
