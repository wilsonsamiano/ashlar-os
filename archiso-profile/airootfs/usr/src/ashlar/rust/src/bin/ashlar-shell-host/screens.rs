//! The screens that are still written in Python (Home, side rail, switcher, taskbar, Start, search and
//! Airborne). They run in one program of their own, `ashlar-shell --screens`, which this starts, keeps
//! running and passes commands to.

use ashlar_native::{runtime_dir, screen_locked};
use std::io::{Read, Write};
use std::os::unix::net::{UnixDatagram, UnixStream};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Another one can be given for tests.
fn program() -> String {
    std::env::var("ASHLAR_SCREENS").unwrap_or("/usr/local/bin/ashlar-shell".into())
}

#[derive(Default)]
struct State {
    /// Which of them are on the screen now, as they told the last time
    open: Vec<String>,
    /// The program ends when this is closed, also when the shell crashes.
    lifeline: Option<ChildStdin>,
    stopping: bool,
}

#[derive(Clone, Default)]
pub struct Screens(Arc<Mutex<State>>);

impl Screens {
    pub fn start() -> Screens {
        let screens = Screens::default();
        let keep_running = screens.clone();
        thread::spawn(move || {
            while let Some(mut child) = keep_running.launch() {
                let started = Instant::now();
                let _ = child.wait();
                let lost = std::mem::take(&mut keep_running.lock().open);
                if started.elapsed() < Duration::from_secs(5) {
                    thread::sleep(Duration::from_secs(2)); // broken, so do not try all the time
                }
                // Only the taskbar is there all the time. The others can be opened again.
                if lost.iter().any(|name| name == "prism-bar") {
                    let bar = keep_running.clone();
                    thread::spawn(move || bar.command(r#"{"surface":"prism-bar","action":"open"}"#));
                }
            }
        });
        screens
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    /// None when the shell is ending.
    fn launch(&self) -> Option<Child> {
        loop {
            let mut state = self.lock();
            if state.stopping {
                return None;
            }
            let _ = std::fs::remove_file(runtime_dir().join("ashlar-screens.sock"));
            match Command::new(program()).arg("--screens").stdin(Stdio::piped()).spawn() {
                Ok(mut child) => {
                    state.lifeline = child.stdin.take();
                    return Some(child);
                }
                Err(error) => eprintln!("{}: {error}", program()),
            }
            drop(state);
            thread::sleep(Duration::from_secs(5));
        }
    }

    pub fn stop(&self) {
        let mut state = self.lock();
        state.stopping = true;
        state.lifeline = None;
    }

    pub fn ready(&self) -> bool {
        runtime_dir().join("ashlar-screens.sock").exists()
    }

    pub fn is_open(&self, name: &str) -> bool {
        self.lock().open.iter().any(|open| open == name)
    }

    pub fn set_open(&self, names: &str) {
        self.lock().open = names.split(',').filter(|name| !name.is_empty()).map(String::from).collect();
    }

    /// Waits while the program starts, and passes on one command. Its answer, or None without one.
    pub fn command(&self, line: &str) -> Option<String> {
        let path = runtime_dir().join("ashlar-screens.sock");
        let started = Instant::now();
        let mut socket = loop {
            match UnixStream::connect(&path) {
                Ok(socket) => break socket,
                Err(_) if started.elapsed() < Duration::from_secs(20) => thread::sleep(Duration::from_millis(50)),
                Err(_) => return None,
            }
        };
        socket.set_read_timeout(Some(Duration::from_secs(20))).ok()?;
        socket.write_all(format!("{line}\n").as_bytes()).ok()?;
        let mut answer = String::new();
        socket.take(4096).read_to_string(&mut answer).ok()?;
        Some(answer)
    }

    /// Passes on a command, without waiting for it.
    pub fn send(&self, line: String) {
        let screens = self.clone();
        thread::spawn(move || screens.command(&line));
    }

    /// Passes on a command, and its answer to whoever sent it.
    pub fn answer(&self, line: String, mut to: UnixStream) {
        let screens = self.clone();
        thread::spawn(move || {
            let answer = screens.command(&line).unwrap_or("err screens\n".into());
            let _ = to.write_all(answer.as_bytes());
        });
    }

    /// Passes on where the finger is.
    pub fn drag(&self, from: &UnixDatagram, message: &[u8]) {
        let _ = from.send_to(message, runtime_dir().join("ashlar-screens-drag.sock"));
    }

    /// Whether one of them hides the windows, so that a swipe cannot be meant for a window
    pub fn cover_windows(&self) -> bool {
        screen_locked() || self.is_open("home") || self.is_open("switcher")
    }
}
