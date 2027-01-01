//! ashlar-nightlight — Night Eye Protection and Bed Mode, without a jump from one to the other
//!
//!   on [kelvins]      warm colors now (2500 to 5500, 3400 without a choice)
//!   auto [kelvins]    warm colors from 7 pm to 7 am
//!   bed [toggle]      as dark as the screen goes: candle light, dimmed, the lowest backlight. `toggle` also goes back to
//!                     what was set before
//!   off               the colors of the screen itself
//!   restore           what was saved, when the desktop starts
//!   status            as JSON
//!
//! Night Mode comes and goes with the warm colors (`night_mode_with_light` in settings.json).
//! These save what is wanted. One program in the background (`run`) holds the colors, moves them there together with the
//! backlight, and ends once there is nothing to hold. It is told about changes on ashlar-nightlight.sock.

use ashlar_native::light::Sensor;
use ashlar_native::nightlight::{self, BED_LEVEL, Look, MODE_S, Morning, SLIDER_S, Wanted, before_bed, bed_file, ease, from_eye, to_eye};
use ashlar_native::wayland::{Connection, DISPLAY, REGISTRY, numbers, reader};
use ashlar_native::{PollFd, clock, detached, now_s, output, runtime_dir, settings, spawn, stop_on_signals, stopping, wait_for};
use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

const MANAGER: &str = "zwlr_gamma_control_manager_v1";
const FRAME_MS: i32 = 16;
/// How often Auto Night looks at the clock
const CLOCK_MS: i32 = 5000;

fn socket() -> PathBuf {
    runtime_dir().join("ashlar-nightlight.sock")
}

/// Whether there is a program in the background, which now reads the settings again
fn poke() -> bool {
    UnixStream::connect(socket()).is_ok()
}

// ---- The screens

struct Screen {
    name: u32,
    /// What sets its colors, and how many steps it has once that is known
    control: u32,
    steps: usize,
}

struct Screens {
    desktop: Connection,
    manager: Option<u32>,
    /// Screens that were listed before the manager
    waiting: Vec<u32>,
    screens: Vec<Screen>,
    shown: Look,
}

impl Screens {
    fn open() -> Option<Self> {
        Some(Self { desktop: Connection::open()?, manager: None, waiting: Vec::new(), screens: Vec::new(), shown: Look::NONE })
    }

    fn add(&mut self, name: u32) {
        let Some(manager) = self.manager else { return self.waiting.push(name) };
        let output = self.desktop.bind(name, "wl_output", 1);
        let control = self.desktop.new_id();
        self.desktop.send(manager, 0, &numbers(&[control, output]));
        self.screens.push(Screen { name, control, steps: 0 });
    }

    /// None when the desktop has ended, or another program holds the colors
    fn handle(&mut self, object: u32, event: u16, content: &[u8]) -> Option<()> {
        let mut content = reader(content);
        if object == REGISTRY && event == 0 {
            let (name, interface) = (content.number()?, content.text()?);
            if interface == "wl_output" {
                self.add(name);
            } else if interface == MANAGER {
                self.manager = Some(self.desktop.bind(name, MANAGER, 1));
                for name in std::mem::take(&mut self.waiting) {
                    self.add(name);
                }
            }
        } else if object == REGISTRY {
            let gone = content.number()?;
            self.waiting.retain(|name| *name != gone);
            self.screens.retain(|screen| screen.name != gone);
        } else if object == DISPLAY && event == 0 {
            return None;
        } else if let Some(at) = self.screens.iter().position(|screen| screen.control == object) {
            if event == 0 {
                self.screens[at].steps = content.number()? as usize;
                let look = self.shown;
                self.paint(at, look)?;
            } else {
                // Also when a screen goes away, which is told right after this.
                self.desktop.send(object, 1, &[]);
                self.screens.remove(at);
                return (!self.screens.is_empty()).then_some(());
            }
        }
        Some(())
    }

