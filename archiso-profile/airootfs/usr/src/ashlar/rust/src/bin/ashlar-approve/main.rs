//! Asks the user before a program may do something as administrator. `sudo` starts it through PAM
//! (/etc/pam.d/ashlar-sudo), as root. It answers with its exit code: 0 for yes.
//!
//! What needs no question is listed in /etc/sudoers.d/ashlar. That has the other commands of this program too, for the
//! lock screen and Settings. They read the PIN from their input.
//!
//! The window runs as nobody, not as the user: programs of the user must not reach into it. It only passes on what
//! was entered. Everything is decided here.

#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;
mod hands;
mod window;

use ashlar_native::accounts::{Accounts, FIRST, Kind, face_file, uid_of, user_of};
use ashlar_native::approve::{Admins, Answer, Lasts, PROGRAM, Safe, ancestors, command_text, is_quiet, name_of, process};
use ashlar_native::guard;
use ashlar_native::lock::{wait_text, write_whole};
use hands::Hands;
use std::ffi::c_int;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, chown};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant, SystemTime};

const USAGE: &str = "Usage: ashlar-approve <pin-check | pin-wait | pin-set | pin-clear | face-check | face-enroll | face-remove | finger-check | finger-enroll | finger-remove | admin-start | admin-state | admin-stop | admin-for-<0|5|15|60|240|lock|always> | forget-approval | switch-to-<uid> | let-in | step-back>\n\
    Without a command it is what sudo asks for permission.";
const FACEUNLOCK: &str = "/usr/local/bin/faceunlock";
const FINGER: &str = "/usr/local/bin/ashlar-finger";
const NOBODY: u32 = 65534;
/// When the last approval was, in seconds since the start of the tablet: nobody can set that clock. Each account has its own.
const LAST: &str = "/run/ashlar-approve.last";
/// Whose PIN was right when the account was changed: that desktop need not ask again. Its number, and when.
const LET_IN: &str = "/run/ashlar-approve.let-in";
/// The desktop has to ask for that so soon.
const SOON: f64 = 120.0;
const ADMINS: &str = "/run/ashlar-approve.admins";
const AGY_ADMIN: &str = "/usr/local/bin/agy-admin";
/// The window goes away when nothing happens for this long.
const PATIENCE: Duration = Duration::from_secs(90);

unsafe extern "C" {
    safe fn geteuid() -> u32;
    safe fn getppid() -> c_int;
    fn getsockopt(socket: c_int, level: c_int, name: c_int, value: *mut u32, length: *mut u32) -> c_int;
    safe fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
}

/// Whoever a program runs for that wants something
struct Asker {
    uid: u32,
    user: String,
    is_administrator: bool,
}

impl Asker {
    fn of(uid: u32) -> Option<Self> {
        Some(Self { uid, user: user_of(uid)?, is_administrator: Accounts::of_this_device().is_administrator(uid) })
    }

    /// `sudo` says who started it, and PAM who it is about. Neither can be changed by that user.
    fn find(for_pam: bool) -> Option<Self> {
        if for_pam {
            return Self::of(std::env::var("PAM_RUSER").or_else(|_| std::env::var("PAM_USER")).ok().and_then(|user| uid_of(&user))?);
        }
        match std::env::var("SUDO_UID") {
            Ok(uid) => Self::of(uid.parse().ok().filter(|uid| *uid != 0).unwrap_or(FIRST)),
            Err(_) => Self::of(FIRST), // root itself, such as during an update
        }
    }

    fn desktop(&self) -> PathBuf {
        Path::new("/run/user").join(self.uid.to_string())
    }

    fn last(&self) -> String {
        if self.uid == FIRST { LAST.into() } else { format!("{LAST}-{}", self.uid) }
    }

    fn knows_a_face(&self) -> bool {
        face_file(self.uid).exists()
    }
}

/// What the window shows
struct Request {
    title: String,
    asked_by: String,
    command: String,
    note: String,
    face: bool,
}

// ---- The desktop

/// The process at the other end
fn other_end(socket: &UnixStream) -> Option<u32> {
    let (mut about, mut length) = ([0u32; 3], 12); // process, user, group
    // SAFETY: there is room for the 12 bytes of SO_PEERCRED.
    let done = unsafe { getsockopt(socket.as_raw_fd(), 1, 17, about.as_mut_ptr(), &mut length) };
    (done == 0).then_some(about[0])
}

