//! ashlar-autobrightness — smooth auto-brightness for Surface Go 2
//!
//! The backlight follows the room's light in one continuous movement:
//!   - The light sensor is read 4 times a second. The middle value of the last 2 seconds counts,
//!     so a hand or a shadow passing by changes nothing.
//!   - Nothing moves until the light has really changed: 4.5% away for 1.75 s. From then on the
//!     brightness follows the light until both are at rest, instead of fading, stopping and
//!     fading again.
//!   - It speeds up and slows down gently, at 60 Hz, in steps the eye sees as equal. The
//!     backlight has only 1500 levels, and the eye notices one level far more in the dark, so it
//!     moves through the dark levels more slowly.
//!   - Moving the slider teaches it an offset, once the slider has been let go.
//!   - Pauses while the screen is blacked out (brightness 0) or when turned off in settings.json.
//!
//! Usage:
//!   ashlar-autobrightness              run (ends at once without a light sensor or a backlight)
//!   ashlar-autobrightness --self-test  check the movement against made-up rooms

use ashlar_native::json::Json;
use ashlar_native::{home, now_s, sleep, stop_on_signals, stopping};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

/// Only the slider gets it this low: for reading in the dark
const MIN_LEVEL: f64 = 0.01;
/// Time between two light readings
const SENSE_S: f64 = 0.25;
/// Readings the middle one is taken from
const READINGS: usize = 9;
/// A smaller difference is left alone
const DEADBAND: f64 = 0.045;
/// How long a difference must last
const CONFIRM_S: f64 = 1.75;
/// Fastest movement, in eye brightness per second
const MAX_SPEED: f64 = 0.15;
// These two make it glide in without overshooting
const APPROACH_S: f64 = 1.0;
const SPEED_UP_S: f64 = 0.25;
/// The slider has been let go after this long
const SLIDER_REST_S: f64 = 1.0;
/// Bed Mode puts the level from before back around the time that this is on again, which is not somebody at the slider.
const TURNED_ON_S: f64 = 2.0;

/// The level for this much light: 0 lux 0.10, 10 lux 0.35, 100 lux 0.58, 500 lux 0.75
fn lux_to_level(lux: f64) -> f64 {
    (0.10 + 0.24 * (lux.max(0.0) + 1.0).log10()).clamp(0.08, 1.0)
}

/// How bright the eye finds a backlight level (0 to 1 of the light it gives)
fn to_eye(level: f64) -> f64 {
    level.clamp(0.0, 1.0).powf(1.0 / 2.2)
}

fn from_eye(eye: f64) -> f64 {
    eye.clamp(0.0, 1.0).powf(2.2)
}

/// All of the decisions, without any files, so that --self-test can try them
struct Control {
    max_raw: f64,
    lux: Vec<f64>,
    lux_next: usize,
    /// Level for this light, smoothed
    wanted: f64,
    /// What the slider taught
    bias: f64,
    /// Where the movement is, and how fast
    eye: f64,
    speed: f64,
    /// How long the light has asked for another level
    away_s: f64,
    rest_s: f64,
    following: bool,
    /// The level this program last set
    written: i64,
    /// Somebody else is changing the level: what it was last, and for how long
    slider: Option<(i64, f64)>,
    /// The screen is off: the level it had before
    blackout: Option<i64>,
}

impl Control {
    fn new(max_raw: i64, raw: i64, lux: f64) -> Self {
        let mut c = Self {
            max_raw: max_raw as f64,
            lux: vec![lux],
            lux_next: 1,
            wanted: 0.0,
            bias: 0.0,
            eye: 0.0,
            speed: 0.0,
            away_s: 0.0,
            rest_s: 0.0,
            following: false,
            written: raw,
            slider: None,
            blackout: None,
        };
        c.wanted = c.level_for_light();
        c.stay(raw);
        c
    }

    fn middle_lux(&self) -> f64 {
        let mut sorted = self.lux.clone();
        sorted.sort_by(f64::total_cmp);
        sorted[sorted.len() / 2]
    }

