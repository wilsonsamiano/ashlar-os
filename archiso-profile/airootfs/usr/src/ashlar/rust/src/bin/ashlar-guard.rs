//! ashlar-guard — keeps the limits that an administrator gave an account (../guard.rs). It runs as root, from
//! `ashlar-guard.service`: `ashlar-account switch-now` starts it before the desktop of somebody with limits, and it ends
//! when nobody like that is there anymore.
//!
//! The kernel asks it before a program starts (fanotify). Nothing in the thread that answers may wait for another
//! program or start one: every program on this device waits for that answer. If this program ends, the kernel lets
//! everything through, and systemd starts it again at once.

use ashlar_native::accounts::{Account, Accounts, FIRST, Kind};
use ashlar_native::guard::{self, Doors, Now, Used, Verdict, is_roots, warning};
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_char, c_int, c_uint};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const OPEN_EXEC_PERM: u64 = 0x0004_0000;
const LOCK_SCREENS: [&str; 2] = ["/usr/local/bin/ashlar-lock-screen", "/usr/local/bin/ashlar-lock-first"];
const DESKTOP: &str = "/usr/bin/wayfire";
/// What loads the libraries of every program. Called by hand it would also run a file that may not be started.
const LOADERS: [&str; 3] = ["/usr/lib/ld-linux-x86-64.so.2", "/usr/lib/ld-linux.so.2", "/usr/lib32/ld-linux.so.2"];
const LOOK: Duration = Duration::from_secs(5);
/// Whoever keeps the screen from being locked for so long loses the desktop.
const PATIENCE: Duration = Duration::from_secs(40);
/// Without anybody to watch for so long it ends.
const IDLE: Duration = Duration::from_secs(60);

unsafe extern "C" {
    fn fanotify_init(flags: c_uint, event_flags: c_uint) -> c_int;
    fn fanotify_mark(fd: c_int, flags: c_uint, mask: u64, folder: c_int, path: *const c_char) -> c_int;
}

/// What the answering thread needs to know of one account
#[derive(Default)]
struct Watched {
    doors: Doors,
    /// Processes of approved apps
    trusted: HashSet<u32>,
    /// Processes that are starting a program just now: the kernel opens its loader next
    starting: HashSet<u32>,
    loaders: Vec<guard::File>,
}

impl Watched {
    fn verdict(&mut self, process: u32, file: guard::File, is_roots: bool, by_trusted: bool) -> Verdict {
        if self.loaders.contains(&file) {
            return if self.starting.remove(&process) || by_trusted { Verdict::Yes } else { Verdict::No };
        }
        let verdict = self.doors.verdict(file, is_roots, by_trusted);
        if verdict != Verdict::No {
            self.starting.insert(process);
        }
        verdict
    }
}

type Everybody = Arc<Mutex<HashMap<u32, Watched>>>;

fn open(everybody: &Everybody) -> MutexGuard<'_, HashMap<u32, Watched>> {
    everybody.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// The effective user of a process, and its parent
fn about(process: u32) -> Option<(u32, u32)> {
    let text = fs::read_to_string(format!("/proc/{process}/status")).ok()?;
    let line = |name: &str| text.lines().find_map(|line| line.strip_prefix(name));
    Some((line("Uid:")?.split_whitespace().nth(1)?.parse().ok()?, line("PPid:")?.trim().parse().ok()?))
}

fn is_below_trusted(mut process: u32, trusted: &HashSet<u32>) -> bool {
    for _ in 0..40 {
        if trusted.contains(&process) {
            return true;
        }
        match about(process) {
            Some((_, parent)) if parent > 1 => process = parent,
            _ => return false,
        }
    }
    false
}

/// Whether this process may start this file
fn may(process: u32, file: &File, everybody: &Everybody) -> bool {
    // A process that cannot be looked at is gone already.
    let Some((uid, _)) = about(process) else { return false };
    let mut all = open(everybody);
    let Some(person) = all.get_mut(&uid) else { return true };
    let Ok(what) = file.metadata() else { return false };
    let by_trusted = is_below_trusted(process, &person.trusted);
    match person.verdict(process, (what.dev(), what.ino()), is_roots(&what), by_trusted) {
        Verdict::Yes => true,
        Verdict::Trusted => {
            person.trusted.insert(process);
            true
        }
        Verdict::No => {
            let name = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap_or_default();
            println!("refused for {uid}: {}", name.display());
            false
        }
    }
}

