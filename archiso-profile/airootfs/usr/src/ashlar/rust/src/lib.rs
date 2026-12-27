//! What the small AshlarOS programs share. The few system calls the standard library has no
//! function for are declared here, so that nothing has to be downloaded to build them.

pub mod apps;
pub mod cascade_anim;
pub mod json;
pub mod wayfire;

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

/// The id in a file that a running program wrote, if that program still runs
pub fn running(pid_file: &str) -> Option<u32> {
    let pid = std::fs::read_to_string(runtime_dir().join(pid_file)).ok()?.trim().parse().ok()?;
    (pid > 0 && std::path::Path::new(&format!("/proc/{pid}")).exists()).then_some(pid)
}

pub fn screen_locked() -> bool {
    running("ashlar-lock.pid").is_some()
}

/// A file or folder in the user's own folder
pub fn home(path: &str) -> PathBuf {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
    PathBuf::from(home.unwrap_or("/home/ashlar".into())).join(path)
}