    fn level_for_light(&self) -> f64 {
        (lux_to_level(self.middle_lux()) + self.bias).clamp(MIN_LEVEL, 1.0)
    }

    fn stay(&mut self, raw: i64) {
        self.written = raw;
        self.eye = to_eye(raw as f64 / self.max_raw);
        self.speed = 0.0;
        self.away_s = 0.0;
        self.rest_s = 0.0;
        self.following = false;
    }

    /// A light reading, every SENSE_S
    fn light(&mut self, lux: f64) {
        if self.lux.len() < READINGS {
            self.lux.push(lux);
        } else {
            self.lux[self.lux_next % READINGS] = lux;
        }
        self.lux_next += 1;
        let level = self.level_for_light();
        self.wanted += (level - self.wanted) * (1.0 - (-SENSE_S / 0.6).exp());
        if self.blackout.is_some() || self.slider.is_some() || self.following {
            return;
        }
        let now = self.written as f64 / self.max_raw;
        self.away_s = if (level - now).abs() >= DEADBAND { self.away_s + SENSE_S } else { 0.0 };
        if self.away_s >= CONFIRM_S {
            self.following = true;
            self.rest_s = 0.0;
        }
    }

    /// One frame. `raw` is the level the backlight has now; returns the one to set.
    fn frame(&mut self, raw: i64, dt: f64) -> i64 {
        if raw <= 1 {
            // ashlar-blackout has the screen off
            let before = self.slider.map_or(self.written, |(level, _)| level);
            self.blackout.get_or_insert(before);
            return raw;
        }
        if let Some(before) = self.blackout.take()
            && (raw - before).abs() <= (0.01 * self.max_raw) as i64 + 1
        {
            // Back as it was: nobody touched the slider.
            self.slider = None;
            self.stay(raw);
            return raw;
        }
        if raw != self.slider.map_or(self.written, |(level, _)| level) {
            self.slider = Some((raw, 0.0));
            return raw;
        }
        if let Some((_, rested)) = &mut self.slider {
            *rested += dt;
            if *rested >= SLIDER_REST_S {
                self.slider = None;
                self.bias = (raw as f64 / self.max_raw - lux_to_level(self.middle_lux())).clamp(-0.35, 0.35);
                self.wanted = self.level_for_light();
                self.stay(raw);
            }
            return raw;
        }
        if !self.following {
            return raw;
        }

        let away = to_eye(self.wanted) - self.eye;
        let speed = (away / APPROACH_S).clamp(-MAX_SPEED, MAX_SPEED);
        self.speed += (speed - self.speed) * (1.0 - (-dt / SPEED_UP_S).exp());
        self.eye = (self.eye + self.speed * dt).clamp(0.0, 1.0);
        self.rest_s = if away.abs() < 0.004 { self.rest_s + dt } else { 0.0 };
        if self.rest_s >= 1.0 {
            self.following = false;
            self.away_s = 0.0;
            self.speed = 0.0;
        }
        self.written = ((from_eye(self.eye) * self.max_raw).round() as i64).max(2);
        self.written
    }
}

fn read_number(path: &Path) -> Option<f64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn entries(dir: &str) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path())
}

/// The light sensor's file, and what to multiply its number with to get lux
fn find_sensor() -> Option<(PathBuf, f64)> {
    entries("/sys/bus/iio/devices").find_map(|device| {
        let lux = device.join("in_illuminance_input");
        if read_number(&lux).is_some() {
            return Some((lux, 1.0));
        }
        let raw = device.join("in_illuminance_raw");
        read_number(&raw)?;
        let scale = read_number(&device.join("in_illuminance_scale")).filter(|s| *s > 0.0);
        Some((raw, scale.unwrap_or(1.0)))
    })
}

/// The backlight's file and its highest level
fn find_backlight() -> Option<(PathBuf, i64)> {
    let intel = PathBuf::from("/sys/class/backlight/intel_backlight");
    std::iter::once(intel).chain(entries("/sys/class/backlight")).find_map(|device| {
        let max = read_number(&device.join("max_brightness")).filter(|max| *max >= 10.0)?;
        Some((device.join("brightness"), max.round() as i64))
    })
}

