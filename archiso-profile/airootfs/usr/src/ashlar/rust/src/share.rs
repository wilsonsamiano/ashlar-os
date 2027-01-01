//! One keyboard, mouse and touchpad for all of the user's own Ashlar computers (part of Ashlar Link).
//!
//! `take_over` lets this computer's keys and pointer work on another one, through the connection of `link.rs`.
//! `receive` is the other end, started by `link_serve.rs`. What both do with the desktop is in `share_desk.rs`.
//!
//! Against lag: movements that wait are added up and go as one, so late ones are never played back one by one. A steady
//! ping keeps the Wi-Fi of both awake, and tells when the other one is gone. It also gets lost packets sent again soon:
//! with 2 % lost, a key that came alone took 140 ms, and one between pings 20. (Measured: turning off Nagle's algorithm
//! changes nothing with today's SSH.) No keys are written down anywhere.

use crate::link::{self, Device};
use crate::share_desk::{DARK, Desk, Heard, Keys};
use crate::touchpad::{Act, Pointer};
use crate::{PollFd, now_s, output, running_program, runtime_dir, screen_locked, settings, spawn, stopping, wait_for};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::time::Duration;

/// In settings.json: whether others may use this computer that way
pub const ALLOWED: &str = "link_input";
/// Past which edge of the screen the pointer goes to another computer, and to which
pub const EDGE: &str = "link_edge";
pub const EDGE_TO: &str = "link_edge_to";
const LAST: &str = "link_input_last";
/// The button in the taskbar: while this is set, no keyboard or pointer goes to another computer or comes from one.
const APART: &str = "link_apart";

/// Of the program that has this computer's keys and pointer right now
const USING: &str = "ashlar-link-using.pid";
/// Of the one through which another computer uses this one
const USED: &str = "ashlar-link-used.pid";
/// Of the one that waits at the edge
const WAITS: &str = "ashlar-link-edge.pid";
const NAME: &str = "ashlar-link";

/// Movements go together for this long. A screen shows no more.
const TOGETHER: f64 = 0.007;
const PING: f64 = 0.025;
/// After this long without anything to do the pings become rare
const CALM: f64 = 2.0;
const SLOW_PING: f64 = 0.5;
/// Without a word for this long the other one is gone.
const GONE: f64 = 3.0;
/// The message stays this long and the screen dark, as somebody may be watching a film here. Then it gets clear, not in a jump.
const TOLD: f64 = 7.0;
const CLEARS: f64 = 0.5;
const MOST_LINE: usize = 200;
const MOST_KEYMAP: usize = 1 << 20;

pub fn is_using() -> bool {
    running_program(USING, NAME).is_some()
}

pub fn is_apart() -> bool {
    settings::load().flag(APART, false)
}

/// What the button in the taskbar shows
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Together {
    Apart,
    Ready,
    /// A keyboard and pointer are at another computer than their own right now.
    InUse,
}

pub fn together() -> Together {
    match () {
        () if is_apart() => Together::Apart,
        () if is_using() || running_program(USED, NAME).is_some() => Together::InUse,
        () => Together::Ready,
    }
}

/// Apart, the pointer stays on this computer, and comes back at once if it is on another one. Files and chats are still kept
/// the same.
pub fn set_apart(apart: bool) {
    settings::save(APART, apart);
    if apart {
        stop(); // `receive` sees it by itself.
    }
    apply();
}

// ---- What goes over the line

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Left,
    Right,
}

impl Edge {
    pub fn read(text: &str) -> Option<Edge> {
        match text {
            "left" => Some(Edge::Left),
            "right" => Some(Edge::Right),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Edge::Left => "left",
            Edge::Right => "right",
        }
    }

    pub fn other(self) -> Edge {
        match self {
            Edge::Left => Edge::Right,
            Edge::Right => Edge::Left,
        }
    }

