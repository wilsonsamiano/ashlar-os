//! Night Eye Protection and Bed Mode: the color of the screen, and how it moves from one to the next
//!
//! What is wanted is in settings.json (`night_light_mode`: off, on, auto or bed, and `night_light_temp`).

use crate::json::Json;
use crate::{home, settings};
use std::f64::consts::PI;
use std::fs;
use std::path::PathBuf;

/// White as the screen has it by itself
const NEUTRAL: f64 = 6500.0;
const DAY: i64 = 24 * 3600;
/// Auto Night becomes warm from 19:00 to 19:30, and white again from 6:30 to 7:00.
const SUNSET: i64 = 19 * 3600;
const SUNRISE: i64 = 7 * 3600;
const TWILIGHT: i64 = 1800;
/// How long a new mode takes to come in. It starts at once, and is gentle at both ends.
pub const MODE_S: f64 = 2.0;
/// The same for a step of the slider
pub const SLIDER_S: f64 = 0.3;
/// The backlight in Bed Mode, of 1
pub const BED_LEVEL: f64 = 0.01;

/// What the screen does with the colors
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// A million divided by the kelvins: the eye sees equal steps of this as equal.
    warmth: f64,
    /// Above 1, everything between black and white gets darker, and text stays readable.
    dim: f64,
}

impl Look {
    pub const NONE: Look = Look { warmth: 1e6 / NEUTRAL, dim: 1.0 };

    fn warm(kelvins: f64) -> Look {
        Look { warmth: 1e6 / kelvins, dim: 1.0 }
    }

    /// Part of the way to another one, from 0 to 1
    pub fn toward(self, other: Look, part: f64) -> Look {
        let between = |from: f64, to: f64| from + (to - from) * part;
        if part >= 1.0 { other } else { Look { warmth: between(self.warmth, other.warmth), dim: between(self.dim, other.dim) } }
    }

    /// So little that nobody sees it change at once
    pub fn is_close_to(self, other: Look) -> bool {
        (self.warmth - other.warmth).abs() < 4.0 && (self.dim - other.dim).abs() < 0.01
    }

    /// The table for the screen: `size` steps of red, then green, then blue
    pub fn table(self, size: usize) -> Vec<u8> {
        let steps = (size.max(2) - 1) as f64;
        let ramp = |most: f64| (0..size).map(move |step| (65535.0 * (step as f64 / steps * most).powf(self.dim)) as u16);
        white(1e6 / self.warmth).into_iter().flat_map(ramp).flat_map(u16::to_ne_bytes).collect()
    }
}

/// Slow, faster, slow again: how far a movement is after this part of its time
pub fn ease(part: f64) -> f64 {
    let part = part.clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// Daylight of this many kelvins, as x and y (https://en.wikipedia.org/wiki/Standard_illuminant)
fn daylight(t: f64) -> (f64, f64) {
    let x = 0.244063 + 0.09911e3 / t + 2.9678e6 / t.powi(2) - 4.6070e9 / t.powi(3);
    (x, -3.0 * x * x + 2.870 * x - 0.275)
}

/// Something glowing, such as a candle (https://en.wikipedia.org/wiki/Planckian_locus)
fn glow(t: f64) -> (f64, f64) {
    let x = -0.2661239e9 / t.powi(3) - 0.2343589e6 / t.powi(2) + 0.8776956e3 / t + 0.179910;
    let y = if t <= 2222.0 {
        -1.1064814 * x.powi(3) - 1.34811020 * x * x + 2.18555832 * x - 0.20219683
    } else {
        -0.9549476 * x.powi(3) - 1.37418593 * x * x + 2.09137015 * x - 0.16748867
    };
    (x, y)
}

/// How much of red, green and blue is left of white. Bright light is like daylight and dim light like a candle, as the eye
/// expects it. The colors are those of wlsunset, which did this before.
fn white(kelvins: f64) -> [f64; 3] {
    if kelvins >= NEUTRAL - 0.5 {
        return [1.0; 3];
    }
    let t = kelvins.max(1667.0);
    let (x, y) = if t >= 4000.0 {
        daylight(t)
    } else if t >= 2500.0 {
        let (day, candle) = (daylight(t), glow(t));
        let part = ((PI * (4000.0 - t) / 1500.0).cos() + 1.0) / 2.0;
        (day.0 * part + candle.0 * (1.0 - part), day.1 * part + candle.1 * (1.0 - part))
    } else {
        glow(t)
    };
    let z = 1.0 - x - y;
    let curve = |value: f64| {
        let value = value.clamp(0.0, 1.0);
        if value <= 0.0031308 { 12.92 * value } else { (1.055 * value).powf(1.0 / 2.2) - 0.055 }
    };
    let colors = [
        curve(3.2404542 * x - 1.5371385 * y - 0.4985314 * z),
        curve(-0.9692660 * x + 1.8760108 * y + 0.0415560 * z),
        curve(0.0556434 * x - 0.2040259 * y + 1.0572252 * z),
    ];
    let most = colors.into_iter().fold(0.0, f64::max);
    colors.map(|color| color / most)
}

/// The mode and the kelvins
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub mode: String,
    pub kelvins: f64,
}