/// "auto_brightness" in ~/.config/ashlar/settings.json; on unless it says false. Bed Mode stays dark.
fn enabled_in_settings() -> bool {
    let settings = fs::read_to_string(home(".config/ashlar/settings.json")).ok().and_then(|text| Json::parse(&text));
    settings.is_none_or(|settings| settings.flag("auto_brightness", true) && settings.text("night_light_mode") != "bed")
}

fn write_level(file: &File, level: i64) -> bool {
    file.write_all_at(format!("{level}\n").as_bytes(), 0).is_ok()
}

fn follow_the_light() -> Option<()> {
    let (sensor, scale) = find_sensor()?;
    let (backlight, max_raw) = find_backlight()?;
    let level = || Some(read_number(&backlight)?.round() as i64);
    let lux = || Some(read_number(&sensor)? * scale);
    let file = OpenOptions::new().write(true).open(&backlight).ok()?;

    let mut control = Control::new(max_raw, level()?, lux().unwrap_or(50.0));
    let mut last = now_s();
    let mut sensed = last;
    let mut enabled = true;
    let mut off_until = last;
    while !stopping() {
        sleep(Duration::from_millis(if control.following && enabled { 16 } else { 250 }));
        let now = now_s();
        let mut dt = now - last;
        last = now;
        if now - sensed >= SENSE_S * 0.95 {
            sensed = now;
            if !enabled_in_settings() {
                off_until = now + TURNED_ON_S;
            }
            enabled = now >= off_until;
            if enabled && let Some(lux) = lux() {
                control.light(lux);
            }
        }
        let Some(raw) = level() else { continue };
        if !enabled {
            // Keep up, so that turning it on again starts from here.
            control.slider = None;
            control.blackout = None;
            control.stay(raw);
            continue;
        }
        // A late frame (busy tablet, wake from sleep) must not become a jump.
        if control.following {
            dt = dt.min(0.05);
        }
        let next = control.frame(raw, dt);
        if next != raw && !write_level(&file, next) {
            control.stay(raw);
        }
    }
    Some(())
}

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--self-test") {
        return self_test::run();
    }
    stop_on_signals();
    follow_the_light();
    ExitCode::SUCCESS
}

/// Rooms played through the same code that runs all day
mod self_test {
    use super::*;

    struct Seen {
        starts: u32,
        turns: u32,
        /// Largest step of one frame, as the eye sees it
        biggest: f64,
        first: i64,
        last: i64,
    }

    /// The same noise every time, from -1 to 1
    fn noise(seed: &mut u32) -> f64 {
        *seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
        f64::from((*seed >> 16) & 0x7fff) / 16383.5 - 1.0
    }

    fn play(c: &mut Control, raw: &mut i64, room: fn(f64) -> f64, seconds: u32) -> Seen {
        let mut seen = Seen { starts: 0, turns: 0, biggest: 0.0, first: *raw, last: *raw };
        let (mut seed, mut direction, mut moving) = (7, 0, false);
        for f in 0..seconds * 60 {
            if f % 15 == 0 {
                c.light(room(f64::from(f) / 60.0) * (1.0 + 0.03 * noise(&mut seed)));
            }
            let next = c.frame(*raw, 1.0 / 60.0);
            let step = to_eye(next as f64 / c.max_raw) - to_eye(*raw as f64 / c.max_raw);
            seen.biggest = seen.biggest.max(step.abs());
            if next != *raw {
                let d = (next - *raw).signum();
                seen.turns += u32::from(direction != 0 && d != direction);
                direction = d;
            }
            seen.starts += u32::from(c.following && !moving);
            moving = c.following;
            *raw = next;
        }
        seen.last = *raw;
        seen
    }

    fn level(lux: f64, bias: f64) -> i64 {
        ((lux_to_level(lux) + bias).clamp(MIN_LEVEL, 1.0) * 1500.0).round() as i64
    }

