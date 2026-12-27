//! ashlar-wallpaper — shows the wallpaper behind everything
//!
//! It gives the picture to the desktop, which keeps it on the graphics chip, and then forgets its own copy.
//! The desktop also turns it and cuts it to size, so turning the tablet needs no new picture.
//! `ashlar-theme` sends it SIGUSR1 when the picture is another one.

use ashlar_native::png::{self, Pixels, fitting};
use ashlar_native::wayland::{Connection, REGISTRY, numbers, reader, text};
use ashlar_native::{PollFd, home, running, runtime_dir, wait_for};
use std::fs;
use std::io::{Seek, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

const PID_FILE: &str = "ashlar-wallpaper.pid";

static NEW_PICTURE: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: i32) {
    NEW_PICTURE.store(true, Ordering::Relaxed);
}

unsafe extern "C" {
    fn signal(signal: i32, handler: usize) -> usize;
    fn malloc_trim(keep: usize) -> i32;
}

/// The wallpaper on one screen
struct Screen {
    /// The number that the desktop gave this screen
    name: u32,
    surface: u32,
    layer: u32,
    viewport: u32,
    /// Width and height in points, once the desktop has said them
    size: Option<(u32, u32)>,
    /// Width and height of the picture
    picture: Option<(usize, usize)>,
}

#[derive(Default)]
struct Globals {
    compositor: Option<u32>,
    shm: Option<u32>,
    layers: Option<u32>,
    viewporter: Option<u32>,
}

struct Wallpaper {
    desktop: Connection,
    globals: Globals,
    /// Screens that were there before everything needed to use them
    waiting: Vec<(u32, u32)>,
    screens: Vec<Screen>,
    /// Pictures that the desktop has not finished reading: the buffer and its pool
    lent: Vec<(u32, u32)>,
}

impl Wallpaper {
    fn add_screen(&mut self, name: u32, version: u32) {
        let (Some(compositor), Some(_), Some(layers), Some(viewporter)) =
            (self.globals.compositor, self.globals.shm, self.globals.layers, self.globals.viewporter)
        else {
            return self.waiting.push((name, version));
        };
        let desktop = &mut self.desktop;
        let output = desktop.bind(name, "wl_output", version.min(1));
        let (surface, region, layer, viewport) = (desktop.new_id(), desktop.new_id(), desktop.new_id(), desktop.new_id());
        desktop.send(compositor, 0, &numbers(&[surface]));
        // Touches go through to the desktop.
        desktop.send(compositor, 1, &numbers(&[region]));
        desktop.send(surface, 5, &numbers(&[region])); // set_input_region
        desktop.send(region, 0, &[]);
        // Layer 0 is behind everything.
        desktop.send(layers, 0, &[numbers(&[layer, surface, output, 0]), text("wallpaper")].concat());
        desktop.send(viewporter, 1, &numbers(&[viewport, surface]));
        desktop.send(layer, 1, &numbers(&[1 | 2 | 4 | 8])); // all four edges
        desktop.send(layer, 2, &numbers(&[-1_i32 as u32])); // also behind the taskbar
        desktop.send(surface, 6, &[]); // commit
        self.screens.push(Screen { name, surface, layer, viewport, size: None, picture: None });
    }

    fn remove_screen(&mut self, at: usize) {
        let screen = self.screens.remove(at);
        for (object, destroy) in [(screen.viewport, 0), (screen.layer, 7), (screen.surface, 0)] {
            self.desktop.send(object, destroy, &[]);
        }
    }

    /// Cuts the picture to the size of the screen. It is shown with the next commit.
    fn fit(&mut self, at: usize) {
        let screen = &self.screens[at];
        if let (Some(size), Some(picture)) = (screen.size, screen.picture) {
            let part = fitting(picture, size).map(|number| (number * 256.0) as i32 as u32);
            self.desktop.send(screen.viewport, 1, &numbers(&part));
            self.desktop.send(screen.viewport, 2, &numbers(&[size.0, size.1]));
            self.desktop.send(screen.surface, 6, &[]);
        }
    }

