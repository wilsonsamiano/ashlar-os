//! The screen that is still written in Python, Airborne's. It runs in a program of its own, `ashlar-shell --screens`.
//! This starts it when it is needed. It ends by itself when it has not been used for a minute.

use ashlar_native::runtime_dir;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const LONGEST_START: Duration = Duration::from_secs(20);
/// A program that crashes at once is not started all the time.
const BETWEEN_STARTS: Duration = Duration::from_secs(2);

/// Another one can be given for tests.
fn program() -> String {
    std::env::var("ASHLAR_SCREENS").unwrap_or("/usr/local/bin/ashlar-shell".into())
}

#[derive(Default)]
struct State {
    running: bool,
    started: Option<Instant>,
    /// The program ends when this is closed, also when the shell crashes.
    lifeline: Option<ChildStdin>,
    stopping: bool,
}

#[derive(Clone, Default)]
pub struct Screens(Arc<Mutex<State>>);

impl Screens {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    pub fn is_running(&self) -> bool {
        self.lock().running
    }

    fn start(&self) {
        let mut state = self.lock();
        if state.running || state.stopping || state.started.is_some_and(|started| started.elapsed() < BETWEEN_STARTS) {
            return;
        }
        state.started = Some(Instant::now());
        let _ = std::fs::remove_file(runtime_dir().join("ashlar-screens.sock"));
        match Command::new(program()).arg("--screens").stdin(Stdio::piped()).spawn() {
            Ok(mut child) => {
                state.running = true;
                state.lifeline = child.stdin.take();
                let screens = self.clone();
                thread::spawn(move || {
                    let _ = child.wait();
                    let mut state = screens.lock();
                    state.running = false;
                    state.lifeline = None;
                });
            }
            Err(error) => eprintln!("{}: {error}", program()),
        }
    }

    pub fn stop(&self) {
        let mut state = self.lock();
        state.stopping = true;
        state.lifeline = None;
    }

    /// Passes on one command. Its answer, or None without one.
    fn command(&self, line: &str) -> Option<String> {
        let started = Instant::now();
        let mut unanswered = 0;
        while started.elapsed() < LONGEST_START && unanswered < 2 {
            self.start();
            match UnixStream::connect(runtime_dir().join("ashlar-screens.sock")) {
                // It may be ending just now. Then the next one gets the command.
                Ok(socket) => match ask(socket, line) {
                    Some(answer) => return Some(answer),
                    None => unanswered += 1,
                },
                Err(_) => thread::sleep(Duration::from_millis(50)),
            }
        }
        None
    }

    /// Passes on a command without waiting for it, if the program is running.
    pub fn tell(&self, line: String) {
        if self.is_running() {
            let screens = self.clone();
            thread::spawn(move || screens.command(&line));
        }
    }

    /// Passes on a command, and its answer to whoever sent it.
    pub fn answer(&self, line: String, mut to: UnixStream) {
        let screens = self.clone();
        thread::spawn(move || {
            let answer = screens.command(&line).unwrap_or("err screens\n".into());
            let _ = to.write_all(answer.as_bytes());
        });
    }
}

fn ask(mut socket: UnixStream, line: &str) -> Option<String> {
    socket.set_read_timeout(Some(LONGEST_START)).ok()?;
    socket.write_all(format!("{line}\n").as_bytes()).ok()?;
    let mut answer = String::new();
    socket.take(4096).read_to_string(&mut answer).ok()?;
    Some(answer).filter(|answer| !answer.is_empty())
}