    /// Just beside this edge, in parts of the screen
    fn beside(self, height: f64) -> Act {
        Act::At(if self == Edge::Left { 0.006 } else { 0.994 }, height)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Swipe {
    Next,
    Previous,
    Up,
}

/// One thing that the other computer should do. Keys and buttons have the numbers of the kernel.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Move(f64, f64),
    Place(f64, f64),
    Button(u32, bool),
    /// From fingers
    Scroll(f64, f64),
    ScrollEnd,
    /// A wheel: how far, and how many notches
    Wheel { sideways: bool, way: f64, notches: i32 },
    Key(u32, bool),
    Modifiers([u32; 4]),
    /// What the keys mean on the keyboard that is used
    Keymap(Vec<u8>),
    Swipe(Swipe),
    Ping(u32),
}

impl Said {
    pub fn write(&self, to: &mut Vec<u8>) {
        let mut line = |text: String| to.extend(format!("{text}\n").as_bytes());
        match self {
            Said::Move(x, y) => line(format!("m {x:.2} {y:.2}")),
            Said::Place(x, y) => line(format!("a {x:.4} {y:.4}")),
            Said::Button(button, down) => line(format!("b {button} {}", u8::from(*down))),
            Said::Scroll(x, y) => line(format!("s {x:.2} {y:.2}")),
            Said::ScrollEnd => line("e".into()),
            Said::Wheel { sideways, way, notches } => line(format!("w {} {way:.2} {notches}", u8::from(*sideways))),
            Said::Key(key, down) => line(format!("k {key} {}", u8::from(*down))),
            Said::Modifiers([a, b, c, d]) => line(format!("o {a} {b} {c} {d}")),
            Said::Swipe(way) => line(format!("g {}", *way as u8)),
            Said::Ping(number) => line(format!("p {number}")),
            Said::Keymap(map) => {
                line(format!("y {}", map.len()));
                to.extend(map);
            }
        }
    }

    /// None for anything that is not exactly as `write` makes it, or out of all proportion.
    fn read(line: &str) -> Option<Said> {
        let words: Vec<&str> = line.split(' ').collect();
        let far = |word: &str| word.parse::<f64>().ok().filter(|number| number.abs() <= 20_000.0);
        let part = |word: &str| word.parse::<f64>().ok().filter(|number| (0.0..=1.0).contains(number));
        let flag = |word: &str| match word {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
        Some(match words[..] {
            ["m", x, y] => Said::Move(far(x)?, far(y)?),
            ["a", x, y] => Said::Place(part(x)?, part(y)?),
            ["b", button, down] => Said::Button(button.parse().ok().filter(|button| (0x110..0x120).contains(button))?, flag(down)?),
            ["s", x, y] => Said::Scroll(far(x)?, far(y)?),
            ["e"] => Said::ScrollEnd,
            ["w", sideways, way, notches] => {
                let notches = notches.parse().ok().filter(|notches: &i32| notches.unsigned_abs() <= 100)?;
                Said::Wheel { sideways: flag(sideways)?, way: far(way)?, notches }
            }
            ["k", key, down] => Said::Key(key.parse().ok().filter(|key| (1..0x300).contains(key))?, flag(down)?),
            ["o", a, b, c, d] => Said::Modifiers([a.parse().ok()?, b.parse().ok()?, c.parse().ok()?, d.parse().ok()?]),
            ["g", way] => Said::Swipe(match way {
                "0" => Swipe::Next,
                "1" => Swipe::Previous,
                "2" => Swipe::Up,
                _ => return None,
            }),
            ["p", number] => Said::Ping(number.parse().ok()?),
            _ => return None,
        })
    }
}

/// Adds something to what waits. Movements that nothing came between become one.
pub fn add(waiting: &mut Vec<Said>, said: Said) {
    match (waiting.last_mut(), &said) {
        (Some(Said::Move(x, y)), Said::Move(more_x, more_y)) | (Some(Said::Scroll(x, y)), Said::Scroll(more_x, more_y)) => {
            *x += more_x;
            *y += more_y;
        }
        _ => waiting.push(said),
    }
}

/// Puts what came in pieces together again.
#[derive(Default)]
pub struct Letters(Vec<u8>);

impl Letters {
    /// What is complete now, with movements added up. None when it makes no sense: then the connection has to end.
    pub fn take(&mut self, piece: &[u8]) -> Option<Vec<Said>> {
        self.0.extend(piece);
        let (mut all, mut at) = (Vec::new(), 0);
        loop {
            let rest = &self.0[at..];
            let Some(end) = rest.iter().position(|byte| *byte == b'\n') else {
                if rest.len() > MOST_LINE {
                    return None;
                }
                break;
            };
            let line = std::str::from_utf8(&rest[..end]).ok().filter(|line| line.len() <= MOST_LINE)?;
            let mut next = end + 1;
            let said = if let Some(size) = line.strip_prefix("y ") {
                let size = size.parse().ok().filter(|size| (1..=MOST_KEYMAP).contains(size))?;
                let Some(map) = rest.get(next..next + size) else { break };
                next += size;
                Said::Keymap(map.to_vec())
            } else {
                Said::read(line)?
            };
            add(&mut all, said);
            at += next;
        }
        self.0.drain(..at);
        Some(all)
    }
}

/// What is held down, so that nothing stays down when it ends
#[derive(Default)]
pub struct Held(Vec<(bool, u32)>);

impl Held {
    /// False for something that must not be passed on: a key that goes up, but went down before this began
    fn note(&mut self, is_key: bool, code: u32, down: bool) -> bool {
        let before = self.0.len();
        self.0.retain(|held| *held != (is_key, code));
        let was_down = self.0.len() != before;
        if down {
            self.0.push((is_key, code));
        }
        down || was_down
    }