    pub fn run() -> ExitCode {
        let mut bad = 0;
        let mut check = |ok: bool, what: &str, s: &Seen| {
            if !ok {
                eprintln!(
                    "FAIL: {what} ({} -> {}, starts {}, turns {}, biggest step {:.2}%)",
                    s.first, s.last, s.starts, s.turns, s.biggest * 100.0
                );
                bad += 1;
            }
        };
        let steady = |_: f64| 366.0;
        let shadow = |t: f64| if t > 5.0 && t < 6.5 { 8.0 } else { 400.0 };
        let lamp_on = |t: f64| if t < 5.0 { 3.0 } else { 400.0 };
        let lamp_off = |t: f64| if t < 5.0 { 400.0 } else { 0.0 };
        let sunset = |t: f64| 1500.0 * 10f64.powf(-t / 20.0);
        let near = 15; // 1%

        let curve = [0.0, 15.0, 150.0, 1200.0].map(lux_to_level);
        let mut raw = level(366.0, 0.0);
        let mut c = Control::new(1500, raw, 366.0);
        let s = play(&mut c, &mut raw, steady, 60);
        check(curve.is_sorted() && curve[0] >= 0.08 && curve[3] <= 1.0, "more light must mean brighter", &s);
        check(s.last == s.first && s.starts == 0, "steady light must not move anything", &s);
        let s = play(&mut c, &mut raw, shadow, 20);
        check(s.last == s.first && s.starts == 0, "a passing shadow must be ignored", &s);

        // One movement, one direction, no visible step, and it gets there.
        raw = level(3.0, 0.0);
        c = Control::new(1500, raw, 3.0);
        let s = play(&mut c, &mut raw, lamp_on, 25);
        let there = (s.last - level(400.0, 0.0)).abs() <= near;
        check(s.starts == 1 && s.biggest < 0.006 && there, "lamp on", &s);
        let mut biggest = s.biggest;
        let s = play(&mut c, &mut raw, lamp_off, 30);
        let there = (s.last - level(0.0, 0.0)).abs() <= near;
        check(s.starts == 1 && s.biggest < 0.006 && there, "lamp off", &s);
        biggest = biggest.max(s.biggest);

        raw = level(1500.0, 0.0);
        c = Control::new(1500, raw, 1500.0);
        let s = play(&mut c, &mut raw, sunset, 60);
        check(s.starts <= 2 && s.biggest < 0.006 && s.last < s.first / 3, "slow sunset", &s);

        // The slider wins at once, also in the middle of a movement, and is remembered.
        raw = level(3.0, 0.0);
        c = Control::new(1500, raw, 3.0);
        play(&mut c, &mut raw, lamp_on, 9);
        raw = 1300;
        let s = play(&mut c, &mut raw, steady, 30);
        check(s.last == 1300 && c.bias > 0.1, "slider must be kept", &s);

        // As dark as it goes, in a dark room
        let mut dark = 15;
        let mut bed = Control::new(1500, level(0.0, 0.0), 0.0);
        let s = play(&mut bed, &mut dark, |_| 0.0, 30);
        check(s.last == 15, "the lowest level must be kept", &s);

        // Screen off and on again: no level set while off, nothing learned.
        let (bias, kept) = (c.bias, raw);
        raw = 0;
        let s = play(&mut c, &mut raw, steady, 10);
        check(s.first == 0 && s.last == 0, "blackout must stay dark", &s);
        raw = kept;
        let s = play(&mut c, &mut raw, steady, 10);
        check(s.last == kept && c.bias == bias, "blackout must not count as the slider", &s);

        if bad > 0 {
            return ExitCode::FAILURE;
        }
        println!(
            "[PASS] ashlar-autobrightness: steady light still, shadows ignored, lamp and sunset in one movement, \
             biggest step {:.2}%/frame, slider and blackout kept",
            biggest * 100.0
        );
        ExitCode::SUCCESS
    }
}
