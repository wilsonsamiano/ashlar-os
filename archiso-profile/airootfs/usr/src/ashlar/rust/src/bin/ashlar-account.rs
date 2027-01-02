//! ashlar-account — the accounts on this device. What an account is: ../accounts.rs
//!
//!   ashlar-account list
//!   sudo ashlar-account name <user> <name>
//!   sudo ashlar-account picture <user> <picture>
//!   sudo ashlar-account add <kind> <date of birth, or -> <picture> <name>     the PIN is read from its input
//!   sudo ashlar-account pin <user>                                            gives a new PIN, from its input
//!   sudo ashlar-account limits <user> [apps=chosen] [approved=a,b] [hidden=c] [weekday=60] [weekend=none]
//!                              [bedtime=19:00-07:00] [terminal=no]            what is not named stays as it is
//!   sudo ashlar-account remove <user>                                         with all files of that account
//!   sudo ashlar-account renew                                                 after an update: what AshlarOS has in every home
//!
//! It is not in /etc/sudoers.d/ashlar, so `sudo` asks an administrator for the PIN or the face. `switch-now` is for
//! `ashlar-approve`, which has looked at the PIN of whoever comes.

use ashlar_native::accounts::{ANIMALS, Accounts, Date, FIRST, Kind, New, PICTURES, Person, face_file, uid_of, user_name, user_of};
use ashlar_native::approve::Safe;
use ashlar_native::clock;
use ashlar_native::guard;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, String>;

/// What is in a new home, and what an update renews there
const HOME: &str = "/usr/share/ashlar/home";
/// What belongs to AshlarOS there. Everything else is only put there once.
const OURS: [&str; 5] = [".bashrc", ".config/wayfire.ini", ".config/gtk-3.0", ".config/gtk-4.0", ".config/foot"];
/// Everybody may use these without being administrator: the screen, sound, touch and Wi-Fi.
const GROUPS: &str = "audio,input,network,render,video,ashlar-people";

/// Who the session belongs to is only changed until the next start. Then the first account is asked for its PIN again, so
/// nothing in here can keep the device from starting.
const SESSION: &str = "/run/systemd/system/greetd.service.d/ashlar-account.conf";
const GREETD: &str = "/run/ashlar-greetd.toml";

fn run(program: &str, words: &[&str]) -> Result<()> {
    let done = Command::new(program).args(words).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output();
    let done = done.map_err(|error| format!("{program}: {error}"))?;
    if done.status.success() { Ok(()) } else { Err(format!("{program}: {}", String::from_utf8_lossy(&done.stderr).trim())) }
}

/// Changes the list. Two at once would lose what one of them changed.
fn change<T>(call: impl FnOnce(&mut Accounts) -> Result<T>) -> Result<T> {
    let file = Accounts::file();
    let lock = fs::File::create(file.with_extension("lock")).map_err(|error| format!("{}: {error}", file.display()))?;
    lock.lock().map_err(|error| error.to_string())?;
    let mut accounts = Accounts::load(&file).ok_or("The list of accounts is damaged, so nothing was changed.")?;
    let result = call(&mut accounts)?;
    accounts.save(&file)?;
    accounts.show_people(Path::new(Person::FILE)).map_err(|error| format!("It could not be saved: {error}"))?;
    Ok(result)
}

fn typed_pin() -> String {
    let mut text = String::new();
    let _ = std::io::stdin().take(100).read_to_string(&mut text);
    text.trim().into()
}

