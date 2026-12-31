//! Where the rotation of the screen is kept: in wayfire.ini, which Wayfire applies as soon as it is saved.
//! Setting it with wlr-randr did not last: any later reload, such as picking a theme, silently undid it.

use std::fs;
use std::path::Path;

/// Wayfire already turns touch with the screen. Another 180° on 90° and 270° lands the tap on the opposite
/// corner, so this stays as it is in every position. Writing it also clears what an older version stored.
pub const CALIBRATION: &str = "1 0 0 0 1 0";

/// How the screen is turned when the sensor reports this
pub fn transform_for(orientation: &str) -> Option<&'static str> {
    match orientation {
        "normal" => Some("normal"),
        "left-up" => Some("90"),
        "bottom-up" => Some("180"),
        "right-up" => Some("270"),
        _ => None,
    }
}

/// A quarter turn further
pub fn next(transform: &str) -> &'static str {
    match transform {
        "90" => "180",
        "180" => "270",
        "270" => "normal",
        _ => "90",
    }
}

/// The built-in screen, from what `wlr-randr` prints
pub fn built_in(printed: &str) -> Option<&str> {
    let ours = |name: &&str| ["eDP-", "LVDS-", "DSI-", "Virtual-", "HEADLESS-"].iter().any(|start| name.starts_with(start));
    printed.lines().filter(|line| !line.starts_with(' ')).filter_map(|line| line.split_whitespace().next()).find(ours)
}

pub fn is_touchscreen(name: &str) -> bool {
    let name = name.to_lowercase();
    ["elan9038", "ipts", "touchscreen", "wacom hid"].iter().any(|part| name.contains(part))
}

/// How large to draw things on a screen with this many pixels: about 853 points along its short side, as on the Surface.
pub fn scale_for((width, height): (u32, u32)) -> f64 {
    ((f64::from(width.min(height)) / 853.0 * 4.0 + 0.01).floor() / 4.0).clamp(1.0, 3.0)
}

/// wayfire.ini with that scale for the built-in screen, if it still has the one AshlarOS comes with. None: nothing to change
pub fn fitted(ini: &str, output: &str, pixels: (u32, u32)) -> Option<String> {
    let mut lines: Vec<String> = ini.lines().map(Into::into).collect();
    let range = section(&lines, &format!("[output:{output}]"))?;
    let scale = lines[range].iter_mut().find(|line| line.replace(' ', "") == "scale=1.5")?;
    let wanted = format!("scale = {}", scale_for(pixels));
    if *scale == wanted {
        return None;
    }
    *scale = wanted;
    Some(lines.join("\n") + "\n")
}

/// The built-in screens of this computer and how many pixels they have. `root` is `/`, except in tests.
pub fn built_in_sizes(root: &Path) -> Vec<(String, (u32, u32))> {
    let screens = fs::read_dir(root.join("sys/class/drm")).into_iter().flatten().flatten().map(|entry| entry.path());
    screens.filter_map(|screen| {
        let name = screen.file_name()?.to_string_lossy().into_owned();
        // Such as "card1-eDP-1", with the sizes it can show, the best one first: "1920x1080"
        let (_, output) = name.split_once('-').filter(|(_, output)| output.starts_with("eDP-"))?;
        let modes = fs::read_to_string(screen.join("modes")).ok()?;
        let (width, height) = modes.lines().next()?.split_once('x')?;
        Some((output.to_string(), (width.parse().ok()?, height.parse().ok()?)))
    }).collect()
}

/// The lines of this section, without its heading
pub(crate) fn section(lines: &[String], heading: &str) -> Option<std::ops::Range<usize>> {
    let start = lines.iter().position(|line| line == heading)? + 1;
    let end = lines[start..].iter().position(|line| line.starts_with('[')).map_or(lines.len(), |length| start + length);
    Some(start..end)
}

/// wayfire.ini with this output turned like this
pub fn rotated(ini: &str, output: &str, transform: &str, touchscreens: &[String]) -> String {
    let mut lines: Vec<String> = ini.lines().map(Into::into).collect();
    let heading = format!("[output:{output}]");
    if section(&lines, &heading).is_none() {
        let scale = if ["eDP", "LVDS", "DSI"].iter().any(|start| output.starts_with(start)) { "1.5" } else { "1.0" };
        lines.extend(["".into(), heading.clone(), "mode = auto".into(), format!("scale = {scale}")]);
    }
    if let Some(range) = section(&lines, &heading) {
        let is_transform = |line: &String| line.replace(' ', "").starts_with("transform=");
        let mut body = vec![format!("transform = {transform}")];
        body.extend(lines[range.clone()].iter().filter(|line| !is_transform(line)).cloned());
        lines.splice(range, body);
    }
    for name in touchscreens {
        let heading = format!("[input-device:{name}]");
        let wanted = [("output", output), ("calibration", CALIBRATION)];
        let Some(range) = section(&lines, &heading) else {
            lines.extend(["".into(), heading]);
            lines.extend(wanted.iter().map(|(key, value)| format!("{key} = {value}")));
            continue;
        };
        let (mut body, mut seen) = (Vec::new(), Vec::new());
        for line in &lines[range.clone()] {
            let key = line.split_once('=').map_or("", |(key, _)| key.trim());
            match wanted.iter().find(|(name, _)| *name == key) {
                Some((key, _)) if seen.contains(key) => {}
                Some((key, value)) => {
                    seen.push(*key);
                    body.push(format!("{key} = {value}"));
                }
                None => body.push(line.clone()),
            }
        }
        body.extend(wanted.iter().filter(|(key, _)| !seen.contains(key)).map(|(key, value)| format!("{key} = {value}")));
        lines.splice(range, body);
    }
    lines.join("\n") + "\n"
}

