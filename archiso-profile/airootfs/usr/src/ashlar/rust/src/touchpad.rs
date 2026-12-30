//! The touchpad on the screen: what the fingers on it mean, and the pointer it moves.
//!
//! One finger moves the pointer, faster the faster it goes. A tap clicks, and a tap that is followed at once by a
//! finger that moves drags. Two fingers scroll, and a tap with two is the right button, as on the Type Cover.

use crate::wayland::{self, Connection, DISPLAY, REGISTRY, numbers};
use crate::{PollFd, wait_for};

pub const LEFT: u32 = 0x110;
pub const RIGHT: u32 = 0x111;
/// A finger that is lifted sooner was a tap
const TAP_MS: f64 = 220.0;
/// and has moved less than this many points
const TAP_TRAVEL: f64 = 9.0;
/// So long after a tap the button stays down, in case the finger comes back to drag
pub const DRAG_WAIT_MS: u32 = 180;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Move(f64, f64),
    /// To this place, in parts of the screen
    At(f64, f64),
    Button(u32, bool),
    Scroll(f64, f64),
    /// The fingers have let go, so the page may glide on
    ScrollEnd,
    /// A mouse wheel: sideways or not, how far, and how many notches
    Wheel(bool, f64, i32),
}

struct Finger {
    id: usize,
    at: (f64, f64),
    since: f64,
}

#[derive(Default)]
pub struct Pad {
    fingers: Vec<Finger>,
    began: f64,
    travel: f64,
    most: usize,
    scrolled: bool,
    /// The left button is down because of a tap
    held: bool,
    /// and this finger came back in time, so it drags.
    drags: bool,
}

impl Pad {
    pub fn down(&mut self, id: usize, at: (f64, f64), ms: f64) -> Vec<Act> {
        self.fingers.retain(|finger| finger.id != id);
        if self.fingers.is_empty() {
            (self.began, self.travel, self.most, self.scrolled) = (ms, 0.0, 0, false);
            self.drags = self.held;
        }
        self.fingers.push(Finger { id, at, since: ms });
        self.most = self.most.max(self.fingers.len());
        // A second finger does not drag.
        if self.most > 1 { self.let_go() } else { Vec::new() }
    }

    pub fn moved(&mut self, id: usize, at: (f64, f64), ms: f64) -> Vec<Act> {
        let count = self.fingers.len();
        let Some(finger) = self.fingers.iter_mut().find(|finger| finger.id == id) else { return Vec::new() };
        let (across, down) = (at.0 - finger.at.0, at.1 - finger.at.1);
        let took = (ms - finger.since).clamp(4.0, 60.0);
        let before = self.travel;
        self.travel += across.hypot(down);
        (finger.at, finger.since) = (at, ms);
        // Until it is clear that this is no tap, the pointer stays where it is, or it would click beside its target.
        if self.travel < TAP_TRAVEL && ms - self.began < TAP_MS {
            return Vec::new();
        }
        let share = if before < TAP_TRAVEL { 0.5 } else { 1.0 };
        match (count, self.most) {
            (1, 1) => {
                let faster = speed(across.hypot(down) / took) * share;
                vec![Act::Move(across * faster, down * faster)]
            }
            (2, 2) => {
                self.scrolled = true;
                // Each of the two fingers tells its own half. The page goes along with them.
                vec![Act::Scroll(-across * 0.75, -down * 0.75)]
            }
            // The one that is left after two fingers would make the pointer jump.
            _ => Vec::new(),
        }
    }