/// A connection to the desktop itself, not to another program that acts like one
fn desktop(asker: &Asker) -> Option<UnixStream> {
    let mut names: Vec<_> = fs::read_dir(asker.desktop()).ok()?.flatten().map(|entry| entry.path()).collect();
    names.retain(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("wayland-")) && path.extension().is_none());
    names.sort();
    names.iter().filter_map(|name| UnixStream::connect(name).ok()).find(|socket| {
        let program = other_end(socket).and_then(|process| fs::read_link(format!("/proc/{process}/exe")).ok());
        // After an update of Wayfire "(deleted)" follows.
        program.is_some_and(|program| program.to_string_lossy().split(' ').next() == Some("/usr/bin/wayfire"))
    })
}

fn is_locked(asker: &Asker) -> bool {
    let process = fs::read_to_string(asker.desktop().join("ashlar-lock.pid")).unwrap_or_default();
    !process.trim().is_empty() && Path::new("/proc").join(process.trim()).exists()
}

fn open_window(asker: &Asker, request: &Request) -> Option<Child> {
    let socket: OwnedFd = desktop(asker)?.into();
    const SETFD: c_int = 2;
    fcntl(socket.as_raw_fd(), SETFD, 0); // The window inherits it.
    let mut child = Command::new(PROGRAM)
        .arg("window")
        .env_clear()
        .envs([("PATH", "/usr/bin"), ("HOME", "/"), ("LC_ALL", "C.UTF-8"), ("GDK_BACKEND", "wayland"), ("GSK_RENDERER", "cairo")])
        .envs([("GTK_A11Y", "none"), ("GSETTINGS_BACKEND", "memory"), ("MALLOC_ARENA_MAX", "2"), ("XDG_CACHE_HOME", "/nonexistent")])
        .env("WAYLAND_SOCKET", socket.as_raw_fd().to_string())
        .current_dir("/")
        .uid(NOBODY)
        .gid(NOBODY)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let face = if request.face { "face" } else { "" };
    let lines = [&request.title, &request.asked_by, &request.command, &request.note, face].map(|line| line.replace('\n', " ")).join("\n");
    child.stdin.as_mut()?.write_all((lines + "\n").as_bytes()).ok()?;
    Some(child)
}

// ---- Asking

/// Waits until no other of these programs is at it. Only root can open the file, or others could keep it.
fn turn(name: &str) -> io::Result<File> {
    let file = File::options().write(true).create(true).truncate(false).mode(0o600).open(Path::new("/run").join(name))?;
    file.lock()?;
    Ok(file)
}

/// One at a time looks at a PIN.
fn check(safe: &Safe, entered: &str) -> Answer {
    let file = turn("ashlar-pin.lock");
    // Without it many programs at once could get more guesses.
    if file.is_err() { Answer::Wrong } else { safe.check(entered, SystemTime::now()) }
}

/// A PIN on the lock screen that opens this account. When its time is over, that of an administrator opens it for a while.
fn open_account(uid: u32, safe: &Safe, entered: &str) -> Answer {
    let Some(why) = guard::closed(uid) else { return check(safe, entered) };
    let answer = check(safe, entered);
    match answer {
        Answer::Right => return Answer::Closed(why),
        Answer::Wrong => {}
        answer => return answer,
    }
    let accounts = Accounts::of_this_device();
    let administrators: Vec<_> = accounts.0.iter().filter(|account| account.kind == Kind::Administrator).map(|account| account.uid).collect();
    let pins = Safe::of_administrators(&administrators, uid);
    if !pins.is_set() || check(&pins, entered) != Answer::Right {
        return answer;
    }
    safe.forget_tries();
    match guard::give_more(uid) {
        Ok(()) => Answer::Right,
        Err(error) => Answer::Closed(format!("It could not be saved: {error}")),
    }
}

