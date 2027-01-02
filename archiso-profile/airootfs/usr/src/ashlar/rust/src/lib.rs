//! What the small AshlarOS programs share. The few system calls the standard library has no
//! function for are declared here, so that nothing has to be downloaded to build them.

pub mod accounts;
pub mod agents;
pub mod ai_apps;
pub mod airborne;
pub mod approve;
pub mod app_look;
pub mod apps;
pub mod backlight;
pub mod backup;
pub mod brave;
pub mod browser;
pub mod calc;
pub mod calculator;
pub mod cascade_anim;
pub mod clipboard;
pub mod clock;
pub mod ctl;
pub mod cursor;
pub mod defaults;
pub mod device;
pub mod disk;
pub mod downloads;
pub mod drives;
pub mod ember_touch;
pub mod engine;
pub mod face;
pub mod ffmpeg;
pub mod files;
pub mod film;
pub mod finger;
mod finger_tables;
pub mod games;
pub mod guard;
pub mod json;
pub mod light;
pub mod limits;
pub mod link;
pub mod link_serve;
pub mod link_sync;
pub mod lock;
pub mod media;
pub mod network;
pub mod neural;
pub mod nightlight;
pub mod notes;
pub mod os_changes;
pub mod palm;
pub mod pictures;
pub mod player;
pub mod png;
pub mod power;
pub mod recipes;
pub mod remote;
pub mod rest;
pub mod rotation;
pub mod screens;
pub mod search;
pub mod settings;
pub mod share;
pub mod share_desk;
pub mod signed;
pub mod settings_text;
pub mod snapshots;
pub mod solitaire;
pub mod sound;
pub mod sound_out;
pub mod stand_in;
pub mod store;
pub mod store_about;
pub mod store_details;
pub mod subtitles;
pub mod sync_repo;
pub mod tablet;
pub mod taskbar;
pub mod tasks;
pub mod terminal;
pub mod theme;
pub mod tiles;
pub mod touchpad;
pub mod tictactoe;
pub mod timesync;
pub mod uninstall;
pub mod updates;
pub mod wallpapers;
pub mod wayfire;
pub mod wayland;
pub mod web_apps;
pub mod windows;

use std::ffi::{c_int, c_ulong};
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn signal(signum: c_int, handler: usize) -> usize;
    fn poll(fds: *mut PollFd, count: c_ulong, timeout_ms: c_int) -> c_int;
    fn getuid() -> u32;
    fn kill(pid: c_int, signal: c_int) -> c_int;
    fn setsid() -> c_int;
}

const SIGINT: c_int = 2;
const SIGTERM: c_int = 15;

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_signum: c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// From now on SIGINT and SIGTERM only make `stopping()` true.
pub fn stop_on_signals() {
    let handler = on_signal as extern "C" fn(c_int) as usize;
    // SAFETY: the handler only stores to an atomic, which is allowed in a signal handler.
    unsafe {
        signal(SIGINT, handler);
        signal(SIGTERM, handler);
    }
}

pub fn stopping() -> bool {
    STOP.load(Ordering::Relaxed)
}

const FIRST_LOCK: &str = "ashlar-lock-first.pid";

/// For a program that goes on after all: the next signal counts anew.
pub fn forget_stop() {
    STOP.store(false, Ordering::Relaxed);
}

/// Sleeps, but wakes up soon after being told to stop.
pub fn sleep(time: Duration) {
    let end = Instant::now() + time;
    while !stopping() {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(250)));
    }
}

/// Seconds on a steady clock.
pub fn now_s() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Touched while Cascade is on screen. The touchpad follows two fingers only then.
pub const CASCADE_MARK: &str = "ashlar-cascade";

/// Touched when the windows start to slide. Palm rejection then takes the fingers on the touchpad
/// from the pointer until they lift, so a two-finger slide does not also scroll the app sideways.
pub const PAD_STEAL_MARK: &str = "ashlar-pad-steal";

/// Streams palm-filtered touchpad events to ashlar-gestures, without stealing slide fingers.
pub const PAD_FEED_SOCK: &str = "ashlar-pad.sock";

/// $XDG_RUNTIME_DIR
pub fn runtime_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => dir.into(),
        // SAFETY: getuid has no arguments and cannot fail.
        _ => format!("/run/user/{}", unsafe { getuid() }).into(),
    }
}

pub const POLLIN: i16 = 0x1;
pub const POLL_GONE: i16 = 0x8 | 0x10 | 0x20; // POLLERR, POLLHUP, POLLNVAL

#[repr(C)]
pub struct PollFd {
    pub fd: RawFd,
    pub events: i16,
    pub revents: i16,
}

impl PollFd {
    pub fn readable(fd: RawFd) -> Self {
        Self { fd, events: POLLIN, revents: 0 }
    }
}

