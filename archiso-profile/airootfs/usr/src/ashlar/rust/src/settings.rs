//! What Settings knows, without its windows: the settings file, and reading what other programs print

use crate::app_look::write_whole;
use crate::json::{Json, object};
use crate::lock::sha256;
use crate::home;
use std::fs;
use std::path::Path;

/// The pages, as the command line and other programs name them
pub const PAGES: [&str; 8] = ["look", "display", "audio", "wifi", "power", "security", "apps", "system"];

const FILE: &str = ".config/ashlar/settings.json";

/// The page that an option such as `--updates` is on
pub fn page_of(option: &str) -> &'static str {
    match option.trim_start_matches('-').to_lowercase().as_str() {
        "updates" | "update" | "about" | "support" => "system",
        "agents" | "games" => "apps",
        name => PAGES.into_iter().find(|page| *page == name).unwrap_or(PAGES[0]),
    }
}

/// All settings of AshlarOS
pub fn load() -> Json {
    read(&home(FILE))
}

fn read(file: &Path) -> Json {
    match fs::read_to_string(file).ok().and_then(|text| Json::parse(&text)) {
        Some(settings @ Json::Object(_)) => settings,
        _ => object([
            ("theme", "crystal".into()),
            ("color_mode", "day".into()),
            ("start_bg", "#001f33".into()),
            ("custom_hex", "#0d9488".into()),
            ("night_light_mode", "off".into()),
            ("night_light_temp", 3400.0.into()),
            ("portrait_game_transform", "90".into()),
            ("speaker_dsp", true.into()),
        ]),
    }
}

/// Changes one setting. Everything else in the file stays, also what others wrote there in the meantime.
pub fn save(key: &str, value: impl Into<Json>) {
    save_in(&home(FILE), key, value.into());
}

fn save_in(file: &Path, key: &str, value: Json) {
    let mut settings = read(file);
    settings.set(key, value);
    let _ = write_whole(file, settings.pretty());
}

/// Whether AshlarOS is in Night Mode
pub fn is_night() -> bool {
    load().text("color_mode") == "night"
}

/// The lock screen has only digits, and takes 12 at most: anything else would lock the user out.
pub fn is_pin(typed: &str) -> bool {
    (4..=12).contains(&typed.len()) && typed.bytes().all(|c| c.is_ascii_digit())
}

/// Saves the PIN of the lock screen. False when it is none, or could not be saved.
pub fn save_pin(file: &Path, typed: &str) -> bool {
    is_pin(typed) && write_whole(file, sha256(typed.as_bytes()) + "\n").is_ok()
}

/// The address and name of every device in what `bluetoothctl devices` prints. Those without a name are listed by
/// address; they are never what the user is after.
pub fn bluetooth_devices(printed: &str) -> Vec<(String, String)> {
    let is_address = |text: &str| text.len() == 17 && text.bytes().all(|c| c.is_ascii_hexdigit() || c == b':');
    let device = |line: &str| {
        let (address, name) = line.strip_prefix("Device ")?.split_once(' ')?;
        let named = is_address(address) && !name.trim().is_empty() && name.replace('-', ":") != address;
        named.then(|| (address.to_string(), name.to_string()))
    };
    printed.lines().filter_map(device).collect()
}

/// The chosen power profile, and what to say about it, from what `ashlar-power status` prints
pub fn power(printed: &str) -> (&'static str, String) {
    let state = Json::parse(printed).unwrap_or(Json::Null);
    let (chosen, name) = match state.text("profile") {
        "" => return ("balanced", "The power profile is not known.".into()),
        "battery" => ("battery", "Battery Saver"),
        "performance" => ("performance", "Performance"),
        _ => ("balanced", "Balanced"),
    };
    let plugged = if state.text("power_source") == "ac" { "plugged in" } else { "on battery" };
    let mut line = format!("Active: {name}, {plugged}");
    if chosen == "battery" {
        if let Some(mhz) = state.number("cpu_max_mhz").filter(|mhz| *mhz > 0.0) {
            line.push_str(&format!(", CPU limited to {} MHz", mhz as i64));
        }
    }
    (chosen, line)
}

