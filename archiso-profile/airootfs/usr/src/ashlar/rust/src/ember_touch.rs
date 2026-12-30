//! Touch for Ember OS and its own small games, which know only buttons, keys and the mouse on a computer.
//!
//! This part decides what fingers mean; `ember_touch_preload.rs` hands it the fingers and passes on the answers.
//! Everything is in points of the window, as the picture has black bars when the tablet is upright.
//!
//! Ember itself:
//!   - tap                            click, where the finger was
//!   - swipe                          the list or the row follows, and glides on after a flick; a touch stops it
//!   - from the left edge             back, with the arrow of the App Store
//!   - press and hold                 options (a right click)
//!   - two fingers up, down, sideways a page
//!   - two-finger tap                 back
//!
//! Its games: a swipe is a step (Snake, Tic Tac Toe, Solitaire, Bastion), or the left thumb is a stick (Honey Ace,
//! Emberling, Aetherwake). A tap is A, the buttons a game needs are drawn, and holding the menu button leaves.
//!
//! What AshlarOS itself does with the edges is left alone, so nothing happens twice.

/// A finger that moved less than this still taps.
const SLOP: f32 = 14.0;
const LONG_PRESS_MS: u64 = 550;
const TWO_FINGER_TAP_MS: u64 = 450;
const TWO_FINGER_SLOP: f32 = 40.0;
const PAGE_STEP: f32 = 90.0;
/// Parts of the picture that a finger crosses for one row of a list, and for one tile of the home row
const ROW: f32 = 1.0 / 13.0;
const TILE: f32 = 1.0 / 6.5;

/// The strips in which `ashlar-gestures` listens, as parts of the screen
const EDGE: f32 = 0.055;
const BOTTOM_SWITCH: f32 = 0.03;

const FLING_START: f32 = 550.0;
const FLING_STOP: f32 = 140.0;
const FLING_MAX: f32 = 3600.0;
const FLING_FADE_S: f32 = 0.28;
/// How fast a finger was is measured over this time before it lifted.
const SPEED_MS: u64 = 90;

/// The same as the App Store's arrow (`store_details.rs`)
const BACK_ZONE: f32 = 60.0;
const BACK_READY: f32 = 80.0;
const BACK_CLAIM: f32 = 16.0;
pub const ARROW: f32 = 48.0;
const ARROW_MAX_X: f32 = 24.0;
const ARROW_AWAY_MS: u64 = 110;

const GAME_STEP: f32 = 34.0;
/// Games look at the keys once a frame, so a key stays down, and up, for longer than one.
const KEY_DOWN_MS: u64 = 45;
const KEY_UP_MS: u64 = 25;
const MOST_WAITING: usize = 4;
const STICK_DEAD: f32 = 16.0;
pub const STICK_REACH: f32 = 60.0;
const LEAVE_MS: u64 = 600;
const BUTTON_MARGIN: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    L,
    R,
    R2,
    Select,
    Start,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Click { right: bool, x: f32, y: f32 },
    /// Steps as a mouse wheel makes them: up and right are positive.
    Wheel { x: i32, y: i32 },
    Key { key: Key, down: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Launcher,
    Steps,
    Stick,
}