/// Answers the kernel, and never comes back.
fn answer(mut questions: File, everybody: Everybody) {
    let number = |bytes: &[u8]| i32::from_ne_bytes(bytes.try_into().unwrap_or_default());
    let mut room = [0u8; 8192];
    loop {
        let size = match questions.read(&mut room) {
            Ok(0) => break,
            Ok(size) => size,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                eprintln!("fanotify: {error}");
                break;
            }
        };
        let mut rest = &room[..size];
        // Each: length (4), version, 1 unused, length of this head (2), mask (8), file (4), process (4)
        while rest.len() >= 24 {
            let length = number(&rest[..4]) as usize;
            let (file, process) = (number(&rest[16..20]), number(&rest[20..24]));
            if file >= 0 {
                // SAFETY: the kernel opened this file for us, and nobody else closes it.
                let file = unsafe { File::from_raw_fd(file) };
                let yes = may(process.unsigned_abs(), &file, &everybody);
                let mut reply = file.as_raw_fd().to_ne_bytes().to_vec();
                reply.extend((if yes { 1u32 } else { 2 }).to_ne_bytes());
                let _ = questions.write_all(&reply);
            }
            if length < 24 || length > rest.len() {
                break;
            }
            rest = &rest[length..];
        }
    }
}

fn ask_about(questions: &OwnedFd, place: &str) -> bool {
    const ADD_WHOLE_FILESYSTEM: c_uint = 0x101;
    const HERE: c_int = -100;
    let Ok(place) = CString::new(place) else { return false };
    // SAFETY: the path ends with a 0.
    unsafe { fanotify_mark(questions.as_raw_fd(), ADD_WHOLE_FILESYSTEM, OPEN_EXEC_PERM, HERE, place.as_ptr()) == 0 }
}

/// Every drive that programs can be started from, also those that were plugged in just now. Not what a program of the user
/// pretends to be a drive (fuse): looking at a file there could wait for that program forever.
fn ask_about_drives(questions: &OwnedFd) {
    const KINDS: [&str; 14] = ["ext2", "ext3", "ext4", "btrfs", "xfs", "f2fs", "vfat", "exfat", "ntfs3", "tmpfs", "overlay", "squashfs", "iso9660", "erofs"];
    let text = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    for line in text.lines() {
        let Some((front, back)) = line.split_once(" - ") else { continue };
        if let (Some(place), Some(kind)) = (front.split(' ').nth(4), back.split(' ').next()) && KINDS.contains(&kind) {
            ask_about(questions, &place.replace("\\040", " "));
        }
    }
}

// ---- Time

/// The programs of somebody that matter here
#[derive(Default)]
struct Running {
    desktop: bool,
    locked: bool,
    any: bool,
}

fn running(people: &[Account]) -> HashMap<u32, Running> {
    let mut found: HashMap<u32, Running> = HashMap::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(process) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else { continue };
        let Some((uid, _)) = about(process).filter(|(uid, _)| people.iter().any(|person| person.uid == *uid)) else { continue };
        let program = fs::read_link(format!("/proc/{process}/exe")).unwrap_or_default();
        // After an update " (deleted)" follows.
        let program = program.to_string_lossy().trim_end_matches(" (deleted)").to_string();
        let person = found.entry(uid).or_default();
        person.any = true;
        person.desktop |= program == DESKTOP;
        person.locked |= LOCK_SCREENS.contains(&program.as_str());
    }
    found
}

/// Starts a program in the desktop of somebody, apart from this one: the lock screen has to outlive it.
fn start_for(person: &Account, words: &[&str]) {
    let runtime = format!("/run/user/{}", person.uid);
    let names = fs::read_dir(&runtime).into_iter().flatten().flatten().filter_map(|name| name.file_name().into_string().ok());
    let mut screens: Vec<String> = names.filter(|name| name.starts_with("wayland-") && !name.contains('.')).collect();
    screens.sort();
    let done = Command::new("systemd-run")
        .args(["--quiet", "--collect", "--no-block"])
        .args([format!("--uid={}", person.user), format!("--setenv=HOME=/home/{}", person.user), format!("--setenv=XDG_RUNTIME_DIR={runtime}")])
        .args([format!("--setenv=DBUS_SESSION_BUS_ADDRESS=unix:path={runtime}/bus"), format!("--setenv=WAYLAND_DISPLAY={}", screens.first().map_or("wayland-1", String::as_str))])
        .args(words)
        .stdin(Stdio::null())
        .status();
    if !done.is_ok_and(|done| done.success()) {
        eprintln!("could not start {}", words[0]);
    }
}

#[derive(Default)]
struct Clock {
    used: Option<Used>,
    left: Option<u32>,
    saved: Option<Instant>,
    /// Since when the screen should be locked, and is not
    overdue: Option<Instant>,
}