    fn has(&self, codes: [u32; 2]) -> bool {
        self.0.iter().any(|(is_key, code)| *is_key && codes.contains(code))
    }
}

/// The pointer pushes against the edge of the screen: far enough, and not only for a moment, as when it is thrown there.
#[derive(Default)]
pub struct Push {
    began: Option<f64>,
    far: f64,
}

impl Push {
    const FAR: f64 = 140.0;
    const LONG: f64 = 0.12;

    pub fn touch(&mut self, now: f64) {
        *self = Push { began: Some(now), far: 0.0 };
    }

    pub fn leave(&mut self) {
        *self = Push::default();
    }

    /// `out` is how far it moved towards the outside. True once, when it goes over.
    pub fn moved(&mut self, out: f64, now: f64) -> bool {
        let Some(began) = self.began else { return false };
        if out < 0.0 {
            self.touch(now);
            return false;
        }
        self.far += out;
        let over = self.far >= Self::FAR && now - began >= Self::LONG;
        if over {
            self.leave();
        }
        over
    }
}

// ---- This computer's keys and pointer go to another one

const CTRL: [u32; 2] = [29, 97];
const ALT: [u32; 2] = [56, 100];
const ESC: u32 = 1;

fn read_piece(from: RawFd, piece: &mut [u8]) -> usize {
    // SAFETY: the file belongs to somebody else and stays open: it is not closed here.
    let mut file = ManuallyDrop::new(unsafe { File::from_raw_fd(from) });
    file.read(piece).unwrap_or(0)
}

struct Mark(&'static str);

impl Mark {
    fn set(name: &'static str) -> io::Result<Mark> {
        fs::write(runtime_dir().join(name), std::process::id().to_string())?;
        Ok(Mark(name))
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        let _ = fs::remove_file(runtime_dir().join(self.0));
    }
}

/// The message with the way back
struct Sign(std::thread::JoinHandle<String>);

impl Sign {
    fn show(name: &str) -> Sign {
        let title = format!("Keyboard and pointer are on {name}");
        Sign(std::thread::spawn(move || {
            let text = "Ctrl + Alt + Esc or a tap on this screen brings them back.";
            output(3, &["notify-send", "-p", "-a", "Ashlar Link", "-t", &format!("{:.0}", TOLD * 1000.0), &title, text]).1.trim().to_string()
        }))
    }

    fn take_away(self) {
        if let Ok(id) = self.0.join() && !id.is_empty() {
            spawn(&["makoctl", "dismiss", "-n", &id]);
        }
    }
}

/// How dark the screen is, this long after the keyboard went to the other computer
fn shade(after: f64) -> u32 {
    (f64::from(DARK) * (1.0 - (after - TOLD) / CLEARS).clamp(0.0, 1.0)) as u32
}

/// How long the way there and back took, in milliseconds: half of them were faster, and nine of ten
pub fn delays(mut all: Vec<f64>) -> Option<(f64, f64)> {
    all.sort_by(f64::total_cmp);
    let at = |part: usize| all.get(all.len() * part / 10).copied();
    Some((at(5)?, at(9)?))
}

/// Until the user comes back. `through` is the edge that the pointer went over, and how high up.
pub fn take_over(device: &Device, through: Option<(Edge, f64)>) -> Result<(), String> {
    if is_using() {
        return Err("The keyboard and pointer are on another computer already.".into());
    }
    if running_program(USED, NAME).is_some() {
        return Err("Another computer uses this one right now.".into());
    }
    let own = settings::load();
    let edge = through.map(|(edge, _)| edge).or_else(|| Edge::read(own.text(EDGE)).filter(|_| own.text(EDGE_TO) == device.id()));
    let mut line = link::open_line(device, &format!("input {}", edge.map_or("none", |edge| edge.other().word())))?;
    let no_desktop = || "The desktop does not answer.".to_string();
    let mut desk = Desk::open().ok_or_else(no_desktop)?;
    let mark = Mark::set(USING).map_err(|error| error.to_string())?;
    desk.cover_screens().ok_or_else(no_desktop)?;
    settings::save(LAST, device.id().as_str());
    let sign = Sign::show(&device.card.name);

    let (mut held, mut waiting, mut came) = (Held::default(), Vec::new(), Vec::new());
    if let Some((edge, height)) = through {
        waiting.push(Said::Place(if edge.other() == Edge::Left { 0.006 } else { 0.994 }, height));
    }
    let (mut sent, mut pinged, mut heard, mut active) = (0.0, 0.0, now_s(), now_s());
    let (mut unfocused, mut looked) = (Some(now_s()), 0.0);
    let began = now_s();
    // Where the pointer comes back
    let mut back = None;
    let ends = 'all: loop {
        let now = now_s();
        desk.darken(shade(now - began));
        let urgent = waiting.iter().any(|said| !matches!(said, Said::Move(..) | Said::Scroll(..)));
        if !waiting.is_empty() && (urgent || now - sent >= TOGETHER) {
            let mut text = Vec::new();
            waiting.drain(..).for_each(|said| said.write(&mut text));
            if line.to.write_all(&text).is_err() {
                break Err("The connection ended.");
            }
            (sent, active) = (now, now);
        }
        if now - pinged >= if now - active < CALM { PING } else { SLOW_PING } {
            pinged = now;
            let mut text = Vec::new();
            Said::Ping((now * 1000.0) as u32).write(&mut text);
            if line.to.write_all(&text).is_err() {
                break Err("The connection ended.");
            }
        }
        if now - heard > GONE {
            break Err("The connection was lost.");
        }
        if stopping() || unfocused.is_some_and(|since| now - since > 1.5) {
            break Ok(());
        }
        if now - looked > 0.5 {
            looked = now;
            if screen_locked() {
                break Ok(());
            }
        }
        let wait = if !waiting.is_empty() { TOGETHER - (now - sent) } else if now - active < CALM { PING } else { 0.25 };
        let wait = if (TOLD..TOLD + CLEARS).contains(&(now - began)) { wait.min(0.03) } else { wait };
        let mut files = [PollFd::readable(desk.as_raw_fd()), PollFd::readable(line.from.as_raw_fd())];
        wait_for(&mut files, (wait * 1000.0).ceil().max(1.0) as i32);

        if files[1].revents != 0 {
            let mut piece = [0; 1024];
            let size = read_piece(line.from.as_raw_fd(), &mut piece);
            if size == 0 {
                break Err("It ended there.");
            }
            came.extend(&piece[..size]);
            while let Some(end) = came.iter().position(|byte| *byte == b'\n') {
                let text: Vec<u8> = came.drain(..=end).collect();
                let text = String::from_utf8_lossy(&text);
                heard = now_s();
                match text.trim().split_once(' ') {
                    Some(("p", _)) => (),
                    Some(("back", height)) => {
                        back = height.parse().ok().filter(|height| (0.0..=1.0).contains(height));
                        break 'all Ok(());
                    }
                    _ if text.trim() == "locked" => break 'all Err("It is locked now."),
                    _ => break 'all Err("It answered something wrong."),
                }
            }
            if came.len() > MOST_LINE {
                break Err("It answered something wrong.");
            }
        }
        if files[0].revents != 0 {
            let Some(all) = desk.hear() else { break Err("The desktop ended.") };
            for heard in all {
                match heard {
                    Heard::Input(Said::Key(key, down)) => {
                        if key == ESC && down && held.has(CTRL) && held.has(ALT) {
                            break 'all Ok(());
                        }
                        if held.note(true, key, down) {
                            add(&mut waiting, Said::Key(key, down));
                        }
                    }
                    Heard::Input(Said::Button(button, down)) => {
                        if held.note(false, button, down) {
                            add(&mut waiting, Said::Button(button, down));
                        }
                    }
                    Heard::Input(said) => add(&mut waiting, said),
                    Heard::Focus(has) => unfocused = if has { None } else { Some(now_s()) },
                    Heard::Finger | Heard::Closed => break 'all Ok(()),
                    Heard::Edge(_) | Heard::Screens => (),
                }
            }
        }
    };
    // The other one lets go of everything when the line ends.
    line.end();
    drop(desk);
    sign.take_away();
    drop(mark);
    if let (Some(edge), Some(height)) = (edge, back)
        && let Some(mut pointer) = Pointer::connect()
    {
        pointer.act(edge.beside(height), now_s() * 1000.0);
    }
    ends.map_err(|why: &str| format!("{}: {why}", device.card.name))
}

/// The same button and shortcut bring them back.
pub fn stop() -> bool {
    let process = running_program(USING, NAME);
    process.is_some_and(|process| output(3, &["kill", &process.to_string()]).0)
}

/// The one that was used last, or the only one
pub fn usual() -> Result<Device, String> {
    let (all, last) = (link::devices(), settings::load().text(LAST).to_string());
    let device = all.iter().find(|device| device.id() == last).or(all.first());
    device.cloned().ok_or_else(|| "No computer is paired yet. Open Ashlar Link to add one.".into())
}

/// How fast the line to another computer is, from pings like those while it is used
pub fn measure(device: &Device) -> Result<String, String> {
    let mut line = link::open_line(device, "input none")?;
    let (mut all, end, mut came) = (Vec::new(), now_s() + 5.0, Vec::new());
    let mut pinged = 0.0;
    while now_s() < end {
        if now_s() - pinged >= PING {
            pinged = now_s();
            let mut text = Vec::new();
            Said::Ping((pinged * 100_000.0) as u32).write(&mut text);
            line.to.write_all(&text).map_err(|_| "The connection ended.")?;
        }
        if wait_for(&mut [PollFd::readable(line.from.as_raw_fd())], 5) {
            let mut piece = [0; 1024];
            let size = read_piece(line.from.as_raw_fd(), &mut piece);
            if size == 0 {
                return Err("The connection ended.".into());
            }
            came.extend(&piece[..size]);
            while let Some(at) = came.iter().position(|byte| *byte == b'\n') {
                let text: Vec<u8> = came.drain(..=at).collect();
                let sent = String::from_utf8_lossy(&text).trim().strip_prefix("p ").and_then(|sent| sent.parse::<f64>().ok());
                all.extend(sent.map(|sent| now_s() * 1000.0 - sent / 100.0));
            }
        }
    }
    line.end();
    let (half, most) = delays(all).ok_or("It did not answer.")?;
    // A movement goes only one way.
    Ok(format!("{} is about {:.0} ms away, and 9 of 10 times less than {:.0} ms.", device.card.name, (half / 2.0).max(1.0), (most / 2.0).max(1.0)))
}

// ---- Another computer uses this one

fn swipe(way: Swipe) {
    match way {
        Swipe::Next => spawn(&["/usr/local/bin/ashlar-toplevel", "cycle", "next"]),
        Swipe::Previous => spawn(&["/usr/local/bin/ashlar-toplevel", "cycle", "prev"]),
        Swipe::Up => spawn(&["/usr/local/bin/ashlar-open", "cascade", "open"]),
    }
}

/// Does what comes in on the standard input, until it ends or this computer is locked.
pub fn receive(from: &str, edge: Option<Edge>) -> Result<(), String> {
    if !settings::load().flag(ALLOWED, false) {
        return Err("Its keyboard and pointer cannot be used from here. Allow it there first, in Ashlar Link under This Computer.".into());
    }
    if is_apart() {
        return Err("It is disconnected from your other computers. The button in its taskbar connects it again.".into());
    }
    if is_using() || running_program(USED, NAME).is_some() {
        return Err("It is connected with another keyboard already.".into());
    }
    let no_desktop = || "The desktop there does not answer.".to_string();
    let mut pointer = Pointer::connect().ok_or_else(no_desktop)?;
    let mut keys = Keys::connect().ok_or_else(no_desktop)?;
    // Where the pointer goes back
    let mut desk = match edge {
        Some(edge) => {
            let mut desk = Desk::open().ok_or_else(no_desktop)?;
            desk.watch_edge(edge).ok_or_else(no_desktop)?;
            Some(desk)
        }
        None => None,
    };
    let _mark = Mark::set(USED).map_err(|error| error.to_string())?;
    let mut answer = io::stdout();
    let mut tell = |text: String| answer.write_all(text.as_bytes()).and_then(|()| answer.flush()).is_ok();
    tell("ready\n".into());
    spawn(&["notify-send", "-a", "Ashlar Link", "-t", "2000", from, "uses its keyboard and pointer here"]);

    let (mut letters, mut held, mut heard) = (Letters::default(), Held::default(), now_s());
    let (mut piece, mut looked) = (vec![0; 1 << 16], now_s());
    'all: loop {
        let mut files = vec![PollFd::readable(0)];
        files.extend(desk.as_ref().map(|desk| PollFd::readable(desk.as_raw_fd())));
        wait_for(&mut files, 400);
        // Before anything is done: nothing may get to the lock screen.
        if screen_locked() {
            tell("locked\n".into());
            break;
        }
        if now_s() - heard > GONE {
            break;
        }
        if now_s() - looked > 0.3 {
            looked = now_s();
            if is_apart() {
                break;
            }
        }
        if files[0].revents != 0 {
            let size = read_piece(0, &mut piece);
            let Some(all) = (size > 0).then(|| letters.take(&piece[..size])).flatten() else { break };
            heard = now_s();
            let ms = heard * 1000.0;
            for said in all {
                match said {
                    Said::Move(x, y) => pointer.act(Act::Move(x, y), ms),
                    Said::Place(x, y) => pointer.act(Act::At(x, y), ms),
                    Said::Scroll(x, y) => pointer.act(Act::Scroll(x, y), ms),
                    Said::ScrollEnd => pointer.act(Act::ScrollEnd, ms),
                    Said::Wheel { sideways, way, notches } => pointer.act(Act::Wheel(sideways, way, notches), ms),
                    Said::Button(button, down) => {
                        if held.note(false, button, down) {
                            pointer.act(Act::Button(button, down), ms);
                        }
                    }
                    Said::Key(key, down) => {
                        if held.note(true, key, down) {
                            keys.press(key, down, ms);
                        }
                    }
                    Said::Modifiers(which) => keys.modifiers(which),
                    Said::Keymap(map) => keys.layout(&map),
                    Said::Swipe(way) => swipe(way),
                    Said::Ping(number) => {
                        if !tell(format!("p {number}\n")) {
                            break 'all;
                        }
                    }
                }
            }
        }
        if let Some(desk) = &mut desk
            && files[1].revents != 0
        {
            let Some(all) = desk.hear() else { break };
            for heard in all {
                if let Heard::Edge(height) = heard {
                    tell(format!("back {height:.4}\n"));
                    break 'all;
                }
            }
        }
    }
    let ms = now_s() * 1000.0;
    for (is_key, code) in std::mem::take(&mut held.0) {
        if is_key { keys.press(code, false, ms) } else { pointer.act(Act::Button(code, false), ms) }
    }
    keys.modifiers([0; 4]);
    keys.finish();
    Ok(())
}

// ---- Past the edge of the screen

fn chosen_edge() -> Option<(Edge, Device)> {
    let settings = settings::load();
    if settings.flag(APART, false) {
        return None;
    }
    let edge = Edge::read(settings.text(EDGE))?;
    let to = settings.text(EDGE_TO);
    Some((edge, link::devices().into_iter().find(|device| device.id() == to)?))
}

/// Waits for the pointer at the chosen edge, for as long as one is chosen. For the background, about 1 MB.
pub fn wait_at_edge() -> Result<(), String> {
    if running_program(WAITS, NAME).is_some() {
        return Ok(());
    }
    let _mark = Mark::set(WAITS).map_err(|error| error.to_string())?;
    let mut quiet_until = 0.0;
    while !stopping() {
        let Some((edge, device)) = chosen_edge() else { break };
        let mut desk = Desk::open().ok_or("The desktop does not answer.")?;
        desk.watch_edge(edge).ok_or("The desktop does not answer.")?;
        // Screens come and go: then it begins again.
        'same: while !stopping() {
            if !wait_for(&mut [PollFd::readable(desk.as_raw_fd())], 5000) {
                if chosen_edge().is_none_or(|chosen| chosen != (edge, device.clone())) {
                    break;
                }
                continue;
            }
            for heard in desk.hear().ok_or("The desktop ended.")? {
                match heard {
                    Heard::Edge(height) if now_s() > quiet_until && running_program(USED, NAME).is_none() => {
                        if let Err(why) = take_over(&device, Some((edge, height))) {
                            spawn(&["notify-send", "-a", "Ashlar Link", "-t", "5000", "Keyboard and pointer stay here", &why]);
                            quiet_until = now_s() + 15.0;
                        }
                        break 'same; // What happened meanwhile does not count.
                    }
                    Heard::Screens | Heard::Closed => {
                        crate::sleep(Duration::from_millis(500));
                        break 'same;
                    }
                    _ => (),
                }
            }
        }
    }
    Ok(())
}

