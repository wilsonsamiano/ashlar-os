//! ashlar-wallpaper-video <film> — a wallpaper that moves, on top of the still one
//!
//! `ashlar-wallpaper` starts it, stops it for a while and ends it, so there is nothing to decide here. The film plays again and
//! again, without sound. It ends with an error when the graphics chip cannot read the film; then the still picture stays.

use ashlar_native::film::{Film, Frame};
use ashlar_native::png::fitting;
use ashlar_native::wayland::{Connection, DISPLAY, REGISTRY, numbers, reader, text};
use ashlar_native::{PollFd, wait_for};
use std::collections::HashMap;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const NV12: u32 = u32::from_le_bytes(*b"NV12");
/// The colors of films: BT.709, in the usual range
const COLORS: (u32, u32) = (2, 2);
/// After this long without a picture it was stopped, so the film goes on from where it was.
const PAUSE: Duration = Duration::from_millis(300);

unsafe extern "C" {
    fn prctl(option: i32, value: usize, ...) -> i32;
}

struct Screen {
    desktop: Connection,
    /// Interface, and the number that the desktop gave it
    offered: HashMap<String, u32>,
    surface: u32,
    layer: u32,
    viewport: u32,
    /// Takes pictures that are on the graphics chip
    films: u32,
    colors: u32,
    knows_colors: bool,
    size: Option<(u32, u32)>,
    /// Tells when the desktop has shown a picture. It is one number that is used again and again.
    shown: u32,
    shown_is_free: bool,
    /// The buffer for each place on the graphics chip
    buffers: HashMap<usize, u32>,
    /// The pictures that the desktop still reads
    lent: Vec<(u32, Frame)>,
    closed: bool,
}

impl Screen {
    fn open() -> Option<Self> {
        let desktop = Connection::open()?;
        let mut screen = Self {
            desktop, offered: HashMap::new(), surface: 0, layer: 0, viewport: 0, films: 0, colors: 0, knows_colors: false, size: None,
            shown: 0, shown_is_free: true, buffers: HashMap::new(), lent: Vec::new(), closed: false,
        };
        screen.wait_for_answer()?;
        let mut bind = |name: &str, version| Some(screen.desktop.bind(*screen.offered.get(name)?, name, version));
        let (compositor, layers, viewporter) = (bind("wl_compositor", 1)?, bind("zwlr_layer_shell_v1", 1)?, bind("wp_viewporter", 1)?);
        let films = bind("zwp_linux_dmabuf_v1", 3)?;
        let colors = screen.offered.get("wp_color_representation_manager_v1").copied();
        let colors = colors.map(|name| screen.desktop.bind(name, "wp_color_representation_manager_v1", 1));
        screen.colors = colors.unwrap_or(0);
        let desktop = &mut screen.desktop;
        let (surface, layer, viewport, region) = (desktop.new_id(), desktop.new_id(), desktop.new_id(), desktop.new_id());
        desktop.send(compositor, 0, &numbers(&[surface]));
        // Layer 1 is behind all windows, but above the still wallpaper in layer 0: in the same layer, a click on the desktop
        // brought that to the front, and the film played on behind it.
        desktop.send(layers, 0, &[numbers(&[layer, surface, 0, 1]), text("wallpaper")].concat());
        desktop.send(viewporter, 1, &numbers(&[viewport, surface]));
        desktop.send(layer, 1, &numbers(&[1 | 2 | 4 | 8])); // all four edges
        desktop.send(layer, 2, &numbers(&[-1_i32 as u32])); // also behind the taskbar
        // Fingers and the mouse reach the still wallpaper below, which opens the menu.
        desktop.send(compositor, 1, &numbers(&[region]));
        desktop.send(surface, 5, &numbers(&[region]));
        desktop.send(region, 0, &[]);
        desktop.send(surface, 6, &[]);
        (screen.surface, screen.layer, screen.viewport, screen.films) = (surface, layer, viewport, films);
        screen.wait_for_answer()?;
        if screen.knows_colors {
            let id = screen.desktop.new_id();
            screen.desktop.send(screen.colors, 1, &numbers(&[id, surface]));
            screen.desktop.send(id, 2, &numbers(&[COLORS.0, COLORS.1]));
        }
        Some(screen)
    }

    /// Returns once the desktop has read everything so far.
    fn wait_for_answer(&mut self) -> Option<()> {
        let done = self.desktop.new_id();
        self.desktop.send(DISPLAY, 0, &numbers(&[done]));
        loop {
            if self.receive()?.contains(&done) {
                return Some(());
            }
        }
    }