fn add(kind: &str, born: &str, picture: &str, name: &str) -> Result<()> {
    let today = Date::read(&clock::text("%Y-%m-%d")).ok_or("The clock of this device is wrong.")?;
    let new = New::read(name, picture, kind, born, today)?;
    let pin = typed_pin();
    if !ashlar_native::settings::is_pin(&pin) {
        return Err("A PIN has 4 to 12 digits, and nothing else.".into());
    }
    if !Safe::of(FIRST).is_set() {
        return Err("Set a PIN for your own account first. Without one, everybody could open it.".into());
    }
    if !Path::new(HOME).join(OURS[1]).is_file() {
        return Err("Update AshlarOS first: what a new account starts with is missing.".into());
    }
    change(|accounts| {
        let user = user_name(&new.name, |name| uid_of(name).is_some() || Path::new("/home").join(name).exists());
        run("groupadd", &["--force", "--system", "ashlar-people"])?;
        run("groupadd", &["--force", "--system", "ashlar-admins"])?;
        let mut groups = GROUPS.to_string();
        if new.kind == Kind::Administrator {
            groups += ",wheel,ashlar-admins";
        }
        run("useradd", &["--create-home", "--skel", HOME, "--user-group", "--groups", &groups, "--shell", "/bin/bash", "--key", "HOME_MODE=0700", &user])?;
        let made = || -> Result<()> {
            let uid = uid_of(&user).ok_or("The account could not be created.")?;
            Safe::of(uid).give(&pin)?;
            accounts.add(new, &user, uid)
        };
        // Half an account would be one that nobody can open or remove.
        made().inspect_err(|_| delete(&user))
    })
}

fn delete(user: &str) {
    if let Some(uid) = uid_of(user).filter(|uid| *uid > FIRST) {
        let _ = fs::remove_file(face_file(uid));
        Safe::of(uid).remove();
        guard::forget(uid);
        let _ = run("userdel", &["--remove", user]);
    }
}

fn is_signed_in(uid: u32) -> bool {
    desktop_of(uid).exists()
}

fn desktop_of(uid: u32) -> PathBuf {
    Path::new("/run/user").join(uid.to_string())
}

fn remove(user: &str) -> Result<()> {
    change(|accounts| {
        let account = accounts.remove(user)?;
        if is_signed_in(account.uid) {
            return Err(format!("{} is using this device. Switch to another account first.", account.name));
        }
        delete(user);
        if uid_of(user).is_some() { Err("The account could not be deleted. Restart the device and try again.".into()) } else { Ok(()) }
    })
}

fn give_pin(user: &str) -> Result<()> {
    let accounts = Accounts::of_this_device();
    let account = accounts.0.iter().find(|account| account.user == user).ok_or("There is no such account.")?;
    if account.uid == FIRST {
        return Err("Change the PIN of the first account in Settings, Security & PIN.".into());
    }
    Safe::of(account.uid).give(&typed_pin())
}

/// Everybody may read what they may use. An older version did not write that down.
fn show_again() -> Result<()> {
    Accounts::of_this_device().show_people(Path::new(Person::FILE)).map_err(|error| error.to_string())
}

/// After an update. Each of these works as the user, as a link that somebody put there must not lead to a file of root.
fn renew() -> Result<()> {
    if Accounts::file().exists() {
        show_again()?;
    }
    for account in Accounts::of_this_device().0.iter().filter(|account| account.uid != FIRST) {
        for name in OURS {
            let (from, to) = (Path::new(HOME).join(name), Path::new("/home").join(&account.user).join(name));
            if from.exists() {
                let (from, to) = (from.to_string_lossy(), to.to_string_lossy());
                run("runuser", &["-u", &account.user, "--", "cp", "-rT", "--remove-destination", &from, &to]).unwrap_or_else(|error| eprintln!("{error}"));
            }
        }
    }
    Ok(())
}

// ---- Another account

