//! Touch controls and gesture translation for Ember OS Desktop on Linux.
//!
//! Ember OS compiles its touch handler (`android.h`) out of desktop Linux builds.
//! This state machine translates raw normalized SDL touch finger events into:
//! - Tap (release without dragging) -> left click
//! - Natural swipe (dominant-axis lock) -> mouse wheel steps (up/down/left/right)
//! - Long press (550 ms stationary hold) -> right click (options / menu)
//! - Two-finger tap -> Escape (Back)
//! - System edge drags (starting inside AshlarOS edge strips) -> suppressed so
//!   AshlarOS edge swipes work cleanly without scrolling Ember at the same time.

pub const SDL_BUTTON_LEFT: u8 = 1;
pub const SDL_BUTTON_RIGHT: u8 = 3;

pub const SLOP: f32 = 0.025;
pub const STEP_Y: f32 = 0.07;
pub const STEP_X: f32 = 0.105;
pub const LONG_PRESS_MS: u64 = 550;
pub const TWO_FINGER_MS: u64 = 450;
pub const TWO_FINGER_SLOP: f32 = 0.06;
pub const EDGE: f32 = 0.055;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Click { button: u8, x: f32, y: f32, window_id: u32 },
    Wheel { x: i32, y: i32, window_id: u32 },
    Back { window_id: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug)]
struct Finger {
    id: i64,
    x0: f32,
    y0: f32,
    x: f32,
    y: f32,
}

#[derive(Debug, Default)]
pub struct TouchState {
    active: Vec<Finger>,
    peak_fingers: usize,
    t0: u64,
    window_id: u32,
    axis: Option<Axis>,
    carry_x: f32,
    carry_y: f32,
    moved: bool,
    two_finger_moved: bool,
    edge_drag: bool,
    long_pressed: bool,
}

fn is_system_edge(x: f32, y: f32) -> bool {
    x >= 1.0 - EDGE || y <= EDGE || y >= 1.0 - EDGE
}

impl TouchState {
    pub fn new() -> Self {
        Self::default()
    }

    fn reset(&mut self) {
        self.active.clear();
        self.peak_fingers = 0;
        self.t0 = 0;
        self.window_id = 0;
        self.axis = None;
        self.carry_x = 0.0;
        self.carry_y = 0.0;
        self.moved = false;
        self.two_finger_moved = false;
        self.edge_drag = false;
        self.long_pressed = false;
    }

    pub fn finger_down(&mut self, id: i64, x: f32, y: f32, now_ms: u64, window_id: u32) {
        if self.active.is_empty() {
            self.reset();
            self.t0 = now_ms;
            self.window_id = window_id;
        } else if window_id != 0 {
            self.window_id = window_id;
        }
        if let Some(f) = self.active.iter_mut().find(|f| f.id == id) {
            f.x0 = x;
            f.y0 = y;
            f.x = x;
            f.y = y;
        } else {
            self.active.push(Finger { id, x0: x, y0: y, x, y });
        }
        if self.active.len() > self.peak_fingers {
            self.peak_fingers = self.active.len();
        }
    }

    pub fn finger_motion(&mut self, id: i64, x: f32, y: f32, _now_ms: u64, window_id: u32) -> Vec<Action> {
        let mut out = Vec::new();
        if window_id != 0 {
            self.window_id = window_id;
        }
        let Some(pos) = self.active.iter().position(|f| f.id == id) else {
            return out;
        };
        let dx = x - self.active[pos].x;
        let dy = y - self.active[pos].y;
        let (x0, y0) = (self.active[pos].x0, self.active[pos].y0);
        self.active[pos].x = x;
        self.active[pos].y = y;

        let dist = (x - x0).hypot(y - y0);
        if dist > TWO_FINGER_SLOP {
            self.two_finger_moved = true;
        }
        if self.peak_fingers != 1 || self.long_pressed {
            return out;
        }

        self.carry_x += dx;
        self.carry_y += dy;

        if !self.moved && dist > SLOP {
            self.moved = true;
            if is_system_edge(x0, y0) {
                self.edge_drag = true;
            } else {
                let ax = if (x - x0).abs() >= (y - y0).abs() {
                    Axis::Horizontal
                } else {
                    Axis::Vertical
                };
                self.axis = Some(ax);
            }
        }
        if !self.moved || self.edge_drag {
            return out;
        }

        match self.axis {
            Some(Axis::Vertical) => {
                while self.carry_y <= -STEP_Y {
                    self.carry_y += STEP_Y;
                    out.push(Action::Wheel { x: 0, y: -1, window_id: self.window_id });
                }
                while self.carry_y >= STEP_Y {
                    self.carry_y -= STEP_Y;
                    out.push(Action::Wheel { x: 0, y: 1, window_id: self.window_id });
                }
            }
            Some(Axis::Horizontal) => {
                while self.carry_x <= -STEP_X {
                    self.carry_x += STEP_X;
                    out.push(Action::Wheel { x: 1, y: 0, window_id: self.window_id });
                }
                while self.carry_x >= STEP_X {
                    self.carry_x -= STEP_X;
                    out.push(Action::Wheel { x: -1, y: 0, window_id: self.window_id });
                }
            }
            None => {}
        }
        out
    }

