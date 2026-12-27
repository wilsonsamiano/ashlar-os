//! ashlar-gestures — touchscreen gestures for AshlarOS (Surface Go 2 + Wayfire)
//!
//!   - Right edge swipe in                        side rail
//!   - Top edge drag straight down (>38%)         close the active window
//!   - Top edge drag down, veer left/right        snap the active window to that side
//!   - Bottom fifth, cover off, left or right     the windows slide with the finger, then the next or previous one
//!   - Bottom edge, cover off, swipe up           Cascade 3D
//!   - Bottom edge, cover on, quick swipe up      KeyboardPOP
//!   - Bottom edge, cover on, swipe up and hold   Tile Home
//!   - 3 or more fingers left or right            previous and next window
//!
//! Side panels, the window pulled down from the top edge, and the cover-off bottom window slide
//! follow the finger: positions stream to ashlar-shell while the swipe is in progress.
//!
//! In Portrait Game Mode ($XDG_RUNTIME_DIR/ashlar-gamemode exists) one-finger edge swipes do
//! nothing, so that thumbs on a telescoping controller never set them off. Two fingers in from the
//! right edge open the side rail.
//!
//! Test hooks:
//!   --test-eval sx0 sy0 sx sy dt_ms fingers gamemode [transform] [keyboard-away]   print what a swipe would do
//!   --replay                                                       read touch events from stdin

use ashlar_native::{
    POLL_GONE, POLLIN, PollFd, home, now_s, running, runtime_dir, screen_locked, sleep, spawn_shell, stop_on_signals,
    stopping, wait_for,
};
use std::ffi::{c_int, c_ulong};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixDatagram, UnixStream};
use std::path::Path;
use std::time::Duration;

const SLOTS: usize = 16;

// Parts of the screen's width or height
const EDGE: f64 = 0.055;
const EDGE_TRAVEL: f64 = 0.12;
/// How much of the screen, from the bottom, a sideways swipe may start in and still change windows.
/// A fingertip on the bezel is reported well above the 5.5% edge the other gestures use.
const BOTTOM_SWITCH: f64 = 0.20;
const TOP_CLOSE_TRAVEL: f64 = 0.38;
const MULTI_TRAVEL: f64 = 0.14;
const DRAG_START: f64 = 0.012;
/// How far a bottom swipe must travel before the windows start following the finger.
const SLIDE_START: f64 = 0.02;
/// Sooner than an app starts moving its own window by the title bar
const PULL_START: f64 = 0.006;

const HOLD_MS: f64 = 280.0;
const COOLDOWN_MS: f64 = 420.0;
const SIDEWAYS_RATIO: f64 = 1.4;

// From linux/input-event-codes.h
const EV_SYN: u16 = 0;
const EV_ABS: u16 = 3;
const SYN_REPORT: u16 = 0;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const O_NONBLOCK: i32 = 0o4000;
const EVENT_SIZE: usize = 24;

fn now_ms() -> f64 {
    now_s() * 1000.0
}

fn game_mode() -> bool {
    runtime_dir().join("ashlar-gamemode").exists()
}

/// Edge swipes must not reach the shell from the lock screen or while the screen is off.
fn gestures_blocked() -> bool {
    screen_locked() || running("ashlar-blackout.pid").is_some()
}

/// The cover switch, unless a test set `ASHLAR_GESTURE_AWAY` to 0 or 1.
fn cover_away() -> bool {
    match std::env::var("ASHLAR_GESTURE_AWAY") {
        Ok(value) => value == "1",
        Err(_) => ashlar_native::tablet::keyboard_away(),
    }
}

fn screen_rotation() -> i32 {
    let text = fs::read_to_string(home(".local/state/autorotate/transform")).unwrap_or_default();
    [90, 180, 270].into_iter().find(|degrees| text.starts_with(&degrees.to_string())).unwrap_or(0)
}

