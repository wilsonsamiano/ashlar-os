//! The top of the Type Cover touchpad, ignored while someone is typing.
//!
//! That touchpad reports neither contact size nor pressure, and it is shorter than the height at
//! which libinput keeps a palm strip along the edge by the keys. A hand resting there moves the
//! pointer. Contacts in that strip are dropped from the moment a typing key goes down until typing
//! has paused, and they stay dropped until the hand lifts. The rest of the pad still works, and
//! Ctrl, Alt and Super do not count, so a shortcut can still use the pad.

/// How much of the pad, from the edge nearest the keys, counts as a palm. 0 on that axis is that edge.
pub const TOP_FRACTION: f64 = 0.34;
/// How long that strip stays ignored after the last key that types.
pub const QUIET_MS: f64 = 700.0;

const SLOTS: usize = 10;

pub const EV_SYN: u16 = 0;
pub const EV_KEY: u16 = 1;
pub const EV_ABS: u16 = 3;
pub const SYN_REPORT: u16 = 0;
pub const ABS_X: u16 = 0x00;
pub const ABS_Y: u16 = 0x01;
pub const ABS_MT_SLOT: u16 = 0x2f;
pub const ABS_MT_POSITION_X: u16 = 0x35;
pub const ABS_MT_POSITION_Y: u16 = 0x36;
pub const ABS_MT_TRACKING_ID: u16 = 0x39;
pub const BTN_LEFT: u16 = 0x110;
pub const BTN_TOUCH: u16 = 0x14a;

/// Ctrl, Alt and Super. Holding one of these is a shortcut, not typing.
pub fn counts_as_typing(code: u16) -> bool {
    !matches!(code, 29 | 97 | 56 | 100 | 125 | 126)
}

