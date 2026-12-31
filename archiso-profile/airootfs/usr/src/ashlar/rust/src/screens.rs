//! More than one screen: next to each other, the same picture on all, or only the built-in one (`ashlar-ctl screens`,
//! the key with the two screens on laptops, and Settings → Display).
//!
//! It is kept in `wayfire.ini` for the same reason as the rotation: anything else is undone by the next reload.
//! The built-in screen is never switched off here. If the other one was then unplugged, nothing would be left to see.

use crate::rotation::{built_in, section};
use crate::{home, output};
use std::fs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Extend,
    Same,
    Only,
}

impl Mode {
    pub const ALL: [(&str, &str); 3] = [("extend", "Side by side"), ("same", "The same on both"), ("only", "Only this one")];

    pub fn from(id: &str) -> Option<Mode> {
        [Mode::Extend, Mode::Same, Mode::Only].into_iter().find(|mode| mode.id() == id)
    }

    pub fn id(self) -> &'static str {
        Self::ALL[self as usize].0
    }

    pub fn name(self) -> &'static str {
        Self::ALL[self as usize].1
    }

    pub fn next(self) -> Mode {
        match self {
            Mode::Extend => Mode::Same,
            Mode::Same => Mode::Only,
            Mode::Only => Mode::Extend,
        }
    }
}

/// The built-in screen and the others, from what `wlr-randr` prints. None without a built-in one
fn screens(printed: &str) -> Option<(String, Vec<String>)> {
    let ours = built_in(printed)?;
    let all = printed.lines().filter(|line| !line.starts_with([' ', '\t'])).filter_map(|line| line.split_whitespace().next());
    Some((ours.to_string(), all.filter(|name| *name != ours).map(str::to_string).collect()))
}

fn mode_in(ini: &str, other: &str) -> Mode {
    let lines: Vec<String> = ini.lines().map(Into::into).collect();
    let range = section(&lines, &format!("[output:{other}]")).unwrap_or_default();
    let mode = lines[range].iter().filter_map(|line| line.split_once('=')).find(|(key, _)| key.trim() == "mode").map(|(_, mode)| mode.trim());
    match mode {
        Some("off") => Mode::Only,
        Some(mode) if mode.starts_with("mirror") => Mode::Same,
        _ => Mode::Extend,
    }
}

fn arranged(ini: &str, ours: &str, others: &[String], mode: Mode) -> String {
    let mut lines: Vec<String> = ini.lines().map(Into::into).collect();
    let wanted = match mode {
        Mode::Extend => "mode = auto".to_string(),
        Mode::Same => format!("mode = mirror {ours}"),
        Mode::Only => "mode = off".to_string(),
    };
    for other in others {
        let heading = format!("[output:{other}]");
        let Some(range) = section(&lines, &heading) else {
            lines.extend(["".into(), heading, wanted.clone()]);
            continue;
        };
        let is_mode = |line: &String| line.split_once('=').is_some_and(|(key, _)| key.trim() == "mode");
        let mut body = vec![wanted.clone()];
        body.extend(lines[range.clone()].iter().filter(|line| !is_mode(line)).cloned());
        lines.splice(range, body);
    }
    lines.join("\n") + "\n"
}

/// How they are used now. None when there is no other screen
pub fn mode() -> Option<Mode> {
    let (_, others) = screens(&output(3, &["wlr-randr"]).1)?;
    Some(mode_in(&fs::read_to_string(home(".config/wayfire.ini")).ok()?, others.first()?))
}

pub fn set(mode: Mode) -> Result<(), String> {
    let (ours, others) = screens(&output(3, &["wlr-randr"]).1).ok_or("The screens could not be read.")?;
    if others.is_empty() {
        return Err("No other screen is connected.".into());
    }
    let ini = home(".config/wayfire.ini");
    let text = fs::read_to_string(&ini).map_err(|error| error.to_string())?;
    let new = home(".config/wayfire.ini.screens");
    fs::write(&new, arranged(&text, &ours, &others, mode)).and_then(|()| fs::rename(&new, &ini)).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "[output:eDP-1]\nmode = auto\nscale = 1.25\n\n[output:DP-3]\nscale = 1.0\nmode = 1920x1080\n\n[input]\nx = 1\n";

    #[test]
    fn finds_the_other_screens() {
        let printed = "eDP-1 \"BOE\"\n  Modes:\n    1920x1080 px\nDP-3 \"Dell\"\n  Enabled: yes\nHDMI-A-1 \"TV\"\n";
        assert_eq!(screens(printed), Some(("eDP-1".into(), vec!["DP-3".into(), "HDMI-A-1".into()])));
        assert_eq!(screens("DP-3 \"Dell\"\n"), None);
    }

    #[test]
    fn arranges_them_and_leaves_the_built_in_one_alone() {
        let others = ["DP-3".to_string(), "HDMI-A-1".to_string()];
        for mode in [Mode::Extend, Mode::Same, Mode::Only] {
            let ini = arranged(INI, "eDP-1", &others, mode);
            assert!(ini.starts_with("[output:eDP-1]\nmode = auto\nscale = 1.25\n\n"));
            assert!(ini.contains("scale = 1.0\n") && ini.contains("[input]\nx = 1\n"));
            assert_eq!((mode_in(&ini, "DP-3"), mode_in(&ini, "HDMI-A-1")), (mode, mode));
            // Once more changes nothing.
            assert_eq!(arranged(&ini, "eDP-1", &others, mode), ini);
            assert_eq!(Mode::from(mode.id()), Some(mode));
        }
        assert!(arranged(INI, "eDP-1", &others, Mode::Same).contains("[output:DP-3]\nmode = mirror eDP-1\n"));
        assert_eq!(mode_in(INI, "DP-9"), Mode::Extend);
        assert_eq!(Mode::Extend.next().next().next(), Mode::Extend);
    }
}