    /// The caller calls `wait_is_over` DRAG_WAIT_MS later.
    pub fn up(&mut self, id: usize, ms: f64) -> Vec<Act> {
        let before = self.fingers.len();
        self.fingers.retain(|finger| finger.id != id);
        if before == self.fingers.len() || !self.fingers.is_empty() {
            return Vec::new();
        }
        let tap = ms - self.began < TAP_MS && self.travel < TAP_TRAVEL;
        let mut acts = Vec::new();
        if self.drags || !tap {
            acts = self.let_go(); // the end of a drag, or the first half of a double tap
        }
        self.drags = false;
        match (tap, self.most) {
            (true, 1) => {
                self.held = true;
                acts.push(Act::Button(LEFT, true));
            }
            (true, 2) => acts.extend([Act::Button(RIGHT, true), Act::Button(RIGHT, false)]),
            _ if self.scrolled => acts.push(Act::ScrollEnd),
            _ => {}
        }
        acts
    }

    /// No finger came back after a tap: the click ends.
    pub fn wait_is_over(&mut self) -> Vec<Act> {
        if self.fingers.is_empty() { self.let_go() } else { Vec::new() }
    }

    /// Also when the touchpad closes: no button may stay down.
    pub fn let_go(&mut self) -> Vec<Act> {
        self.drags = false;
        if std::mem::take(&mut self.held) { vec![Act::Button(LEFT, false)] } else { Vec::new() }
    }
}

/// How much further than the finger the pointer goes, for a finger with this speed in points per millisecond:
/// exact when it is slow, and across the whole screen with one quick swipe
fn speed(finger: f64) -> f64 {
    (0.9 + 2.4 * finger).min(4.0)
}

/// A pointer of our own (zwlr_virtual_pointer_v1). It is gone when this is dropped.
pub struct Pointer {
    desktop: Connection,
    pointer: u32,
}

impl Pointer {
    pub fn connect() -> Option<Self> {
        let mut desktop = Connection::open()?;
        let mut manager = None;
        let done = desktop.new_id();
        desktop.send(DISPLAY, 0, &numbers(&[done])); // sync
        'all: while wait_for(&mut [PollFd::readable(desktop.as_raw_fd())], 1000) {
            for (object, event, content) in desktop.receive()? {
                if object == done {
                    break 'all;
                }
                let mut content = wayland::reader(&content);
                if (object, event) == (REGISTRY, 0)
                    && let (Some(name), Some(interface)) = (content.number(), content.text())
                    && interface == "zwlr_virtual_pointer_manager_v1"
                {
                    manager = Some(name);
                }
            }
        }
        let manager = desktop.bind(manager?, "zwlr_virtual_pointer_manager_v1", 1);
        let pointer = desktop.new_id();
        desktop.send(manager, 0, &numbers(&[0, pointer])); // for the only seat
        Some(Self { desktop, pointer })
    }

    pub fn act(&mut self, act: Act, ms: f64) {
        let now = ms as u64 as u32;
        // Numbers with 8 bits behind the point
        let fixed = |number: f64| (number * 256.0).round() as i32 as u32;
        match act {
            Act::Move(across, down) => self.send(0, &[now, fixed(across), fixed(down)]),
            Act::At(across, down) => {
                let part = |part: f64| (part.clamp(0.0, 1.0) * 10_000.0) as u32;
                self.send(1, &[now, part(across), part(down), 10_000, 10_000]);
            }
            Act::Wheel(sideways, way, notches) => {
                self.send(5, &[0]); // from a wheel
                self.send(7, &[now, u32::from(sideways), fixed(way), notches as u32]);
            }
            Act::Button(button, down) => self.send(2, &[now, button, u32::from(down)]),
            Act::Scroll(across, down) => {
                self.send(5, &[1]); // from fingers
                for (axis, way) in [(0, down), (1, across)] {
                    if way != 0.0 {
                        self.send(3, &[now, axis, fixed(way)]);
                    }
                }
            }
            Act::ScrollEnd => {
                self.send(5, &[1]);
                self.send(6, &[now, 0]);
                self.send(6, &[now, 1]);
            }
        }
        self.send(4, &[]); // all of this belongs together
    }

    fn send(&mut self, request: u16, content: &[u32]) {
        self.desktop.send(self.pointer, request, &numbers(content));
    }
}