impl Wanted {
    pub fn load() -> Self {
        Self::of(&settings::load())
    }

    fn of(settings: &Json) -> Self {
        let mode = match settings.text("night_light_mode") {
            mode @ ("on" | "auto" | "bed") => mode,
            _ => "off",
        };
        Self { mode: mode.into(), kelvins: clamped(settings.number("night_light_temp").unwrap_or(3400.0)) }
    }

    pub fn is_bed(&self) -> bool {
        self.mode == "bed"
    }

    /// Whether the colors are warm at this second of the day, also on the way there
    pub fn is_warm(&self, second: i64) -> bool {
        match self.mode.as_str() {
            "auto" => night(second) > 0.0,
            mode => mode != "off",
        }
    }

    /// How the screen should look at this second of the day
    pub fn look(&self, second: i64) -> Look {
        match self.mode.as_str() {
            "on" => Look::warm(self.kelvins),
            "auto" => Look::NONE.toward(Look::warm(self.kelvins), night(second)),
            "bed" => Look { dim: 1.0 / 0.7, ..Look::warm(1667.0) },
            _ => Look::NONE,
        }
    }
}

/// More would be blue again, and less is not readable.
pub fn clamped(kelvins: f64) -> f64 {
    kelvins.clamp(2500.0, 5500.0)
}

/// How much of the night there is at this second of the day, from 0 to 1
fn night(second: i64) -> f64 {
    let second = second.rem_euclid(DAY);
    if second < SUNRISE {
        ((SUNRISE - second) as f64 / TWILIGHT as f64).min(1.0)
    } else {
        ((second - SUNSET) as f64 / TWILIGHT as f64).clamp(0.0, 1.0)
    }
}

/// In settings.json: whether Night Mode comes and goes with the warm colors
pub const WITH_NIGHT_MODE: &str = "night_mode_with_light";

/// Night Mode when the colors become warm, and Day Mode when that ends. In between it stays as the user sets it, so only a
/// change counts. What it was last is in a file, as the tablet may have been off at 7 in the morning.
pub fn new_mode(was_warm: Option<bool>, is_warm: bool, now_night: bool) -> Option<&'static str> {
    // The first time nothing is known yet: warm colors then are the evening, and without them nothing has ended.
    let changed = was_warm.map_or(is_warm, |was| was != is_warm);
    (changed && is_warm != now_night).then_some(if is_warm { "night" } else { "day" })
}

pub fn warm_file() -> PathBuf {
    home(".local/state/ashlar-night-light")
}

/// In settings.json: whether Bed Mode ends by itself when it is day
pub const BED_ENDS: &str = "bed_ends_by_day";
/// Without a light sensor, this is the morning.
const GET_UP: i64 = 8 * 3600;
/// Daylight at a window. A lamp in the evening is below that.
const BRIGHT: f64 = 250.0;
/// A bedroom at night, also with a small lamp
const DARK: f64 = 60.0;
/// How long it must be bright: not just a door that opens
const BRIGHT_S: f64 = 15.0;
/// Bed Mode from this long ago was not switched on for now.
const LONG_AGO_S: f64 = 1800.0;