/// Raw panel axes to the upright picture, the same map Wayfire uses. 90° is (1-y, x) and 270° is
/// (y, 1-x). The other pair puts the finger on the opposite corner.
fn rotated((x, y): (f64, f64), degrees: i32) -> (f64, f64) {
    match degrees {
        90 => (1.0 - y, x),
        180 => (1.0 - x, 1.0 - y),
        270 => (y, 1.0 - x),
        _ => (x, y),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Rail,
    Home,
    Keyboard,
    Cascade,
    CloseActive,
    SnapLeft,
    SnapRight,
    NextWindow,
    PrevWindow,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Self::Rail => "rail",
            Self::Home => "home",
            Self::Keyboard => "keyboard",
            Self::Cascade => "cascade",
            Self::CloseActive => "close-active",
            Self::SnapLeft => "snap-left",
            Self::SnapRight => "snap-right",
            Self::NextWindow => "next-window",
            Self::PrevWindow => "prev-window",
        }
    }

    /// Asks the shell, or starts a program when there is no shell to do it.
    fn run(self) {
        let (request, command) = match self {
            Self::Rail => (Some(("rail", "toggle")), "/usr/local/bin/ashlar-rail toggle"),
            Self::Home => (Some(("home", "toggle")), "/usr/local/bin/ashlar-home toggle"),
            Self::Keyboard => (Some(("home", "edge-up")), "/usr/local/bin/keyboardpop toggle"),
            Self::Cascade => (Some(("cascade", "open")), "/usr/local/bin/ashlar-cascade open"),
            Self::CloseActive => (
                Some(("window", "close")),
                "/usr/local/bin/ashlar-toplevel close-active || /usr/local/bin/ashlar-ctl key alt+F4",
            ),
            Self::SnapLeft => (Some(("window", "left")), "/usr/local/bin/ashlar-ctl snap left"),
            Self::SnapRight => (Some(("window", "right")), "/usr/local/bin/ashlar-ctl snap right"),
            // A virtual Alt+Tab never reaches Wayfire's shortcut, so the window is chosen directly.
            Self::NextWindow => (None, "/usr/local/bin/ashlar-toplevel cycle next"),
            Self::PrevWindow => (None, "/usr/local/bin/ashlar-toplevel cycle prev"),
        };
        if !request.is_some_and(|(surface, action)| ask_shell(surface, action)) {
            spawn_shell(command);
        }
    }
}

/// A finished swipe, on the upright screen
struct Swipe {
    from: (f64, f64),
    to: (f64, f64),
    ms: f64,
    fingers: usize,
}

fn classify(swipe: &Swipe, game_mode: bool, keyboard_away: bool) -> Option<Action> {
    let ((x0, y0), (x, y)) = (swipe.from, swipe.to);
    let (dx, dy) = (x - x0, y - y0);
    let (across, along) = (dx.abs(), dy.abs());

    if game_mode {
        let in_from_right = x0 >= 1.0 - EDGE * 1.5 && -dx >= EDGE_TRAVEL;
        return (swipe.fingers == 2 && in_from_right).then_some(Action::Rail);
    }
    if swipe.fingers >= 3 {
        let sideways = across >= MULTI_TRAVEL && across >= along * SIDEWAYS_RATIO;
        return sideways.then_some(if dx < 0.0 { Action::NextWindow } else { Action::PrevWindow });
    }
    if swipe.fingers != 1 {
        return None;
    }
    // Checked before the right edge, so a sideways swipe from the bottom corner changes windows
    // instead of opening the side rail.
    if keyboard_away && y0 >= 1.0 - BOTTOM_SWITCH && across >= EDGE_TRAVEL && across > along {
        return Some(if dx < 0.0 { Action::NextWindow } else { Action::PrevWindow });
    }
    if x0 >= 1.0 - EDGE && -dx >= EDGE_TRAVEL && across > along {
        return Some(Action::Rail);
    }
    if y0 <= EDGE && dy >= 0.18 {
        if dy >= TOP_CLOSE_TRAVEL && (0.25..=0.75).contains(&x) {
            return Some(Action::CloseActive);
        }
        if x < 0.30 {
            return Some(Action::SnapLeft);
        }
        if x > 0.70 {
            return Some(Action::SnapRight);
        }
    }
    // With the cover off, the bottom edge is the iPad gesture: sideways changes windows, and up
    // opens Cascade. With the cover on, up still opens the keyboard or, held, Tile Home.
    if y0 >= 1.0 - EDGE {
        if keyboard_away {
            if -dy >= EDGE_TRAVEL && along > across {
                return Some(Action::Cascade);
            }
        } else if -dy >= EDGE_TRAVEL && along > across {
            return Some(if swipe.ms >= HOLD_MS { Action::Home } else { Action::Keyboard });
        }
    }
    None
}