/// Where the palm strip ends, in the units of the axis. `min` is the edge by the keys.
pub fn top_end(min: i32, max: i32) -> i32 {
    min + (f64::from(max - min) * TOP_FRACTION) as i32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ev {
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

pub fn ev(kind: u16, code: u16, value: i32) -> Ev {
    Ev { kind, code, value }
}

#[derive(Clone, Copy)]
struct Finger {
    id: i32,
    y: i32,
    down: bool,
    known: bool,
    palm: bool,
    sent: bool,
}

impl Finger {
    const EMPTY: Self = Self { id: -1, y: 0, down: false, known: false, palm: false, sent: false };
}

/// Decides which touchpad events reach the pointer.
pub struct Gate {
    top_end: i32,
    typing_until: f64,
    slot: usize,
    last_x: [Option<i32>; SLOTS],
    last_y: [Option<i32>; SLOTS],
    fingers: [Finger; SLOTS],
}

impl Gate {
    pub fn new(top_end: i32) -> Self {
        Self::with_slot(top_end, 0)
    }

    pub fn with_slot(top_end: i32, slot: usize) -> Self {
        Self {
            top_end,
            typing_until: f64::NEG_INFINITY,
            slot: slot.min(SLOTS - 1),
            last_x: [None; SLOTS],
            last_y: [None; SLOTS],
            fingers: [Finger::EMPTY; SLOTS],
        }
    }

    fn typing(&self, now_ms: f64) -> bool {
        now_ms < self.typing_until
    }

    /// A key went down or repeated. A press in the palm strip that is already down is cancelled.
    pub fn key(&mut self, code: u16, value: i32, now_ms: f64) -> Vec<Ev> {
        if value == 0 || !counts_as_typing(code) {
            return Vec::new();
        }
        self.typing_until = now_ms + QUIET_MS;
        let mut out = Vec::new();
        for i in 0..SLOTS {
            let finger = &mut self.fingers[i];
            if finger.sent && finger.known && finger.y < self.top_end {
                finger.palm = true;
                finger.sent = false;
                out.push(ev(EV_ABS, ABS_MT_SLOT, i as i32));
                out.push(ev(EV_ABS, ABS_MT_TRACKING_ID, -1));
            }
        }
        if !out.is_empty() {
            if !self.fingers.iter().any(|finger| finger.sent) {
                out.push(ev(EV_KEY, BTN_TOUCH, 0));
            }
            out.push(ev(EV_SYN, SYN_REPORT, 0));
        }
        out
    }

    /// Whether the pointer has been told about a finger that is still down.
    pub fn has_sent(&self) -> bool {
        self.fingers.iter().any(|finger| finger.sent)
    }

    /// The fingers down now belong to a gesture: the pointer hears them lift, and nothing more of
    /// them until they really lift.
    pub fn steal(&mut self) -> Vec<Ev> {
        let mut out = Vec::new();
        for (i, finger) in self.fingers.iter_mut().enumerate() {
            if !finger.down {
                continue;
            }
            finger.palm = true;
            if finger.sent {
                finger.sent = false;
                out.push(ev(EV_ABS, ABS_MT_SLOT, i as i32));
                out.push(ev(EV_ABS, ABS_MT_TRACKING_ID, -1));
            }
        }
        if !out.is_empty() {
            out.push(ev(EV_KEY, BTN_TOUCH, 0));
            out.push(ev(EV_SYN, SYN_REPORT, 0));
        }
        out
    }

    /// One report from the touchpad, without its closing syn. The answer includes a syn when it moved the pointer.
    pub fn frame(&mut self, events: &[Ev], now_ms: f64) -> Vec<Ev> {
        let typing = self.typing(now_ms);
        let mut lifted = [false; SLOTS];
        let mut began = [false; SLOTS];
        let mut y_set = [false; SLOTS];
        let mut x_at = [None; SLOTS];
        let mut tool = [None; SLOTS];
        let mut abs_x = None;
        let mut abs_y = None;
        let mut buttons = Vec::new();
        let mut extra = Vec::new();

        for event in events {
            if event.kind == EV_SYN {
                continue;
            }
            match (event.kind, event.code) {
                (EV_ABS, ABS_MT_SLOT) => self.slot = event.value.clamp(0, SLOTS as i32 - 1) as usize,
                (EV_ABS, ABS_MT_TRACKING_ID) if event.value < 0 => lifted[self.slot] = true,
                (EV_ABS, ABS_MT_TRACKING_ID) => {
                    began[self.slot] = true;
                    let finger = &mut self.fingers[self.slot];
                    finger.id = event.value;
                    finger.down = true;
                    finger.palm = false;
                    if let Some(y) = self.last_y[self.slot] {
                        finger.y = y;
                        finger.known = true;
                    } else {
                        finger.known = false;
                    }
                }
                (EV_ABS, ABS_MT_POSITION_Y) => {
                    self.last_y[self.slot] = Some(event.value);
                    self.fingers[self.slot].y = event.value;
                    self.fingers[self.slot].known = true;
                    y_set[self.slot] = true;
                }
                (EV_ABS, ABS_MT_POSITION_X) => {
                    self.last_x[self.slot] = Some(event.value);
                    x_at[self.slot] = Some(event.value);
                }
                (EV_ABS, 0x37) => tool[self.slot] = Some(event.value), // ABS_MT_TOOL_TYPE
                (EV_ABS, ABS_X) => abs_x = Some(event.value),
                (EV_ABS, ABS_Y) => {
                    abs_y = Some(event.value);
                    if !lifted[0] && !y_set[0] && (self.fingers[0].down || !self.fingers.iter().any(|finger| finger.down)) {
                        self.fingers[0].y = event.value;
                        self.fingers[0].known = true;
                        y_set[0] = true;
                    }
                }
                (EV_KEY, _) => buttons.push(*event),
                _ => extra.push(*event),
            }
        }

        for i in 0..SLOTS {
            let finger = &mut self.fingers[i];
            if !lifted[i] && finger.down && finger.known && typing && finger.y < self.top_end {
                finger.palm = true;
            }
        }

        let mut out = Vec::new();
        for i in 0..SLOTS {
            let finger = &mut self.fingers[i];
            if began[i] && finger.sent {
                out.push(ev(EV_ABS, ABS_MT_SLOT, i as i32));
                out.push(ev(EV_ABS, ABS_MT_TRACKING_ID, -1));
                finger.sent = false;
            }
            if lifted[i] {
                if finger.sent {
                    out.push(ev(EV_ABS, ABS_MT_SLOT, i as i32));
                    out.push(ev(EV_ABS, ABS_MT_TRACKING_ID, -1));
                }
                *finger = Finger::EMPTY;
                continue;
            }
            if finger.palm || !finger.down {
                if finger.palm && finger.sent {
                    out.push(ev(EV_ABS, ABS_MT_SLOT, i as i32));
                    out.push(ev(EV_ABS, ABS_MT_TRACKING_ID, -1));
                    finger.sent = false;
                }
                continue;
            }
            let moved = began[i] || y_set[i] || x_at[i].is_some();
            if !moved {
                continue;
            }
            let newly_sent = !finger.sent;
            if newly_sent {
                if !finger.known {
                    continue;
                }
                out.push(ev(EV_ABS, ABS_MT_SLOT, i as i32));
                out.push(ev(EV_ABS, ABS_MT_TRACKING_ID, finger.id));
                finger.sent = true;
            } else {
                out.push(ev(EV_ABS, ABS_MT_SLOT, i as i32));
            }
            if let Some(x) = if newly_sent { x_at[i].or(self.last_x[i]) } else { x_at[i] } {
                out.push(ev(EV_ABS, ABS_MT_POSITION_X, x));
            }
            if newly_sent || y_set[i] {
                out.push(ev(EV_ABS, ABS_MT_POSITION_Y, finger.y));
            }
            if let Some(kind) = tool[i] {
                out.push(ev(EV_ABS, 0x37, kind));
            }
        }

        if self.fingers[0].sent {
            if let Some(x) = abs_x {
                out.push(ev(EV_ABS, ABS_X, x));
            }
            if let Some(y) = abs_y {
                out.push(ev(EV_ABS, ABS_Y, y));
            }
        }

        let any_sent = self.fingers.iter().any(|finger| finger.sent);
        let any_palm = self.fingers.iter().any(|finger| finger.palm && finger.down);
        let released = out.iter().any(|event| event.code == ABS_MT_TRACKING_ID && event.value < 0);
        for button in buttons {
            if button.code == BTN_LEFT && any_palm && !any_sent {
                continue;
            }
            // Tool and touch buttons describe fingers the pointer was told about. A palm that was
            // never reported must not send them, including the release when that hand lifts.
            if button.code != BTN_LEFT && ((button.value != 0 && !any_sent) || (button.value == 0 && !any_sent && !released)) {
                continue;
            }
            out.push(button);
        }
        if !any_sent && out.iter().any(|event| event.code == ABS_MT_TRACKING_ID && event.value < 0)
            && !out.iter().any(|event| event.kind == EV_KEY && event.code == BTN_TOUCH)
        {
            out.push(ev(EV_KEY, BTN_TOUCH, 0));
        }
        if !out.is_empty() {
            out.extend(extra);
            out.push(ev(EV_SYN, SYN_REPORT, 0));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(y: i32) -> Vec<Ev> {
        vec![
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 4),
            ev(EV_ABS, ABS_MT_POSITION_X, 80),
            ev(EV_ABS, ABS_MT_POSITION_Y, y),
            ev(EV_ABS, ABS_X, 80),
            ev(EV_ABS, ABS_Y, y),
            ev(EV_KEY, BTN_TOUCH, 1),
            ev(EV_KEY, BTN_LEFT, 1),
        ]
    }

    fn has_y(events: &[Ev], y: i32) -> bool {
        events.iter().any(|event| event.code == ABS_MT_POSITION_Y && event.value == y)
    }

    #[test]
    fn stolen_fingers_lift_and_stay_quiet_until_they_really_lift() {
        let mut gate = Gate::new(top_end(0, 1000));
        assert!(!gate.frame(&down(800), 0.0).is_empty());
        assert!(gate.has_sent());
        let out = gate.steal();
        assert!(out.iter().any(|e| e.code == ABS_MT_TRACKING_ID && e.value == -1));
        assert!(out.iter().any(|e| e.code == BTN_TOUCH && e.value == 0));
        assert!(!gate.has_sent());
        assert!(gate.frame(&[ev(EV_ABS, ABS_MT_POSITION_X, 300), ev(EV_ABS, ABS_X, 300)], 10.0).is_empty());
        let lift = [ev(EV_ABS, ABS_MT_TRACKING_ID, -1), ev(EV_KEY, BTN_TOUCH, 0), ev(EV_KEY, BTN_LEFT, 0)];
        assert!(gate.frame(&lift, 20.0).iter().all(|e| e.code != BTN_TOUCH));
        assert!(!gate.frame(&down(800), 30.0).is_empty());
    }

    #[test]
    fn gesture_gate_keeps_streaming_after_pointer_gate_steals() {
        let mut pointer_gate = Gate::new(top_end(0, 1000));
        let mut gesture_gate = Gate::new(top_end(0, 1000));
        let start = down(800);
        assert!(!pointer_gate.frame(&start, 0.0).is_empty());
        assert!(!gesture_gate.frame(&start, 0.0).is_empty());

        let stolen = pointer_gate.steal();
        assert!(stolen.iter().any(|e| e.code == ABS_MT_TRACKING_ID && e.value == -1));
        assert!(stolen.iter().any(|e| e.code == BTN_TOUCH && e.value == 0));

        let moved = [ev(EV_ABS, ABS_MT_POSITION_X, 300), ev(EV_ABS, ABS_X, 300)];
        assert!(pointer_gate.frame(&moved, 10.0).is_empty());
        let g_moved = gesture_gate.frame(&moved, 10.0);
        assert!(g_moved.iter().any(|e| e.code == ABS_MT_POSITION_X && e.value == 300));

        let lift = [ev(EV_ABS, ABS_MT_TRACKING_ID, -1), ev(EV_KEY, BTN_TOUCH, 0), ev(EV_KEY, BTN_LEFT, 0)];
        assert!(pointer_gate.frame(&lift, 20.0).iter().all(|e| e.code != ABS_MT_TRACKING_ID));
        let g_lift = gesture_gate.frame(&lift, 20.0);
        assert!(g_lift.iter().any(|e| e.code == ABS_MT_TRACKING_ID && e.value == -1));
    }

    #[test]
    fn mt_slot_persists_across_frames_without_resending_slot() {
        let mut gate = Gate::new(top_end(0, 1000));
        // Finger 0 on slot 0, finger 1 on slot 1 (leaves active slot = 1).
        let land = [
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 1),
            ev(EV_ABS, ABS_MT_POSITION_X, 400),
            ev(EV_ABS, ABS_MT_POSITION_Y, 800),
            ev(EV_ABS, ABS_MT_SLOT, 1),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 2),
            ev(EV_ABS, ABS_MT_POSITION_X, 700),
            ev(EV_ABS, ABS_MT_POSITION_Y, 800),
            ev(EV_KEY, BTN_TOUCH, 1),
        ];
        assert!(!gate.frame(&land, 0.0).is_empty());

        // Move slot 1 without resending ABS_MT_SLOT 1.
        let move_slot1 = [ev(EV_ABS, ABS_MT_POSITION_X, 650)];
        let out_move = gate.frame(&move_slot1, 10.0);
        assert!(out_move.contains(&ev(EV_ABS, ABS_MT_SLOT, 1)));
        assert!(!out_move.contains(&ev(EV_ABS, ABS_MT_SLOT, 0)));
        assert!(out_move.contains(&ev(EV_ABS, ABS_MT_POSITION_X, 650)));

        // Lift slot 1 without resending ABS_MT_SLOT 1; slot 0 must stay down.
        let lift_slot1 = [ev(EV_ABS, ABS_MT_TRACKING_ID, -1)];
        let out_lift1 = gate.frame(&lift_slot1, 20.0);
        assert_eq!(out_lift1, vec![
            ev(EV_ABS, ABS_MT_SLOT, 1),
            ev(EV_ABS, ABS_MT_TRACKING_ID, -1),
            ev(EV_SYN, SYN_REPORT, 0),
        ]);
        assert!(gate.has_sent());

        // Lift slot 0 explicitly; nothing stays stuck.
        let lift_slot0 = [
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_TRACKING_ID, -1),
            ev(EV_KEY, BTN_TOUCH, 0),
        ];
        let out_lift0 = gate.frame(&lift_slot0, 30.0);
        assert!(out_lift0.contains(&ev(EV_ABS, ABS_MT_SLOT, 0)));
        assert!(out_lift0.contains(&ev(EV_ABS, ABS_MT_TRACKING_ID, -1)));
        assert!(!gate.has_sent());

        // A fresh 2-finger touch emits cleanly for both slots.
        let second = [
            ev(EV_ABS, ABS_MT_TRACKING_ID, 3),
            ev(EV_ABS, ABS_MT_POSITION_X, 500),
            ev(EV_ABS, ABS_MT_POSITION_Y, 850),
            ev(EV_ABS, ABS_MT_SLOT, 1),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 4),
            ev(EV_ABS, ABS_MT_POSITION_X, 800),
            ev(EV_ABS, ABS_MT_POSITION_Y, 850),
            ev(EV_KEY, BTN_TOUCH, 1),
        ];
        let out_second = gate.frame(&second, 40.0);
        assert!(out_second.contains(&ev(EV_ABS, ABS_MT_TRACKING_ID, 3)));
        assert!(out_second.contains(&ev(EV_ABS, ABS_MT_TRACKING_ID, 4)));
    }

    #[test]
    fn deduplicated_axes_still_emit_full_contact_on_new_touch() {
        let mut gate = Gate::new(top_end(0, 1000));
        let first = [
            ev(EV_ABS, ABS_MT_SLOT, 0),
            ev(EV_ABS, ABS_MT_TRACKING_ID, 1),
            ev(EV_ABS, ABS_MT_POSITION_X, 500),
            ev(EV_ABS, ABS_MT_POSITION_Y, 800),
            ev(EV_KEY, BTN_TOUCH, 1),
        ];
        assert!(!gate.frame(&first, 0.0).is_empty());
        let lift = [ev(EV_ABS, ABS_MT_TRACKING_ID, -1), ev(EV_KEY, BTN_TOUCH, 0)];
        assert!(!gate.frame(&lift, 10.0).is_empty());

        // Kernel deduplicates unchanged X and Y for the new contact on slot 0.
        let again = [ev(EV_ABS, ABS_MT_TRACKING_ID, 2), ev(EV_KEY, BTN_TOUCH, 1)];
        let out = gate.frame(&again, 20.0);
        assert!(out.contains(&ev(EV_ABS, ABS_MT_TRACKING_ID, 2)));
        assert!(out.contains(&ev(EV_ABS, ABS_MT_POSITION_X, 500)));
        assert!(out.contains(&ev(EV_ABS, ABS_MT_POSITION_Y, 800)));
    }

    #[test]
    fn the_strip_is_the_top_third() {
        assert_eq!(top_end(0, 1677), (1677.0 * TOP_FRACTION) as i32);
        assert!(top_end(0, 1000) < 1000);
    }

    #[test]
    fn a_palm_while_typing_does_not_move_or_click() {
        let mut gate = Gate::new(1000);
        assert!(gate.key(30, 1, 0.0).is_empty());
        let out = gate.frame(&down(100), 10.0);
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn the_same_touch_passes_once_typing_has_paused() {
        let mut gate = Gate::new(1000);
        gate.key(30, 1, 0.0);
        let out = gate.frame(&down(100), QUIET_MS + 1.0);
        assert!(has_y(&out, 100), "{out:?}");
        assert!(out.iter().any(|event| event.code == BTN_LEFT));
    }

    #[test]
    fn the_lower_part_still_works_while_typing() {
        let mut gate = Gate::new(1000);
        gate.key(30, 1, 0.0);
        let out = gate.frame(&down(2000), 10.0);
        assert!(has_y(&out, 2000), "{out:?}");
        assert!(out.iter().any(|event| event.code == BTN_LEFT && event.value == 1));
        assert!(out.iter().any(|event| event.code == ABS_Y && event.value == 2000));
    }

    #[test]
    fn ctrl_alt_and_super_are_not_typing() {
        let mut gate = Gate::new(1000);
        for code in [29, 97, 56, 100, 125, 126] {
            assert!(gate.key(code, 1, 0.0).is_empty(), "{code}");
        }
        assert!(has_y(&gate.frame(&down(100), 10.0), 100));
    }

    #[test]
    fn a_hand_already_down_is_cancelled_when_a_key_goes_down() {
        let mut gate = Gate::new(1000);
        assert!(has_y(&gate.frame(&down(100), 0.0), 100));
        let cancel = gate.key(30, 1, 50.0);
        assert!(cancel.iter().any(|event| event.code == ABS_MT_TRACKING_ID && event.value == -1), "{cancel:?}");
        let later = gate.frame(&[ev(EV_ABS, ABS_MT_SLOT, 0), ev(EV_ABS, ABS_MT_POSITION_Y, 120), ev(EV_ABS, ABS_Y, 120)], 60.0);
        assert!(!has_y(&later, 120), "{later:?}");
    }

    #[test]
    fn a_palm_that_slides_down_stays_ignored_until_it_lifts() {
        let mut gate = Gate::new(1000);
        gate.key(30, 1, 0.0);
        assert!(gate.frame(&down(100), 10.0).is_empty());
        let slid = gate.frame(&[ev(EV_ABS, ABS_MT_SLOT, 0), ev(EV_ABS, ABS_MT_POSITION_Y, 2000)], 20.0);
        assert!(slid.is_empty(), "{slid:?}");
        let lift = gate.frame(&[ev(EV_ABS, ABS_MT_SLOT, 0), ev(EV_ABS, ABS_MT_TRACKING_ID, -1), ev(EV_KEY, BTN_TOUCH, 0)], 30.0);
        assert!(lift.is_empty(), "{lift:?}");
    }

    #[test]
    fn lifting_a_real_finger_is_forwarded() {
        let mut gate = Gate::new(1000);
        gate.frame(&down(2000), 0.0);
        let lift = gate.frame(&[ev(EV_ABS, ABS_MT_SLOT, 0), ev(EV_ABS, ABS_MT_TRACKING_ID, -1)], 10.0);
        assert!(lift.iter().any(|event| event.code == ABS_MT_TRACKING_ID && event.value == -1), "{lift:?}");
    }

    #[test]
    fn a_key_repeating_keeps_the_strip_quiet_and_a_release_does_not() {
        let mut gate = Gate::new(1000);
        gate.key(30, 1, 0.0);
        gate.key(30, 0, 100.0);
        assert!(gate.frame(&down(100), 200.0).is_empty());
        gate.key(30, 2, 600.0);
        assert!(gate.frame(&down(100), 1200.0).is_empty());
    }
}