/// The side of the picture the camera is on: left 0, right 1, top 2, bottom 3.
/// The camera is in the middle of the top of the panel. Wayfire's map puts that point on the right for
/// 90°, the bottom for 180°, and the left for 270°.
pub fn camera_edge(transform: &str) -> i32 {
    match transform {
        "90" => 1,
        "180" => 3,
        "270" => 0,
        _ => 2,
    }
}

/// The rotation to offer while auto-rotate is locked and the tablet is held another way.
/// None when the screen already matches, when rotation is free, or during a portrait game.
pub fn rotate_offer(locked: bool, game: bool, screen: &str, held: &str) -> Option<&'static str> {
    if !locked || game {
        return None;
    }
    let wanted = transform_for(held)?;
    (screen != wanted).then_some(wanted)
}

/// How long the rotate button stays when nobody taps it.
pub const OFFER_FOR_MS: u32 = 7000;

/// Milliseconds left for that button. Zero once it has been ignored for [`OFFER_FOR_MS`].
pub fn offer_left(elapsed_ms: u128) -> u32 {
    OFFER_FOR_MS.saturating_sub(u32::try_from(elapsed_ms).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_screen_gets_its_scale() {
        for (pixels, scale) in [((1920, 1280), 1.5), ((1280, 1920), 1.5), ((1920, 1080), 1.25), ((3840, 2160), 2.5), ((1366, 768), 1.0)] {
            assert_eq!(scale_for(pixels), scale);
        }
        let ini = "[output:eDP-1]\nscale = 1.5\n\n[output:DP-1]\nscale = 1.5\n";
        assert_eq!(fitted(ini, "eDP-1", (1920, 1280)), None);
        assert_eq!(fitted(ini, "eDP-1", (1920, 1080)).unwrap(), "[output:eDP-1]\nscale = 1.25\n\n[output:DP-1]\nscale = 1.5\n");
        // Somebody chose another one.
        assert_eq!(fitted("[output:eDP-1]\nscale = 2\n", "eDP-1", (1920, 1080)), None);
    }

    #[test]
    fn turns_only_the_built_in_screen() {
        assert_eq!(built_in("HDMI-A-1 \"TV\"\n  Modes:\neDP-1 \"Sharp\"\n  eDP-2 x\n"), Some("eDP-1"));
        assert_eq!(built_in("HDMI-A-1 \"TV\"\n"), None);
        let ini = "[core]\na = 1\n\n[output:eDP-1]\nmode = auto\ntransform = 90\nscale = 1.5\n\n[output:DP-1]\ntransform = 90\n";
        let expected = "[core]\na = 1\n\n[output:eDP-1]\ntransform = 180\nmode = auto\nscale = 1.5\n\n[output:DP-1]\ntransform = 90\n";
        assert_eq!(rotated(ini, "eDP-1", "180", &[]), expected);
        assert_eq!(rotated("", "eDP-1", "90", &[]), "\n[output:eDP-1]\ntransform = 90\nmode = auto\nscale = 1.5\n");
    }

    #[test]
    fn touch_follows_the_screen() {
        let ini = "[output:eDP-1]\n[input-device:Pen]\ncalibration = -1 0 1 0 -1 1\nother = 2\ncalibration = 3\n[z]\n";
        let expected = "[output:eDP-1]\ntransform = 270\n[input-device:Pen]\ncalibration = 1 0 0 0 1 0\nother = 2\noutput = eDP-1\n[z]\n";
        assert_eq!(rotated(ini, "eDP-1", "270", &["Pen".into()]), expected);
        assert!(rotated("", "eDP-1", "90", &["T".into()]).ends_with("\n[input-device:T]\noutput = eDP-1\ncalibration = 1 0 0 0 1 0\n"));
        assert!(is_touchscreen("ELAN9038:00 04F3:2A1C") && !is_touchscreen("Touchpad"));
    }

    #[test]
    fn four_quarter_turns_are_a_whole_one() {
        let mut transform = "normal";
        for expected in ["90", "180", "270", "normal"] {
            transform = next(transform);
            assert_eq!(transform, expected);
        }
        assert_eq!((transform_for("right-up"), transform_for("undefined")), (Some("270"), None));
    }

    #[test]
    fn the_button_sits_under_the_camera() {
        // The same map as ashlar-gestures: native (x, y) to the picture.
        let picture = |transform, (x, y)| match transform {
            "90" => (1.0 - y, x),
            "180" => (1.0 - x, 1.0 - y),
            "270" => (y, 1.0 - x),
            _ => (x, y),
        };
        let camera = (0.5, 0.0);
        let edge = |x, y| if x > 0.9 { 1 } else if y > 0.9 { 3 } else if x < 0.1 { 0 } else { 2 };
        for transform in ["normal", "90", "180", "270"] {
            let (x, y) = picture(transform, camera);
            assert_eq!(camera_edge(transform), edge(x, y), "{transform}");
        }
    }

    #[test]
    fn a_locked_turn_can_be_accepted() {
        assert_eq!(rotate_offer(true, false, "normal", "left-up"), Some("90"));
        assert_eq!(rotate_offer(true, false, "90", "left-up"), None);
        assert_eq!(rotate_offer(true, false, "90", "normal"), Some("normal"));
        assert_eq!(rotate_offer(false, false, "normal", "left-up"), None);
        assert_eq!(rotate_offer(true, true, "normal", "left-up"), None);
        assert_eq!(rotate_offer(true, false, "90", "undefined"), None);
    }

    #[test]
    fn an_ignored_rotate_button_leaves() {
        assert_eq!(offer_left(0), 7000);
        assert_eq!(offer_left(6999), 1);
        assert_eq!(offer_left(7000), 0);
        assert_eq!(offer_left(20_000), 0);
    }
}
