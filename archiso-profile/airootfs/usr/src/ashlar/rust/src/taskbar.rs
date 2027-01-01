//! Which apps are pinned to the taskbar: taskbar.json

use crate::apps::{App, Icons};
use crate::home;
use crate::json::{Json, object};
use std::fs;
use std::io::Result;

const FILE: &str = ".config/ashlar/taskbar.json";

const DEFAULT_PINS: &str = r#"[
{"id":"cascade","title":"Cascade 3D","icon":"/usr/share/ashlar/icons/app-cascade.svg","cmd":"/usr/local/bin/ashlar-cascade toggle"},
{"id":"ashlar-files","title":"Files","icon":"/usr/share/ashlar/icons/app-files.svg","cmd":"ashlar-files"},
{"id":"ashlar-brave","title":"Brave","icon":"brave","cmd":"/usr/local/bin/ashlar-browser"},
{"id":"ashlar-terminal","title":"Terminal","icon":"/usr/share/ashlar/icons/app-terminal.svg","cmd":"ashlar-terminal"},
{"id":"ashlar-airborne","title":"Airborne Voice AI","icon":"/usr/share/ashlar/icons/app-airborne.svg","cmd":"/usr/local/bin/airborne-voice toggle"}
]"#;

/// What can be pinned besides the installed apps
const EXTRA: &str = r#"[
{"id":"cascade","title":"Cascade 3D","icon":"/usr/share/ashlar/icons/app-cascade.svg","cmd":"/usr/local/bin/ashlar-cascade toggle"},
{"id":"blackout","title":"Screen Off","icon":"/usr/share/ashlar/icons/app-blackout.svg","cmd":"/usr/local/bin/ashlar-blackout"},
{"id":"home","title":"Home","icon":"/usr/share/ashlar/icons/ashlar-logo.svg","cmd":"/usr/local/bin/ashlar-desktop exit"}
]"#;

pub struct Config {
    pub pins: Vec<Json>,
    pub show_desktop: bool,
    /// Whether the button for the on-screen keyboard is there
    pub keyboard: bool,
}

fn list(text: &str) -> Vec<Json> {
    Json::parse(text).map(|pins| pins.list().to_vec()).unwrap_or_default()
}

impl Default for Config {
    fn default() -> Config {
        Config { pins: list(DEFAULT_PINS), show_desktop: true, keyboard: true }
    }
}

impl Config {
    pub fn load() -> Config {
        fs::read_to_string(home(FILE)).map(|text| Config::read(&text)).unwrap_or_default()
    }

    fn read(text: &str) -> Config {
        let Some(config @ Json::Object(_)) = Json::parse(text) else { return Config::default() };
        let pins = match config.get("pinned") {
            Some(Json::List(pins)) => pins.iter().filter(|pin| matches!(pin, Json::Object(_))).cloned().collect(),
            _ => list(DEFAULT_PINS),
        };
        Config { pins, show_desktop: config.flag("show_desktop", true), keyboard: config.flag("keyboard", true) }
    }

    /// Writes a new file and puts it in place of the old one, so that there is never half a file.
    pub fn save(&self) -> Result<()> {
        let pins = Json::List(self.pins.clone());
        let config = object([("pinned", pins), ("show_desktop", self.show_desktop.into()), ("keyboard", self.keyboard.into())]);
        let new = home(FILE).with_extension("json.new");
        fs::create_dir_all(home(".config/ashlar"))?;
        fs::write(&new, config.pretty())?;
        fs::rename(new, home(FILE))
    }

    /// Where an app is pinned, found by its name or by its command
    pub fn find(&self, id: &str, command: &str) -> Option<usize> {
        let same = |a: &str, b: &str| !a.is_empty() && a.to_lowercase() == b.to_lowercase();
        self.pins.iter().position(|pin| same(pin.text("id"), id) || same(pin.text("cmd").trim(), command.trim()))
    }

    pub fn pin(&mut self, app: &Pinnable) {
        if self.find(&app.id, &app.command).is_none() {
            self.pins.push(object([
                ("id", app.id.as_str().into()),
                ("title", app.title.as_str().into()),
                ("icon", app.icon.as_str().into()),
                ("cmd", app.command.as_str().into()),
            ]));
        }
    }
}

/// An app that can be pinned
#[derive(Clone, Debug, PartialEq)]
pub struct Pinnable {
    pub id: String,
    pub title: String,
    pub icon: String,
    pub command: String,
}

impl Pinnable {
    pub fn of(app: &App, icons: &Icons) -> Pinnable {
        let known = || icons.of_command(&app.id, &app.title, &app.command);
        Pinnable {
            id: app.id.clone(),
            title: app.title.clone(),
            icon: if app.icon.is_empty() { known() } else { app.icon.clone() },
            command: app.command.clone(),
        }
    }
}

/// Everything that can be pinned
pub fn pinnable(apps: &[App], icons: &Icons) -> Vec<Pinnable> {
    let extra = list(EXTRA);
    let text = |entry: &Json, key| entry.text(key).to_string();
    let extra = extra.iter().map(|entry| Pinnable {
        id: text(entry, "id"),
        title: text(entry, "title"),
        icon: text(entry, "icon"),
        command: text(entry, "cmd"),
    });
    let mut all: Vec<Pinnable> = extra.collect();
    for app in apps {
        if !all.iter().any(|known| known.id == app.id) {
            all.push(Pinnable::of(app, icons));
        }
    }
    all
}

/// The app that a window belongs to
pub fn app_of_window(app_id: &str, title: &str, apps: &[App], icons: &Icons) -> Pinnable {
    let id = app_id.to_lowercase();
    let exactly = apps.iter().find(|app| app.id == id || app.window_class == id);
    let similar = || apps.iter().find(|app| app.id.contains(&id) || app.command.to_lowercase().contains(&id));
    match exactly.or_else(similar).filter(|_| !id.is_empty()) {
        Some(app) => Pinnable::of(app, icons),
        None => {
            let name = if id.is_empty() { title.to_lowercase() } else { id };
            let icon = icons.of(app_id, title);
            Pinnable { icon, id: name.clone(), title: title.chars().take(20).collect(), command: name }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_is_pinned() {
        let config = Config::read(r#"{"pinned":[{"id":"Foot","cmd":"foot"},7],"show_desktop":false}"#);
        assert_eq!((config.pins.len(), config.show_desktop), (1, false));
        assert_eq!((config.find("foot", ""), config.find("x", " foot "), config.find("", "")), (Some(0), Some(0), None));
        assert_eq!(Config::read("broken").pins.len(), 5);
        assert_eq!(Config::read(r#"{"pinned":[]}"#).pins.len(), 0);
        assert!(config.keyboard && !Config::read(r#"{"keyboard":false}"#).keyboard);
        assert!(Config::read("{}").show_desktop && list(EXTRA).len() == 3);
    }

    #[test]
    fn pins_an_app_once() {
        let mut config = Config::read(r#"{"pinned":[]}"#);
        let app = Pinnable { id: "a".into(), title: "A".into(), icon: "i".into(), command: "a -b".into() };
        config.pin(&app);
        config.pin(&app);
        assert_eq!(config.pins.len(), 1);
        assert_eq!(config.pins[0].to_string(), r#"{"id":"a","title":"A","icon":"i","cmd":"a -b"}"#);
    }
}