/// Finds out when Bed Mode should end, as hardly anything can be seen on such a dark screen in daylight. Whoever
/// switches it on while it is bright wants it like that, so it has to have been dark in between.
#[derive(Default)]
pub struct Morning {
    was_dark: bool,
    bright_s: f64,
}

impl Morning {
    /// `age` is how long ago Bed Mode was switched on, and `passed` how long ago this was asked last, in seconds.
    pub fn is_here(&mut self, second: i64, age: f64, lux: Option<f64>, passed: f64) -> bool {
        let second = second.rem_euclid(DAY);
        let Some(lux) = lux else {
            return (GET_UP..SUNSET).contains(&second) && age > (second - GET_UP) as f64;
        };
        self.was_dark |= lux < DARK || age > LONG_AGO_S;
        let bright = lux >= BRIGHT && (SUNRISE - 3600..SUNSET).contains(&second);
        self.bright_s = if bright && self.was_dark { self.bright_s + passed.min(5.0) } else { 0.0 };
        self.bright_s >= BRIGHT_S
    }
}

/// How long ago Bed Mode was switched on, in seconds
pub fn bed_age() -> f64 {
    let since = fs::metadata(bed_file()).and_then(|file| file.modified()).ok().and_then(|since| since.elapsed().ok());
    since.map_or(0.0, |since| since.as_secs_f64())
}

/// What was there before Bed Mode: "on 648" is the mode and the backlight. The file stays until the backlight is back.
pub fn bed_file() -> PathBuf {
    home(".local/state/ashlar-bed")
}

pub fn before_bed() -> Option<(String, i64)> {
    remembered(&fs::read_to_string(bed_file()).ok()?)
}

fn remembered(text: &str) -> Option<(String, i64)> {
    let mut words = text.split_whitespace();
    let mode = words.next().filter(|mode| matches!(*mode, "on" | "auto")).unwrap_or("off");
    Some((mode.into(), words.next().and_then(|level| level.parse().ok()).unwrap_or(0)))
}

/// How bright the eye finds a backlight level, both from 0 to 1, and back
pub fn to_eye(level: f64) -> f64 {
    level.clamp(0.0, 1.0).powf(1.0 / 2.2)
}

