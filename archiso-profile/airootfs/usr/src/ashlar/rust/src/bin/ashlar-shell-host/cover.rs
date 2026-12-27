//! Hides the taskbar while no keyboard is attached.
//!
//! The Intel HID switch SW_TABLET_MODE is on when the cover is off or folded behind the screen.
//! Attaching it again brings the taskbar back in Glass Desktop. Tile Mode and a game leave it away.

use crate::{Shell, glass_desktop, gtk};
use ashlar_native::tablet::{self, SW_TABLET_MODE};
use ashlar_native::{POLL_GONE, PollFd, runtime_dir, screen_locked, wait_for};
use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

const O_NONBLOCK: i32 = 0o4000;

static KEYBOARD_AWAY: AtomicBool = AtomicBool::new(false);

thread_local! {
    static WAITING: Cell<bool> = const { Cell::new(false) };
}

pub fn keyboard_away() -> bool {
    KEYBOARD_AWAY.load(Ordering::Relaxed)
}

/// Reads the cover once, and watches it for as long as the shell runs.
pub fn start(shell: &Rc<Shell>) {
    let away = cover_is_away().unwrap_or(false);
    KEYBOARD_AWAY.store(away, Ordering::Relaxed);
    if away {
        shell.taskbar_command("close");
    }
    let shell = shell.clone();
    let Ok(updates) = gtk::line(move |away: bool| {
        if KEYBOARD_AWAY.swap(away, Ordering::Relaxed) != away {
            follow(&shell);
        }
        true
    }) else {
        return;
    };
    thread::spawn(move || watch(updates, away));
}

pub fn taskbar_belongs() -> bool {
    tablet::show_taskbar(glass_desktop(), game_mode(), keyboard_away())
}

/// Opens the taskbar when the cover is back, and closes it when the cover goes away.
fn follow(shell: &Rc<Shell>) {
    if !taskbar_belongs() {
        if keyboard_away() {
            shell.taskbar_command("close");
        }
        return;
    }
    // Opening while locked would put the bar on top of the lock screen. Try again after it unlocks.
    if screen_locked() {
        if WAITING.get() {
            return;
        }
        WAITING.set(true);
        let shell = Rc::downgrade(shell);
        gtk::once_after(400, move || {
            WAITING.set(false);
            if let Some(shell) = shell.upgrade() {
                follow(&shell);
            }
        });
        return;
    }
    // A taskbar that opens after Home would lie on top of it. Home opens it when it closes.
    if shell.home.borrow().is_none() {
        shell.taskbar_command("open");
    }
}

fn game_mode() -> bool {
    runtime_dir().join("ashlar-gamemode").exists()
}

/// Every input device that reports the cover switch. None when this tablet has no such device.
fn cover_is_away() -> Option<bool> {
    let switches = switch_devices();
    if switches.is_empty() {
        return None;
    }
    let mut away = false;
    let mut saw = false;
    for path in switches {
        let Ok(file) = open_input(&path) else { continue };
        let Ok(on) = switch_is_on(&file) else { continue };
        saw = true;
        away |= on;
    }
    saw.then_some(away)
}

fn switch_devices() -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir("/sys/class/input") else { return Vec::new() };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("event") {
            continue;
        }
        let caps = fs::read_to_string(format!("/sys/class/input/{name}/device/capabilities/sw")).unwrap_or_default();
        if tablet::bitmap_has(&caps, SW_TABLET_MODE) {
            found.push(PathBuf::from(format!("/dev/input/{name}")));
        }
    }
    found
}

fn open_input(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path)
}

fn switch_is_on(file: &File) -> std::io::Result<bool> {
    unsafe extern "C" {
        fn ioctl(fd: i32, request: u64, ...) -> i32;
    }
    let mut bits = [0u8; 16];
    // EVIOCGSW(16): _IOC(_IOC_READ, 'E', 0x1b, 16)
    let request = (2u64 << 30) | (16 << 16) | (u64::from(b'E') << 8) | 0x1b;
    // SAFETY: the kernel writes the switch bitmap into `bits` and nothing past it.
    let done = unsafe { ioctl(file.as_raw_fd(), request, bits.as_mut_ptr()) };
    if done < 0 { Err(std::io::Error::last_os_error()) } else { Ok(tablet::switch_on(&bits, SW_TABLET_MODE)) }
}

fn watch(updates: gtk::Line<bool>, mut away: bool) {
    loop {
        let Some(path) = switch_devices().into_iter().next() else {
            thread::sleep(Duration::from_secs(1));
            continue;
        };
        let Ok(mut file) = open_input(&path) else {
            thread::sleep(Duration::from_secs(1));
            continue;
        };
        loop {
            let Some(now) = cover_is_away() else { break };
            if now != away {
                away = now;
                updates.send(away);
            }
            let mut poll = [PollFd::readable(file.as_raw_fd())];
            if !wait_for(&mut poll, 1000) {
                continue;
            }
            if poll[0].revents & POLL_GONE != 0 && poll[0].revents & ashlar_native::POLLIN == 0 {
                break;
            }
            let mut buf = [0u8; 24 * 32];
            match file.read(&mut buf) {
                Ok(0) => break,
                Err(error) if error.kind() == ErrorKind::WouldBlock || error.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
                Ok(_) => {}
            }
        }
        // The switch is gone, or does not answer: never ask again at once.
        thread::sleep(Duration::from_secs(1));
    }
}