/// What a program of Ember OS needs, by its name. `None`: it has touch of its own, or no window.
pub fn mode_of(program: &str) -> Option<(Mode, &'static [Key])> {
    use Key::*;
    Some(match program {
        "ember" => (Mode::Launcher, &[]),
        "ember-snake" | "ember-tictactoe" => (Mode::Steps, &[Start]),
        "ember-solitaire" => (Mode::Steps, &[Start, X, Y, L, R]),
        "ember-bastion" => (Mode::Steps, &[Start, Select, R2, X, Y, L, R]),
        "ember-honeyace" => (Mode::Stick, &[Start, A, B, L]),
        "ember-emberling" => (Mode::Stick, &[Start, A, B, X, R]),
        "ember-aetherwake" => (Mode::Stick, &[Start, A, B, X, Y, L, R]),
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Button {
    pub key: Key,
    pub x: f32,
    pub y: f32,
    pub r: f32,
}

/// Where a button is: around the right thumb, as on the handheld, and the menu in the corner
fn place(key: Key, w: f32, h: f32) -> Button {
    let (cx, cy) = (w - 112.0, h - 128.0);
    let (x, y, r) = match key {
        Key::A => (cx + 60.0, cy, 34.0),
        Key::B => (cx, cy + 60.0, 34.0),
        Key::X => (cx, cy - 60.0, 34.0),
        Key::Y => (cx - 60.0, cy, 34.0),
        Key::L => (cx - 60.0, cy - 138.0, 26.0),
        Key::R => (cx + 60.0, cy - 138.0, 26.0),
        Key::R2 => (w - 176.0, 40.0, 24.0),
        Key::Select => (w - 108.0, 40.0, 24.0),
        _ => (w - 40.0, 40.0, 24.0),
    };
    Button { key, x, y, r }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    /// It has not moved far enough to tell.
    Waiting,
    Rows,
    Tiles,
    Back,
    Steps,
    Stick,
    Button(Key),
    /// AshlarOS's swipe, or a finger that is done
    Nothing,
}

#[derive(Clone, Debug)]
struct Finger {
    id: i64,
    from: (f32, f32),
    at: (f32, f32),
    since: u64,
    role: Role,
    /// Travel that has not become a step yet
    carry: (f32, f32),
    trail: Vec<(u64, f32, f32)>,
}

#[derive(Clone, Copy, Debug)]
struct Fling {
    rows: bool,
    speed: f32,
    last: u64,
    carry: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrow {
    /// Its left side and its middle
    pub x: f32,
    pub y: f32,
    pub opacity: f32,
    pub ready: bool,
}

#[derive(Debug)]
pub struct Touch {
    pub mode: Mode,
    keys: &'static [Key],
    size: (f32, f32),
    picture_h: f32,
    fingers: Vec<Finger>,
    most: usize,
    since: u64,
    /// The touch did something already, so lifting it is no tap.
    used: bool,
    pages: f32,
    fling: Option<Fling>,
    leaving_arrow: Option<(Arrow, u64)>,
    stick_keys: [bool; 4],
    waiting: Vec<Key>,
    pressed: Option<(Key, u64)>,
    next_press: u64,
    leaving: bool,
}

const STICK_KEYS: [Key; 4] = [Key::Up, Key::Down, Key::Left, Key::Right];

impl Touch {
    pub fn new(mode: Mode, keys: &'static [Key]) -> Self {
        Self {
            mode,
            keys,
            size: (1280.0, 853.0),
            picture_h: 853.0,
            fingers: Vec::new(),
            most: 0,
            since: 0,
            used: false,
            pages: 0.0,
            fling: None,
            leaving_arrow: None,
            stick_keys: [false; 4],
            waiting: Vec::new(),
            pressed: None,
            next_press: 0,
            leaving: false,
        }
    }

    /// The window, and how tall the picture in it is
    pub fn resize(&mut self, w: f32, h: f32, picture_h: f32) {
        self.size = (w, h);
        self.picture_h = picture_h;
    }

    pub fn buttons(&self) -> impl Iterator<Item = (Button, bool)> + '_ {
        let (w, h) = self.size;
        self.keys.iter().map(move |key| {
            (place(*key, w, h), self.fingers.iter().any(|finger| finger.role == Role::Button(*key)))
        })
    }

    /// The middle of the stick and where the thumb is, or where a thumb may go
    pub fn stick(&self) -> Option<((f32, f32), Option<(f32, f32)>)> {
        if self.mode != Mode::Stick {
            return None;
        }
        let held = self.fingers.iter().find(|finger| finger.role == Role::Stick);
        Some(held.map_or(((112.0, self.size.1 - 128.0), None), |finger| (finger.from, Some(finger.at))))
    }

    pub fn arrow(&self, now: u64) -> Option<Arrow> {
        if let Some(finger) = self.fingers.iter().find(|finger| finger.role == Role::Back) {
            return Some(self.arrow_at(finger));
        }
        let (arrow, since) = self.leaving_arrow?;
        let t = now.saturating_sub(since) as f32 / ARROW_AWAY_MS as f32;
        if t >= 1.0 {
            return None;
        }
        let ease = 1.0 - (1.0 - t).powi(3);
        Some(Arrow { x: arrow.x + (-ARROW - arrow.x) * ease, opacity: arrow.opacity * (1.0 - ease), ready: false, ..arrow })
    }

    fn arrow_at(&self, finger: &Finger) -> Arrow {
        let (dx, dy) = ((finger.at.0 - finger.from.0).max(0.0), finger.at.1 - finger.from.1);
        Arrow {
            x: -ARROW + (ARROW + ARROW_MAX_X) * (dx / BACK_READY).min(1.0) + ((dx - BACK_READY).max(0.0) * 0.12).min(12.0),
            y: finger.from.1.clamp(ARROW, (self.size.1 - ARROW).max(ARROW)),
            opacity: (dx / 36.0).clamp(0.15, 1.0),
            ready: dx >= BACK_READY && dx > dy.abs() * 1.25,
        }
    }

    fn button_at(&self, x: f32, y: f32) -> Option<Key> {
        let (w, h) = self.size;
        let away = |button: &Button| (x - button.x).hypot(y - button.y) - button.r;
        self.keys
            .iter()
            .map(|key| place(*key, w, h))
            .filter(|button| away(button) <= BUTTON_MARGIN)
            .min_by(|a, b| away(a).total_cmp(&away(b)))
            .map(|button| button.key)
    }

    pub fn down(&mut self, id: i64, x: f32, y: f32, now: u64) -> Vec<Action> {
        let mut out = Vec::new();
        // The same finger twice: its end got lost, as when AshlarOS takes a swipe over. The others are gone too.
        if self.fingers.iter().any(|finger| finger.id == id) {
            out = self.let_go();
        }
        if self.fingers.is_empty() {
            self.most = 0;
            self.since = now;
            self.pages = 0.0;
            // Touching a gliding list stops it, and nothing opens.
            self.used = self.fling.take().is_some();
        }
        let button = self.button_at(x, y);
        let role = match (button, self.mode) {
            (Some(key), _) => Role::Button(key),
            (None, Mode::Stick) if x < self.size.0 * 0.5 && !self.fingers.iter().any(|f| f.role == Role::Stick) => Role::Stick,
            _ => Role::Waiting,
        };
        if let Some(key) = button {
            out.push(Action::Key { key, down: true });
        }
        self.fingers.push(Finger { id, from: (x, y), at: (x, y), since: now, role, carry: (0.0, 0.0), trail: vec![(now, x, y)] });
        self.most = self.most.max(self.fingers.len());
        if self.mode != Mode::Stick && self.most > 1 {
            // More fingers mean something else than the first one alone did.
            for finger in &mut self.fingers {
                if !matches!(finger.role, Role::Button(_)) {
                    finger.role = Role::Nothing;
                }
            }
        }
        out
    }

    pub fn motion(&mut self, id: i64, x: f32, y: f32, now: u64) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(i) = self.fingers.iter().position(|finger| finger.id == id) else { return out };
        let (dx, dy) = (x - self.fingers[i].at.0, y - self.fingers[i].at.1);
        let finger = &mut self.fingers[i];
        finger.at = (x, y);
        finger.trail.push((now, x, y));
        finger.trail.retain(|(then, ..)| now.saturating_sub(*then) <= SPEED_MS);
        if (x - finger.from.0).hypot(y - finger.from.1) > TWO_FINGER_SLOP && self.most > 1 {
            self.used = true;
        }
        if self.mode == Mode::Launcher && self.most == 2 {
            self.page(dx, dy);
            return out;
        }
        if self.fingers[i].role == Role::Waiting {
            self.decide(i);
        }
        match self.fingers[i].role {
            Role::Rows => {
                let steps = whole_steps(&mut self.fingers[i].carry.1, dy, self.picture_h * ROW);
                wheel(true, steps, &mut out);
            }
            Role::Tiles => {
                let steps = whole_steps(&mut self.fingers[i].carry.0, dx, self.picture_h * TILE);
                wheel(false, steps, &mut out);
            }
            Role::Steps => self.game_steps(i, dx, dy),
            Role::Stick => self.move_stick(i, &mut out),
            Role::Button(held) => {
                // A thumb rolls from one button to the next.
                if let Some(key) = self.button_at(x, y).filter(|key| *key != held && held != Key::Start && *key != Key::Start) {
                    self.fingers[i].role = Role::Button(key);
                    out.push(Action::Key { key: held, down: false });
                    out.push(Action::Key { key, down: true });
                }
            }
            Role::Waiting | Role::Back | Role::Nothing => {}
        }
        out
    }

    pub fn up(&mut self, id: i64, now: u64) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(i) = self.fingers.iter().position(|finger| finger.id == id) else { return out };
        let finger = self.fingers.remove(i);
        match finger.role {
            Role::Waiting if !self.used && self.mode == Mode::Launcher => {
                out.push(Action::Click { right: false, x: finger.from.0, y: finger.from.1 });
            }
            Role::Waiting if !self.used => self.tap(Key::A),
            // A stick that was only touched is a tap too, so menus and "press A" work with either thumb.
            Role::Stick => {
                if (finger.at.0 - finger.from.0).hypot(finger.at.1 - finger.from.1) < STICK_DEAD
                    && self.stick_keys == [false; 4]
                    && now.saturating_sub(finger.since) < 250
                {
                    self.tap(Key::A);
                }
                self.hold_stick([false; 4], &mut out);
            }
            Role::Rows | Role::Tiles => self.fling = fling(&finger, now),
            Role::Back => {
                let arrow = self.arrow_at(&finger);
                if arrow.ready {
                    self.leaving_arrow = None;
                    self.tap(Key::B);
                } else {
                    self.leaving_arrow = Some((arrow, now));
                }
            }
            Role::Button(key) => {
                out.push(Action::Key { key, down: false });
                if key == Key::Start && std::mem::take(&mut self.leaving) {
                    out.push(Action::Key { key: Key::Select, down: false });
                }
                self.used = true;
            }
            _ => {}
        }
        if self.fingers.is_empty()
            && self.mode != Mode::Stick
            && self.most == 2
            && !self.used
            && now.saturating_sub(self.since) <= TWO_FINGER_TAP_MS
        {
            self.tap(Key::B);
        }
        out
    }

    /// Call it once a frame: holding, gliding, and keys that go up again
    pub fn tick(&mut self, now: u64) -> Vec<Action> {
        let mut out = Vec::new();
        if let [finger] = &mut self.fingers[..] {
            let held = now.saturating_sub(finger.since);
            if self.mode == Mode::Launcher && finger.role == Role::Waiting && !self.used && held >= LONG_PRESS_MS {
                finger.role = Role::Nothing;
                self.used = true;
                out.push(Action::Click { right: true, x: finger.from.0, y: finger.from.1 });
            }
            if finger.role == Role::Button(Key::Start) && !self.leaving && held >= LEAVE_MS {
                self.leaving = true;
                out.push(Action::Key { key: Key::Select, down: true });
            }
        }
        if let Some(mut glide) = self.fling.take() {
            let seconds = (now.saturating_sub(glide.last) as f32 / 1000.0).min(0.1);
            let step = self.picture_h * if glide.rows { ROW } else { TILE };
            wheel(glide.rows, whole_steps(&mut glide.carry, glide.speed * seconds, step), &mut out);
            glide.speed *= (-seconds / FLING_FADE_S).exp();
            glide.last = now;
            self.fling = (glide.speed.abs() > FLING_STOP).then_some(glide);
        }
        if let Some((key, since)) = self.pressed
            && now.saturating_sub(since) >= KEY_DOWN_MS
        {
            self.pressed = None;
            self.next_press = now + KEY_UP_MS;
            out.push(Action::Key { key, down: false });
        }
        if self.pressed.is_none() && now >= self.next_press && !self.waiting.is_empty() {
            let key = self.waiting.remove(0);
            self.pressed = Some((key, now));
            out.push(Action::Key { key, down: true });
        }
        out
    }

    fn tap(&mut self, key: Key) {
        if self.waiting.len() < MOST_WAITING {
            self.waiting.push(key);
        }
    }

    /// Every finger is gone without having been lifted.
    fn let_go(&mut self) -> Vec<Action> {
        let mut out = Vec::new();
        for finger in std::mem::take(&mut self.fingers) {
            if let Role::Button(key) = finger.role {
                out.push(Action::Key { key, down: false });
            }
        }
        if std::mem::take(&mut self.leaving) {
            out.push(Action::Key { key: Key::Select, down: false });
        }
        self.hold_stick([false; 4], &mut out);
        out
    }

    fn decide(&mut self, i: usize) {
        let (w, h) = self.size;
        let finger = &self.fingers[i];
        let ((x0, y0), (x, y)) = (finger.from, finger.at);
        let (dx, dy) = (x - x0, y - y0);
        if self.mode == Mode::Stick {
            if dx.hypot(dy) > SLOP * 2.0 {
                self.fingers[i].role = Role::Nothing;
            }
            return;
        }
        let sideways = dx.abs() > dy.abs();
        if x0 <= BACK_ZONE && sideways && dx > 0.0 {
            if dx >= BACK_CLAIM {
                self.fingers[i].role = Role::Back;
            }
            return;
        }
        if dx.hypot(dy) <= SLOP {
            return;
        }
        let ashlar = if sideways {
            y0 >= h * (1.0 - BOTTOM_SWITCH) || x0 >= w * (1.0 - EDGE)
        } else {
            y0 >= h * (1.0 - EDGE) || y0 <= h * EDGE
        };
        self.fingers[i].role = match (ashlar, self.mode, sideways) {
            (true, ..) => Role::Nothing,
            (false, Mode::Launcher, true) => Role::Tiles,
            (false, Mode::Launcher, false) => Role::Rows,
            _ => Role::Steps,
        };
        // What it moved so far counts, or a short swipe would do nothing. The last bit is added by `motion`.
        if let [.., (_, px, py), _] = self.fingers[i].trail[..] {
            self.fingers[i].carry = (px - x0, py - y0);
        }
    }

    /// Two fingers: a page each time their middle moved far enough
    fn page(&mut self, dx: f32, dy: f32) {
        // Half, as each of the two fingers reports the same movement.
        let steps = whole_steps(&mut self.pages, (if dx.abs() > dy.abs() { dx } else { dy }) / 2.0, PAGE_STEP);
        for _ in 0..steps.abs() {
            self.used = true;
            self.tap(if steps < 0 { Key::R } else { Key::L });
        }
    }

    fn game_steps(&mut self, i: usize, dx: f32, dy: f32) {
        // A step sideways starts the count up and down again, or a slanted swipe turns twice.
        let carry = &mut self.fingers[i].carry;
        let across = whole_steps(&mut carry.0, dx, GAME_STEP);
        let along = whole_steps(&mut carry.1, dy, GAME_STEP);
        let (key, steps) = if across != 0 && across.abs() >= along.abs() {
            carry.1 = 0.0;
            (if across > 0 { Key::Right } else { Key::Left }, across)
        } else {
            if along != 0 {
                carry.0 = 0.0;
            }
            (if along > 0 { Key::Down } else { Key::Up }, along)
        };
        for _ in 0..steps.abs() {
            self.tap(key);
        }
    }

    fn move_stick(&mut self, i: usize, out: &mut Vec<Action>) {
        let finger = &mut self.fingers[i];
        let (dx, dy) = (finger.at.0 - finger.from.0, finger.at.1 - finger.from.1);
        let far = dx.hypot(dy);
        if far > STICK_REACH {
            // The stick comes along, so turning back works at once.
            let extra = 1.0 - STICK_REACH / far;
            finger.from = (finger.from.0 + dx * extra, finger.from.1 + dy * extra);
        }
        let on = far > STICK_DEAD;
        // Eight directions of the same size: 0.414 is the tangent of 22.5 degrees.
        let across = on && dx.abs() > dy.abs() * 0.414;
        let along = on && dy.abs() > dx.abs() * 0.414;
        self.hold_stick([along && dy < 0.0, along && dy > 0.0, across && dx < 0.0, across && dx > 0.0], out);
    }

    fn hold_stick(&mut self, keys: [bool; 4], out: &mut Vec<Action>) {
        for ((key, was), is) in STICK_KEYS.into_iter().zip(self.stick_keys).zip(keys) {
            if was != is {
                out.push(Action::Key { key, down: is });
            }
        }
        self.stick_keys = keys;
    }
}

fn whole_steps(carry: &mut f32, moved: f32, step: f32) -> i32 {
    *carry += moved;
    let steps = (*carry / step.max(1.0)).trunc();
    *carry -= steps * step.max(1.0);
    steps as i32
}

/// The list goes with the finger: up shows what is further down.
fn wheel(rows: bool, steps: i32, out: &mut Vec<Action>) {
    for _ in 0..steps.abs() {
        out.push(if rows { Action::Wheel { x: 0, y: steps.signum() } } else { Action::Wheel { x: -steps.signum(), y: 0 } });
    }
}

fn fling(finger: &Finger, now: u64) -> Option<Fling> {
    let rows = finger.role == Role::Rows;
    let (then, x, y) = *finger.trail.iter().find(|(then, ..)| now.saturating_sub(*then) <= SPEED_MS)?;
    let seconds = now.saturating_sub(then).max(8) as f32 / 1000.0;
    let speed = if rows { finger.at.1 - y } else { finger.at.0 - x } / seconds;
    let carry = if rows { finger.carry.1 } else { finger.carry.0 };
    (speed.abs() >= FLING_START).then(|| Fling { rows, speed: speed.clamp(-FLING_MAX, FLING_MAX), last: now, carry })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launcher() -> Touch {
        Touch::new(Mode::Launcher, &[])
    }

    fn game(name: &str) -> Touch {
        let (mode, keys) = mode_of(name).unwrap();
        Touch::new(mode, keys)
    }

    /// A straight swipe with a point every 10 ms, and everything it did
    fn swipe(touch: &mut Touch, from: (f32, f32), to: (f32, f32), start: u64, ms: u64) -> Vec<Action> {
        let mut out = touch.down(0, from.0, from.1, start);
        for i in 1..=ms / 10 {
            let part = i as f32 * 10.0 / ms as f32;
            out.extend(touch.motion(0, from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part, start + i * 10));
            out.extend(touch.tick(start + i * 10));
        }
        out
    }

    fn run(touch: &mut Touch, from: u64, to: u64) -> Vec<Action> {
        (from..to).step_by(16).flat_map(|now| touch.tick(now)).collect()
    }

    fn pressed(actions: &[Action]) -> Vec<Key> {
        actions.iter().filter_map(|action| if let Action::Key { key, down: true } = action { Some(*key) } else { None }).collect()
    }

    #[test]
    fn a_tap_clicks_where_the_finger_landed() {
        let mut touch = launcher();
        touch.down(0, 600.0, 400.0, 0);
        assert!(touch.motion(0, 606.0, 404.0, 30).is_empty());
        assert_eq!(touch.up(0, 80), [Action::Click { right: false, x: 600.0, y: 400.0 }]);
    }

    #[test]
    fn lists_follow_the_finger_row_by_row() {
        let mut touch = launcher();
        let row = 853.0 * ROW;
        let did = swipe(&mut touch, (600.0, 600.0), (600.0, 600.0 - row * 3.2), 0, 1000);
        assert_eq!(did, [Action::Wheel { x: 0, y: -1 }; 3]);
        touch.motion(0, 600.0, 600.0 - row * 3.2, 1200);
        assert!(touch.up(0, 1400).is_empty());
        assert!(run(&mut touch, 1400, 2400).is_empty(), "a finger that rested first does not flick");
    }

    #[test]
    fn a_flick_glides_and_a_touch_stops_it_without_opening() {
        let mut touch = launcher();
        swipe(&mut touch, (600.0, 600.0), (600.0, 400.0), 0, 100);
        touch.up(0, 104);
        let glide = run(&mut touch, 110, 200);
        assert!(!glide.is_empty() && glide.iter().all(|action| *action == Action::Wheel { x: 0, y: -1 }));
        touch.down(0, 600.0, 400.0, 210);
        assert!(touch.up(0, 260).is_empty());
        assert!(run(&mut touch, 260, 1500).is_empty());
        // And it ends by itself.
        swipe(&mut touch, (600.0, 600.0), (600.0, 400.0), 2000, 100);
        touch.up(0, 2104);
        assert!(run(&mut touch, 2110, 5000).len() < 12);
        assert!(run(&mut touch, 5000, 6000).is_empty());
    }

    #[test]
    fn the_home_row_moves_with_the_finger() {
        let mut touch = launcher();
        let tile = 853.0 * TILE;
        assert_eq!(swipe(&mut touch, (700.0, 300.0), (700.0 - tile * 1.2, 310.0), 0, 600), [Action::Wheel { x: 1, y: 0 }]);
        touch.up(0, 900);
        assert_eq!(swipe(&mut touch, (500.0, 300.0), (500.0 + tile * 1.2, 310.0), 1000, 600), [Action::Wheel { x: -1, y: 0 }]);
    }

    #[test]
    fn the_left_edge_goes_back_with_an_arrow() {
        let mut touch = launcher();
        assert!(swipe(&mut touch, (20.0, 400.0), (60.0, 404.0), 0, 60).is_empty());
        let half = touch.arrow(60).unwrap();
        assert!(!half.ready && half.x < 0.0);
        touch.up(0, 70);
        assert!(run(&mut touch, 70, 400).is_empty(), "let go too early");
        assert_eq!(touch.arrow(400), None);

        swipe(&mut touch, (20.0, 400.0), (130.0, 404.0), 1000, 100);
        assert!(touch.arrow(1100).unwrap().ready);
        touch.up(0, 1110);
        assert_eq!(pressed(&run(&mut touch, 1110, 1400)), [Key::B]);
        assert_eq!(touch.arrow(1111), None);

        // Up and down along the edge still scrolls.
        assert!(!swipe(&mut touch, (20.0, 500.0), (22.0, 300.0), 2000, 300).is_empty());
    }

    #[test]
    fn swipes_of_ashlar_do_nothing_in_ember() {
        for (from, to) in [
            ((1270.0, 400.0), (900.0, 400.0)), // side rail
            ((600.0, 845.0), (600.0, 500.0)),  // Cascade, or the keyboard
            ((900.0, 845.0), (300.0, 700.0)),  // next window
            ((600.0, 10.0), (600.0, 500.0)),   // close or snap
        ] {
            let mut touch = launcher();
            let mut did = swipe(&mut touch, from, to, 0, 150);
            did.extend(touch.up(0, 155));
            did.extend(run(&mut touch, 160, 1200));
            assert!(did.is_empty(), "{from:?}: {did:?}");
        }
        // Up from just above that edge is Ember's again.
        assert!(!swipe(&mut launcher(), (600.0, 760.0), (600.0, 500.0), 0, 150).is_empty());
    }

    #[test]
    fn holding_opens_the_options_once() {
        let mut touch = launcher();
        touch.down(0, 300.0, 500.0, 1000);
        assert!(touch.tick(1549).is_empty());
        assert_eq!(touch.tick(1550), [Action::Click { right: true, x: 300.0, y: 500.0 }]);
        assert!(touch.tick(1700).is_empty());
        assert!(touch.up(0, 1800).is_empty());
    }

    #[test]
    fn two_fingers_tap_for_back_and_swipe_for_pages() {
        let mut touch = launcher();
        touch.down(0, 500.0, 400.0, 0);
        touch.down(1, 700.0, 400.0, 20);
        touch.up(0, 90);
        touch.up(1, 100);
        assert_eq!(pressed(&run(&mut touch, 100, 400)), [Key::B]);

        touch.down(0, 500.0, 600.0, 1000);
        touch.down(1, 700.0, 600.0, 1010);
        for i in 1..=20 {
            touch.motion(0, 500.0, 600.0 - i as f32 * 5.0, 1010 + i * 10);
            touch.motion(1, 700.0, 600.0 - i as f32 * 5.0, 1010 + i * 10);
        }
        touch.up(0, 1300);
        touch.up(1, 1310);
        assert_eq!(pressed(&run(&mut touch, 1310, 1800)), [Key::R]);
    }

    #[test]
    fn a_lost_finger_does_not_block_the_next_touch() {
        let mut touch = launcher();
        swipe(&mut touch, (600.0, 700.0), (300.0, 700.0), 0, 100); // taken over by AshlarOS, never lifted
        touch.down(0, 600.0, 400.0, 3000);
        assert_eq!(touch.up(0, 3060), [Action::Click { right: false, x: 600.0, y: 400.0 }]);

        let mut game = game("ember-honeyace");
        game.down(0, 100.0, 600.0, 0);
        assert_eq!(game.motion(0, 150.0, 600.0, 10), [Action::Key { key: Key::Right, down: true }]);
        assert_eq!(game.down(0, 100.0, 600.0, 900), [Action::Key { key: Key::Right, down: false }]);
    }

    #[test]
    fn snake_turns_once_for_each_direction() {
        let mut touch = game("ember-snake");
        let mut did = swipe(&mut touch, (600.0, 400.0), (645.0, 410.0), 0, 60);
        for i in 1..=5 {
            did.extend(touch.motion(0, 645.0, 410.0 - i as f32 * 9.0, 60 + i * 10));
        }
        did.extend(touch.up(0, 120));
        did.extend(run(&mut touch, 120, 600));
        assert_eq!(pressed(&did), [Key::Right, Key::Up]);
        // Every key goes up again, and only after a frame.
        assert_eq!(did.iter().filter(|action| matches!(action, Action::Key { down: false, .. })).count(), 2);
        touch.down(0, 600.0, 400.0, 1000);
        touch.up(0, 1050);
        assert_eq!(pressed(&run(&mut touch, 1050, 1300)), [Key::A]);
    }

    #[test]
    fn stick_and_buttons_work_together() {
        let mut touch = game("ember-aetherwake");
        touch.down(0, 120.0, 700.0, 0);
        assert_eq!(touch.motion(0, 160.0, 660.0, 10), [
            Action::Key { key: Key::Up, down: true },
            Action::Key { key: Key::Right, down: true },
        ]);
        let a = place(Key::A, 1280.0, 853.0);
        let b = place(Key::B, 1280.0, 853.0);
        assert_eq!(touch.down(1, a.x, a.y, 20), [Action::Key { key: Key::A, down: true }]);
        assert_eq!(touch.motion(1, b.x, b.y, 40), [
            Action::Key { key: Key::A, down: false },
            Action::Key { key: Key::B, down: true },
        ]);
        assert_eq!(touch.up(1, 60), [Action::Key { key: Key::B, down: false }]);
        // Far out, the stick comes along, so a little back is already the other way.
        touch.motion(0, 400.0, 660.0, 80);
        assert_eq!(touch.motion(0, 310.0, 660.0, 90), [
            Action::Key { key: Key::Left, down: true },
            Action::Key { key: Key::Right, down: false },
        ]);
        assert_eq!(touch.up(0, 100), [Action::Key { key: Key::Left, down: false }]);
    }

    #[test]
    fn holding_the_menu_button_leaves_the_game() {
        let mut touch = game("ember-snake");
        let start = place(Key::Start, 1280.0, 853.0);
        assert_eq!(touch.down(0, start.x, start.y, 0), [Action::Key { key: Key::Start, down: true }]);
        assert!(touch.tick(500).is_empty());
        assert_eq!(touch.tick(600), [Action::Key { key: Key::Select, down: true }]);
        assert_eq!(touch.up(0, 1800), [
            Action::Key { key: Key::Start, down: false },
            Action::Key { key: Key::Select, down: false },
        ]);
    }

    #[test]
    fn buttons_never_overlap() {
        for name in ["ember-solitaire", "ember-bastion", "ember-honeyace", "ember-emberling", "ember-aetherwake"] {
            for (w, h) in [(1280.0, 853.0), (853.0, 1280.0)] {
                let mut touch = game(name);
                touch.resize(w, h, 640.0);
                let all: Vec<Button> = touch.buttons().map(|(button, _)| button).collect();
                for (i, a) in all.iter().enumerate() {
                    assert!(a.x + a.r <= w && a.y + a.r <= h && a.x > a.r && a.y > a.r, "{name} {a:?}");
                    for b in &all[i + 1..] {
                        assert!((a.x - b.x).hypot(a.y - b.y) > a.r + b.r, "{name} {a:?} {b:?}");
                    }
                }
            }
        }
    }
}
