//! ashlar-lock-first — locks the screen before the desktop takes its first key, and keeps it black
//!
//! An encrypted drive is open once the tablet has started, but the real lock screen needs a moment longer. Until then
//! this one holds the lock. `ashlar-session` starts it before the desktop, and `ashlar-lock-screen` sends it SIGTERM
//! once it is ready to take over. For that moment there is a black layer in front of everything, which also gets the
//! keys. If nobody takes over, this one locks again. If it ends, the desktop stays locked for the next lock screen.

use ashlar_native::wayland::{Connection, DISPLAY, REGISTRY, numbers, reader, text};
use ashlar_native::{PollFd, runtime_dir, forget_stop, stop_on_signals, stopping, wait_for};
use std::fs;
use std::os::fd::AsRawFd;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const PID_FILE: &str = "ashlar-lock-first.pid";
/// How long the desktop may take to start, and then the lock screen. Ending lets any lock screen take over.
const PATIENCE: Duration = Duration::from_secs(30);
const HAND_OVER: Duration = Duration::from_secs(4);

const LOCK: &str = "ext_session_lock_manager_v1";
const LAYERS: &str = "zwlr_layer_shell_v1";

/// Black in front of every screen, through one connection to the desktop
struct Cover {
    desktop: Connection,
    /// LOCK or LAYERS
    through: &'static str,
    globals: [Option<u32>; 4],
    screens: Vec<u32>,
    /// The answer to this one comes after everything there is has been listed.
    listed: u32,
    lock: Option<u32>,
    is_locked: bool,
    /// The answer to `sync` came.
    synced: Option<u32>,
    buffer: Option<u32>,
    /// What tells the size of a surface, the surface, and its viewport
    surfaces: Vec<(u32, u32, u32)>,
}

impl Cover {
    fn new(through: &'static str) -> Option<Self> {
        let mut desktop = Connection::open()?;
        let listed = desktop.new_id();
        desktop.send(DISPLAY, 0, &numbers(&[listed]));
        Some(Self { desktop, through, globals: [None; 4], screens: Vec::new(), listed, lock: None, is_locked: false, synced: None, buffer: None, surfaces: Vec::new() })
    }

    /// Everything is there: lock, and cover the screens.
    fn begin(&mut self) -> Option<()> {
        let [Some(_), Some(shm), Some(_), Some(manager)] = self.globals else { return None };
        if self.through == LOCK {
            let lock = self.desktop.new_id();
            self.desktop.send(manager, 1, &numbers(&[lock]));
            self.lock = Some(lock);
        }
        // One black point, which the desktop makes as large as the screen
        let path = runtime_dir().join(format!("ashlar-lock-first-{}", std::process::id()));
        fs::write(&path, [0; 4]).ok()?;
        let file = fs::OpenOptions::new().read(true).write(true).open(&path);
        let _ = fs::remove_file(&path);
        let (pool, buffer) = (self.desktop.new_id(), self.desktop.new_id());
        if !self.desktop.send_file(shm, 0, &numbers(&[pool, 4]), file.ok()?.as_raw_fd()) {
            return None;
        }
        self.desktop.send(pool, 0, &numbers(&[buffer, 0, 1, 1, 4, 1]));
        self.buffer = Some(buffer);
        for screen in std::mem::take(&mut self.screens) {
            self.cover(screen);
        }
        Some(())
    }

    fn cover(&mut self, screen: u32) {
        let [Some(compositor), _, Some(viewporter), Some(manager)] = self.globals else { return };
        let desktop = &mut self.desktop;
        let output = desktop.bind(screen, "wl_output", 1);
        let (surface, viewport, role) = (desktop.new_id(), desktop.new_id(), desktop.new_id());
        desktop.send(compositor, 0, &numbers(&[surface]));
        desktop.send(viewporter, 1, &numbers(&[viewport, surface]));
        if let Some(lock) = self.lock {
            desktop.send(lock, 1, &numbers(&[role, surface, output]));
        } else {
            // Layer 3 is in front of everything.
            desktop.send(manager, 0, &[numbers(&[role, surface, output, 3]), text("ashlar-lock-first")].concat());
            desktop.send(role, 1, &numbers(&[1 | 2 | 4 | 8])); // all four edges
            desktop.send(role, 2, &numbers(&[-1_i32 as u32])); // also over the taskbar
            desktop.send(role, 4, &numbers(&[1])); // all keys
            desktop.send(surface, 6, &[]); // commit
        }
        self.surfaces.push((role, surface, viewport));
    }