    fn paint(&mut self, at: usize, look: Look) -> Option<()> {
        let Screen { control, steps, .. } = self.screens[at];
        if steps == 0 {
            return Some(());
        }
        // A new file each time, as the desktop may still be reading the last one
        let path = runtime_dir().join(format!("ashlar-nightlight-{}", std::process::id()));
        fs::write(&path, look.table(steps)).ok()?;
        let file = File::open(&path);
        let _ = fs::remove_file(&path);
        self.desktop.send_file(control, 0, &[], file.ok()?.as_raw_fd()).then_some(())
    }

    fn show(&mut self, look: Look) -> Option<()> {
        if look != self.shown {
            self.shown = look;
            for at in 0..self.screens.len() {
                self.paint(at, look)?;
            }
        }
        Some(())
    }
}

// ---- The backlight

struct Backlight {
    file: PathBuf,
    most: f64,
}

impl Backlight {
    fn find() -> Option<Self> {
        let number = |path: PathBuf| fs::read_to_string(path).ok()?.trim().parse::<f64>().ok();
        fs::read_dir("/sys/class/backlight").ok()?.flatten().find_map(|device| {
            let most = number(device.path().join("max_brightness")).filter(|most| *most >= 10.0)?;
            Some(Self { file: device.path().join("brightness"), most })
        })
    }

    fn level(&self) -> Option<i64> {
        fs::read_to_string(&self.file).ok()?.trim().parse().ok()
    }
}

/// The backlight on its way
struct Lamp {
    from: f64,
    to: i64,
    /// What was last set. Anything else means that somebody else is at it, who then wins.
    written: i64,
}

// ---- One movement

struct Movement {
    start: f64,
    seconds: f64,
    from: Look,
    lamp: Option<Lamp>,
}

struct Night {
    screens: Screens,
    backlight: Option<Backlight>,
    wanted: Wanted,
    goal: Look,
    movement: Option<Movement>,
    /// Whether the colors were warm when it was last looked at
    warm: Option<bool>,
    /// For the end of Bed Mode: the light in the room, and when it was last looked at
    sensor: Option<Sensor>,
    morning: Morning,
    looked: f64,
}

impl Night {
    /// Night Mode comes and goes with the warm colors.
    fn follow_mode(&mut self) {
        let warm = self.wanted.is_warm(clock::second_of_day());
        if self.warm == Some(warm) {
            return;
        }
        let before = self.warm.or_else(|| fs::read_to_string(nightlight::warm_file()).ok().map(|text| text.trim() == "warm"));
        self.warm = Some(warm);
        let file = nightlight::warm_file();
        let _ = file.parent().map(fs::create_dir_all);
        let _ = fs::write(file, if warm { "warm\n" } else { "clear\n" });
        if settings::load().flag(nightlight::WITH_NIGHT_MODE, true)
            && let Some(mode) = nightlight::new_mode(before, warm, settings::is_night())
        {
            // It takes a moment, and the colors must not wait for it.
            spawn(&["/usr/local/bin/ashlar-theme", "mode", mode]);
        }
    }

    /// Moves to what the settings say now. `first` when this program has just started
    fn follow(&mut self, first: bool) {
        let wanted = Wanted::load();
        let new_mode = first || wanted.mode != self.wanted.mode;
        self.goal = wanted.look(clock::second_of_day());
        let lamp = if new_mode { self.lamp(&wanted) } else { self.movement.take().and_then(|movement| movement.lamp) };
        self.wanted = wanted;
        if lamp.is_none() && self.goal == self.screens.shown {
            self.movement = None;
            return self.leave_bed();
        }
        // The lamp starts from where it is, so that its movement goes with the new one.
        let seconds = if new_mode || lamp.is_some() { MODE_S } else { SLIDER_S };
        self.movement = Some(Movement { start: now_s(), seconds, from: self.screens.shown, lamp: lamp.map(|lamp| self.from_here(lamp)) });
    }

    fn from_here(&self, lamp: Lamp) -> Lamp {
        let most = self.backlight.as_ref().map_or(1.0, |backlight| backlight.most);
        Lamp { from: to_eye(lamp.written as f64 / most), ..lamp }
    }

