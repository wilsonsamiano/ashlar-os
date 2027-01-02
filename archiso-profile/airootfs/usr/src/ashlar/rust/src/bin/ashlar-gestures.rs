//! ashlar-gestures — touchscreen gestures for AshlarOS (Surface Go 2 + Wayfire)
//!
//!   - Right edge swipe in                        side rail
//!   - Top edge drag straight down (>38%)         close the active window
//!   - Top edge drag down, veer left/right        snap the active window to that side
//!   - Bottom edge, cover off, left or right     the windows slide with the finger, then the next or previous one
//!   - Bottom edge, cover off, short swipe up     Home
//!   - Bottom edge, cover off, swipe up and hold  Cascade 3D
//!   - Bottom edge, cover on, quick swipe up      KeyboardPOP
//!   - Bottom edge, cover on, swipe up and hold   Tile Home
//!   - 3 or more fingers left or right            previous and next window
//!   - Touchpad, 2 fingers left or right          the windows slide with the fingers, as along the bottom of the screen
//!   - Touchpad, 3 fingers left or right          previous and next window
//!   - Touchpad, 3 fingers up                     Cascade 3D
//!   - Touchpad, 2 fingers while Cascade is open  the cards follow, as a finger on the screen does
//!
//! Side panels, the window pulled down from the top edge, and the cover-off bottom window slide
//! follow the finger: positions stream to ashlar-shell while the swipe is in progress. The same
//! line carries a two-finger touchpad swipe to Cascade (`cascade begin|move|end|cancel`), or, while
//! Cascade is closed, a sideways one to the same window slide (`slide begin|move|end|cancel`). The
//! whole width of the pad is the width of the screen. Once the windows slide, the shell asks palm
//! rejection to take those fingers from the pointer, so the app below does not also scroll sideways.
//!
//! In Portrait Game Mode ($XDG_RUNTIME_DIR/ashlar-gamemode exists) one-finger edge swipes do
//! nothing, so that thumbs on a telescoping controller never set them off, and so it is while one of Ember's games
//! with a stick on the screen is in front. Two fingers in from the
//! right edge open the side rail.
//!
//! Test hooks:
//!   --test-eval sx0 sy0 sx sy dt_ms fingers gamemode [transform] [keyboard-away]   print what a swipe would do
//!   --test-pad dx_mm dy_mm fingers                                 print what a touchpad swipe would do
//!   --replay                                                       read touch events from stdin
//!   --replay-pad                                                   read touchpad events from stdin

use ashlar_native::device::Device;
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
use std::path::{Path, PathBuf};
use std::time::Duration;

const SLOTS: usize = 16;

// Parts of the screen's width or height
const EDGE: f64 = 0.055;
const EDGE_TRAVEL: f64 = 0.12;
/// How far up from the bottom edge a short swipe must go in tablet mode (about 12 mm landscape, 18 mm portrait).
const HOME_TRAVEL: f64 = 0.08;
/// How much of the screen, from the bottom, a sideways swipe may start in and still change windows.
/// Wilson wants only the very edge, about 4 mm: a fifth of the screen got in the way of the apps.
const BOTTOM_SWITCH: f64 = 0.03;
const TOP_CLOSE_TRAVEL: f64 = 0.38;
const MULTI_TRAVEL: f64 = 0.14;
/// Extra cushion around KeyboardPOP so edge-key typing/swiping never triggers OS gestures.
const KB_PAD: f64 = 0.015;
const DRAG_START: f64 = 0.012;
/// How far a bottom swipe must travel before the windows start following the finger.
const SLIDE_START: f64 = 0.02;
/// Sooner than an app starts moving its own window by the title bar
const PULL_START: f64 = 0.006;

const HOLD_MS: f64 = 280.0;
/// How long a finger must pause after swiping up from the bottom edge before Cascade opens while still down.
const PAUSE_MS: f64 = 120.0;
/// Tiny movement tolerated while holding a finger still (about 2 mm on a 10" screen).
const PAUSE_SLOP: f64 = 0.015;
const COOLDOWN_MS: f64 = 420.0;
const SIDEWAYS_RATIO: f64 = 1.4;
/// How far three fingers must travel on the touchpad. Shorter than this is a click, not a swipe.
const PAD_SWIPE_MM: f64 = 16.0;
/// Two fingers must move this far before Cascade follows them, so a tap still clicks.
const PAD_FOLLOW_MM: f64 = 2.0;
/// How far two fingers must travel sideways, and further than up or down, before the windows slide with them.
const PAD_SLIDE_MM: f64 = 6.0;
/// How far two fingers must travel up or down, further than sideways, before that swipe stays a scroll.
const PAD_SCROLL_MM: f64 = 12.0;
const PAD_CLONE: &str = "Ashlar Palm Touchpad";
const PAD_REAL: &str = "Microsoft Surface Keyboard Touchpad";