fn wait_until(seconds: u64, is_so: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(seconds);
    while !is_so() {
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

/// Whose session greetd starts from now on, until the device is switched off
fn choose_session(uid: u32, user: &str) -> Result<()> {
    if uid == FIRST {
        let _ = fs::remove_file(SESSION);
    } else {
        let write = |file: &str, text: &str| {
            fs::create_dir_all(Path::new(file).parent().unwrap_or(Path::new("/"))).and_then(|()| fs::write(file, text)).map_err(|error| format!("{file}: {error}"))
        };
        write(GREETD, &format!("[terminal]\nvt = 1\n\n[default_session]\ncommand = \"/usr/local/bin/ashlar-session\"\nuser = \"{user}\"\n"))?;
        write(SESSION, &format!("[Service]\nExecStart=\nExecStart=greetd --config {GREETD}\n"))?;
    }
    run("systemctl", &["daemon-reload"])
}

/// Nothing of the other accounts may run without their desktop: it could read the PIN of whoever comes next. The rules of
/// polkit refuse it, and this takes away what was there before.
fn end_with_desktop(user: &str) {
    let _ = fs::remove_file(Path::new("/var/lib/systemd/linger").join(user));
}

/// Ends the desktops of everybody else, with all their programs, and starts the one of this user.
fn switch(uid: u32) -> Result<()> {
    let accounts = Accounts::of_this_device();
    let user = accounts.of(uid).map(|account| account.user.clone()).filter(|user| user_of(uid).as_ref() == Some(user)).ok_or("There is no such account.")?;
    let others = || accounts.0.iter().filter(|account| account.uid != uid).map(|account| account.uid).filter(|uid| is_signed_in(*uid)).collect::<Vec<_>>();
    // Before anything of it starts. Without it there would be no limits, so the desktop stays closed.
    let rules = accounts.of(uid).filter(|account| account.kind != Kind::Administrator).map(|account| &account.rules);
    if rules.is_some_and(|rules| rules.limits_apps() || rules.limits_time()) {
        run("systemctl", &["start", "ashlar-guard.service"])?;
    }
    choose_session(uid, &user)?;
    accounts.0.iter().filter(|account| account.uid != FIRST).for_each(|account| end_with_desktop(&account.user));
    let _ = run("systemctl", &["stop", "greetd.service"]);
    for other in others() {
        let _ = run("loginctl", &["terminate-user", &other.to_string()]);
    }
    if !wait_until(12, || others().is_empty()) {
        // Whatever does not listen must not go on below the next one.
        for other in others() {
            let _ = run("loginctl", &["kill-user", "--signal=KILL", &other.to_string()]);
        }
        wait_until(5, || others().is_empty());
    }
    let start = || {
        let _ = run("systemctl", &["reset-failed", "greetd.service"]);
        run("systemctl", &["start", "greetd.service"])
    };
    let is_there = || {
        let names = fs::read_dir(desktop_of(uid)).into_iter().flatten().flatten();
        names.map(|name| name.file_name()).any(|name| name.to_string_lossy().starts_with("wayland-"))
    };
    // A session that ends at once is started again a few times, and then greetd gives up.
    let gave_up = || run("systemctl", &["is-failed", "greetd.service"]).is_ok();
    if start().is_ok() && wait_until(40, || is_there() || gave_up()) && is_there() {
        return Ok(());
    }
    if uid != FIRST {
        // Back to the one that works, which is locked.
        choose_session(FIRST, "")?;
        let _ = run("systemctl", &["stop", "greetd.service"]);
        start()?;
    }
    Err(format!("The desktop of {user} did not start."))
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let result = match words[..] {
        ["list"] => {
            println!("{}", fs::read_to_string(Person::FILE).unwrap_or_else(|_| "[]".into()).trim_end());
            Ok(())
        }
        ["name", user, name] => change(|accounts| accounts.change(user, Some(name), None)),
        ["picture", user, picture] => change(|accounts| accounts.change(user, None, Some(picture))),
        ["add", kind, born, picture, name] => add(kind, born, picture, name),
        ["limits", user, ref limits @ ..] if !limits.is_empty() => change(|accounts| accounts.limit(user, limits)),
        ["pin", user] => give_pin(user),
        ["remove", user] => remove(user),
        ["renew"] => renew(),
        ["switch-now", uid] => uid.parse().map_err(|_| "There is no such account.".to_string()).and_then(switch),
        _ => {
            let pictures: Vec<&str> = PICTURES.iter().chain(&ANIMALS).map(|(id, _)| *id).collect();
            println!(
                "Usage: ashlar-account <list | name <user> <name> | picture <user> <picture> | add <kind> <born or -> <picture> <name> | pin <user> | limits <user> <limit=value>… | remove <user> | renew>\n\
                Kinds: administrator, standard, teen, child, young-child. The PIN is read from the input.\nPictures: {}",
                pictures.join(", ")
            );
            return ExitCode::from(2);
        }
    };
    if let Err(error) = result {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