    fn handle(&mut self, object: u32, event: u16, content: &[u8]) -> Option<()> {
        let mut content = reader(content);
        if object == REGISTRY && event == 0 {
            let (name, interface) = (content.number()?, content.text()?);
            if interface == "wl_output" {
                self.screens.push(name);
                if self.buffer.is_some() {
                    self.screens.clear();
                    self.cover(name);
                }
            } else if let Some(at) = ["wl_compositor", "wl_shm", "wp_viewporter", self.through].iter().position(|wanted| *wanted == interface) {
                self.globals[at] = Some(self.desktop.bind(name, &interface, 1));
            }
        } else if object == self.listed && self.buffer.is_none() {
            return self.begin();
        } else if self.lock == Some(object) {
            self.is_locked = event == 0;
            return self.is_locked.then_some(()); // Otherwise another one has locked it.
        } else if self.synced == Some(object) {
            self.synced = None;
        } else if let Some((role, surface, viewport)) = self.surfaces.iter().copied().find(|(role, ..)| *role == object) {
            if event != 0 {
                return Some(());
            }
            let (serial, width, height) = (content.number()?, content.number()?, content.number()?);
            // ack_configure
            self.desktop.send(role, if self.lock.is_some() { 1 } else { 6 }, &numbers(&[serial]));
            self.desktop.send(viewport, 2, &numbers(&[width.max(1), height.max(1)]));
            self.desktop.send(surface, 1, &numbers(&[self.buffer?, 0, 0])); // attach
            self.desktop.send(surface, 2, &numbers(&[0, 0, i32::MAX as u32, i32::MAX as u32])); // damage
            self.desktop.send(surface, 6, &[]); // commit
        }
        Some(())
    }

    /// Returns when the desktop has done everything so far.
    fn sync(&mut self) -> Option<()> {
        let answer = self.desktop.new_id();
        self.synced = Some(answer);
        self.desktop.send(DISPLAY, 0, &numbers(&[answer]));
        let end = Instant::now() + Duration::from_secs(1);
        while self.synced.is_some() && Instant::now() < end {
            self.wait(50)?;
        }
        Some(())
    }

    /// Waits this long for news from the desktop. None when it is gone or refuses
    fn wait(&mut self, ms: i32) -> Option<()> {
        if !wait_for(&mut [PollFd::readable(self.desktop.as_raw_fd())], ms) {
            return Some(());
        }
        for (object, event, content) in self.desktop.receive()? {
            self.handle(object, event, &content)?;
        }
        Some(())
    }
}

/// Listens before the desktop takes any key.
fn first(end: Instant) -> Option<Cover> {
    while !stopping() && Instant::now() < end {
        if let Some(lock) = Cover::new(LOCK) {
            return Some(lock);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

/// None when the desktop is gone, or when another program holds the lock
fn hold() -> Option<()> {
    let end = Instant::now() + PATIENCE;
    let file = runtime_dir().join(PID_FILE);
    let mut lock = first(end)?;
    let mut black = Cover::new(LAYERS)?;
    while Instant::now() < end {
        // Unlocking is only allowed once it is locked.
        if stopping() && lock.is_locked {
            // Never open: the black layer covers everything and gets all keys until there is a lock again.
            lock.desktop.send(lock.lock?, 2, &[]);
            lock.sync()?;
            forget_stop();
            let _ = fs::remove_file(&file);
            let until = Instant::now() + HAND_OVER;
            while Instant::now() < until {
                black.wait(20)?;
                if stopping() {
                    return Some(()); // The lock screen has it.
                }
            }
            // It does not. Start over.
            let _ = fs::write(&file, std::process::id().to_string());
            lock = Cover::new(LOCK)?;
        }
        lock.wait(20)?;
        black.wait(0)?;
    }
    Some(())
}

fn main() -> ExitCode {
    stop_on_signals();
    let file = runtime_dir().join(PID_FILE);
    let _ = fs::write(&file, std::process::id().to_string());
    let done = hold();
    let _ = fs::remove_file(file);
    if done.is_some() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