    /// Reads what the desktop says. The answer is the objects that are done.
    fn receive(&mut self) -> Option<Vec<u32>> {
        let mut done = Vec::new();
        for (object, event, content) in self.desktop.receive()? {
            let mut content = reader(&content);
            match (object, event) {
                (DISPLAY, 0) => {
                    let (object, code, message) = (content.number()?, content.number()?, content.text()?);
                    eprintln!("ashlar-wallpaper-video: error {code} at {object}: {message}");
                    return None;
                }
                (DISPLAY, 1) => {
                    let object = content.number()?;
                    self.shown_is_free |= object == self.shown;
                    done.push(object);
                }
                (REGISTRY, 0) => {
                    let (name, interface) = (content.number()?, content.text()?);
                    self.offered.entry(interface).or_insert(name);
                }
                (object, 1) if object == self.colors => self.knows_colors |= (content.number()?, content.number()?) == COLORS,
                (object, 0) if object == self.layer => {
                    let (serial, width, height) = (content.number()?, content.number()?, content.number()?);
                    self.desktop.send(object, 6, &numbers(&[serial]));
                    self.size = Some((width.max(1), height.max(1)));
                }
                (object, 1) if object == self.layer => self.closed = true,
                (object, 0) => self.lent.retain(|(buffer, _)| *buffer != object),
                _ => {}
            }
        }
        Some(done)
    }

    fn buffer(&mut self, film: &Film, frame: &Frame) -> Option<u32> {
        if let Some(buffer) = self.buffers.get(&frame.surface) {
            return Some(*buffer);
        }
        let films = self.films;
        let desktop = &mut self.desktop;
        let (parts, buffer) = (desktop.new_id(), desktop.new_id());
        let sent = film.planes(frame, |planes| {
            desktop.send(films, 1, &numbers(&[parts]));
            (0..).zip(planes).all(|(at, plane)| {
                let content = numbers(&[at, plane.offset, plane.pitch, (plane.modifier >> 32) as u32, plane.modifier as u32]);
                desktop.send_file(parts, 1, &content, plane.file)
            })
        })?;
        if !sent {
            return None;
        }
        desktop.send(parts, 3, &numbers(&[buffer, frame.size.0 as u32, frame.size.1 as u32, NV12, 0]));
        desktop.send(parts, 0, &[]);
        self.buffers.insert(frame.surface, buffer);
        Some(buffer)
    }

    fn show(&mut self, film: &Film, frame: Frame) -> Option<()> {
        let buffer = self.buffer(film, &frame)?;
        let size = self.size?;
        let part = fitting(frame.size, size).map(|number| (number * 256.0) as i32 as u32);
        let desktop = &mut self.desktop;
        desktop.send(self.viewport, 1, &numbers(&part));
        desktop.send(self.viewport, 2, &numbers(&[size.0, size.1]));
        desktop.send(self.surface, 1, &numbers(&[buffer, 0, 0])); // attach
        desktop.send(self.surface, 2, &numbers(&[0, 0, i32::MAX as u32, i32::MAX as u32])); // damage
        if self.shown == 0 {
            self.shown = desktop.new_id(); // Not earlier: numbers have to be used in their order.
        }
        desktop.send(self.surface, 3, &numbers(&[self.shown])); // Tell when it is time for the next one.
        desktop.send(self.surface, 6, &[]); // commit
        self.shown_is_free = false;
        self.lent.push((buffer, frame));
        Some(())
    }
}

fn play(film: &mut Film, screen: &mut Screen) -> Option<()> {
    // When the film began, as if it had never been stopped
    let mut began = Instant::now();
    let mut last = Instant::now();
    // When the picture before was due, and how long each one is there
    let (mut before, mut each) = (0.0, 1.0 / 24.0);
    let mut next = film.next();
    loop {
        if next.is_none() {
            // The end: once more from the start, a picture later than the last one
            film.rewind().then_some(())?;
            began += Duration::from_secs_f64(before + each);
            next = Some(film.next()?);
        }
        let frame = next.take()?;
        if frame.time > before {
            each = (frame.time - before).min(1.0);
        }
        before = frame.time;
        let due = Duration::from_secs_f64(frame.time);
        loop {
            let late = began.elapsed().checked_sub(due);
            // A desktop that is locked or turned off does not ask for pictures, and then none is made.
            let ready = screen.shown_is_free && screen.size.is_some() && screen.lent.len() < 4;
            if ready && late.is_some() {
                break;
            }
            let wait = due.saturating_sub(began.elapsed()).as_micros().div_ceil(1000) as i32;
            if wait_for(&mut [PollFd::readable(screen.desktop.as_raw_fd())], if ready { wait } else { 60_000 }) {
                screen.receive()?;
                if screen.closed {
                    return Some(());
                }
            }
        }
        if last.elapsed() > PAUSE {
            began = Instant::now().checked_sub(due)?;
        }
        last = Instant::now();
        screen.show(film, frame)?;
        next = film.next();
    }
}

fn main() -> ExitCode {
    // SAFETY: only sets that this program is killed together with the one that started it, even while it is stopped.
    unsafe { prctl(1, 9) };
    let Some(path) = std::env::args_os().nth(1) else {
        eprintln!("Usage: ashlar-wallpaper-video <film>");
        return ExitCode::FAILURE;
    };
    let Some(mut film) = Film::open(path.as_ref()) else {
        eprintln!("ashlar-wallpaper-video: this film cannot be played by the graphics chip");
        return ExitCode::FAILURE;
    };
    let worked = Screen::open().and_then(|mut screen| play(&mut film, &mut screen));
    if worked.is_some() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
