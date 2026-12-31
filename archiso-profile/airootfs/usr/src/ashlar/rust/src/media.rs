//! Play, pause, stop, next and previous, for the keys of the Type Cover and of headphones: `ashlar-ctl media play-pause`
//!
//! Browsers and music apps tell the desktop what they are playing (MPRIS), and can be told to stop. mpv does not, but takes
//! these keys itself while it is in front.

use crate::{output, runtime_dir, wayfire};
use std::fs;

const START: &str = "org.mpris.MediaPlayer2.";
const PLACE: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
/// Which player the keys were last for
const LAST: &str = "ashlar-media-player";

/// The players in what `busctl list` prints
fn names(printed: &str) -> Vec<String> {
    printed.lines().filter_map(|line| line.split_whitespace().next()).filter(|name| name.starts_with(START)).map(String::from).collect()
}

/// The one the keys are for: what is playing, else what they last stopped, else what is paused, else any
fn chosen<'a>(players: &'a [(String, String)], last: &str) -> Option<&'a str> {
    let first = |wanted: &dyn Fn(&(String, String)) -> bool| players.iter().find(|player| wanted(player));
    first(&|(_, state)| state == "Playing")
        .or_else(|| first(&|(name, _)| name == last))
        .or_else(|| first(&|(_, state)| state == "Paused"))
        .or_else(|| players.first())
        .map(|(name, _)| name.as_str())
}

fn state(name: &str) -> String {
    let printed = output(2, &["busctl", "--user", "get-property", name, PLACE, PLAYER, "PlaybackStatus"]).1;
    printed.trim_start_matches("s ").trim_matches('"').to_string()
}

/// The answer tells whether anybody took it.
pub fn press(what: &str) -> Result<bool, String> {
    let (method, key) = match what {
        "play-pause" => ("PlayPause", "XF86AudioPlay"),
        "next" => ("Next", "XF86AudioNext"),
        "previous" => ("Previous", "XF86AudioPrev"),
        "stop" => ("Stop", "XF86AudioStop"),
        _ => return Err("play-pause, stop, next or previous?".into()),
    };
    // Wayfire keeps the key for this program, and does not look at keys typed this way, so it does not come back here.
    let hand_on = || output(2, &["wtype", "-k", key]).0;
    if wayfire::windows().iter().any(|window| window.activated && window.app_id == "mpv") {
        return Ok(hand_on());
    }
    let players: Vec<(String, String)> =
        names(&output(2, &["busctl", "--user", "list", "--no-legend"]).1).into_iter().map(|name| (name.clone(), state(&name))).collect();
    let note = runtime_dir().join(LAST);
    let last = fs::read_to_string(&note).unwrap_or_default();
    let Some(player) = chosen(&players, &last) else { return Ok(hand_on()) };
    let _ = fs::write(note, player);
    Ok(output(3, &["busctl", "--user", "call", player, PLACE, PLAYER, method]).0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_players() {
        let printed = ":1.5 900 brave ashlar :1.5 - - -\norg.mpris.MediaPlayer2.brave.instance900 900 brave ashlar :1.5\norg.freedesktop.Notifications 7 mako\n";
        assert_eq!(names(printed), ["org.mpris.MediaPlayer2.brave.instance900"]);
        assert!(names("").is_empty());
    }

    #[test]
    fn what_plays_comes_first() {
        let players = |states: &[(&str, &str)]| states.iter().map(|(name, state)| (name.to_string(), state.to_string())).collect::<Vec<_>>();
        let two = players(&[("a", "Paused"), ("b", "Playing")]);
        assert_eq!(chosen(&two, "a"), Some("b"));
        // The same key starts again what it stopped.
        let stopped = players(&[("a", "Paused"), ("b", "Paused")]);
        assert_eq!((chosen(&stopped, "b"), chosen(&stopped, "gone")), (Some("b"), Some("a")));
        assert_eq!(chosen(&players(&[("a", "Stopped"), ("b", "Paused")]), ""), Some("b"));
        assert_eq!((chosen(&players(&[("a", "Stopped")]), ""), chosen(&[], "a")), (Some("a"), None));
    }

    #[test]
    fn refuses_other_words() {
        assert!(press("louder").is_err());
    }
}