pub fn from_eye(eye: f64) -> f64 {
    eye.clamp(0.0, 1.0).powf(2.2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(mode: &str) -> Wanted {
        Wanted { mode: mode.into(), kelvins: 3000.0 }
    }

    #[test]
    fn colors_become_warmer() {
        assert_eq!(white(6500.0), [1.0; 3]);
        let mut before = white(6400.0);
        for kelvins in (1700..6400).rev().step_by(100) {
            let now = white(f64::from(kelvins));
            assert!(now[0] == 1.0 && now[1] <= before[1] && now[2] <= before[2], "{kelvins}: {now:?}");
            before = now;
        }
        assert_eq!(white(1500.0), white(1667.0));
    }

    #[test]
    fn a_table_has_three_ramps() {
        let table = Look::NONE.table(256);
        let value = |at: usize| u16::from_ne_bytes([table[at * 2], table[at * 2 + 1]]);
        assert_eq!((table.len(), value(0), value(255), value(256), value(511), value(767)), (1536, 0, 65535, 0, 65535, 65535));
        let bed = wanted("bed").look(0).table(256);
        // Darker in the middle, and as bright as before at the end of red
        assert!(u16::from_ne_bytes([bed[256], bed[257]]) < value(128) && bed[510..512] == [255, 255]);
    }

    #[test]
    fn no_step_of_a_movement_is_large() {
        let (from, to) = (Look::NONE, wanted("bed").look(0));
        let frames = (MODE_S * 60.0) as usize;
        let mut before = from.table(256);
        for frame in 1..=frames {
            let now = from.toward(to, ease(frame as f64 / frames as f64)).table(256);
            for (a, b) in before.chunks_exact(2).zip(now.chunks_exact(2)) {
                let step = i32::from(u16::from_ne_bytes([a[0], a[1]])) - i32::from(u16::from_ne_bytes([b[0], b[1]]));
                assert!(step.abs() < 65535 / 30, "frame {frame}: {step}");
            }
            before = now;
        }
        assert_eq!(before, to.table(256));
    }

    #[test]
    fn auto_follows_the_clock() {
        let at = |hour: i64, minute: i64| night(hour * 3600 + minute * 60);
        assert_eq!([at(12, 0), at(19, 0), at(19, 15), at(19, 30), at(0, 0), at(6, 30), at(6, 45), at(7, 0)], [0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 0.5, 0.0]);
        assert_eq!((wanted("auto").look(12 * 3600), wanted("auto").look(0)), (Look::NONE, wanted("on").look(0)));
        assert_eq!(wanted("nonsense").look(0), Look::NONE);
    }

    #[test]
    fn night_mode_comes_with_the_warm_colors() {
        assert_eq!([wanted("on"), wanted("bed"), wanted("off")].map(|wanted| wanted.is_warm(12 * 3600)), [true, true, false]);
        assert_eq!([12, 20, 3].map(|hour| wanted("auto").is_warm(hour * 3600)), [false, true, true]);
        assert_eq!((new_mode(Some(false), true, false), new_mode(Some(true), false, true)), (Some("night"), Some("day")));
        // What the user chose in the meantime stays, and nothing is done twice.
        assert_eq!((new_mode(Some(true), true, false), new_mode(Some(false), false, true)), (None, None));
        assert_eq!((new_mode(Some(false), true, true), new_mode(Some(true), false, false)), (None, None));
        assert_eq!((new_mode(None, true, false), new_mode(None, false, true)), (Some("night"), None));
    }

    #[test]
    fn reads_what_was_before() {
        assert_eq!(remembered("auto 648\n"), Some(("auto".into(), 648)));
        assert_eq!((remembered("off 15"), remembered("bed")), (Some(("off".into(), 15)), Some(("off".into(), 0))));
        let settings = Json::parse(r#"{"night_light_mode":"on","night_light_temp":900}"#).unwrap();
        assert_eq!(Wanted::of(&settings), Wanted { mode: "on".into(), kelvins: 2500.0 });
    }

    #[test]
    fn bed_mode_ends_in_the_morning() {
        const HOUR: i64 = 3600;
        let after = |hour: i64, age: f64, light: &[(f64, u32)]| {
            let mut morning = Morning::default();
            light.iter().any(|(lux, seconds)| (0..*seconds).any(|i| morning.is_here(hour * HOUR, age + f64::from(i), Some(*lux), 1.0)))
        };
        assert!(after(9, 10.0, &[(5.0, 5), (400.0, 20)]), "the curtains are opened");
        assert!(after(9, 7.0 * 3600.0, &[(400.0, 20)]), "the device was asleep while it got bright");
        assert!(!after(9, 10.0, &[(5.0, 5), (400.0, 8), (20.0, 2), (400.0, 8)]), "a door");
        assert!(!after(14, 1.0, &[(900.0, 600)]), "somebody wants it now");
        assert!(!after(23, 7200.0, &[(5.0, 5), (400.0, 60)]), "a bright lamp at night");
        assert!(!after(11, 7200.0, &[(20.0, 600)]), "still dark behind the curtains");
        // Without a light sensor
        let clock = |second: i64, age: f64| Morning::default().is_here(second, age, None, 1.0);
        assert_eq!([clock(8 * HOUR - 1, 36000.0), clock(8 * HOUR, 36000.0), clock(10 * HOUR, 3.0 * 3600.0), clock(10 * HOUR, 3600.0), clock(23 * HOUR, 80000.0)], [false, true, true, false, false]);
    }
}