    /// In daylight hardly anything can be seen in Bed Mode, so it ends then, unless the user does not want that.
    fn end_bed_by_day(&mut self) {
        if !self.wanted.is_bed() {
            self.morning = Morning::default();
            return;
        }
        let now = now_s();
        let passed = now - self.looked;
        if passed < 1.0 {
            return;
        }
        self.looked = now;
        let lux = self.sensor.as_ref().and_then(Sensor::lux);
        if self.morning.is_here(clock::second_of_day(), nightlight::bed_age(), lux, passed) && settings::load().flag(nightlight::BED_ENDS, true) {
            settings::save("night_light_mode", before_bed().map_or("off".into(), |(mode, _)| mode).as_str());
            self.morning = Morning::default();
            self.follow(false);
            spawn(&["notify-send", "-a", "Ashlar", "-t", "6000", "Bed Mode has ended", "It is day. Settings → Display can keep it on."]);
        }
    }

    /// Down for Bed Mode, and up to where it was after that
    fn lamp(&self, wanted: &Wanted) -> Option<Lamp> {
        let backlight = self.backlight.as_ref()?;
        // At 0 the screen is off, and comes back on by itself.
        let now = backlight.level().filter(|now| *now > 0)?;
        let to = if wanted.is_bed() {
            (backlight.most * BED_LEVEL).round().max(1.0) as i64
        } else {
            before_bed()?.1.min(backlight.most as i64)
        };
        (to > 0 && to != now).then_some(Lamp { from: 0.0, to, written: now })
    }

    /// Everything is back as it was, and the automatic brightness may go on.
    fn leave_bed(&self) {
        if !self.wanted.is_bed() {
            let _ = fs::remove_file(bed_file());
        }
    }

    fn frame(&mut self) -> Option<()> {
        let Some(movement) = &mut self.movement else {
            // The clock moves Auto Night, and waking up from a long sleep can be a large step.
            let goal = self.wanted.look(clock::second_of_day());
            if goal == self.goal {
                return Some(());
            }
            self.goal = goal;
            if goal.is_close_to(self.screens.shown) {
                return self.screens.show(goal);
            }
            self.movement = Some(Movement { start: now_s(), seconds: MODE_S, from: self.screens.shown, lamp: None });
            return Some(());
        };
        let time = (now_s() - movement.start) / movement.seconds;
        let part = ease(time);
        let look = movement.from.toward(self.goal, part);
        if let (Some(lamp), Some(backlight)) = (&mut movement.lamp, &self.backlight) {
            let eye = lamp.from + (to_eye(lamp.to as f64 / backlight.most) - lamp.from) * part;
            let level = if time >= 1.0 { lamp.to } else { ((from_eye(eye) * backlight.most).round() as i64).max(1) };
            if backlight.level() != Some(lamp.written) || (level != lamp.written && fs::write(&backlight.file, level.to_string()).is_err()) {
                movement.lamp = None;
            } else {
                lamp.written = level;
            }
        }
        if time >= 1.0 {
            self.movement = None;
            self.leave_bed();
        }
        self.screens.show(look)
    }

    /// Nothing to hold, and nothing to wait for
    fn is_done(&self) -> bool {
        self.movement.is_none() && self.wanted.mode == "off"
    }
}

/// Returns true when it is no longer needed, false when the desktop or its colors are gone.
fn hold(listener: &UnixListener) -> bool {
    let Some(screens) = Screens::open() else { return false };
    let wanted = Wanted::load();
    let mut night = Night { screens, backlight: Backlight::find(), wanted, goal: Look::NONE, movement: None, warm: None, sensor: Sensor::find(), morning: Morning::default(), looked: now_s() };
    let mut ready = false;
    let patience = now_s() + 3.0;
    while !stopping() {
        // The movement starts once the screens can show it.
        if !ready && night.screens.screens.iter().any(|screen| screen.steps > 0) {
            ready = true;
            night.follow(true);
        }
        if !ready && now_s() > patience {
            return false;
        }
        if ready {
            night.follow_mode();
            night.end_bed_by_day();
            if night.frame().is_none() {
                return false;
            }
            if night.is_done() {
                return true;
            }
        }
        let wait = if !ready { 100 } else if night.movement.is_some() { FRAME_MS } else { CLOCK_MS };
        let mut sources = [PollFd::readable(night.screens.desktop.as_raw_fd()), PollFd::readable(listener.as_raw_fd())];
        if !wait_for(&mut sources, wait) {
            continue;
        }
        if sources[0].revents != 0 {
            let Some(messages) = night.screens.desktop.receive() else { return false };
            for (object, event, content) in messages {
                if night.screens.handle(object, event, &content).is_none() {
                    return false;
                }
            }
        }
        if sources[1].revents != 0 {
            while listener.accept().is_ok() {}
            if ready {
                night.follow(false);
            }
        }
    }
    true
}