impl Clock {
    fn tick(&mut self, person: &Account, running: &Running, passed: Duration) {
        if !person.rules.limits_time() || !running.desktop {
            *self = Clock::default();
            return;
        }
        let now = Now::read();
        // What an administrator gave on top is written by another program.
        let mut used = Used::load(person.uid);
        if let Some(own) = self.used.take() {
            used.take_time_of(own);
        }
        if !running.locked {
            used.add(passed.as_secs(), &now);
            if self.saved.is_none_or(|saved| saved.elapsed() > Duration::from_secs(20)) {
                self.saved = Some(Instant::now());
                if let Err(error) = used.save(person.uid) {
                    eprintln!("the time could not be saved: {error}");
                }
            }
        }
        let left = used.left(&person.rules, &now);
        if left != Some(0) || running.locked {
            self.overdue = None;
            if !running.locked && let Some(text) = warning(self.left, left) {
                start_for(person, &["notify-send", "--urgency=critical", "--expire-time=20000", &text, "Then the screen is locked."]);
            }
        } else if self.overdue.is_none() {
            let _ = used.save(person.uid);
            self.overdue = Some(Instant::now());
            start_for(person, &["/usr/local/bin/ashlar-lock"]);
        } else if self.overdue.is_some_and(|since| since.elapsed() > PATIENCE) {
            println!("the screen of {} could not be locked, so the desktop ends", person.uid);
            self.overdue = Some(Instant::now());
            let _ = Command::new("systemd-run").args(["--collect", "--quiet", "--no-block", "--unit=ashlar-switch", "/usr/local/bin/ashlar-account", "switch-now", &FIRST.to_string()]).status();
        }
        (self.left, self.used) = (left, Some(used));
    }
}

/// Tells systemd that everything is watched now.
fn ready() {
    if let (Some(place), Ok(socket)) = (std::env::var_os("NOTIFY_SOCKET"), UnixDatagram::unbound()) {
        let _ = socket.send_to(b"READY=1", place);
    }
}

fn with_limits() -> Vec<Account> {
    let accounts = Accounts::of_this_device().0.into_iter();
    accounts.filter(|account| account.kind != Kind::Administrator && account.uid != FIRST && (account.rules.limits_apps() || account.rules.limits_time())).collect()
}

fn main() -> ExitCode {
    // SAFETY: there are no pointers in it. Questions are never dropped, as the kernel would say yes to those.
    let questions = unsafe { fanotify_init(0x4 | 0x1 | 0x10, 0o2000000) };
    if questions < 0 {
        eprintln!("ashlar-guard: {} (it has to run as root)", std::io::Error::last_os_error());
        return ExitCode::FAILURE;
    }
    // SAFETY: it was just made, and belongs to nobody else.
    let questions = unsafe { OwnedFd::from_raw_fd(questions) };
    let Ok(other) = questions.try_clone() else { return ExitCode::FAILURE };
    let everybody: Everybody = Arc::default();
    let same = everybody.clone();
    std::thread::spawn(move || {
        // If this thread ended and the program went on, every program on this device would wait forever.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| answer(File::from(other), same)));
        std::process::exit(1);
    });

    let mut clocks: HashMap<u32, Clock> = HashMap::new();
    let (mut last, mut seen, mut is_ready) = (Instant::now(), Instant::now(), false);
    loop {
        let people = with_limits();
        // Built first, so that nobody waits for it.
        let mut doors: HashMap<u32, Doors> = people.iter().filter(|person| person.rules.limits_apps()).map(|person| (person.uid, Doors::of(&person.rules))).collect();
        {
            let mut all = open(&everybody);
            all.retain(|uid, _| doors.contains_key(uid));
            for (uid, doors) in doors.drain() {
                let person = all.entry(uid).or_default();
                person.doors = doors;
                person.loaders = LOADERS.iter().filter_map(|path| guard::id(Path::new(path))).collect();
                person.starting.retain(|process| fs::exists(format!("/proc/{process}")).unwrap_or(false));
                person.trusted.retain(|process| fs::exists(format!("/proc/{process}")).unwrap_or(false));
            }
        }
        ask_about_drives(&questions);
        if !is_ready {
            is_ready = true;
            ready();
        }
        let running = running(&people);
        // A sleeping device counts nothing, and neither does a program that had to wait.
        let passed = last.elapsed().min(LOOK * 3);
        last = Instant::now();
        for person in &people {
            if let Some(programs) = running.get(&person.uid) {
                clocks.entry(person.uid).or_default().tick(person, programs, passed);
            } else {
                clocks.remove(&person.uid);
            }
        }
        if running.values().any(|programs| programs.any) {
            seen = Instant::now();
        } else if seen.elapsed() > IDLE {
            return ExitCode::SUCCESS;
        }
        std::thread::sleep(LOOK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loader_is_no_way_around() {
        let mut person = Watched { loaders: vec![(1, 7)], ..Watched::default() };
        assert_eq!(person.verdict(5, (1, 7), true, false), Verdict::No, "called by hand");
        assert_eq!(person.verdict(5, (1, 2), true, false), Verdict::Yes);
        assert_eq!(person.verdict(5, (1, 7), true, false), Verdict::Yes, "for the program before it");
        assert_eq!(person.verdict(5, (1, 7), true, false), Verdict::No);
        assert_eq!(person.verdict(6, (1, 3), false, false), Verdict::No);
        assert_eq!(person.verdict(6, (1, 7), true, false), Verdict::No);
    }
}