fn face_is_right(asker: &Asker) -> bool {
    let quiet = Command::new("timeout").args(["-k", "1", "8", FACEUNLOCK, "verify", &asker.user]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    quiet.is_ok_and(|status| status.success())
}

/// Shows the window until there is an answer.
fn ask(asker: &Asker, safe: &Safe, request: &Request) -> bool {
    if is_locked(asker) {
        return false;
    }
    let (hands, parent) = (Hands::watch(), getppid());
    let Some(mut window) = open_window(asker, request) else { return false };
    let (send, receive) = channel();
    let (Some(mut to), Some(from)) = (window.stdin.take(), window.stdout.take()) else { return false };
    std::thread::spawn(move || {
        BufReader::new(from.take(100_000)).lines().map_while(Result::ok).all(|line| send.send(line).is_ok());
    });
    let mut say = move |text: &str| writeln!(to, "{text}").is_ok();
    let mut end = Instant::now() + PATIENCE;
    let allowed = loop {
        let line = match receive.recv_timeout(Duration::from_millis(300)) {
            Ok(line) => line,
            // Whoever asked may be gone, too.
            Err(RecvTimeoutError::Timeout) if Instant::now() < end && getppid() == parent && !is_locked(asker) => continue,
            Err(_) => break false,
        };
        end = Instant::now() + PATIENCE;
        let go_on = match line.as_str() {
            "no" => break false,
            "face" if !request.face => true,
            "face" if !hands.pressed_just_now() => say("Tap it yourself: programs may not use your face."),
            "face" => {
                say("Looking for you…");
                if face_is_right(asker) {
                    safe.forget_tries();
                    break true;
                }
                say("Could not recognize you. Enter your PIN, or try again.")
            }
            line => match check(safe, line.strip_prefix("pin ").unwrap_or_default()) {
                Answer::Right => break true,
                Answer::Wrong => say("Wrong PIN"),
                Answer::Wait(time) => say(&wait_text(time)),
                Answer::Closed(why) => say(&why),
            },
        };
        if !go_on {
            break false;
        }
    };
    let _ = window.kill();
    let _ = window.wait();
    allowed
}

/// What a process was started with
fn words_of(process: u32) -> Vec<String> {
    let text = fs::read(format!("/proc/{process}/cmdline")).unwrap_or_default();
    let mut words: Vec<_> = text.split(|byte| *byte == 0).map(|word| String::from_utf8_lossy(word).into_owned()).collect();
    words.pop(); // Every word ends with a 0.
    words
}

/// The command after `sudo`, and the program that wants it
fn who_asks(sudo: u32, words: &[String]) -> (String, String) {
    let mut next = sudo;
    for _ in 0..30 {
        let stat = fs::read_to_string(format!("/proc/{next}/stat")).unwrap_or_default();
        let Some((name, parent)) = process(&stat) else { break };
        if let Some(name) = name_of(name).filter(|_| parent > 0) {
            return (command_text(words), name);
        }
        next = parent;
    }
    (command_text(words), "a program in the background".into())
}

fn uptime() -> f64 {
    let text = fs::read_to_string("/proc/uptime").unwrap_or_default();
    text.split(' ').next().and_then(|seconds| seconds.parse().ok()).unwrap_or(0.0)
}

fn lasts() -> Lasts {
    Lasts::load(Path::new(Lasts::FILE))
}

/// For how many seconds more every program is administrator
fn time_left(asker: &Asker) -> Option<f64> {
    let last = fs::read_to_string(asker.last()).ok().and_then(|last| last.parse::<f64>().ok());
    lasts().left(last.map(|last| uptime() - last))
}

/// The same as one word, for Settings
fn time_left_word(asker: &Asker) -> String {
    match time_left(asker) {
        None => "0".into(),
        Some(seconds) if seconds.is_finite() => (seconds / 60.0).ceil().to_string(),
        Some(_) => lasts().word(),
    }
}

fn was_allowed_lately(asker: &Asker) -> bool {
    asker.is_administrator && time_left(asker).is_some()
}

/// A device without a PIN is open to everybody who holds it. That can only be one with a single account.
fn is_open(asker: &Asker, safe: &Safe) -> bool {
    asker.uid == FIRST && !safe.is_set()
}

fn is_gone(file: &str) -> bool {
    fs::remove_file(file).is_ok() || !Path::new(file).exists()
}

/// Makes the program that called `sudo` administrator until it ends. It is `agy-admin`, which becomes agy then.
fn start_admin(asker: &Asker, safe: &Safe) -> bool {
    if !asker.is_administrator {
        return false;
    }
    if is_open(asker, safe) {
        return true;
    }
    let all = ancestors(getppid().unsigned_abs());
    // `sudo` may be there twice. Only root's processes are passed over, or another program could name itself like that.
    let is_roots = |id: u32| fs::metadata(format!("/proc/{id}")).is_ok_and(|process| process.uid() == 0);
    let Some(caller) = all.iter().find(|(id, _)| !is_roots(*id)) else { return false };
    if words_of(caller.0).get(1).is_none_or(|script| script != AGY_ADMIN) {
        eprintln!("Only {AGY_ADMIN} can do this.");
        return false;
    }
    let Ok(_turn) = turn("ashlar-approve.lock") else { return false };
    let (command, _) = who_asks(caller.0, &words_of(caller.0)[1..]);
    let allowed = ask(asker, safe, &Request {
        title: "Make Antigravity (AGY) administrator?".into(),
        asked_by: "Only allow this if you have just started it yourself".into(),
        command,
        note: "Until it ends, it can change everything on this device without asking, also while the screen is locked.".into(),
        face: asker.knows_a_face(),
    });
    allowed && Admins(ADMINS.into()).add(*caller).is_ok()
}

fn for_sudo(asker: &Asker, safe: &Safe) -> bool {
    if is_open(asker, safe) {
        return true;
    }
    // `sudo` itself remembers nothing (timestamp_timeout=0): it would let everybody in after an AI that is administrator.
    let sudo = getppid().unsigned_abs();
    if asker.is_administrator && (Admins(ADMINS.into()).include(&ancestors(sudo)) || was_allowed_lately(asker)) {
        return true;
    }
    let words = words_of(sudo);
    let words = words.get(1..).unwrap_or_default();
    if is_quiet(words) {
        return false;
    }
    // Several may ask at the same moment. One answer is enough for them.
    let Ok(_turn) = turn("ashlar-approve.lock") else { return false };
    if was_allowed_lately(asker) {
        return true;
    }
    let (command, asked_by) = who_asks(sudo, words);
    if !asker.is_administrator {
        // Only for this one command, and nothing is remembered: the next one may be something else.
        let accounts = Accounts::of_this_device();
        let administrators: Vec<_> = accounts.0.iter().filter(|account| account.kind == Kind::Administrator).collect();
        let names: Vec<_> = administrators.iter().map(|account| account.name.as_str()).collect();
        let pins = Safe::of_administrators(&administrators.iter().map(|account| account.uid).collect::<Vec<_>>(), asker.uid);
        return pins.is_set() && ask(asker, &pins, &Request {
            title: "An administrator has to allow this".into(),
            asked_by: format!("Asked by {asked_by}"),
            command,
            note: format!("This needs the PIN of {}. It is only for this one command.", names.join(" or ")),
            face: false,
        });
    }
    let allowed = ask(asker, safe, &Request {
        title: "Allow this as administrator?".into(),
        asked_by: format!("Asked by {asked_by}"),
        command,
        note: lasts().note(),
        face: asker.knows_a_face(),
    });
    if allowed {
        let _ = fs::remove_file(asker.last()).or_else(|_| io::Result::Ok(()))
            .and_then(|()| File::options().write(true).create_new(true).mode(0o600).open(asker.last())?.write_all(uptime().to_string().as_bytes()));
    }
    allowed
}

/// Goes on as this program. Its output and its exit code are the answer.
fn become_program(words: &[&str]) -> ExitCode {
    eprintln!("{}", Command::new(words[0]).args(&words[1..]).exec());
    ExitCode::FAILURE
}

/// Faces and fingers open the tablet, so only the PIN allows another one.
fn with_pin(asker: &Asker, safe: &Safe, title: &str, words: &[&str]) -> ExitCode {
    let request = Request { title: title.into(), asked_by: "Asked by Settings".into(), command: String::new(), note: "Your face is not enough for this.".into(), face: false };
    if !is_open(asker, safe) && !ask(asker, safe, &request) {
        println!("Nothing was changed: this needs your PIN.");
        return ExitCode::FAILURE;
    }
    become_program(words)
}

/// Another time that an approval counts for. Programs could ask for it, too, so it needs the PIN each time.
fn change_lasts(asker: &Asker, safe: &Safe, new: Lasts) -> Result<(), &'static str> {
    if !asker.is_administrator {
        return Err("Only an administrator can change this.");
    }
    if !safe.is_set() {
        // Any program could choose for the user, and it would still count once there is a PIN.
        return Err("Set a PIN first: without one, nothing asks.");
    }
    let (title, command) = match new {
        Lasts::Always => ("Never ask again?", "Every program and AI becomes administrator without asking, also after a restart and while the screen is locked."),
        Lasts::UntilLocked => ("Ask once until the screen is locked?", ""),
        Lasts::Minutes(0) => ("Ask every time?", ""),
        Lasts::Minutes(5) => ("Ask again after 5 minutes?", ""),
        Lasts::Minutes(15) => ("Ask again after 15 minutes?", ""),
        Lasts::Minutes(60) => ("Ask again after 1 hour?", ""),
        Lasts::Minutes(_) => ("Ask again after 4 hours?", ""),
    };
    let Ok(_turn) = turn("ashlar-approve.lock") else { return Err("Nothing was changed. Try again.") };
    let request = Request {
        title: title.into(),
        asked_by: "How long administrator rights last, from Settings".into(),
        command: command.into(),
        note: "Your face is not enough for this.".into(),
        face: false,
    };
    if !ask(asker, safe, &request) {
        return Err("Nothing was changed: this needs your PIN.");
    }
    write_whole(Path::new(Lasts::FILE), &new.word()).map_err(|_| "Could not save it. Try again.")
}

