//! The battery, and the brightness of the screen

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Battery {
    /// None without a battery
    pub percent: Option<i64>,
    pub charging: bool,
    pub icon: String,
    /// How long it lasts, or what it is doing
    pub state: String,
    pub health: String,
}

fn number(path: PathBuf) -> Option<i64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn supplies(folder: &Path) -> Vec<PathBuf> {
    let mut all: Vec<_> = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    all.sort();
    all
}

fn hours(minutes: i64, what: &str) -> String {
    if minutes >= 60 { format!("{}h {:02}m {what}", minutes / 60, minutes % 60) } else { format!("{minutes}m {what}") }
}

/// Whether the charger is there
pub fn plugged_in() -> bool {
    // A pretend one in tests
    let folder = std::env::var_os("ASHLAR_POWER_SUPPLY").map_or("/sys/class/power_supply".into(), PathBuf::from);
    supplies(&folder).iter().any(|supply| number(supply.join("online")) == Some(1))
}

/// Which sleep was chosen with `ashlar-power sleep-kind`
pub fn sleep_kind() -> &'static str {
    let file = fs::read_to_string("/etc/systemd/sleep.conf.d/ashlar.conf").unwrap_or_default();
    if file.lines().any(|line| line.trim().starts_with("MemorySleepMode=deep")) { "deep" } else { "instant" }
}

pub fn battery() -> Battery {
    read(Path::new("/sys/class/power_supply"))
}

fn read(folder: &Path) -> Battery {
    let supplies = supplies(folder);
    let plugged_in = supplies.iter().any(|supply| number(supply.join("online")) == Some(1));
    let is_battery = |path: &&PathBuf| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("BAT"));
    let found = supplies.iter().filter(is_battery).find_map(|path| Some((path, number(path.join("capacity"))?)));
    let Some((path, percent)) = found else {
        return Battery {
            percent: None,
            charging: false,
            icon: "ac-adapter-symbolic".into(),
            state: "Running on AC power".into(),
            health: String::new(),
        };
    };
    let percent = percent.clamp(0, 100);
    let status = fs::read_to_string(path.join("status")).unwrap_or_default();
    let status = status.trim();
    // Some batteries tell their energy, others their charge.
    let value = |names: [&str; 2]| names.iter().find_map(|name| number(path.join(name)).filter(|value| *value != 0));

    let level = (percent as f64 / 10.0).round_ties_even() as i64 * 10;
    let icon = if status == "Full" || (plugged_in && percent >= 99) {
        "battery-level-100-charged-symbolic".into()
    } else if status == "Charging" || plugged_in {
        format!("battery-level-{level}-charging-symbolic")
    } else {
        format!("battery-level-{level}-symbolic")
    };

    let left = value(["energy_now", "charge_now"]);
    let full = value(["energy_full", "charge_full"]);
    let rate = value(["power_now", "current_now"]).filter(|rate| *rate > 0);
    let minutes = |amount: i64| rate.map(|rate| (amount as f64 / rate as f64 * 60.0) as i64);
    let time = match status {
        "Discharging" => left.and_then(minutes).filter(|m| (1..60 * 48).contains(m)).map(|m| hours(m, "remaining")),
        "Charging" => left.zip(full).and_then(|(left, full)| minutes(full - left)).filter(|m| (1..60 * 24).contains(m)).map(|m| hours(m, "until full")),
        _ => None,
    };
    let state = time.unwrap_or_else(|| {
        match status {
            "Charging" => "Charging",
            "Full" => "Fully charged",
            _ if plugged_in => "Plugged in",
            _ => "On battery",
        }
        .into()
    });

    let design = value(["energy_full_design", "charge_full_design"]).filter(|design| *design > 0);
    let health = full.zip(design).map(|(full, design)| (full as f64 * 100.0 / design as f64).round().min(100.0));
    let health = health.map(|percent| format!("Health {percent}%"));
    let cycles = number(path.join("cycle_count")).filter(|cycles| *cycles > 0).map(|cycles| format!("{cycles} cycles"));
    let health = health.into_iter().chain(cycles).collect::<Vec<_>>().join("  •  ");
    Battery { percent: Some(percent), charging: status == "Charging", icon, state, health }
}

/// What the side rail says. Charging is written out, and a cord that is not filling the
/// battery does not use the same words.
pub fn rail_line(battery: &Battery) -> String {
    match battery.percent {
        Some(percent) if battery.charging => format!("Charging {percent}%"),
        Some(percent) if matches!(battery.state.as_str(), "Plugged in" | "Fully charged") => format!("{} {percent}%", battery.state),
        Some(percent) => format!("🔋 {percent}%"),
        None => "On AC".into(),
    }
}

/// The power mode that was chosen: battery, balanced or performance
pub fn mode() -> String {
    let mode = fs::read_to_string("/var/lib/ashlar/power-profile").unwrap_or_default().trim().to_lowercase();
    if ["battery", "performance"].contains(&mode.as_str()) { mode } else { "balanced".into() }
}

/// The brightness of the screen in percent
pub fn brightness() -> f64 {
    let light = supplies(Path::new("/sys/class/backlight")).into_iter().next();
    let now = light.and_then(|light| Some((number(light.join("brightness"))?, number(light.join("max_brightness"))?)));
    now.filter(|(_, most)| *most > 0).map_or(70.0, |(now, most)| (now as f64 * 100.0 / most as f64).clamp(1.0, 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(name: &str, files: &[(&str, &str)]) -> Battery {
        let folder = std::env::temp_dir().join(format!("ashlar-power-{}-{name}", std::process::id()));
        for (file, text) in files {
            let path = folder.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let battery = read(&folder);
        let _ = fs::remove_dir_all(folder);
        battery
    }

    #[test]
    fn tells_what_the_battery_does() {
        let energy = [("BAT1/energy_now", "20000000"), ("BAT1/energy_full", "26000000"), ("BAT1/power_now", "8000000")];
        let more = [("BAT1/capacity", "75\n"), ("BAT1/energy_full_design", "28000000"), ("BAT1/cycle_count", "57")];
        let battery = |name, state| with(name, &[&energy[..], &more[..], state].concat());
        let using = battery("using", &[("BAT1/status", "Discharging\n"), ("ADP1/online", "0")]);
        assert_eq!((using.percent, using.icon.as_str()), (Some(75), "battery-level-80-symbolic"));
        assert_eq!((using.state.as_str(), using.health.as_str()), ("2h 30m remaining", "Health 93%  •  57 cycles"));
        let charging = battery("charging", &[("BAT1/status", "Charging"), ("ADP1/online", "1")]);
        assert_eq!((charging.state.as_str(), charging.icon.as_str()), ("45m until full", "battery-level-80-charging-symbolic"));
        let full = with("full", &[("BAT1/status", "Not charging"), ("BAT1/capacity", "100"), ("ADP1/online", "1")]);
        assert_eq!((charging.charging, using.charging, full.charging), (true, false, false));
        assert_eq!(rail_line(&charging), "Charging 75%");
        assert_eq!(rail_line(&using), "🔋 75%");
        assert_eq!(rail_line(&full), "Plugged in 100%");
        assert_eq!(rail_line(&with("none", &[("ADP1/online", "1")])), "On AC");
        assert_eq!((full.state.as_str(), full.icon.as_str()), ("Plugged in", "battery-level-100-charged-symbolic"));
        assert_eq!(with("none", &[("ADP1/online", "1")]).percent, None);
    }
}
