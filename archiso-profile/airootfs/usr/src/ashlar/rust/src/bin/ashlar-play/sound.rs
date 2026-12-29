//! Short tones, made here and played by PipeWire. Nothing runs between them.

use std::f64::consts::TAU;
use std::io::Write;
use std::process::{Command, Stdio};

const RATE: f64 = 24_000.0;

/// Pitch in Hz, length in seconds, loudness from 0 to 1, and when it starts
pub type Tone = (f64, f64, f64, f64);

pub const PLACE: &[Tone] = &[(520.0, 0.07, 0.14, 0.0)];
pub const DRAW: &[Tone] = &[(300.0, 0.06, 0.10, 0.0), (380.0, 0.05, 0.08, 0.04)];
pub const UNDO: &[Tone] = &[(330.0, 0.08, 0.10, 0.0)];
pub const HINT: &[Tone] = &[(740.0, 0.09, 0.10, 0.0), (880.0, 0.09, 0.10, 0.09)];
pub const NO: &[Tone] = &[(160.0, 0.12, 0.10, 0.0)];
pub const WIN: &[Tone] = &[
    (523.0, 0.22, 0.14, 0.0),
    (659.0, 0.22, 0.14, 0.13),
    (784.0, 0.22, 0.14, 0.26),
    (1047.0, 0.22, 0.14, 0.39),
    (1319.0, 0.22, 0.14, 0.52),
];

fn samples(tones: &[Tone]) -> Vec<u8> {
    let seconds = tones.iter().map(|(_, length, _, start)| start + length).fold(0.0, f64::max) + 0.03;
    let at = |time: f64| -> f64 {
        let one = |&(pitch, length, loudness, start): &Tone| {
            let time = time - start;
            if !(0.0..length).contains(&time) {
                return 0.0;
            }
            let wave = (time * pitch * TAU).sin() + (time * pitch * 3.0 * TAU).sin() / 9.0;
            // It starts softly, or it would click, and fades away.
            wave * loudness * (time / 0.004).min(1.0) * (0.007_f64).powf(time / length)
        };
        tones.iter().map(one).sum()
    };
    let count = (seconds * RATE) as usize;
    (0..count).flat_map(|i| ((at(i as f64 / RATE) * 32_000.0).clamp(-32_000.0, 32_000.0) as i16).to_le_bytes()).collect()
}

pub fn play(tones: &'static [Tone]) {
    std::thread::spawn(move || {
        let mut player = Command::new("pw-play");
        player.args(["--raw", "--rate", "24000", "--channels", "1", "--format", "s16", "-"]);
        let started = player.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Ok(mut player) = started {
            if let Some(mut input) = player.stdin.take() {
                let _ = input.write_all(&samples(tones));
            }
            let _ = player.wait();
        }
    });
}
