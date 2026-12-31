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

/// Where the kernel tells about the charger and the battery. Tests have pretend ones.
fn folder() -> PathBuf {
    std::env::var_os("ASHLAR_POWER_SUPPLY").map_or("/sys/class/power_supply".into(), PathBuf::from)
}

/// Whether the charger is there, and how full the battery is. `ashlar-power auto` chooses the power mode from these.
pub fn situation() -> (bool, Option<i64>) {
    (plugged_in(), read(&folder()).percent)
}

/// Whether the charger is there
pub fn plugged_in() -> bool {
    supplies(&folder()).iter().any(|supply| number(supply.join("online")) == Some(1))
}

/// Which sleep was chosen with `ashlar-power sleep-kind`
pub fn sleep_kind() -> &'static str {
    let file = fs::read_to_string("/etc/systemd/sleep.conf.d/ashlar.conf").unwrap_or_default();
    if file.lines().any(|line| line.trim().starts_with("MemorySleepMode=deep")) { "deep" } else { "instant" }
}

pub fn battery() -> Battery {
    read(&folder())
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

/// Where charging stops: at 80 %, which a battery that is mostly plugged in likes better, or when it is full.
/// The device remembers it by itself, also when it is off. Not every device can do it: the Surface Go 2 cannot.
#[derive(Clone, Debug, PartialEq)]
pub enum ChargeLimit {
    /// Dell, Lenovo and others: the battery itself takes two numbers
    Numbers(PathBuf),
    /// HP: a choice in the BIOS, which is called "Battery Health Manager"
    Bios(PathBuf),
}

impl ChargeLimit {
    pub const STOPS_AT: i64 = 80;

    pub fn of_this_device() -> Option<ChargeLimit> {
        ChargeLimit::find(Path::new("/sys/class"))
    }

    fn find(class: &Path) -> Option<ChargeLimit> {
        let has_numbers = |battery: &PathBuf| battery.join("charge_control_end_threshold").exists();
        if let Some(battery) = supplies(&class.join("power_supply")).into_iter().find(has_numbers) {
            return Some(ChargeLimit::Numbers(battery));
        }
        let bios = supplies(&class.join("firmware-attributes/hp-bioscfg/attributes")).into_iter();
        let limits = bios.map(ChargeLimit::Bios).filter(|limit| limit.name().contains("battery health"));
        limits.into_iter().find(|limit| limit.bios_choice(true).is_some() && limit.bios_choice(false).is_some())
    }

    fn name(&self) -> String {
        let (ChargeLimit::Numbers(path) | ChargeLimit::Bios(path)) = self;
        path.file_name().unwrap_or_default().to_string_lossy().to_lowercase()
    }

    /// What this BIOS calls it. The words are different from one version to the next.
    fn bios_choice(&self, limited: bool) -> Option<String> {
        let ChargeLimit::Bios(folder) = self else { return None };
        let choices = fs::read_to_string(folder.join("possible_values")).ok()?;
        let find = |words: &str| choices.trim().split(';').find(|choice| choice.to_lowercase().contains(words)).map(String::from);
        if limited { find("battery health") } else { find("let hp manage").or_else(|| find("battery duration")) }
            .filter(|choice| !limited || choice.to_lowercase().contains("maximize"))
    }

    pub fn is_on(&self) -> bool {
        match self {
            ChargeLimit::Numbers(battery) => {
                // A Dell keeps the numbers while it does not follow them: "Trickle Fast [Standard] Adaptive Custom".
                let kind = fs::read_to_string(battery.join("charge_types")).unwrap_or_default();
                let follows = !kind.contains("Custom") || kind.contains("[Custom]");
                follows && number(battery.join("charge_control_end_threshold")).is_some_and(|end| (1..100).contains(&end))
            }
            ChargeLimit::Bios(folder) => {
                let now = fs::read_to_string(folder.join("current_value")).unwrap_or_default();
                self.bios_choice(true).is_some_and(|choice| choice == now.trim())
            }
        }
    }

    /// Only for the administrator. An error unless the device says afterwards that it does so.
    pub fn set(&self, limited: bool) -> Result<(), String> {
        match self {
            ChargeLimit::Numbers(battery) => {
                let write = |file: &str, text: &str| fs::write(battery.join(file), text).is_ok();
                let kinds = fs::read_to_string(battery.join("charge_types")).unwrap_or_default();
                let end = if limited { ChargeLimit::STOPS_AT } else { 100 };
                if kinds.contains("Custom") && !limited && kinds.contains("Standard") {
                    write("charge_types", "Standard");
                } else {
                    if kinds.contains("Custom") {
                        write("charge_types", "Custom");
                    }
                    // The two may never be too close, whatever they were before, so some devices need it twice.
                    for _ in 0..2 {
                        write("charge_control_start_threshold", &(end - 5).to_string());
                        write("charge_control_end_threshold", &end.to_string());
                    }
                }
            }
            ChargeLimit::Bios(folder) => {
                let choice = self.bios_choice(limited).ok_or("This BIOS does not have it.")?;
                let written = fs::write(folder.join("current_value"), choice);
                written.map_err(|error| format!("The BIOS did not take it ({error}). With a BIOS password it can only be changed there."))?;
            }
        }
        if self.is_on() == limited { Ok(()) } else { Err("The device did not take it.".into()) }
    }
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

    /// A pretend device with these files. The kernel's own checks of what is written are not in it.
    fn device(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("ashlar-charge-{}-{name}", std::process::id()));
        for (file, text) in files {
            let path = folder.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        folder
    }

    #[test]
    fn charging_stops_at_80() {
        // The Surface Go 2
        let folder = device("surface", &[("power_supply/BAT1/capacity", "50")]);
        assert_eq!(ChargeLimit::find(&folder), None);
        fs::remove_dir_all(folder).unwrap();

        let folder = device("plain", &[
            ("power_supply/BAT0/charge_control_start_threshold", "0"),
            ("power_supply/BAT0/charge_control_end_threshold", "100"),
        ]);
        let limit = ChargeLimit::find(&folder).unwrap();
        assert!(!limit.is_on());
        limit.set(true).unwrap();
        assert!(limit.is_on());
        assert_eq!(number(folder.join("power_supply/BAT0/charge_control_end_threshold")), Some(80));
        assert_eq!(number(folder.join("power_supply/BAT0/charge_control_start_threshold")), Some(75));
        limit.set(false).unwrap();
        assert!(!limit.is_on());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_dell_only_follows_its_numbers_when_told_to() {
        let folder = device("dell", &[
            ("power_supply/BAT0/charge_types", "Trickle Fast [Standard] Adaptive Custom"),
            ("power_supply/BAT0/charge_control_start_threshold", "50"),
            ("power_supply/BAT0/charge_control_end_threshold", "80"),
        ]);
        let limit = ChargeLimit::find(&folder).unwrap();
        assert!(!limit.is_on());
        fs::write(folder.join("power_supply/BAT0/charge_types"), "Trickle Fast Standard Adaptive [Custom]").unwrap();
        assert!(limit.is_on());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_hp_has_it_in_the_bios() {
        let bios = "firmware-attributes/hp-bioscfg/attributes";
        let value = |name: &str, file: &str| format!("{bios}/{name}/{file}");
        let choices = "Let HP manage my battery charging;Maximize my battery health";
        let folder = device("hp", &[
            (&value("Fingerprint Device", "possible_values"), "Disable;Enable"),
            (&value("Battery Health Manager", "possible_values"), choices),
            (&value("Battery Health Manager", "current_value"), "Let HP manage my battery charging\n"),
        ]);
        let limit = ChargeLimit::find(&folder).unwrap();
        assert!(!limit.is_on());
        limit.set(true).unwrap();
        assert_eq!(fs::read_to_string(folder.join(value("Battery Health Manager", "current_value"))).unwrap(), "Maximize my battery health");
        limit.set(false).unwrap();
        assert!(!limit.is_on());
        // An older BIOS without that choice
        fs::write(folder.join(value("Battery Health Manager", "possible_values")), "Disable;Enable").unwrap();
        assert_eq!(ChargeLimit::find(&folder), None);
        fs::remove_dir_all(folder).unwrap();
    }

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