// From linux/input-event-codes.h
const EV_SYN: u16 = 0;
const EV_ABS: u16 = 3;
const SYN_REPORT: u16 = 0;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const O_NONBLOCK: i32 = 0o4000;
/// A dropped finger shorter than this is the touchpad losing a contact, not the hand lifting.
const PAD_BLIP_MS: f64 = 48.0;
const EVENT_SIZE: usize = 24;

fn now_ms() -> f64 {
    now_s() * 1000.0
}

fn game_mode() -> bool {
    runtime_dir().join("ashlar-gamemode").exists() || stick_game()
}

/// One of Ember's games with a stick on the screen is in front (`ember_touch_preload.rs` says so): the left thumb
/// rests where a sideways swipe changes windows. Or a card of Solitaire is held. Checked by name, as another program may have its number by now.
fn stick_game() -> bool {
    running("ashlar-stick-game.pid")
        .and_then(|pid| fs::read_link(format!("/proc/{pid}/exe")).ok())
        .is_some_and(|program| program.file_name().is_some_and(|name| name.to_string_lossy().starts_with("ember-") || name == "ashlar-play"))
}

/// Edge swipes must not reach the shell from the lock screen, while the screen is off, or while the touchpad belongs to
/// another computer.
fn gestures_blocked() -> bool {
    screen_locked() || running("ashlar-blackout.pid").is_some() || ashlar_native::share::is_using()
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
    /// `true` only opens Home (tablet mode); `false` toggles it (cover on).
    Home(bool),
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
            Self::Home(_) => "home",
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
            Self::Home(true) => (Some(("home", "open")), "/usr/local/bin/ashlar-home open"),
            Self::Home(false) => (Some(("home", "toggle")), "/usr/local/bin/ashlar-home toggle"),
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
    // With the cover off, the bottom edge is the iPad/iPhone gesture: sideways changes windows,
    // a short quick swipe up brings up Home, and swiping up and holding opens Cascade. With the
    // cover on, up still opens the keyboard or, held, Tile Home.
    if y0 >= 1.0 - EDGE {
        if keyboard_away {
            if -dy >= HOME_TRAVEL && along > across {
                return Some(if swipe.ms >= HOLD_MS { Action::Cascade } else { Action::Home(true) });
            }
        } else if -dy >= EDGE_TRAVEL && along > across {
            return Some(if swipe.ms >= HOLD_MS { Action::Home(false) } else { Action::Keyboard });
        }
    }
    None
}