/// Starts or ends what waits at the edge, as it was chosen.
pub fn apply() {
    match (chosen_edge(), running_program(WAITS, NAME)) {
        (Some(_), None) => crate::spawn(&[link::PROGRAM, "edge"]),
        (None, Some(process)) => drop(output(3, &["kill", &process.to_string()])),
        _ => (), // It sees another choice by itself.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_is_dark_only_as_long_as_the_message() {
        assert_eq!([0.0, TOLD, TOLD + CLEARS / 2.0, TOLD + CLEARS, 1e6].map(shade), [DARK, DARK, DARK / 2, 0, 0]);
    }

    #[test]
    fn everything_arrives_as_it_was_sent_also_in_pieces() {
        let all = vec![
            Said::Place(0.006, 0.5),
            Said::Move(1.5, -2.25),
            Said::Button(0x110, true),
            Said::Button(0x110, false),
            Said::Scroll(0.0, 12.0),
            Said::ScrollEnd,
            Said::Wheel { sideways: false, way: 15.0, notches: 1 },
            Said::Keymap(b"xkb {\n k 1 1\n};\0".to_vec()),
            Said::Key(30, true),
            Said::Key(30, false),
            Said::Modifiers([1, 0, 2, 0]),
            Said::Swipe(Swipe::Previous),
            Said::Ping(7),
        ];
        let mut bytes = Vec::new();
        all.iter().for_each(|said| said.write(&mut bytes));
        for size in [1, 3, 17, bytes.len()] {
            let mut letters = Letters::default();
            let got: Vec<Said> = bytes.chunks(size).flat_map(|piece| letters.take(piece).unwrap()).collect();
            assert_eq!(got, all, "in pieces of {size}");
        }
    }

    #[test]
    fn late_movements_become_one_but_never_pass_a_click() {
        let got = Letters::default().take(b"m 1 2\nm 3 -1\nb 272 1\nm 5 5\nm 1 1\n").unwrap();
        assert_eq!(got, [Said::Move(4.0, 1.0), Said::Button(272, true), Said::Move(6.0, 6.0)]);
    }

    #[test]
    fn nonsense_ends_it() {
        for text in ["x\n", "k 0 1\n", "k 99999 1\n", "k 30 2\n", "m nan 0\n", "m inf 0\n", "m 1e9 0\n", "a 2 0\n", "b 30 1\n", "y 0\n", "y 99999999\n", "w 0 1 999\n", "g 3\n"] {
            assert_eq!(Letters::default().take(text.as_bytes()), None, "{text}");
        }
        assert_eq!(Letters::default().take(&[b'm'; 300]), None);
        assert_eq!(Letters::default().take(b"\xff\n"), None);
    }

    #[test]
    fn a_key_that_was_down_before_is_not_passed_on() {
        let mut held = Held::default();
        assert!(!held.note(true, 125, false));
        assert!(held.note(true, 29, true) && held.note(true, 56, true));
        assert!(held.has(CTRL) && held.has(ALT));
        assert!(held.note(true, 29, false) && !held.has(CTRL));
        assert!(!held.note(false, 56, false), "a button is no key");
    }

    #[test]
    fn only_a_push_goes_over() {
        let mut push = Push::default();
        assert!(!push.moved(500.0, 0.0), "it is not at the edge");
        push.touch(1.0);
        assert!(!push.moved(400.0, 1.02), "thrown there");
        assert!(push.moved(5.0, 1.2));
        assert!(!push.moved(500.0, 1.3), "only once");
        push.touch(2.0);
        assert!(!push.moved(100.0, 2.1) && !push.moved(-1.0, 2.2) && !push.moved(100.0, 2.5), "it went back in between");
    }

    #[test]
    fn delays_are_counted() {
        assert_eq!(delays(vec![]), None);
        assert_eq!(delays((1..=10).map(f64::from).collect()), Some((6.0, 10.0)));
    }
}