/// True when at least one of them has something to report.
pub fn wait_for(fds: &mut [PollFd], timeout_ms: i32) -> bool {
    // SAFETY: PollFd has the layout of struct pollfd, and the count is that of the slice.
    unsafe { poll(fds.as_mut_ptr(), fds.len() as c_ulong, timeout_ms) > 0 }
}

/// Makes the program that this command starts go on by itself, also when the terminal closes.
pub fn detached(command: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid touches no memory, and may be called between fork and exec.
    unsafe {
        command.pre_exec(|| {
            setsid();
            Ok(())
        })
    }
}

/// Starts a program or shell command on its own, so that it outlives this one.
pub fn spawn_shell(command: &str) {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let child = Command::new("/bin/bash")
        .args(["-lc", command])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        // Something has to notice that it ended, or it stays in the process list.
        std::thread::spawn(move || child.wait());
    }
}

/// The same for a program and its words, as they are
pub fn spawn(words: &[&str]) {
    spawn_shell(&words.iter().map(|word| quote_word(word)).collect::<Vec<_>>().join(" "));
}

/// Runs a program to its end, for this many seconds at most: whether it worked, and what it printed. Its warnings and
/// messages about progress are not part of that. Not for the thread that draws.
pub fn output(seconds: u32, words: &[&str]) -> (bool, String) {
    use std::process::{Command, Stdio};
    let limit = seconds.to_string();
    // Timeout ends what the program started, too.
    match Command::new("timeout").args(["-k", "2", &limit]).args(words).stdin(Stdio::null()).stderr(Stdio::null()).output() {
        Ok(done) => (done.status.success(), String::from_utf8_lossy(&done.stdout).trim().to_string()),
        Err(error) => (false, error.to_string()),
    }
}

/// Runs a program to its end, and gives every line it prints to `line` as it comes. The answer is its exit code. Not for
/// the thread that draws.
pub fn each_line(words: &[&str], line: impl FnMut(&str)) -> std::io::Result<Option<i32>> {
    each_line_after(words, "", line)
}

/// The same for a program that reads something first, like a PIN: others could see it among its words.
pub fn each_line_after(words: &[&str], input: &str, mut line: impl FnMut(&str)) -> std::io::Result<Option<i32>> {
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};
    // One pipe for everything it prints, in the order in which it does
    let program = Command::new("/bin/bash")
        .args(["-c", "exec \"$@\" 2>&1", "bash"])
        .args(words)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn();
    let mut program = program?;
    if let Some(mut to) = program.stdin.take() {
        let _ = to.write_all(input.as_bytes()); // One that reads nothing may be gone already.
    }
    let printed = program.stdout.take().map(std::io::BufReader::new);
    for text in printed.into_iter().flat_map(|printed| printed.split(b'\n')).map_while(Result::ok) {
        let text = String::from_utf8_lossy(&text);
        // A progress meter writes over its own line.
        let text = text.trim_end().rsplit('\r').next().unwrap_or_default();
        if !text.trim().is_empty() {
            line(text);
        }
    }
    Ok(program.wait()?.code())
}

/// Asks a program that this one started to end. It must not have been waited for yet, or its id may be another's.
pub fn terminate(child: &std::process::Child) {
    if let Ok(pid) = c_int::try_from(child.id()) {
        // SAFETY: sends a signal, and touches no memory.
        unsafe { kill(pid, SIGTERM) };
    }
}

/// The black lock screen that was there first (ashlar-lock-first), if it is
pub fn first_lock() -> Option<c_int> {
    running_program(FIRST_LOCK, "ashlar-lock-first").and_then(|pid| c_int::try_from(pid).ok())
}

/// Tells it that the real one is ready to lock, and then that it has.
pub fn tell_first_lock(pid: c_int) {
    // SAFETY: sends a signal, and touches no memory.
    unsafe { kill(pid, SIGTERM) };
}

