//! ashlar-sign — signs versions of AshlarOS, and checks them before an update. How is in ../signed.rs.
//!
//!   ashlar-sign publish [branch] [--with-others]
//!                                          sign what is on GitHub now, so that tablets get it. Another branch than that
//!                                          of this tablet, such as main, has to be checked out in ~/ashlar-os, or be the
//!                                          same commit. With --with-others also commits that were not made on this
//!                                          tablet: look at them first
//!   sudo ashlar-sign new-key               make the key, once
//!   sudo ashlar-sign backup <folder>       a copy of the key, closed with a password that you choose
//!   sudo ashlar-sign restore <file>        put such a copy back
//!   ashlar-sign newest <file> <branch> <installed>   for updates: prints the signed commit and its time
//!   ashlar-sign check <file> <folder>                for updates: whether the folder is exactly what was signed

use ashlar_native::recipes::{Result, Workplace, program, run};
use ashlar_native::signed::{KEY, Publisher, SIGNERS, Signed, newest, open, seal};
use ashlar_native::{home, sync_repo};
use std::fs::{self, Permissions};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};

const COPY: &str = "ashlar-update-key";

fn read(file: &str) -> Result<String> {
    fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))
}

/// Writes the public half next to the key, where everybody can read it.
fn show_public() -> Result<()> {
    let done = program(&["ssh-keygen", "-y", "-f", KEY]).output().map_err(|error| format!("ssh-keygen: {error}"))?;
    let public = String::from_utf8_lossy(&done.stdout).trim().to_string();
    let words: Vec<_> = public.split(' ').take(2).collect();
    if words.len() != 2 {
        return Err("the key cannot be read".into());
    }
    let file = format!("{KEY}.pub");
    fs::write(&file, format!("ashlar-update {}\n", words.join(" "))).and_then(|()| fs::set_permissions(&file, Permissions::from_mode(0o644)))
        .map_err(|error| format!("{file}: {error}"))?;
    println!("The public half is in {file}. It belongs in {SIGNERS}.");
    Ok(())
}

/// Lets `ssh-keygen` ask for the passwords in this terminal.
fn change_password(key: &Path, new: &[&str]) -> Result<()> {
    let done = program(&["ssh-keygen", "-q", "-p", "-f"]).arg(key).args(new).status().map_err(|error| format!("ssh-keygen: {error}"))?;
    if done.success() { Ok(()) } else { Err("the password was not changed".into()) }
}

fn has_no_password(key: &Path) -> bool {
    run(program(&["ssh-keygen", "-y", "-P", "", "-f"]).arg(key).stdout(Stdio::null()).stderr(Stdio::null())).is_ok()
}

fn no_key_yet() -> Result<()> {
    if Path::new(KEY).exists() { Err(format!("there is a key already: {KEY}")) } else { Ok(()) }
}

fn act(words: &[&str]) -> Result<()> {
    match *words {
        ["publish", ref options @ ..] if options.iter().all(|word| *word == "--with-others" || !word.starts_with('-')) && options.len() <= 2 => {
            let settings = fs::read_to_string("/etc/ashlar-update.conf").unwrap_or_default();
            let named = options.iter().find(|word| **word != "--with-others");
            let branch = named.map_or_else(|| sync_repo::source_of(&settings, "main").1, |name| name.to_string());
            let publisher = Publisher { repo: home("ashlar-os"), branch, signers: SIGNERS.into(), key: None };
            match publisher.publish(options.contains(&"--with-others"))? {
                Signed::Now => println!("==> Signed. Devices can install it now."),
                Signed::Before => println!("==> The newest version is signed already."),
                Signed::LookFirst(commits) => {
                    println!("==> These commits came from GitHub and were not made on this device:");
                    commits.iter().for_each(|commit| println!("    {commit}"));
                    return Err("nothing was signed. Look at each of them (git show), then run: ashlar-sign publish --with-others".into());
                }
            }
        }
        ["seal"] => {
            let mut text = String::new();
            std::io::stdin().take(20_000_000).read_to_string(&mut text).map_err(|error| error.to_string())?;
            print!("{}", seal(&text, Path::new(KEY))?);
        }
        ["new-key"] => {
            no_key_yet()?;
            run(&mut program(&["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "ashlar-update", "-f", KEY]))?;
            show_public()?;
        }
        ["backup", folder] => {
            let copy: PathBuf = Path::new(folder).join(COPY);
            if copy.exists() {
                return Err(format!("there is a copy already: {}", copy.display()));
            }
            // Closed with the password before it gets there: a memory card may keep what was deleted.
            let place = Workplace::new(Path::new("/run"))?;
            let closed = place.0.join(COPY);
            run(program(&["install", "-m", "600", KEY]).arg(&closed))?;
            println!("Choose a password for the copy. Without it the copy is of no use, so write it down.");
            change_password(&closed, &[])?;
            // An empty password would leave it open.
            if has_no_password(&closed) {
                return Err("the copy needs a password. Nothing was saved".into());
            }
            run(program(&["cp", "--"]).arg(&closed).arg(&copy))?;
            run(program(&["sync", "-f"]).arg(&copy))?;
            println!("Saved {}", copy.display());
        }
        ["restore", file] => {
            no_key_yet()?;
            // In another place first: half a key must not stay behind.
            let place = Workplace::new(Path::new("/run"))?;
            let open = place.0.join(COPY);
            run(program(&["install", "-m", "600", "--", file]).arg(&open))?;
            println!("Enter the password of the copy.");
            change_password(&open, &["-N", ""])?;
            run(program(&["install", "-m", "600"]).arg(&open).arg(KEY))?;
            show_public()?;
        }
        ["newest", file, branch, installed] => {
            let version = newest(&read(file)?, Path::new(SIGNERS), branch, installed.trim().parse().unwrap_or(0))?;
            println!("{} {}", version.commit, version.time);
        }
        ["check", file, folder] => open(&read(file)?, Path::new(SIGNERS))?.fits(Path::new(folder))?,
        _ => return Err("this is not how it works. See the start of /usr/src/ashlar/rust/src/bin/ashlar-sign.rs".into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    match act(&words.iter().map(String::as_str).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ERROR: {error}.");
            ExitCode::FAILURE
        }
    }
}