/// A finished three-finger swipe on the touchpad. `dx` and `dy` are millimetres from where the
/// fingers landed. Right is positive. Down, toward the front of the pad and away from the keys, is
/// positive, so up is negative. Left is the next window and right the previous, as on the screen.
/// Up opens Cascade.
fn classify_pad(dx: f64, dy: f64, fingers: usize) -> Option<Action> {
    if fingers < 3 {
        return None;
    }
    let (across, along) = (dx.abs(), dy.abs());
    if across >= PAD_SWIPE_MM && across >= along * SIDEWAYS_RATIO {
        return Some(if dx < 0.0 { Action::NextWindow } else { Action::PrevWindow });
    }
    if -dy >= PAD_SWIPE_MM && along >= across * SIDEWAYS_RATIO {
        return Some(Action::Cascade);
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
        self.deliver(&message)
    }

    /// `x` and `y` are millimetres. Right and down are positive.
    fn send_xy(&self, surface: &str, phase: &str, x: f64, y: f64) -> bool {
        self.deliver(&format!("{surface} {phase} {x:.2} {y:.2}"))
    }

    fn deliver(&self, message: &str) -> bool {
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
    /// Where and since when the finger stopped moving, for swipe-up-and-hold in tablet mode.
    still_at: Option<(f64, f64)>,
    still_since: f64,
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
    /// Swipe-up-and-hold already opened Cascade while this finger is still down.
    hold_fired: bool,
    /// Normalized bounds of KeyboardPOP and the touchpad on the screen when this touch started.
    keyboard: Vec<(f64, f64, f64, f64)>,
    /// First finger landed on one of them, so this entire touch belongs to it.
    on_keyboard: bool,
    /// True in `--replay` mode so tests only query Wayfire if it lives in their runtime dir.
    replay: bool,
    // The last sample, for the speed at which the finger lets go
    drag_x: f64,
    drag_ms: f64,
    drag_speed: f64,
}

/// What stays the same for all touchscreens
struct Gestures {
    line: DragLine,
    last_fired: f64,
    wayfire: ashlar_native::wayfire::Wayfire,
}

impl Gestures {
    fn keyboard_rects(&mut self, replay: bool) -> Vec<(f64, f64, f64, f64)> {
        if let Ok(val) = std::env::var("ASHLAR_GESTURE_KEYBOARD_RECT") {
            let trimmed = val.trim();
            if trimmed.is_empty() || trimmed == "none" {
                return Vec::new();
            }
            let parts: Vec<f64> = trimmed.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            return if let [left, top, right, bottom] = parts[..] { vec![(left, top, right, bottom)] } else { Vec::new() };
        }
        if replay {
            let rt = runtime_dir();
            let in_rt = std::env::var_os("WAYFIRE_SOCKET")
                .is_some_and(|sock| Path::new(&sock).starts_with(&rt));
            if !in_rt {
                return Vec::new();
            }
        }
        let Some(views) = self.wayfire.call("window-rules/list-views", ashlar_native::json::object([])) else { return Vec::new() };
        let Some(outputs) = self.wayfire.call("window-rules/list-outputs", ashlar_native::json::object([])) else { return Vec::new() };
        let rect = |app_id| ashlar_native::wayfire::view_rect(&views, &outputs, app_id);
        ["keyboardpop", "ashlar-touchpad"].into_iter().filter_map(rect).collect()
    }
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
            hold_fired: false,
            keyboard: Vec::new(),
            on_keyboard: false,
            replay: false,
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
                    self.hold_fired = false;
                    self.on_keyboard = false;
                    self.keyboard = gestures.keyboard_rects(self.replay);
                }
                let now = now_ms();
                self.fingers[self.slot] = Some(Finger {
                    raw_x: None,
                    raw_y: None,
                    path: None,
                    since_ms: now,
                    still_at: None,
                    still_since: now,
                });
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
                let now = now_ms();
                for slot in 0..SLOTS {
                    let Some(finger) = &mut self.fingers[slot] else { continue };
                    let (Some(x), Some(y)) = (finger.raw_x, finger.raw_y) else { continue };
                    let at = rotated((x, y), self.rotation);
                    let first = finger.path.is_none();
                    let from = finger.path.map_or(at, |(from, _)| from);
                    if first
                        && self.drag.is_none()
                        && self.keyboard.iter().any(|kb| ashlar_native::wayfire::rect_contains(*kb, at, KB_PAD))
                    {
                        self.on_keyboard = true;
                    }
                    if !finger.still_at.is_some_and(|anchor| (at.0 - anchor.0).hypot(at.1 - anchor.1) <= PAUSE_SLOP) {
                        finger.still_at = Some(at);
                        finger.still_since = now;
                    }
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
        if self.on_keyboard {
            return;
        }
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
        if self.drag.is_some() || self.slide_no || !self.away || self.on_keyboard {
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

    /// When a tablet-mode bottom swipe-up-and-hold should open Cascade while the finger is still down.
    fn hold_deadline(&self, last_fired: f64) -> Option<f64> {
        if !self.away || self.hold_fired || self.drag.is_some() || self.on_keyboard {
            return None;
        }
        if self.down() != 1 || self.most_fingers != 1 || game_mode() || gestures_blocked() {
            return None;
        }
        let finger = self.fingers.iter().flatten().next()?;
        let (from, at) = finger.path?;
        if from.1 < 1.0 - EDGE {
            return None;
        }
        let (dx, dy) = (at.0 - from.0, at.1 - from.1);
        if -dy < HOME_TRAVEL || dy.abs() <= dx.abs() {
            return None;
        }
        Some((finger.since_ms + HOLD_MS).max(finger.still_since + PAUSE_MS).max(last_fired + COOLDOWN_MS))
    }

    /// Opens Cascade as soon as the finger has swiped up from the bottom edge and paused long enough.
    fn check_hold(&mut self, gestures: &mut Gestures) {
        let Some(deadline) = self.hold_deadline(gestures.last_fired) else { return };
        let now = now_ms();
        if now < deadline {
            return;
        }
        self.hold_fired = true;
        gestures.last_fired = now;
        Action::Cascade.run();
    }

    fn lifted(&mut self, finger: Option<Finger>, gestures: &mut Gestures) {
        let now = now_ms();
        let swipe = finger.and_then(|finger| {
            let (from, to) = finger.path?;
            Some(Swipe { from, to, ms: now - finger.since_ms, fingers: self.most_fingers })
        });
        let away = self.away;
        let on_keyboard = self.on_keyboard;
        let hold_fired = self.hold_fired;
        let action = || {
            if on_keyboard || hold_fired {
                return None;
            }
            swipe.as_ref().and_then(|swipe| classify(swipe, game_mode(), away)).filter(|_| !gestures_blocked())
        };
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
            self.on_keyboard = false;
            self.hold_fired = false;
        }
    }

    /// The screen is gone, or this program ends, with a finger still on it: nothing stays halfway.
    fn abandon(&mut self, line: &DragLine) {
        match self.drag.take() {
            Some(Drag::Rail) => line.send(Drag::Rail, "end", self.drag_x, 0.0),
            Some(Drag::Window) => line.send(Drag::Window, "cancel", 0.0, 0.0),
            Some(Drag::Slide) => line.send(Drag::Slide, "cancel", self.drag_x, 0.0),
            None => false,
        };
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

/// Lowest and highest value of an axis, and how many units make a millimetre.
fn axis_info(fd: RawFd, axis: u16) -> Option<(i32, i32, i32)> {
    unsafe extern "C" {
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    }
    let mut info = [0i32; 6]; // struct input_absinfo: value, minimum, maximum, fuzz, flat, resolution
    let request = (2 << 30) | (24 << 16) | (0x45 << 8) | (0x40 + c_ulong::from(axis)); // EVIOCGABS(axis)
    // SAFETY: the kernel writes one struct input_absinfo, which is what `info` has room for.
    let done = unsafe { ioctl(fd, request, info.as_mut_ptr()) };
    // A pad that does not say its resolution is the Type Cover, which is 32 units per millimetre.
    let resolution = if info[5] > 0 { info[5] } else { 32 };
    (done == 0 && info[2] > info[1]).then_some((info[1], info[2], resolution))
}

fn axis_range(fd: RawFd, axis: u16) -> Option<(i32, i32)> {
    axis_info(fd, axis).map(|(min, max, _)| (min, max))
}

fn device_name(file: &File) -> String {
    unsafe extern "C" {
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    }
    let mut buf = [0u8; 256];
    let request = (2 << 30) | ((buf.len() as c_ulong) << 16) | ((b'E' as c_ulong) << 8) | 0x06; // EVIOCGNAME
    // SAFETY: the kernel writes a C string of at most `buf`'s length.
    let done = unsafe { ioctl(file.as_raw_fd(), request, buf.as_mut_ptr()) };
    if done < 0 {
        return String::new();
    }
    let end = buf.iter().position(|byte| *byte == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// What udev found out about it
fn udev_says(device: &Path) -> Option<String> {
    fs::metadata(device).ok().and_then(|data| {
        let id = data.rdev();
        let major = ((id >> 8) & 0xfff) | ((id >> 32) & !0xfff);
        let minor = (id & 0xff) | ((id >> 12) & !0xff);
        fs::read_to_string(format!("/run/udev/data/c{major}:{minor}")).ok()
    })
}

fn is_touchscreen(device: &Path) -> bool {
    let udev = udev_says(device);
    // The Type Cover's name contains "surface", which used to count as the screen.
    if udev.as_ref().is_some_and(|text| text.contains("E:ID_INPUT_TOUCHPAD=1")) {
        return false;
    }
    if udev.as_ref().is_some_and(|text| text.contains("E:ID_INPUT_TOUCHSCREEN=1")) {
        return true;
    }
    let name = device.file_name().unwrap_or_default();
    let name = fs::read_to_string(Path::new("/sys/class/input").join(name).join("device/name")).unwrap_or_default();
    let name = name.to_lowercase();
    if name.contains("touchpad") {
        return false;
    }
    ["ipts", "touchscreen", "elan", "goodix", "surface"].iter().any(|known| name.contains(known))
}

/// Where the fingers are on the touchpad, in millimetres. 0 is the left and the edge by the keys.
#[derive(Clone, Copy)]
struct Contact {
    x: Option<f64>,
    y: Option<f64>,
}

enum PadInput {
    File(File),
    Socket(UnixStream),
}

impl PadInput {
    fn as_raw_fd(&self) -> RawFd {
        match self {
            Self::File(file) => file.as_raw_fd(),
            Self::Socket(stream) => stream.as_raw_fd(),
        }
    }

    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::File(file) => file.read(buf),
            Self::Socket(stream) => stream.read(buf),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum PadSource {
    Feed(PathBuf),
    Device(PathBuf),
}

/// The Type Cover. Palm rejection keeps the real pad and streams un-stolen events over its socket
/// so stealing slide fingers from the pointer never cuts off the gesture. It never grabs.
struct Pad {
    input: PadInput,
    source: Option<PadSource>,
    x_min: i32,
    y_min: i32,
    x_res: f64,
    y_res: f64,
    /// How wide the pad is. Two fingers across all of it slide the windows a whole screen.
    width_mm: f64,
    slot: usize,
    fingers: [Option<Contact>; SLOTS],
    last_x: [Option<f64>; SLOTS],
    last_y: [Option<f64>; SLOTS],
    /// 2 while Cascade follows. 3 while a swipe may switch windows or open Cascade.
    /// 4 while two fingers have not yet shown whether they scroll or slide, 5 while the windows slide.
    gesture: u8,
    origin: Option<(f64, f64)>,
    last: (f64, f64),
    /// Cascade has been told this swipe began.
    begun: bool,
    /// These fingers went down while Cascade was closed, so they keep scrolling.
    scrolling: bool,
    /// When one of the two fingers last disappeared. 0 while both are down.
    odd_since: f64,
    // The last slide sample, in parts of the screen, for the speed at which the fingers let go
    slide_x: f64,
    slide_ms: f64,
    slide_speed: f64,
    carry: [u8; EVENT_SIZE],
    carried: usize,
}

impl Pad {
    fn open(source: &PadSource) -> Option<Self> {
        match source {
            PadSource::Device(path) => {
                let input = OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path).ok()?;
                let (x_min, x_max, x_res) = axis_info(input.as_raw_fd(), ABS_MT_POSITION_X)?;
                let (y_min, _, y_res) = axis_info(input.as_raw_fd(), ABS_MT_POSITION_Y)?;
                let width_mm = f64::from(x_max - x_min) / f64::from(x_res);
                Some(Self::new(
                    PadInput::File(input),
                    Some(source.clone()),
                    (x_min, y_min),
                    (f64::from(x_res), f64::from(y_res)),
                    width_mm,
                ))
            }
            PadSource::Feed(path) => {
                let mut stream = UnixStream::connect(path).ok()?;
                stream.set_read_timeout(Some(Duration::from_millis(250))).ok()?;
                let mut header = [0u8; 24];
                stream.read_exact(&mut header).ok()?;
                let int = |i: usize| i32::from_ne_bytes([header[i], header[i + 1], header[i + 2], header[i + 3]]);
                let (x_min, x_max, x_res, y_min, _y_max, y_res) =
                    (int(0), int(4), int(8), int(12), int(16), int(20));
                if x_max <= x_min || x_res <= 0 || y_res <= 0 {
                    return None;
                }
                stream.set_nonblocking(true).ok()?;
                let width_mm = f64::from(x_max - x_min) / f64::from(x_res);
                Some(Self::new(
                    PadInput::Socket(stream),
                    Some(source.clone()),
                    (x_min, y_min),
                    (f64::from(x_res), f64::from(y_res)),
                    width_mm,
                ))
            }
        }
    }

    /// The Type Cover's axes, so a replay is in the same millimetres as the tablet.
    fn replay(input: File) -> Self {
        Self::new(PadInput::File(input), None, (0, 0), (32.0, 32.0), 100.0)
    }

    fn new(input: PadInput, source: Option<PadSource>, (x_min, y_min): (i32, i32), (x_res, y_res): (f64, f64), width_mm: f64) -> Self {
        Self {
            input,
            source,
            x_min,
            y_min,
            x_res,
            y_res,
            width_mm: width_mm.max(20.0),
            slot: 0,
            fingers: [None; SLOTS],
            last_x: [None; SLOTS],
            last_y: [None; SLOTS],
            gesture: 0,
            origin: None,
            last: (0.0, 0.0),
            begun: false,
            scrolling: false,
            odd_since: 0.0,
            slide_x: 0.0,
            slide_ms: 0.0,
            slide_speed: 0.0,
            carry: [0; EVENT_SIZE],
            carried: 0,
        }
    }

    fn event(&mut self, kind: u16, code: u16, value: i32) {
        let mm = |value: i32, min: i32, res: f64| f64::from(value - min) / res;
        match (kind, code) {
            (EV_ABS, ABS_MT_SLOT) => {
                if let Some(slot) = usize::try_from(value).ok().filter(|slot| *slot < SLOTS) {
                    self.slot = slot;
                }
            }
            (EV_ABS, ABS_MT_TRACKING_ID) if value < 0 => self.fingers[self.slot] = None,
            (EV_ABS, ABS_MT_TRACKING_ID) => {
                self.fingers[self.slot] = Some(Contact { x: self.last_x[self.slot], y: self.last_y[self.slot] });
            }
            (EV_ABS, ABS_MT_POSITION_X) => {
                let x = mm(value, self.x_min, self.x_res);
                self.last_x[self.slot] = Some(x);
                if let Some(finger) = &mut self.fingers[self.slot] {
                    finger.x = Some(x);
                }
            }
            (EV_ABS, ABS_MT_POSITION_Y) => {
                let y = mm(value, self.y_min, self.y_res);
                self.last_y[self.slot] = Some(y);
                if let Some(finger) = &mut self.fingers[self.slot] {
                    finger.y = Some(y);
                }
            }
            // A lift is a tracking id going away. Touch going up while the slots are still filled is a
            // report the pad sends in the same frame as the positions, and it must not throw those away.
            _ => {}
        }
    }

    /// How many fingers have a place, and their centre.
    fn placed(&self) -> (usize, (f64, f64)) {
        let mut count = 0usize;
        let mut sum = (0.0, 0.0);
        for finger in self.fingers.iter().flatten() {
            if let (Some(x), Some(y)) = (finger.x, finger.y) {
                count += 1;
                sum.0 += x;
                sum.1 += y;
            }
        }
        if count == 0 { (0, (0.0, 0.0)) } else { (count, (sum.0 / count as f64, sum.1 / count as f64)) }
    }

    fn clear(&mut self) {
        self.gesture = 0;
        self.origin = None;
        self.begun = false;
        self.odd_since = 0.0;
    }

    /// One finger missing for a moment. The gesture keeps going until that lasts.
    fn finger_blip(&mut self, count: usize) -> bool {
        if count != 1 {
            return false;
        }
        let now = now_ms();
        if self.odd_since == 0.0 {
            self.odd_since = now;
        }
        now - self.odd_since < PAD_BLIP_MS
    }

    fn delta(&self) -> (f64, f64) {
        self.origin.map(|origin| (self.last.0 - origin.0, self.last.1 - origin.1)).unwrap_or((0.0, 0.0))
    }

    fn finish_switch(&mut self, gestures: &mut Gestures) {
        let (dx, dy) = self.delta();
        self.clear();
        if gestures_blocked() {
            return;
        }
        let Some(action) = classify_pad(dx, dy, 3) else { return };
        // Two fingers move through Cascade. A sideways swipe must not also change the window behind the cards.
        if cascade_open() && matches!(action, Action::NextWindow | Action::PrevWindow) {
            return;
        }
        let now = now_ms();
        if now - gestures.last_fired < COOLDOWN_MS {
            return;
        }
        gestures.last_fired = now;
        action.run();
    }

    fn finish_follow(&mut self, gestures: &Gestures) {
        if self.begun {
            let (dx, dy) = self.delta();
            gestures.line.send_xy("cascade", "end", dx, dy);
        }
        self.clear();
    }

    fn cancel_follow(&mut self, gestures: &Gestures) {
        if self.begun {
            gestures.line.send_xy("cascade", "cancel", 0.0, 0.0);
        }
        self.clear();
    }

    /// `at` is where the fingers are now. Cascade hears how far that is from where they started.
    fn follow(&mut self, at: (f64, f64), gestures: &Gestures) {
        let Some(origin) = self.origin else { return };
        let (dx, dy) = (at.0 - origin.0, at.1 - origin.1);
        if !self.begun {
            if dx.hypot(dy) < PAD_FOLLOW_MM {
                return;
            }
            if !gestures.line.send_xy("cascade", "begin", 0.0, 0.0) {
                return;
            }
            self.begun = true;
        }
        gestures.line.send_xy("cascade", "move", dx, dy);
    }

    /// Where the fingers are, as a part of the screen's width. The slide only uses how far that moved.
    fn slide_at(&self, at: (f64, f64)) -> f64 {
        let origin = self.origin.map_or(at.0, |origin| origin.0);
        0.5 + (at.0 - origin) / self.width_mm
    }

    /// Two fingers that have not yet shown whether they scroll or slide.
    fn decide_slide(&mut self, at: (f64, f64), gestures: &Gestures) {
        let Some(origin) = self.origin else { return };
        let (across, along) = ((at.0 - origin.0).abs(), (at.1 - origin.1).abs());
        // A sideways swipe starts with the fingers pressing down. That is not a scroll. The windows
        // slide once sideways leads, even when the swipe also drifted. Scrolling keeps the swipe only
        // after up or down has gone further than sideways, and far enough to mean it.
        if along >= PAD_SCROLL_MM && along > across {
            self.clear();
            self.scrolling = true;
            return;
        }
        if across < PAD_SLIDE_MM || across <= along {
            return;
        }
        // `begin` carries where the fingers landed, so the first move includes the whole travel.
        if game_mode() || gestures_blocked() || !gestures.line.send(Drag::Slide, "begin", 0.5, 0.0) {
            self.clear();
            self.scrolling = true;
            return;
        }
        self.gesture = 5;
        self.slide_x = self.slide_at(at);
        self.slide_ms = now_ms();
        self.slide_speed = 0.0;
        self.slide(at, gestures);
    }

    fn slide(&mut self, at: (f64, f64), gestures: &Gestures) {
        let x = self.slide_at(at);
        let now = now_ms();
        let dt = now - self.slide_ms;
        // The sample taken in the same breath as the last one is not a flick.
        if dt >= 8.0 {
            let speed = ((x - self.slide_x) / dt * 1000.0).clamp(-8.0, 8.0);
            self.slide_speed = 0.6 * self.slide_speed + 0.4 * speed;
            self.slide_x = x;
            self.slide_ms = now;
        }
        gestures.line.send(Drag::Slide, "move", x, self.slide_speed);
    }

    /// `finish` when the fingers lifted. A third finger cancels instead.
    fn finish_slide(&mut self, gestures: &mut Gestures, finish: bool) {
        let x = self.slide_at(self.last);
        if finish {
            // Fingers that rested before lifting have no fling left in them.
            let speed = if now_ms() - self.slide_ms > 80.0 { 0.0 } else { self.slide_speed };
            gestures.line.send(Drag::Slide, "end", x, speed);
        } else {
            gestures.line.send(Drag::Slide, "cancel", x, 0.0);
        }
        gestures.last_fired = now_ms();
        self.clear();
    }

    fn report(&mut self, gestures: &mut Gestures) {
        let (count, at) = self.placed();
        if self.gesture == 3 && count < 3 {
            self.finish_switch(gestures);
            // Fingers still down belong to the swipe that just finished. They must lift before two can follow.
            if count > 0 {
                self.scrolling = true;
            }
        } else if self.gesture == 2 && count < 2 {
            self.finish_follow(gestures);
        } else if self.gesture == 5 && count != 2 {
            if self.finger_blip(count) {
                return;
            }
            self.finish_slide(gestures, count < 2);
            // The finger still down belongs to the slide that just finished.
            if count == 1 {
                self.scrolling = true;
            }
        } else if self.gesture == 4 && count != 2 {
            if self.finger_blip(count) {
                return;
            }
            self.clear();
        }
        if count == 0 {
            self.scrolling = false;
            return;
        }
        if count >= 3 {
            self.scrolling = false;
            if self.gesture == 2 {
                self.cancel_follow(gestures);
            }
            if self.gesture != 3 {
                self.gesture = 3;
                self.origin = Some(at);
            }
            self.last = at;
            return;
        }
        if count == 2 && self.gesture == 0 && !self.scrolling && !gestures_blocked() {
            // With Cascade open the cards follow. Otherwise the fingers may still slide the windows.
            self.gesture = if cascade_open() { 2 } else { 4 };
            self.origin = Some(at);
            self.begun = false;
        }
        match self.gesture {
            2 => {
                self.last = at;
                self.follow(at, gestures);
            }
            4 => {
                self.odd_since = 0.0;
                self.last = at;
                self.decide_slide(at, gestures);
            }
            5 => {
                self.odd_since = 0.0;
                self.last = at;
                self.slide(at, gestures);
            }
            _ if count == 2 => self.scrolling = true,
            _ => {}
        }
    }

    /// The touchpad is gone with fingers still on it.
    fn abandon(&mut self, gestures: &mut Gestures) {
        match self.gesture {
            2 => self.cancel_follow(gestures),
            5 => self.finish_slide(gestures, false),
            _ => {}
        }
    }

    fn read(&mut self, gestures: &mut Gestures) -> bool {
        let mut buf = [0u8; EVENT_SIZE * 65];
        buf[..self.carried].copy_from_slice(&self.carry[..self.carried]);
        let size = match self.input.read(&mut buf[self.carried..]) {
            Ok(0) => return false,
            Ok(size) => size,
            Err(error) => return matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted),
        };
        let total = self.carried + size;
        let (chunks, rem) = buf[..total].as_chunks::<EVENT_SIZE>();
        for event in chunks {
            let kind = u16::from_ne_bytes([event[16], event[17]]);
            let code = u16::from_ne_bytes([event[18], event[19]]);
            let value = i32::from_ne_bytes([event[20], event[21], event[22], event[23]]);
            self.event(kind, code, value);
            if kind == EV_SYN && code == SYN_REPORT {
                self.report(gestures);
            }
        }
        self.carry[..rem.len()].copy_from_slice(rem);
        self.carried = rem.len();
        true
    }
}

/// The un-stolen palm-rejection feed socket, or the copy/real device when that is not running.
fn pad_source() -> Option<PadSource> {
    let mut real = None;
    let mut clone = None;
    // A laptop has its own touchpad. It is only read, never taken over: libinput ignores palms on a pad of that size.
    let is_laptop = !Device::this().is_surface();
    let nodes = fs::read_dir("/dev/input").into_iter().flatten().flatten().map(|entry| entry.path());
    for path in nodes {
        if !path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"event")) {
            continue;
        }
        let Ok(file) = OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(&path) else { continue };
        match device_name(&file).as_str() {
            PAD_CLONE => clone = Some(path),
            PAD_REAL => real = Some(path),
            _ if is_laptop && real.is_none() => {
                let has_fingers = axis_range(file.as_raw_fd(), ABS_MT_POSITION_X).is_some();
                if has_fingers && udev_says(&path).is_some_and(|text| text.contains("E:ID_INPUT_TOUCHPAD=1")) {
                    real = Some(path);
                }
            }
            _ => {}
        }
    }
    let feed = runtime_dir().join(ashlar_native::PAD_FEED_SOCK);
    if clone.is_some() && feed.exists() {
        return Some(PadSource::Feed(feed));
    }
    clone.or(real).map(PadSource::Device)
}

fn cascade_open() -> bool {
    runtime_dir().join(ashlar_native::CASCADE_MARK).exists()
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

/// Listens until a screen disappears or this program has to stop, and then lets go of everything.
fn listen(screens: &mut [Screen], pad: &mut Option<Pad>, gestures: &mut Gestures, watch: bool) {
    attend(screens, pad, gestures, watch);
    screens.iter_mut().for_each(|screen| screen.abandon(&gestures.line));
    if let Some(pad) = pad {
        pad.abandon(gestures);
    }
}

/// `watch` looks again for the touchpad. Palm rejection replaces it with a copy after this starts,
/// and a touch on the screen must not put off that change. The touchpad comes and goes with the
/// cover, and does not always open: the screen never waits for it.
fn attend(screens: &mut [Screen], pad: &mut Option<Pad>, gestures: &mut Gestures, watch: bool) {
    let mut looked = 0.0;
    while !stopping() {
        if watch && now_ms() - looked >= 2000.0 {
            looked = now_ms();
            let source = pad_source();
            if pad.as_ref().and_then(|pad| pad.source.as_ref()) != source.as_ref() {
                if let Some(mut old) = pad.take() {
                    old.abandon(gestures);
                }
                *pad = source.and_then(|source| Pad::open(&source));
            }
            // The touchscreen can be later than the touchpad when the tablet starts.
            if screens.is_empty() && (pad.is_none() || !touchscreens().is_empty()) {
                return;
            }
        }
        for screen in screens.iter_mut() {
            screen.check_hold(gestures);
        }
        let now = now_ms();
        let timeout = screens
            .iter()
            .filter_map(|screen| screen.hold_deadline(gestures.last_fired))
            .map(|deadline| (deadline - now).ceil().clamp(1.0, 2000.0) as i32)
            .min()
            .unwrap_or(2000);
        let mut waiting: Vec<_> = screens.iter().map(|screen| PollFd::readable(screen.input.as_raw_fd())).collect();
        let pad_at = pad.as_ref().map(|pad| {
            waiting.push(PollFd::readable(pad.input.as_raw_fd()));
            waiting.len() - 1
        });
        if !wait_for(&mut waiting, timeout) {
            continue;
        }
        let mut pad_gone = false;
        for (index, ready) in waiting.iter().enumerate() {
            if ready.revents == 0 {
                continue;
            }
            if Some(index) == pad_at {
                let failed = ready.revents & POLLIN != 0 && !pad.as_mut().is_some_and(|pad| pad.read(gestures));
                if failed || ready.revents & POLL_GONE != 0 {
                    pad_gone = true;
                }
                continue;
            }
            if ready.revents & POLLIN != 0 && !screens[index].read(gestures) {
                return;
            }
            if ready.revents & POLL_GONE != 0 {
                return;
            }
        }
        if pad_gone {
            if let Some(mut old) = pad.take() {
                old.abandon(gestures);
            }
            if !watch {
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

fn test_pad(args: &[String]) {
    let number = |i: usize| args.get(i).and_then(|arg| arg.parse::<f64>().ok()).unwrap_or(0.0);
    println!("{}", classify_pad(number(0), number(1), number(2) as usize).map_or("none", Action::name));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut gestures = Gestures {
        line: DragLine::new(),
        last_fired: f64::NEG_INFINITY,
        wayfire: ashlar_native::wayfire::Wayfire::default(),
    };
    match args.first().map(String::as_str) {
        Some("--test-eval") if args.len() >= 8 => return test_eval(&args[1..]),
        Some("--test-pad") if args.len() >= 4 => return test_pad(&args[1..]),
        Some("--replay") => {
            stop_on_signals();
            // SAFETY: nothing else in this program uses standard input.
            let input = unsafe { File::from_raw_fd(0) };
            let mut screen = Screen::new(input, (0, 10000), (0, 10000));
            screen.replay = true;
            return listen(&mut [screen], &mut None, &mut gestures, false);
        }
        Some("--replay-pad") => {
            stop_on_signals();
            // SAFETY: nothing else in this program uses standard input.
            let input = unsafe { File::from_raw_fd(0) };
            return listen(&mut [], &mut Some(Pad::replay(input)), &mut gestures, false);
        }
        _ => {}
    }
    stop_on_signals();
    while !stopping() {
        let mut screens = touchscreens();
        let mut pad = pad_source().and_then(|source| Pad::open(&source));
        if screens.is_empty() && pad.is_none() {
            sleep(Duration::from_secs(3));
            continue;
        }
        listen(&mut screens, &mut pad, &mut gestures, true);
        drop(screens);
        drop(pad);
        sleep(Duration::from_secs(1));
    }
}