    pub fn finger_up(&mut self, id: i64, x: f32, y: f32, now_ms: u64, window_id: u32) -> Vec<Action> {
        let mut out = Vec::new();
        if window_id != 0 {
            self.window_id = window_id;
        }
        let Some(pos) = self.active.iter().position(|f| f.id == id) else {
            return out;
        };
        let finger = self.active.remove(pos);
        let dist = (x - finger.x0).hypot(y - finger.y0);
        if dist > SLOP && self.peak_fingers == 1 {
            self.moved = true;
        }
        if dist > TWO_FINGER_SLOP {
            self.two_finger_moved = true;
        }

        if self.active.is_empty() {
            if self.peak_fingers == 1 && !self.moved && !self.long_pressed {
                out.push(Action::Click {
                    button: SDL_BUTTON_LEFT,
                    x: finger.x0,
                    y: finger.y0,
                    window_id: self.window_id,
                });
            } else if self.peak_fingers == 2
                && !self.moved
                && !self.long_pressed
                && !self.two_finger_moved
                && now_ms.saturating_sub(self.t0) <= TWO_FINGER_MS
            {
                out.push(Action::Back { window_id: self.window_id });
            }
            self.reset();
        }
        out
    }

    pub fn tick(&mut self, now_ms: u64) -> Option<Action> {
        if self.peak_fingers == 1
            && self.active.len() == 1
            && !self.moved
            && !self.long_pressed
            && now_ms.saturating_sub(self.t0) >= LONG_PRESS_MS
        {
            self.long_pressed = true;
            let f = self.active[0];
            return Some(Action::Click {
                button: SDL_BUTTON_RIGHT,
                x: f.x0,
                y: f.y0,
                window_id: self.window_id,
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_clicks_at_origin_on_release() {
        let mut s = TouchState::new();
        s.finger_down(1, 0.5, 0.4, 100, 7);
        assert!(s.finger_motion(1, 0.51, 0.41, 140, 7).is_empty());
        assert_eq!(
            s.finger_up(1, 0.51, 0.41, 180, 7),
            vec![Action::Click { button: SDL_BUTTON_LEFT, x: 0.5, y: 0.4, window_id: 7 }]
        );
    }

    #[test]
    fn vertical_swipe_scrolls_naturally() {
        let mut s = TouchState::new();
        s.finger_down(1, 0.5, 0.5, 0, 1);
        // Drag finger up -> scroll down (wheel y = -1)
        let mut acts = s.finger_motion(1, 0.5, 0.42, 30, 1);
        acts.extend(s.finger_motion(1, 0.5, 0.34, 60, 1));
        assert_eq!(
            acts,
            vec![
                Action::Wheel { x: 0, y: -1, window_id: 1 },
                Action::Wheel { x: 0, y: -1, window_id: 1 },
            ]
        );
        assert!(s.finger_up(1, 0.5, 0.34, 90, 1).is_empty());

        // Drag finger down -> scroll up (wheel y = +1)
        s.finger_down(2, 0.5, 0.3, 200, 1);
        assert_eq!(
            s.finger_motion(2, 0.5, 0.38, 240, 1),
            vec![Action::Wheel { x: 0, y: 1, window_id: 1 }]
        );
        assert!(s.finger_up(2, 0.5, 0.38, 280, 1).is_empty());
    }

    #[test]
    fn horizontal_swipe_moves_left_and_right() {
        let mut s = TouchState::new();
        s.finger_down(1, 0.6, 0.5, 0, 2);
        // Drag finger left -> A_RIGHT (wheel x = +1)
        assert_eq!(
            s.finger_motion(1, 0.48, 0.5, 40, 2),
            vec![Action::Wheel { x: 1, y: 0, window_id: 2 }]
        );
        assert!(s.finger_up(1, 0.48, 0.5, 80, 2).is_empty());

        // Drag finger right -> A_LEFT (wheel x = -1)
        s.finger_down(2, 0.4, 0.5, 200, 2);
        assert_eq!(
            s.finger_motion(2, 0.52, 0.5, 240, 2),
            vec![Action::Wheel { x: -1, y: 0, window_id: 2 }]
        );
        assert!(s.finger_up(2, 0.52, 0.5, 280, 2).is_empty());
    }

    #[test]
    fn axis_lock_ignores_minor_drift() {
        let mut s = TouchState::new();
        s.finger_down(1, 0.5, 0.5, 0, 1);
        // Dominant vertical drag with noticeable sideways drift
        let acts = s.finger_motion(1, 0.54, 0.40, 50, 1);
        assert_eq!(acts, vec![Action::Wheel { x: 0, y: -1, window_id: 1 }]);
        let acts2 = s.finger_motion(1, 0.70, 0.32, 90, 1);
        assert_eq!(acts2, vec![Action::Wheel { x: 0, y: -1, window_id: 1 }]);
        assert!(s.finger_up(1, 0.70, 0.32, 120, 1).is_empty());
    }

    #[test]
    fn long_press_fires_once_and_suppresses_tap() {
        let mut s = TouchState::new();
        s.finger_down(1, 0.3, 0.6, 1000, 3);
        assert_eq!(s.tick(1549), None);
        assert_eq!(
            s.tick(1550),
            Some(Action::Click { button: SDL_BUTTON_RIGHT, x: 0.3, y: 0.6, window_id: 3 })
        );
        assert_eq!(s.tick(1800), None);
        assert!(s.finger_up(1, 0.3, 0.6, 1900, 3).is_empty());
    }

    #[test]
    fn two_finger_tap_goes_back() {
        let mut s = TouchState::new();
        s.finger_down(1, 0.4, 0.5, 100, 4);
        s.finger_down(2, 0.6, 0.5, 130, 4);
        assert_eq!(s.tick(800), None);
        assert!(s.finger_up(1, 0.41, 0.51, 200, 4).is_empty());
        assert_eq!(s.finger_up(2, 0.59, 0.49, 250, 4), vec![Action::Back { window_id: 4 }]);
    }

    #[test]
    fn two_finger_drag_or_slow_hold_cancels_back() {
        let mut s = TouchState::new();
        s.finger_down(1, 0.4, 0.5, 100, 4);
        s.finger_down(2, 0.6, 0.5, 120, 4);
        assert!(s.finger_motion(1, 0.4, 0.6, 160, 4).is_empty());
        assert!(s.finger_up(1, 0.4, 0.6, 200, 4).is_empty());
        assert!(s.finger_up(2, 0.6, 0.5, 220, 4).is_empty());

        s.finger_down(1, 0.4, 0.5, 1000, 4);
        s.finger_down(2, 0.6, 0.5, 1020, 4);
        assert!(s.finger_up(1, 0.4, 0.5, 1600, 4).is_empty());
        assert!(s.finger_up(2, 0.6, 0.5, 1610, 4).is_empty());
    }

    #[test]
    fn three_finger_gesture_is_ignored() {
        let mut s = TouchState::new();
        s.finger_down(1, 0.3, 0.5, 0, 1);
        s.finger_down(2, 0.5, 0.5, 10, 1);
        s.finger_down(3, 0.7, 0.5, 20, 1);
        assert!(s.finger_motion(1, 0.1, 0.5, 50, 1).is_empty());
        assert!(s.finger_up(1, 0.1, 0.5, 80, 1).is_empty());
        assert!(s.finger_up(2, 0.5, 0.5, 90, 1).is_empty());
        assert!(s.finger_up(3, 0.7, 0.5, 100, 1).is_empty());
    }

    #[test]
    fn system_edge_drag_is_suppressed_but_edge_tap_clicks() {
        let mut s = TouchState::new();
        // Drag inward from right edge (AshlarOS Side Rail)
        s.finger_down(1, 0.98, 0.5, 0, 1);
        assert!(s.finger_motion(1, 0.75, 0.5, 60, 1).is_empty());
        assert!(s.finger_up(1, 0.75, 0.5, 100, 1).is_empty());

        // Drag up from bottom edge (AshlarOS home/cascade/keyboard)
        s.finger_down(2, 0.5, 0.97, 200, 1);
        assert!(s.finger_motion(2, 0.5, 0.75, 260, 1).is_empty());
        assert!(s.finger_up(2, 0.5, 0.75, 300, 1).is_empty());

        // Stationary tap near the bottom edge (e.g. Ember footer button) still clicks
        s.finger_down(3, 0.5, 0.96, 400, 1);
        assert_eq!(
            s.finger_up(3, 0.5, 0.96, 460, 1),
            vec![Action::Click { button: SDL_BUTTON_LEFT, x: 0.5, y: 0.96, window_id: 1 }]
        );
    }
}