/// True when the shell took the command.
fn ask_shell(surface: &str, action: &str) -> bool {
    let Ok(mut shell) = UnixStream::connect(runtime_dir().join("ashlar-shell.sock")) else { return false };
    let limit = Some(Duration::from_millis(250));
    let request = format!("{{\"surface\":\"{surface}\",\"action\":\"{action}\",\"args\":[]}}\n");
    if shell.set_read_timeout(limit).is_err()
        || shell.set_write_timeout(limit).is_err()
        || shell.write_all(request.as_bytes()).is_err()
    {
        return false;
    }
    let mut reply = [0; 64];
    match shell.read(&mut reply) {
        Ok(size) => reply[..size].starts_with(b"ok"),
        // Too slow: the shell has the command, so do not open a second copy.
        Err(error) => error.kind() == ErrorKind::WouldBlock,
    }
}

/// Tells ashlar-shell where the finger is. Never waits.
struct DragLine(Option<UnixDatagram>);

impl DragLine {
    fn new() -> Self {
        Self(UnixDatagram::unbound().and_then(|socket| socket.set_nonblocking(true).map(|()| socket)).ok())
    }

    /// False when the shell is not listening
    fn send(&self, surface: Drag, phase: &str, distance: f64, velocity: f64) -> bool {
        let message = format!("{} {phase} {distance:.5} {velocity:.3}", surface.name());
        let to = runtime_dir().join("ashlar-drag.sock");
        self.0.as_ref().is_some_and(|socket| socket.send_to(message.as_bytes(), to).is_ok())
    }
}

/// What follows the finger
#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Rail,
    Window,
    /// The current window and its neighbour, sliding with a bottom swipe.
    Slide,
}

impl Drag {
    fn name(self) -> &'static str {
        match self {
            Self::Rail => "rail",
            Self::Window => "window",
            Self::Slide => "slide",
        }
    }
}

#[derive(Clone, Copy)]
struct Finger {
    raw_x: Option<f64>,
    raw_y: Option<f64>,
    /// Where it landed and where it is, on the upright screen. None before the first full report.
    path: Option<((f64, f64), (f64, f64))>,
    since_ms: f64,
}

struct Screen {
    input: File,
    x_range: (i32, i32),
    y_range: (i32, i32),
    rotation: i32,
    slot: usize,
    /// The most fingers down at once in this touch
    most_fingers: usize,
    fingers: [Option<Finger>; SLOTS],
    drag: Option<Drag>,
    /// Cover off when this touch began. The bottom slide is only for that.
    away: bool,
    /// This touch has gone up rather than sideways, so it is Cascade, the keyboard or Home.
    slide_no: bool,
    // The last sample, for the speed at which the finger lets go
    drag_x: f64,
    drag_ms: f64,
    drag_speed: f64,
}

/// What stays the same for all touchscreens
struct Gestures {
    line: DragLine,
    last_fired: f64,
}

/// 0 to 1 within the range of an axis
fn part(value: i32, (min, max): (i32, i32)) -> f64 {
    ((f64::from(value) - f64::from(min)) / (f64::from(max) - f64::from(min))).clamp(0.0, 1.0)
}

impl Screen {
    fn new(input: File, x_range: (i32, i32), y_range: (i32, i32)) -> Self {
        Self {
            input,
            x_range,
            y_range,
            rotation: 0,
            slot: 0,
            most_fingers: 0,
            fingers: [None; SLOTS],
            drag: None,
            away: false,
            slide_no: false,
            drag_x: 0.0,
            drag_ms: 0.0,
            drag_speed: 0.0,
        }
    }

    fn down(&self) -> usize {
        self.fingers.iter().flatten().count()
    }