/// All time zones a person may choose, in alphabetical order
pub fn time_zones() -> Vec<String> {
    zones(&fs::read_to_string("/usr/share/zoneinfo/tzdata.zi").unwrap_or_default())
}

fn zones(database: &str) -> Vec<String> {
    let zone = |line: &str| {
        let mut words = line.split_whitespace();
        match words.next()? {
            "Z" => words.next(),
            "L" => words.nth(1),
            _ => None,
        }
        .map(str::to_string)
    };
    let mut zones: Vec<_> = database.lines().filter_map(zone).filter(|zone| zone.contains('/') && !zone.starts_with("Etc/")).collect();
    zones.sort();
    zones.dedup();
    zones
}

/// "Crystal" for "crystal"
pub fn capital(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_page() {
        let pages = ["--wifi", "--updates", "--about", "games", "--LOOK", "--nonsense", ""].map(page_of);
        assert_eq!(pages, ["wifi", "system", "system", "apps", "look", "look", "look"]);
    }

    #[test]
    fn saves_no_pin_that_cannot_be_entered() {
        let file = std::env::temp_dir().join(format!("ashlar-pin-{}", std::process::id()));
        let cases = [("2580", true), ("123456789012", true), ("258", false), ("1234567890123", false), ("abcd", false),
            ("12 34", false), ("\u{661}\u{662}\u{663}\u{664}", false), ("", false)];
        for (pin, good) in cases {
            let _ = fs::remove_file(&file);
            assert_eq!((save_pin(&file, pin), file.exists()), (good, good), "{pin}");
            assert_eq!(crate::lock::is_right(&file, pin), good);
        }
        let _ = fs::remove_file(file);
    }

    #[test]
    fn changes_one_setting_and_keeps_the_rest() {
        let file = std::env::temp_dir().join(format!("ashlar-settings-{}.json", std::process::id()));
        fs::write(&file, "{\"mine\": [1, 2.5], \"theme\": \"ruby\"}").unwrap();
        save_in(&file, "theme", "slate".into());
        save_in(&file, "night_light_temp", 3400.0.into());
        let saved = fs::read_to_string(&file).unwrap();
        assert_eq!(saved, "{\n  \"mine\": [\n    1,\n    2.5\n  ],\n  \"theme\": \"slate\",\n  \"night_light_temp\": 3400\n}\n");
        let _ = fs::remove_file(&file);
        assert_eq!(read(&file).text("theme"), "crystal");
    }

    #[test]
    fn reads_what_programs_print() {
        let devices = "Device 00:11:22:33:44:55 My Headset\nDevice AA-BB nothing\n[NEW] x\nDevice 66:77:88:99:AA:BB 66-77-88-99-AA-BB\n";
        assert_eq!(bluetooth_devices(devices), [("00:11:22:33:44:55".to_string(), "My Headset".to_string())]);
        assert_eq!(power(r#"{"profile":"auto","power_source":"ac"}"#), ("balanced", "Active: Balanced, plugged in".into()));
        assert_eq!(power(r#"{"profile":"battery","power_source":"battery"}"#), ("battery", "Active: Battery Saver, on battery".into()));
        let limited = r#"{"profile":"battery","power_source":"battery","cpu_max_mhz":800}"#;
        assert_eq!(power(limited).1, "Active: Battery Saver, on battery, CPU limited to 800 MHz");
        assert_eq!(power("sudo: no").0, "balanced");
        let database = "# version\nR A 1 2\nZ Europe/Berlin 0:53 - LMT\n1 E CE%sT\nZ Etc/UTC 0 - UTC\nL Europe/Berlin Arctic/Longyearbyen\nL Etc/UTC UTC\n";
        assert_eq!(zones(database), ["Arctic/Longyearbyen", "Europe/Berlin"]);
    }
}
