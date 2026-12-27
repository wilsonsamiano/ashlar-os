//! ashlar-toplevel — lists and controls open windows (zwlr_foreign_toplevel_manager_v1)
//!
//!   ashlar-toplevel list
//!   ashlar-toplevel activate|fullscreen|minimize|close <id or part of the name>
//!   ashlar-toplevel close-active
//!   ashlar-toplevel snap-pair <id or part of the name> <left|right>
//!   ashlar-toplevel show-desktop
//!   ashlar-toplevel cycle <next|prev>
//!
//! It speaks the few Wayland messages it needs by itself, as it runs every other second and has to
//! be done in milliseconds.

use ashlar_native::json::quoted;
use ashlar_native::wayland::{self, Connection, DISPLAY, REGISTRY, Reader};
use ashlar_native::{PollFd, wait_for};
use std::io::Write;
use std::process::{Command, ExitCode};
use std::thread::sleep;
use std::time::Duration;

// Requests of zwlr_foreign_toplevel_handle_v1
const SET_MAXIMIZED: u16 = 0;
const UNSET_MAXIMIZED: u16 = 1;
const SET_MINIMIZED: u16 = 2;
const UNSET_MINIMIZED: u16 = 3;
const ACTIVATE: u16 = 4;
const CLOSE: u16 = 5;
const UNSET_FULLSCREEN: u16 = 9;

#[derive(Default)]
struct Window {
    id: u32,
    app_id: String,
    title: String,
    maximized: bool,
    minimized: bool,
    activated: bool,
    fullscreen: bool,
}

struct Client {
    desktop: Connection,
    manager: Option<u32>,
    seat: Option<u32>,
    windows: Vec<Window>,
    /// The answer that wait() waits for
    awaited: u32,
    answered: bool,
}

impl Client {
    fn connect() -> Option<Self> {
        let mut client = Self {
            desktop: Connection::open()?,
            manager: None,
            seat: None,
            windows: Vec::new(),
            awaited: 0,
            answered: false,
        };
        client.wait();
        if client.manager.is_some() {
            client.wait(); // the windows
            client.wait(); // their names and states
        }
        Some(client)
    }

    fn send(&mut self, object: u32, request: u16, content: &[u8]) {
        self.desktop.send(object, request, content);
    }

    /// Until the compositor has handled everything sent so far
    fn wait(&mut self) {
        self.awaited = self.desktop.new_id();
        self.answered = false;
        self.send(DISPLAY, 0, &self.awaited.to_ne_bytes()); // sync
        while !self.answered && wait_for(&mut [PollFd::readable(self.desktop.as_raw_fd())], 1000) {
            let Some(messages) = self.desktop.receive() else { return };
            for (object, event, content) in messages {
                self.handle(object, event, wayland::reader(&content));
            }
        }
    }

    /// None when the message was not complete, or not one that matters.
    fn handle(&mut self, object: u32, event: u16, mut content: Reader) -> Option<()> {
        if object == self.awaited && event == 0 {
            self.answered = true;
        } else if object == REGISTRY && event == 0 {
            let (name, interface, version) = (content.number()?, content.text()?, content.number()?);
            match interface.as_str() {
                "zwlr_foreign_toplevel_manager_v1" if self.manager.is_none() => {
                    self.manager = Some(self.desktop.bind(name, &interface, version.min(3)));
                }
                "wl_seat" if self.seat.is_none() => self.seat = Some(self.desktop.bind(name, &interface, 1)),
                _ => {}
            }
        } else if Some(object) == self.manager && event == 0 {
            self.windows.push(Window { id: content.number()?, ..Window::default() });
        } else if let Some(at) = self.windows.iter().position(|window| window.id == object) {
            let window = &mut self.windows[at];
            match event {
                0 => window.title = content.text()?,
                1 => window.app_id = content.text()?,
                4 => {
                    let count = content.number()? / 4;
                    let states: Vec<_> = (0..count).map_while(|_| content.number()).collect();
                    window.maximized = states.contains(&0);
                    window.minimized = states.contains(&1);
                    window.activated = states.contains(&2);
                    window.fullscreen = states.contains(&3);
                }
                6 => drop(self.windows.remove(at)), // closed
                _ => {}
            }
        }
        Some(())
    }

    /// The window with this id, or else the first one with this in its name
    fn find(&self, wanted: &str) -> Option<u32> {
        let id = wanted.parse().ok();
        let wanted = wanted.to_lowercase();
        let named = |window: &&Window| {
            window.app_id.to_lowercase().contains(&wanted) || window.title.to_lowercase().contains(&wanted)
        };
        let by_id = self.windows.iter().find(|window| Some(window.id) == id);
        by_id.or_else(|| self.windows.iter().find(named)).map(|window| window.id)
    }