    fn event(&mut self, kind: u16, code: u16, value: i32, gestures: &mut Gestures) {
        match (kind, code) {
            (EV_ABS, ABS_MT_SLOT) => {
                if let Some(slot) = usize::try_from(value).ok().filter(|slot| *slot < SLOTS) {
                    self.slot = slot;
                }
            }
            (EV_ABS, ABS_MT_TRACKING_ID) if value == -1 => {
                let finger = self.fingers[self.slot].take();
                self.lifted(finger, gestures);
            }
            (EV_ABS, ABS_MT_TRACKING_ID) => {
                if self.down() == 0 {
                    self.rotation = screen_rotation();
                    self.away = cover_away();
                    self.slide_no = false;
                }
                self.fingers[self.slot] = Some(Finger { raw_x: None, raw_y: None, path: None, since_ms: now_ms() });
                self.most_fingers = self.most_fingers.max(self.down());
            }
            (EV_ABS, ABS_MT_POSITION_X) => {
                if let Some(finger) = &mut self.fingers[self.slot] {
                    finger.raw_x = Some(part(value, self.x_range));
                }
            }
            (EV_ABS, ABS_MT_POSITION_Y) => {
                if let Some(finger) = &mut self.fingers[self.slot] {
                    finger.raw_y = Some(part(value, self.y_range));
                }
            }
            (EV_SYN, SYN_REPORT) => {
                for slot in 0..SLOTS {
                    let Some(finger) = &mut self.fingers[slot] else { continue };
                    let (Some(x), Some(y)) = (finger.raw_x, finger.raw_y) else { continue };
                    let at = rotated((x, y), self.rotation);
                    let from = finger.path.map_or(at, |(from, _)| from);
                    finger.path = Some((from, at));
                    self.follow(from, at, gestures);
                }
            }
            _ => {}
        }
    }

    /// One finger, still where it could be the start of an edge swipe
    fn may_start(&self, inward: f64, sideways: f64, least: f64) -> bool {
        self.down() == 1
            && self.most_fingers == 1
            && inward >= least
            && inward >= sideways.abs()
            && !game_mode()
            && !gestures_blocked()
    }

    /// Called for every touch frame: starts or moves whatever follows the finger.
    fn follow(&mut self, from: (f64, f64), at: (f64, f64), gestures: &Gestures) {
        let from_top = from.1 <= EDGE && from.0 > EDGE && from.0 < 1.0 - EDGE;
        if self.drag.map_or(from_top, |drag| drag == Drag::Window) {
            // The active window hangs from the finger. Its messages carry y and x.
            if self.drag.is_none() {
                if !self.may_start(at.1 - from.1, at.0 - from.0, PULL_START)
                    || !gestures.line.send(Drag::Window, "begin", from.1, from.0)
                {
                    return;
                }
                self.drag = Some(Drag::Window);
            }
            gestures.line.send(Drag::Window, "move", at.1, at.0);
            return;
        }

        if self.follow_slide(from, at, gestures) {
            return;
        }

        // Only the side rail follows a finger in from the edge. The left edge is not a gesture.
        // With the cover off, the bottom band slides between windows, so it must not open the rail.
        let from_right = from.0 >= 1.0 - EDGE && !(self.away && from.1 >= 1.0 - BOTTOM_SWITCH);
        if self.drag != Some(Drag::Rail) && !from_right {
            return;
        }
        let distance = 1.0 - at.0;
        let now = now_ms();
        if self.drag.is_some() {
            if now > self.drag_ms {
                let speed = (distance - self.drag_x) / (now - self.drag_ms) * 1000.0;
                self.drag_speed = 0.6 * self.drag_speed + 0.4 * speed;
            }
            gestures.line.send(Drag::Rail, "move", distance, self.drag_speed);
        } else {
            let inward = from.0 - at.0;
            if !self.may_start(inward, at.1 - from.1, DRAG_START) || !gestures.line.send(Drag::Rail, "begin", distance, 0.0) {
                return;
            }
            self.drag = Some(Drag::Rail);
            self.drag_speed = 0.0;
        }
        self.drag_x = distance;
        self.drag_ms = now;
    }