/// The program in the background
fn run() -> ExitCode {
    let Ok(lock) = File::create(runtime_dir().join("ashlar-nightlight.lock")) else { return ExitCode::FAILURE };
    // Only one may hold the colors. One that is just ending no longer listens, so it is waited for.
    let end = now_s() + 2.0;
    while lock.try_lock().is_err() {
        if poke() {
            return ExitCode::SUCCESS;
        }
        if now_s() > end {
            return ExitCode::FAILURE;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // The filter that older versions used
    if output(2, &["pkill", "-x", "wlsunset"]).0 {
        std::thread::sleep(Duration::from_millis(100));
    }
    stop_on_signals();
    let _ = fs::remove_file(socket());
    let Ok(listener) = UnixListener::bind(socket()) else { return ExitCode::FAILURE };
    let _ = listener.set_nonblocking(true);
    // When the colors are taken away, for example as the screen changes, ask for them again.
    let done = (0..10).any(|_| {
        let done = hold(&listener);
        if !done && !stopping() {
            std::thread::sleep(Duration::from_secs(1));
        }
        done || stopping()
    });
    let _ = fs::remove_file(socket());
    if done { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

// ---- What is asked for

/// Tells the program in the background, or starts it.
fn apply() -> std::io::Result<()> {
    if poke() {
        return Ok(());
    }
    let myself = std::env::current_exe()?;
    detached(Command::new(myself).arg("run").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())).spawn().map(|_| ())
}

fn start_bed(before: &str) -> std::io::Result<()> {
    // On the way back from the last time, the level from then still counts.
    let level = before_bed().map(|(_, level)| level).filter(|level| *level > 0);
    let level = level.or_else(|| Backlight::find()?.level()).unwrap_or(0);
    fs::create_dir_all(bed_file().parent().unwrap_or(&bed_file()))?;
    fs::write(bed_file(), format!("{before} {level}\n"))
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let now = Wanted::load();
    let kelvins = words.get(1).and_then(|word| word.parse().ok()).map(nightlight::clamped);
    let change = |mode: &str| {
        settings::save("night_light_mode", mode);
        if let Some(kelvins) = kelvins {
            settings::save("night_light_temp", kelvins);
        }
        apply()
    };
    let done = match words.first().copied().unwrap_or("status") {
        "run" => return run(),
        mode @ ("on" | "auto") => change(mode),
        "off" => change("off"),
        "bed" if now.is_bed() && words.get(1) == Some(&"toggle") => change(&before_bed().map_or("off".into(), |(mode, _)| mode)),
        "bed" if now.is_bed() => apply(),
        "bed" => start_bed(&now.mode).and_then(|()| change("bed")),
        "restore" if now.mode == "off" && !bed_file().exists() => Ok(()),
        "restore" => apply(),
        "status" => {
            println!("{{\"mode\":\"{}\",\"temp\":{},\"active\":{}}}", now.mode, now.kelvins, socket().exists());
            Ok(())
        }
        _ => {
            eprintln!("Usage: ashlar-nightlight <on [kelvins]|auto [kelvins]|bed [toggle]|off|restore|status>");
            return ExitCode::FAILURE;
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ashlar-nightlight: {error}");
            ExitCode::FAILURE
        }
    }
}