    /// The next or previous window in the list the compositor gave. One window stays where it is.
    fn cycle(&mut self, next: bool) {
        if self.windows.is_empty() {
            return;
        }
        let current = self.windows.iter().position(|window| window.activated).unwrap_or(0);
        let count = self.windows.len();
        let step = if next { 1 } else { count - 1 };
        let target = self.windows[(current + step) % count].id;
        if Some(target) != self.windows.get(current).map(|window| window.id) {
            self.activate(target);
        }
    }

    fn activate(&mut self, window: u32) {
        if let Some(seat) = self.seat {
            self.send(window, UNSET_MINIMIZED, &[]);
            self.send(window, ACTIVATE, &seat.to_ne_bytes());
            self.wait();
        }
    }

    fn snap(&mut self, window: u32, side: &str) {
        self.send(window, UNSET_MAXIMIZED, &[]);
        self.send(window, UNSET_FULLSCREEN, &[]);
        self.wait();
        self.activate(window);
        sleep(Duration::from_millis(80));
        let ctl = std::env::var_os("ASHLAR_CTL_BIN").filter(|ctl| !ctl.is_empty());
        let _ = Command::new(ctl.unwrap_or("/usr/local/bin/ashlar-ctl".into())).args(["snap", side]).status();
    }

    /// This window on one side, and the one used before it on the other
    fn snap_pair(&mut self, window: u32, right: bool) {
        let (side, other_side) = if right { ("right", "left") } else { ("left", "right") };
        let others = || self.windows.iter().filter(|other| other.id != window);
        let other = others().find(|other| other.activated).or_else(|| others().find(|other| !other.minimized));
        if let Some(other) = other.map(|other| other.id) {
            self.snap(other, other_side);
            sleep(Duration::from_millis(100));
        }
        self.snap(window, side);
    }

    fn list(&self) -> String {
        let windows: Vec<_> = self.windows.iter().map(|w| {
            format!(
                "{{\"id\":{},\"app_id\":{},\"title\":{},\"activated\":{},\"maximized\":{},\"minimized\":{},\"fullscreen\":{}}}",
                w.id, quoted(&w.app_id), quoted(&w.title), w.activated, w.maximized, w.minimized, w.fullscreen
            )
        }).collect();
        format!("[{}]", windows.join(","))
    }
}

/// None when there is no such window or command.
fn run(client: &mut Client, args: &[&str]) -> Option<()> {
    match *args {
        ["list", ..] => {
            let _ = writeln!(std::io::stdout(), "{}", client.list());
            return Some(());
        }
        ["show-desktop", ..] => {
            let open: Vec<_> = client.windows.iter().filter(|w| !w.minimized).map(|w| w.id).collect();
            for window in open {
                client.send(window, SET_MINIMIZED, &[]);
            }
        }
        ["close-active", ..] => {
            let active = client.windows.iter().find(|window| window.activated)?.id;
            client.send(active, CLOSE, &[]);
        }
        ["cycle", "next"] => client.cycle(true),
        ["cycle", "prev"] => client.cycle(false),
        [command, wanted, ..] => {
            let window = client.find(wanted)?;
            match command {
                "activate" => client.activate(window),
                "fullscreen" => {
                    client.send(window, UNSET_MINIMIZED, &[]);
                    client.send(window, SET_MAXIMIZED, &[]);
                    if let Some(seat) = client.seat {
                        client.send(window, ACTIVATE, &seat.to_ne_bytes());
                    }
                }
                "minimize" => client.send(window, SET_MINIMIZED, &[]),
                "close" => client.send(window, CLOSE, &[]),
                "snap-pair" => client.snap_pair(window, args.get(2) == Some(&"right")),
                _ => return None,
            }
        }
        _ => return None,
    }
    client.wait();
    Some(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args.is_empty() {
        eprintln!("Usage: ashlar-toplevel <list|activate|fullscreen|minimize|close|close-active|snap-pair|show-desktop|cycle> [id] [side|next|prev]");
        return ExitCode::FAILURE;
    }
    let Some(mut client) = Client::connect() else {
        if args[0] == "list" {
            println!("[]");
            return ExitCode::SUCCESS;
        }
        eprintln!("Wayland connection failed");
        return ExitCode::FAILURE;
    };
    if run(&mut client, &args).is_some() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