    /// The cover-off bottom swipe. The shell (and the compositor) slide the windows while the finger is down.
    /// True when this touch belongs to that slide, so nothing else should follow it.
    fn follow_slide(&mut self, from: (f64, f64), at: (f64, f64), gestures: &Gestures) -> bool {
        if self.drag == Some(Drag::Slide) {
            if self.down() != 1 || self.most_fingers != 1 {
                gestures.line.send(Drag::Slide, "cancel", self.drag_x, 0.0);
                self.drag = None;
                return true;
            }
            self.note_speed(at.0);
            gestures.line.send(Drag::Slide, "move", at.0, self.drag_speed);
            return true;
        }
        if self.drag.is_some() || self.slide_no || !self.away {
            return false;
        }
        if self.down() != 1 || self.most_fingers != 1 || game_mode() || gestures_blocked() || from.1 < 1.0 - BOTTOM_SWITCH {
            return false;
        }
        let (dx, dy) = (at.0 - from.0, at.1 - from.1);
        if dy.abs() >= SLIDE_START && dy.abs() > dx.abs() {
            self.slide_no = true;
            return false;
        }
        if dx.abs() < SLIDE_START || dx.abs() <= dy.abs() {
            return false;
        }
        // `begin` carries where the finger landed, so the first move includes the whole travel.
        if !gestures.line.send(Drag::Slide, "begin", from.0, 0.0) {
            return false;
        }
        self.drag = Some(Drag::Slide);
        self.drag_x = from.0;
        self.drag_ms = now_ms();
        self.drag_speed = 0.0;
        self.note_speed(at.0);
        gestures.line.send(Drag::Slide, "move", at.0, self.drag_speed);
        true
    }

    fn note_speed(&mut self, x: f64) {
        let now = now_ms();
        let dt = now - self.drag_ms;
        // The sample taken in the same breath as the last one is not a flick.
        if dt >= 8.0 {
            let speed = ((x - self.drag_x) / dt * 1000.0).clamp(-8.0, 8.0);
            self.drag_speed = 0.6 * self.drag_speed + 0.4 * speed;
        }
        self.drag_x = x;
        self.drag_ms = now;
    }

    fn lifted(&mut self, finger: Option<Finger>, gestures: &mut Gestures) {
        let now = now_ms();
        let swipe = finger.and_then(|finger| {
            let (from, to) = finger.path?;
            Some(Swipe { from, to, ms: now - finger.since_ms, fingers: self.most_fingers })
        });
        let away = self.away;
        let action = || swipe.as_ref().and_then(|swipe| classify(swipe, game_mode(), away)).filter(|_| !gestures_blocked());
        match self.drag.take() {
            Some(Drag::Slide) if self.down() > 0 => {
                gestures.line.send(Drag::Slide, "cancel", self.drag_x, 0.0);
                gestures.last_fired = now;
            }
            Some(Drag::Window) => {
                gestures.last_fired = now;
                if let Some(action) = action() {
                    action.run();
                } else {
                    let (x, y) = swipe.as_ref().map_or((0.0, 0.0), |swipe| swipe.to);
                    gestures.line.send(Drag::Window, "cancel", y, x);
                }
            }
            Some(drag) => {
                // A finger that rested before lifting has no fling left in it.
                let speed = if now - self.drag_ms > 80.0 { 0.0 } else { self.drag_speed };
                gestures.line.send(drag, "end", self.drag_x, speed);
                gestures.last_fired = now;
            }
            None if self.down() == 0 && now - gestures.last_fired >= COOLDOWN_MS => {
                if let Some(action) = action() {
                    gestures.last_fired = now;
                    action.run();
                }
            }
            None => {}
        }
        if self.down() == 0 {
            self.most_fingers = 0;
        }
    }

    /// Handles what the screen has to say. False when it is gone.
    fn read(&mut self, gestures: &mut Gestures) -> bool {
        let mut events = [0; EVENT_SIZE * 64];
        let size = match self.input.read(&mut events) {
            Ok(0) => return false,
            Ok(size) => size,
            Err(error) => return matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted),
        };
        for event in events[..size].chunks_exact(EVENT_SIZE) {
            // struct input_event: 16 bytes of time, then type, code and value
            let kind = u16::from_ne_bytes([event[16], event[17]]);
            let code = u16::from_ne_bytes([event[18], event[19]]);
            let value = i32::from_ne_bytes([event[20], event[21], event[22], event[23]]);
            self.event(kind, code, value, gestures);
        }
        true
    }
}