/// Returns when it has let go of the lock, or did not listen.
pub fn take_over_lock(pid: c_int) {
    tell_first_lock(pid);
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end && runtime_dir().join(FIRST_LOCK).exists() {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The id in a file that a running program wrote, if that program still runs
pub fn running(pid_file: &str) -> Option<u32> {
    let pid = std::fs::read_to_string(runtime_dir().join(pid_file)).ok()?.trim().parse().ok()?;
    (pid > 0 && std::path::Path::new(&format!("/proc/{pid}")).exists()).then_some(pid)
}

/// The same, but only if this number still belongs to this program and not to a newer one, or to one that just ended
pub fn running_program(pid_file: &str, name: &str) -> Option<u32> {
    running(pid_file).filter(|pid| {
        let words = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let program = words.split(|byte| *byte == 0).next().unwrap_or_default();
        program.rsplit(|byte| *byte == b'/').next() == Some(name.as_bytes())
    })
}

/// Tells the shell to do something. False when there is no shell.
pub fn tell_shell(surface: &str, action: &str) -> bool {
    use std::io::{Read, Write};
    let Ok(mut shell) = std::os::unix::net::UnixStream::connect(runtime_dir().join("ashlar-shell.sock")) else { return false };
    let _ = shell.set_read_timeout(Some(Duration::from_secs(2)));
    let command = json::object([("surface", surface.into()), ("action", action.into())]);
    let mut answer = String::new();
    // In one piece, or the other side may read half of it.
    if shell.write_all(format!("{command}\n").as_bytes()).is_err() {
        return false;
    }
    match shell.read_to_string(&mut answer) {
        Ok(_) => answer.starts_with("ok"),
        // It has the command, and is only slow.
        Err(error) => matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut),
    }
}

pub fn screen_locked() -> bool {
    running("ashlar-lock.pid").is_some()
}

/// A file or folder in the user's own folder
pub fn home(path: &str) -> PathBuf {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
    PathBuf::from(home.unwrap_or("/home/ashlar".into())).join(path)
}

/// The style sheet of the theme, and then the user's own
pub fn style_files() -> [PathBuf; 2] {
    let own = std::env::var_os("ASHLAR_USER_CSS").map_or(home(".config/ashlar/shell.css"), Into::into);
    [home(".config/ashlar/theme.css"), own]
}

/// The words of a command, split as a shell does it. None when a quote is not closed.
pub fn split_words(command: &str) -> Option<Vec<String>> {
    let (mut words, mut word, mut quote) = (Vec::new(), None::<String>, None);
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (Some('"'), '\\') => {
                let c = chars.next()?;
                let word = word.get_or_insert_default();
                if !matches!(c, '"' | '\\') {
                    word.push('\\');
                }
                word.push(c);
            }
            (Some(_), c) => word.get_or_insert_default().push(c),
            (None, '"' | '\'') => {
                word.get_or_insert_default();
                quote = Some(c);
            }
            (None, '\\') => word.get_or_insert_default().push(chars.next()?),
            (None, c) if c.is_ascii_whitespace() => words.extend(word.take()),
            (None, c) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

/// The word with quotes around it, if a shell would not take it as it is
pub fn quote_word(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', "'\"'\"'"))
}

fn memory_kb(name: &str) -> Option<u64> {
    let memory = std::fs::read_to_string("/proc/meminfo").ok()?;
    memory.lines().find_map(|line| line.strip_prefix(name)?.split_whitespace().next()?.parse().ok())
}

/// How much memory all programs use, in MB
pub fn used_memory() -> Option<u64> {
    Some(whole_memory()?.saturating_sub(memory_kb("MemAvailable:")? / 1024))
}

/// How much memory the tablet has, in MB
pub fn whole_memory() -> Option<u64> {
    Some(memory_kb("MemTotal:")? / 1024)
}

/// The volume in percent, from what `wpctl get-volume` prints: "Volume: 0.55 [MUTED]"
pub fn volume(printed: &str) -> Option<f64> {
    let volume: f64 = printed.split_whitespace().nth(1)?.parse().ok()?;
    Some((volume * 100.0).clamp(0.0, 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_commands_like_a_shell() {
        let split = |command| split_words(command).map(|words| words.join("|"));
        assert_eq!(split(r#" a  "b c" d\ e 'f"g' "" h"i\"j\k" "#), Some(r#"a|b c|d e|f"g||hi"j\k"#.into()));
        assert_eq!((split("a 'b"), split("a \\"), split("")), (None, None, Some("".into())));
    }

    #[test]
    fn warnings_are_no_output() {
        let run = |script| output(5, &["sh", "-c", script]);
        assert_eq!(run("echo busy >&2; echo 'a 1 -> 2'; echo b"), (true, "a 1 -> 2\nb".into()));
        assert_eq!(run("echo busy >&2"), (true, String::new()));
        assert_eq!(run("echo half; exit 3"), (false, "half".into()));
        assert!(!output(1, &["sleep", "5"]).0);
    }

    #[test]
    fn reads_volume_and_memory() {
        assert_eq!((volume("Volume: 0.50 [MUTED]\n"), volume("Volume: 1.40"), volume("")), (Some(50.0), Some(100.0), None));
        assert!(used_memory().unwrap() > 50);
    }

    #[test]
    fn quotes_only_what_needs_it() {
        for word in ["plain/path-1.2", "two words", "it's", "", "$HOME"] {
            assert_eq!(split_words(&quote_word(word)), Some(vec![word.to_string()]));
        }
        assert_eq!(quote_word("--app=x"), "--app=x");
    }
}