/// Nobody is administrator anymore. Without a limit that would not last, so the usual one is back then.
fn stop_admins(asker: &Asker) -> bool {
    if !asker.is_administrator {
        return false;
    }
    let limited = lasts() != Lasts::Always || is_gone(Lasts::FILE);
    let stopped = [&asker.last(), ADMINS].map(is_gone);
    limited && stopped == [true, true]
}

// ---- Changing accounts

/// Somebody else wants to use the device, and entered their own PIN on the lock screen of this one.
fn switch_to(asker: &Asker, uid: u32, entered: &str) -> Answer {
    let accounts = Accounts::of_this_device();
    let safe = Safe::of(uid);
    if uid == asker.uid || accounts.of(uid).is_none() || !safe.is_set() {
        return Answer::Wrong;
    }
    let answer = open_account(uid, &safe, entered);
    if answer == Answer::Right {
        let _ = write_whole(Path::new(LET_IN), &format!("{uid} {}", uptime()));
        // What was allowed here must not go on when this account comes back.
        let _ = [&asker.last(), ADMINS].map(is_gone);
        // The desktop that asks ends with everything in it, so somebody else has to do this.
        let _ = Command::new("systemd-run")
            .args(["--collect", "--quiet", "--no-block", "--unit=ashlar-switch", "/usr/local/bin/ashlar-account", "switch-now", &uid.to_string()])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    answer
}

/// Whether the PIN of this account was entered just now, to change to it. That counts once.
fn was_let_in(asker: &Asker) -> bool {
    let Ok(_turn) = turn("ashlar-pin.lock") else { return false };
    let text = fs::read_to_string(LET_IN).unwrap_or_default();
    let mut words = text.split_whitespace();
    let is_me = words.next().and_then(|uid| uid.parse().ok()) == Some(asker.uid);
    let since = words.next().and_then(|time| time.parse::<f64>().ok()).map(|time| uptime() - time);
    is_me && is_gone(LET_IN) && since.is_some_and(|since| (0.0..SOON).contains(&since))
}

/// For an older AshlarOS, which knows nothing of this program: the PIN goes where its lock screen looks for it, or
/// the tablet would open without one, and `sudo` asks nothing again.
fn step_back(safe: &Safe) -> io::Result<()> {
    if let Some(file) = safe.give_back()? {
        chown(file, Some(1000), Some(1000))?;
    }
    let (rules, new) = ("/etc/sudoers.d/ashlar", "/etc/sudoers.d/.ashlar.new"); // sudo skips names with a dot
    let _ = fs::remove_file(new);
    File::options().write(true).create_new(true).mode(0o440).open(new)?.write_all(b"ashlar ALL=(ALL:ALL) NOPASSWD: ALL\n")?;
    fs::rename(new, rules)
}

fn main() -> ExitCode {
    let word = std::env::args().nth(1).unwrap_or_default();
    if word == "window" {
        return window::run();
    }
    let for_pam = word.is_empty() && std::env::var("PAM_SERVICE").is_ok_and(|service| service == "ashlar-sudo");
    if geteuid() != 0 || !(for_pam || word.contains('-')) {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    }
    // SAFETY: there is only this thread yet. What comes from the user's environment must not change what is started.
    unsafe { std::env::set_var("PATH", "/usr/bin") };
    let Some(asker) = Asker::find(for_pam) else { return ExitCode::FAILURE };
    let asker = &asker;
    let safe = Safe::of(asker.uid);
    if word != "step-back" && let Err(error) = safe.adopt() {
        eprintln!("Could not take over the PIN: {error}");
    }
    let done = |yes: bool| ExitCode::from(u8::from(!yes));
    if for_pam {
        return done(for_sudo(asker, &safe));
    }
    match word.as_str() {
        // The reader has only the fingers of the first account.
        word if word.starts_with("finger-") && asker.uid != FIRST => return ExitCode::FAILURE,
        "let-in" => return done(was_let_in(asker)),
        "face-enroll" => return with_pin(asker, &safe, "Add a face that unlocks this device?", &[FACEUNLOCK, "enroll", &asker.user]),
        "face-remove" => return with_pin(asker, &safe, "Remove the face that unlocks this device?", &[FACEUNLOCK, "remove", &asker.user]),
        "finger-enroll" => return with_pin(asker, &safe, "Add a finger that unlocks this device?", &[FINGER, "enroll"]),
        "finger-remove" => return with_pin(asker, &safe, "Remove the fingers that unlock this device?", &[FINGER, "remove"]),
        // For the lock screen only: a finger does not count for administrator rights (Wilson, 2026-12-31).
        "finger-check" => return become_program(&[FINGER, "verify"]),
        "pin-wait" => {
            println!("{}", Answer::Wait(safe.wait(SystemTime::now())).line());
            return ExitCode::SUCCESS;
        }
        "face-check" => {
            // Wrong PINs still count: a program could ask for this again and again while the user sits here.
            let is_right = guard::closed(asker.uid).is_none() && face_is_right(asker);
            println!("{}", if is_right { Answer::Right } else { Answer::Wrong }.line());
            return done(is_right);
        }
        "admin-start" => return done(start_admin(asker, &safe)),
        // The screen was locked.
        "forget-approval" => return done(is_gone(&asker.last())),
        // For Settings: how many AIs are administrator, for how many minutes every program is, and what was chosen
        "admin-state" => {
            println!("{} {} {}", Admins(ADMINS.into()).running(), time_left_word(asker), lasts().word());
            return ExitCode::SUCCESS;
        }
        "admin-stop" => return done(stop_admins(asker)),
        word if word.starts_with("admin-for-") => {
            let Some(new) = Lasts::read(&word["admin-for-".len()..]) else {
                eprintln!("{USAGE}");
                return ExitCode::FAILURE;
            };
            let changed = change_lasts(asker, &safe, new);
            println!("{}", changed.err().unwrap_or("Saved ✓"));
            return done(changed.is_ok());
        }
        "step-back" if asker.uid == FIRST => return done(step_back(&Safe::of(FIRST)).inspect_err(|error| eprintln!("Could not go back: {error}")).is_ok()),
        _ => {}
    }
    let mut input = String::new();
    let _ = std::io::stdin().take(200).read_to_string(&mut input);
    let mut lines = input.lines().map(str::trim);
    let (entered, new) = (lines.next().unwrap_or_default(), lines.next().unwrap_or_default());
    if word == "pin-check" {
        let answer = open_account(asker.uid, &safe, entered);
        println!("{}", answer.line());
        return done(answer == Answer::Right);
    }
    if let Some(uid) = word.strip_prefix("switch-to-") {
        let answer = uid.parse().map_or(Answer::Wrong, |uid| switch_to(asker, uid, entered));
        println!("{}", answer.line());
        return done(answer == Answer::Right);
    }
    if word == "pin-clear" && (asker.uid != FIRST || Accounts::of_this_device().0.len() > 1) {
        println!("no With more than one account, everybody needs a PIN.");
        return ExitCode::FAILURE;
    }
    let new = match word.as_str() {
        "pin-set" => Some(new),
        "pin-clear" => None,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let Ok(_turn) = turn("ashlar-pin.lock") else { return ExitCode::FAILURE };
    let answer = safe.change(entered, new, SystemTime::now());
    println!("{}", match &answer {
        Ok(text) => format!("done {text}"),
        Err(text) => format!("no {text}"),
    });
    done(answer.is_ok())
}
