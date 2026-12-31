//! ashlar-wallpaper — shows the wallpaper behind everything
//!
//! It gives the picture to the desktop, which keeps it on the graphics chip, and then forgets its own copy.
//! The desktop also turns it and cuts it to size, so turning the tablet needs no new picture.
//! `ashlar-theme` sends it SIGUSR1 when the picture is another one.
//!
//! Where the background has a film, `ashlar-wallpaper-video` shows that on top of the picture. This program starts it only while
//! somebody can see it, and ends it soon after, so that it takes no memory otherwise.
//!
//! It also tells the shell about a right click on the desktop, or a finger that stays there: that opens a menu.

use ashlar_native::png::{self, Pixels, fitting};
use ashlar_native::wayland::{Connection, REGISTRY, Reader, numbers, reader, text};
use ashlar_native::json::object;
use ashlar_native::wayfire::Wayfire;
use ashlar_native::{PollFd, home, power, running_program, runtime_dir, screen_locked, settings, tell_shell, wait_for, wallpapers};
use std::fs;
use std::io::{Seek, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const PID_FILE: &str = "ashlar-wallpaper.pid";
const RIGHT_BUTTON: u32 = 0x111;
/// How long a finger has to stay, and how many points it may move meanwhile
const HOLD: Duration = Duration::from_millis(550);
const STILL: f64 = 12.0;

static NEW_PICTURE: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: i32) {
    NEW_PICTURE.store(true, Ordering::Relaxed);
}

unsafe extern "C" {
    fn signal(signal: i32, handler: usize) -> usize;
    fn malloc_trim(keep: usize) -> i32;
    fn kill(pid: i32, signal: i32) -> i32;
}

const STOP: i32 = 19;
const GO_ON: i32 = 18;
/// How often it looks whether the film can be seen, and how long one waits that cannot
const LOOK: Duration = Duration::from_secs(2);
const REST: Duration = Duration::from_secs(30);

/// The film of the background
#[derive(Default)]
struct Film {
    player: Option<(Child, PathBuf)>,
    /// Since when it is stopped
    resting: Option<Instant>,
    /// One that cannot be played on this computer
    broken: Option<PathBuf>,
    looked: Option<Instant>,
    desktop: Wayfire,
}

impl Film {
    /// How many milliseconds it has time
    fn wait(&self) -> i32 {
        self.looked.map_or(0, |looked| LOOK.saturating_sub(looked.elapsed()).as_millis() as i32)
    }

    fn look(&mut self) {
        self.looked = Some(Instant::now());
        let film = fs::read_link(home(wallpapers::FILM)).ok();
        if let Some((player, playing)) = &mut self.player {
            match player.try_wait() {
                Ok(None) => {}
                ended => {
                    if !ended.is_ok_and(|ended| ended.is_some_and(|ended| ended.success())) {
                        self.broken = Some(playing.clone());
                    }
                    (self.player, self.resting) = (None, None);
                }
            }
        }
        if self.player.as_ref().is_some_and(|(_, playing)| Some(playing) != film.as_ref()) {
            self.end();
        }
        let Some(film) = film.filter(|film| self.broken.as_ref() != Some(film)) else { return };
        let wanted = wallpapers::may_move(&settings::load(), power::plugged_in)
            && !screen_locked()
            && self.desktop.call("window-rules/list-views", object([])).is_some_and(|views| wallpapers::is_visible(&views));
        match (&self.player, wanted) {
            (None, true) => {
                let player = Command::new("/usr/local/bin/ashlar-wallpaper-video").arg(&film).spawn();
                match player {
                    Ok(player) => self.player = Some((player, film)),
                    Err(_) => self.broken = Some(film),
                }
            }
            (Some((player, _)), true) if self.resting.take().is_some() => tell(player, GO_ON),
            (Some((player, _)), false) => match self.resting {
                None => {
                    tell(player, STOP);
                    self.resting = Some(Instant::now());
                }
                Some(since) if since.elapsed() > REST => self.end(),
                Some(_) => {}
            },
            _ => {}
        }
    }

    fn end(&mut self) {
        if let Some((mut player, _)) = self.player.take() {
            let _ = player.kill();
            let _ = player.wait();
        }
        self.resting = None;
    }
}

fn tell(player: &Child, signal: i32) {
    // SAFETY: sends a signal to a program that this one started and has not waited for, so the number is still its own.
    unsafe { kill(player.id() as i32, signal) };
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
    seat: Option<u32>,
    cursors: Option<u32>,
}

/// The mouse and the fingers on the desktop
#[derive(Default)]
struct Hands {
    pointer: Option<u32>,
    /// Sets the look of the pointer
    cursor: Option<u32>,
    touch: Option<u32>,
    at: (f64, f64),
    /// The only finger, where it is, and since when
    finger: Option<(u32, (f64, f64), Instant)>,
    fingers: u32,
}

struct Wallpaper {
    desktop: Connection,
    globals: Globals,
    hands: Hands,
    /// Screens that were there before everything needed to use them
    waiting: Vec<(u32, u32)>,
    screens: Vec<Screen>,
    /// Pictures that the desktop has not finished reading: the buffer and its pool
    lent: Vec<(u32, u32)>,
    film: Film,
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
        let (surface, layer, viewport) = (desktop.new_id(), desktop.new_id(), desktop.new_id());
        desktop.send(compositor, 0, &numbers(&[surface]));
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