    /// Gives the picture to the desktop.
    fn show(&mut self, at: usize) -> Option<()> {
        let files: [PathBuf; 2] = [home(".config/ashlar/wallpaper.png"), "/usr/share/ashlar/aurora.png".into()];
        let picture = files.iter().find_map(|file| png::read(file, Pixels::Bgra))?;
        let (width, height, bytes) = (picture.width, picture.height, picture.pixels.len());
        let path = runtime_dir().join(format!("ashlar-wallpaper-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        let mut file = fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).ok()?;
        let _ = fs::remove_file(&path); // only the two programs that have it open need it
        file.write_all(&picture.pixels).ok()?;
        file.rewind().ok()?;
        drop(picture);
        // SAFETY: it only gives memory back that is not in use. Otherwise 10 MB would wait here for the next picture.
        unsafe { malloc_trim(0) };

        let shm = self.globals.shm?;
        let (pool, buffer) = (self.desktop.new_id(), self.desktop.new_id());
        if !self.desktop.send_file(shm, 0, &numbers(&[pool, bytes as u32]), file.as_raw_fd()) {
            return None;
        }
        // Format 1 is blue, green, red, and a byte that is not used.
        self.desktop.send(pool, 0, &numbers(&[buffer, 0, width as u32, height as u32, width as u32 * 4, 1]));
        self.lent.push((buffer, pool));
        let surface = self.screens[at].surface;
        self.desktop.send(surface, 1, &numbers(&[buffer, 0, 0])); // attach
        self.desktop.send(surface, 2, &numbers(&[0, 0, i32::MAX as u32, i32::MAX as u32])); // damage
        self.screens[at].picture = Some((width, height));
        self.fit(at);
        Some(())
    }

    /// False when the desktop no longer wants this program.
    fn handle(&mut self, object: u32, event: u16, content: &[u8]) -> Option<()> {
        let mut content = reader(content);
        if object == REGISTRY && event == 0 {
            let (name, interface, version) = (content.number()?, content.text()?, content.number()?);
            let place = match interface.as_str() {
                "wl_compositor" => &mut self.globals.compositor,
                "wl_shm" => &mut self.globals.shm,
                "zwlr_layer_shell_v1" => &mut self.globals.layers,
                "wp_viewporter" => &mut self.globals.viewporter,
                "wl_output" => {
                    self.add_screen(name, version);
                    return Some(());
                }
                _ => return Some(()),
            };
            *place = Some(self.desktop.bind(name, &interface, 1));
            if self.globals.compositor.is_some() && self.globals.shm.is_some() && self.globals.layers.is_some() && self.globals.viewporter.is_some() {
                for (name, version) in std::mem::take(&mut self.waiting) {
                    self.add_screen(name, version);
                }
            }
        } else if object == REGISTRY && event == 1 {
            let name = content.number()?;
            self.waiting.retain(|(waiting, _)| *waiting != name);
            if let Some(at) = self.screens.iter().position(|screen| screen.name == name) {
                self.remove_screen(at);
            }
        } else if let Some(at) = self.screens.iter().position(|screen| screen.layer == object) {
            if event == 1 {
                self.remove_screen(at); // closed
                return Some(());
            }
            let (serial, width, height) = (content.number()?, content.number()?, content.number()?);
            self.desktop.send(object, 6, &numbers(&[serial])); // ack_configure
            self.screens[at].size = Some((width.max(1), height.max(1)));
            if self.screens[at].picture.is_some() {
                self.fit(at);
            } else if self.show(at).is_none() {
                eprintln!("ashlar-wallpaper: there is no picture to show");
            }
        } else if let Some(at) = self.lent.iter().position(|(buffer, _)| *buffer == object) {
            // The desktop has its own copy now.
            let (buffer, pool) = self.lent.remove(at);
            self.desktop.send(buffer, 0, &[]);
            self.desktop.send(pool, 1, &[]);
        } else if object == 1 && event == 0 {
            let (object, code, message) = (content.number()?, content.number()?, content.text()?);
            eprintln!("ashlar-wallpaper: error {code} at {object}: {message}");
        }
        Some(())
    }

    fn run(&mut self) {
        loop {
            if NEW_PICTURE.swap(false, Ordering::Relaxed) {
                for at in 0..self.screens.len() {
                    if self.screens[at].size.is_some() {
                        self.show(at);
                    }
                }
            }
            let mut socket = [PollFd::readable(self.desktop.as_raw_fd())];
            // A minute at most, in case a signal comes just before this
            if wait_for(&mut socket, 60_000) {
                let Some(messages) = self.desktop.receive() else { return };
                for (object, event, content) in messages {
                    self.handle(object, event, &content);
                }
            }
        }
    }
}

fn main() -> ExitCode {
    // SAFETY: the handler only stores to an atomic, which is allowed in a signal handler. SIGUSR1 is 10.
    unsafe { signal(10, on_signal as extern "C" fn(i32) as usize) };
    let Some(desktop) = Connection::open() else {
        eprintln!("ashlar-wallpaper: there is no desktop");
        return ExitCode::FAILURE;
    };
    let before = running(PID_FILE);
    let _ = fs::write(runtime_dir().join(PID_FILE), std::process::id().to_string());
    if let Some(before) = before.filter(|pid| fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|name| name.trim() == "ashlar-wallpape")) {
        let _ = std::process::Command::new("kill").arg(before.to_string()).status();
    }
    Wallpaper { desktop, globals: Globals::default(), waiting: Vec::new(), screens: Vec::new(), lent: Vec::new() }.run();
    ExitCode::SUCCESS
}