/// Lowest and highest value of an axis
fn axis_range(fd: RawFd, axis: u16) -> Option<(i32, i32)> {
    unsafe extern "C" {
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    }
    let mut info = [0i32; 6]; // struct input_absinfo: value, minimum, maximum, fuzz, flat, resolution
    let request = (2 << 30) | (24 << 16) | (0x45 << 8) | (0x40 + c_ulong::from(axis)); // EVIOCGABS(axis)
    // SAFETY: the kernel writes one struct input_absinfo, which is what `info` has room for.
    let done = unsafe { ioctl(fd, request, info.as_mut_ptr()) };
    (done == 0 && info[2] > info[1]).then_some((info[1], info[2]))
}

fn is_touchscreen(device: &Path) -> bool {
    let udev = fs::metadata(device).ok().and_then(|data| {
        let id = data.rdev();
        let major = ((id >> 8) & 0xfff) | ((id >> 32) & !0xfff);
        let minor = (id & 0xff) | ((id >> 12) & !0xff);
        fs::read_to_string(format!("/run/udev/data/c{major}:{minor}")).ok()
    });
    if udev.is_some_and(|text| text.contains("E:ID_INPUT_TOUCHSCREEN=1")) {
        return true;
    }
    let name = device.file_name().unwrap_or_default();
    let name = fs::read_to_string(Path::new("/sys/class/input").join(name).join("device/name")).unwrap_or_default();
    let name = name.to_lowercase();
    ["ipts", "touchscreen", "elan", "goodix", "surface"].iter().any(|known| name.contains(known))
}

fn touchscreens() -> Vec<Screen> {
    let devices = fs::read_dir("/dev/input").into_iter().flatten().flatten().map(|entry| entry.path());
    devices
        .filter(|path| path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"event")))
        .filter(|path| is_touchscreen(path))
        .filter_map(|path| {
            let input = OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path).ok()?;
            let x = axis_range(input.as_raw_fd(), ABS_MT_POSITION_X)?;
            let y = axis_range(input.as_raw_fd(), ABS_MT_POSITION_Y)?;
            Some(Screen::new(input, x, y))
        })
        .collect()
}

/// Listens until a screen disappears (it comes back after sleep) or this program has to stop.
fn listen(screens: &mut [Screen], gestures: &mut Gestures) {
    let mut waiting: Vec<_> = screens.iter().map(|screen| PollFd::readable(screen.input.as_raw_fd())).collect();
    while !stopping() {
        if !wait_for(&mut waiting, 2000) {
            continue;
        }
        for (screen, ready) in screens.iter_mut().zip(&waiting) {
            if ready.revents & POLLIN != 0 {
                if !screen.read(gestures) {
                    return;
                }
            } else if ready.revents & POLL_GONE != 0 {
                return;
            }
        }
    }
}

fn test_eval(args: &[String]) {
    let number = |i: usize| args.get(i).and_then(|arg| arg.parse::<f64>().ok()).unwrap_or(0.0);
    let turn = number(7) as i32;
    let swipe = Swipe {
        from: rotated((number(0), number(1)), turn),
        to: rotated((number(2), number(3)), turn),
        ms: number(4),
        fingers: number(5) as usize,
    };
    println!("{}", classify(&swipe, number(6) != 0.0, number(8) != 0.0).map_or("none", Action::name));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut gestures = Gestures { line: DragLine::new(), last_fired: f64::NEG_INFINITY };
    match args.first().map(String::as_str) {
        Some("--test-eval") if args.len() >= 8 => return test_eval(&args[1..]),
        Some("--replay") => {
            stop_on_signals();
            // SAFETY: nothing else in this program uses standard input.
            let input = unsafe { File::from_raw_fd(0) };
            return listen(&mut [Screen::new(input, (0, 10000), (0, 10000))], &mut gestures);
        }
        _ => {}
    }
    stop_on_signals();
    while !stopping() {
        let mut screens = touchscreens();
        if screens.is_empty() {
            sleep(Duration::from_secs(3));
            continue;
        }
        listen(&mut screens, &mut gestures);
        drop(screens);
        sleep(Duration::from_secs(1));
    }
}