    /// The mouse and the touch screen come and go with the keyboard cover.
    fn find_hands(&mut self, seat: u32, there: u32) {
        if there & 1 != 0 && self.hands.pointer.is_none() {
            let pointer = self.desktop.new_id();
            self.desktop.send(seat, 0, &numbers(&[pointer]));
            self.hands.pointer = Some(pointer);
            if let Some(cursors) = self.globals.cursors {
                let cursor = self.desktop.new_id();
                self.desktop.send(cursors, 1, &numbers(&[cursor, pointer]));
                self.hands.cursor = Some(cursor);
            }
        }
        if there & 4 != 0 && self.hands.touch.is_none() {
            let touch = self.desktop.new_id();
            self.desktop.send(seat, 2, &numbers(&[touch]));
            self.hands.touch = Some(touch);
        }
    }

    fn pointer(&mut self, event: u16, mut content: Reader) -> Option<()> {
        match event {
            0 => {
                let (serial, _surface) = (content.number()?, content.number()?);
                self.hands.at = place(&mut content)?;
                if let Some(cursor) = self.hands.cursor {
                    self.desktop.send(cursor, 1, &numbers(&[serial, 1])); // the usual arrow
                }
            }
            2 => {
                content.number()?;
                self.hands.at = place(&mut content)?;
            }
            3 => {
                let (_serial, _time, button, pressed) = (content.number()?, content.number()?, content.number()?, content.number()?);
                if button == RIGHT_BUTTON && pressed == 1 {
                    open_menu(self.hands.at);
                }
            }
            _ => {}
        }
        Some(())
    }

    fn touch(&mut self, event: u16, mut content: Reader) -> Option<()> {
        match event {
            0 => {
                let (_serial, _time, _surface, finger) = (content.number()?, content.number()?, content.number()?, content.number()?);
                self.hands.fingers += 1;
                let at = place(&mut content)?;
                self.hands.finger = (self.hands.fingers == 1).then(|| (finger, at, Instant::now()));
            }
            1 => {
                self.hands.fingers = self.hands.fingers.saturating_sub(1);
                self.hands.finger = None;
            }
            2 => {
                let (_time, finger) = (content.number()?, content.number()?);
                let at = place(&mut content)?;
                let still = |(first, start, _): &(u32, (f64, f64), Instant)| *first == finger && (start.0 - at.0).hypot(start.1 - at.1) < STILL;
                self.hands.finger = self.hands.finger.filter(still);
            }
            4 => (self.hands.fingers, self.hands.finger) = (0, None), // The desktop has taken them for a swipe.
            _ => {}
        }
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
                "wl_seat" if self.globals.seat.is_none() => &mut self.globals.seat,
                "wp_cursor_shape_manager_v1" => &mut self.globals.cursors,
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
        } else if self.globals.seat == Some(object) {
            if event == 0 {
                let there = content.number()?;
                self.find_hands(object, there);
            }
        } else if self.hands.pointer == Some(object) {
            self.pointer(event, content);
        } else if self.hands.touch == Some(object) {
            self.touch(event, content);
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
                // The new picture may have another film, or none.
                self.film.looked = None;
            }
            if self.film.wait() == 0 {
                self.film.look();
            }
            let mut socket = [PollFd::readable(self.desktop.as_raw_fd())];
            // Not long, as a signal may come just before this
            let mut wait = self.film.wait().max(1);
            if let Some((_, at, since)) = self.hands.finger {
                let left = HOLD.saturating_sub(since.elapsed()).as_millis() as i32;
                wait = wait.min(left);
                if left == 0 {
                    self.hands.finger = None;
                    open_menu(at);
                    continue;
                }
            }
            if wait_for(&mut socket, wait) {
                let Some(messages) = self.desktop.receive() else { return };
                for (object, event, content) in messages {
                    self.handle(object, event, &content);
                }
            }
        }
    }
}

/// Two numbers with 8 bits after the point
fn place(content: &mut Reader) -> Option<(f64, f64)> {
    let mut number = || Some(f64::from(content.number()? as i32) / 256.0);
    Some((number()?, number()?))
}

fn open_menu((x, y): (f64, f64)) {
    std::thread::spawn(move || tell_shell("desktop-menu", &format!("open {x:.0} {y:.0}")));
}

fn main() -> ExitCode {
    // SAFETY: the handler only stores to an atomic, which is allowed in a signal handler. SIGUSR1 is 10.
    unsafe { signal(10, on_signal as extern "C" fn(i32) as usize) };
    let Some(desktop) = Connection::open() else {
        eprintln!("ashlar-wallpaper: there is no desktop");
        return ExitCode::FAILURE;
    };
    let before = running_program(PID_FILE, "ashlar-wallpaper");
    let _ = fs::write(runtime_dir().join(PID_FILE), std::process::id().to_string());
    if let Some(before) = before {
        let _ = std::process::Command::new("kill").arg(before.to_string()).status();
    }
    Wallpaper { desktop, globals: Globals::default(), hands: Hands::default(), waiting: Vec::new(), screens: Vec::new(), lent: Vec::new(), film: Film::default() }.run();
    ExitCode::SUCCESS
}