#[cfg(test)]
mod tests {
    use super::Act::*;
    use super::*;

    #[test]
    fn a_tap_clicks_and_two_taps_click_twice() {
        let mut pad = Pad::default();
        assert_eq!(pad.down(1, (50.0, 50.0), 0.0), []);
        assert_eq!(pad.moved(1, (52.0, 51.0), 30.0), []);
        assert_eq!(pad.up(1, 80.0), [Button(LEFT, true)]);
        assert_eq!(pad.wait_is_over(), [Button(LEFT, false)]);
        assert_eq!(pad.wait_is_over(), []);

        pad.down(1, (50.0, 50.0), 1000.0);
        assert_eq!(pad.up(1, 1080.0), [Button(LEFT, true)]);
        pad.down(2, (50.0, 50.0), 1160.0);
        assert_eq!(pad.wait_is_over(), [], "the finger is back");
        assert_eq!(pad.up(2, 1230.0), [Button(LEFT, false), Button(LEFT, true)]);
        assert_eq!(pad.wait_is_over(), [Button(LEFT, false)]);
    }

    #[test]
    fn a_tap_and_then_a_moving_finger_drags() {
        let mut pad = Pad::default();
        pad.down(1, (50.0, 50.0), 0.0);
        pad.up(1, 80.0);
        pad.down(1, (50.0, 50.0), 200.0);
        assert!(matches!(pad.moved(1, (80.0, 50.0), 230.0)[..], [Move(across, 0.0)] if across > 0.0));
        assert_eq!(pad.wait_is_over(), []);
        assert_eq!(pad.up(1, 900.0), [Button(LEFT, false)]);
        assert_eq!(pad.wait_is_over(), []);
    }

    #[test]
    fn two_fingers_scroll_or_click_right() {
        let mut pad = Pad::default();
        pad.down(1, (50.0, 50.0), 0.0);
        pad.down(2, (90.0, 50.0), 10.0);
        assert_eq!(pad.up(1, 90.0), []);
        assert_eq!(pad.up(2, 100.0), [Button(RIGHT, true), Button(RIGHT, false)]);

        pad.down(1, (50.0, 100.0), 1000.0);
        pad.down(2, (90.0, 100.0), 1010.0);
        assert!(matches!(pad.moved(1, (50.0, 60.0), 1040.0)[..], [Scroll(_, down)] if down > 0.0), "up shows what is below");
        pad.up(1, 1300.0);
        assert_eq!(pad.moved(2, (150.0, 60.0), 1320.0), [], "the last finger does not move the pointer");
        assert_eq!(pad.up(2, 1330.0), [ScrollEnd]);
    }

    #[test]
    fn a_second_finger_ends_a_drag_and_closing_lets_go() {
        let mut pad = Pad::default();
        pad.down(1, (50.0, 50.0), 0.0);
        pad.up(1, 80.0);
        pad.down(1, (50.0, 50.0), 150.0);
        assert_eq!(pad.down(2, (90.0, 50.0), 160.0), [Button(LEFT, false)]);
        pad.up(1, 900.0);
        pad.up(2, 900.0);
        pad.down(1, (50.0, 50.0), 2000.0);
        pad.up(1, 2050.0);
        assert_eq!(pad.let_go(), [Button(LEFT, false)]);
    }

    #[test]
    fn a_quick_finger_goes_further() {
        assert!(speed(0.05) < 1.1 && speed(1.0) > 3.0 && speed(9.0) == 4.0);
        let mut pad = Pad::default();
        pad.down(1, (0.0, 0.0), 0.0);
        let far = |acts: Vec<Act>| if let [Move(across, _)] = acts[..] { across } else { 0.0 };
        pad.moved(1, (10.0, 0.0), 300.0);
        let slow = far(pad.moved(1, (20.0, 0.0), 360.0));
        let quick = far(pad.moved(1, (30.0, 0.0), 368.0));
        assert!(quick > slow * 2.0, "{quick} {slow}");
    }
}
