//! The installed apps and their icons

use crate::accounts::{Apps, Person};
use crate::{guard, home, quote_word, split_words, terminal};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const ICONS: &str = "/usr/share/ashlar/icons";

/// One icon per app everywhere: public apps have their own, AshlarOS's apps have the files in ICONS.
fn known_icon(name: &str) -> Option<String> {
    let own = |file: &str| Some(format!("{ICONS}/{file}"));
    let theme = |icon: &str| Some(icon.to_string());
    match name {
        "brave" | "ashlar-brave" | "brave-browser" => theme("brave"),
        "thunar" | "org.xfce.thunar" => theme("org.xfce.thunar"),
        "foot" | "footclient" | "foot-server" => theme("foot"),
        "localsend" | "localsend_app" | "org.localsend.localsend_app" => theme("localsend"),
        "youtube" => theme("youtube"),
        "airborne" | "ashlar-airborne" | "airborne-voice" | "com.ashlar.airborne" => own("app-airborne.svg"),
        "settings" | "ashlar-settings" | "com.ashlar.settings" => own("app-settings.svg"),
        "store" | "ashlar-store" | "com.ashlar.store" => own("app-store.svg"),
        "brightguard" | "ashlar-brightguard" => own("brightguard-icon.png"),
        "ember" | "emberos" | "ashlar-emberos" => own("app-ember.svg"),
        "ashlar-pkg-install" | "com.ashlar.pkginstall" => own("app-pkg-install.svg"),
        "windows-programs" => own("app-windows.svg"),
        "desktop" | "__desktop__" => own("app-desktop.svg"),
        "blackout" | "ashlar-blackout" => own("app-blackout.svg"),
        "cascade" | "ashlar-cascade" | "com.ashlar.cascade" => own("app-cascade.svg"),
        "link" | "ashlar-link" | "com.ashlar.link" => own("app-link.svg"),
        "calculator" | "ashlar-calculator" | "com.ashlar.calculator" => own("app-calculator.svg"),
        "notepad" | "ashlar-notepad" | "com.ashlar.notepad" => own("app-notepad.svg"),
        "ashlar-pictures" | "com.ashlar.pictures" => own("app-pictures.svg"),
        "ashlar-player" | "com.ashlar.player" => own("app-player.svg"),
        "tasks" | "ashlar-tasks" | "com.ashlar.tasks" => own("app-tasks.svg"),
        "files" | "ashlar-files" | "com.ashlar.files" => own("app-files.svg"),
        "terminal" | "ashlar-terminal" | "com.ashlar.terminal" => own("app-terminal.svg"),
        "keyboard" | "keyboardpop" => own("app-keyboard.svg"),
        "home" | "ashlar-home" | "ashlar" => own("ashlar-logo.svg"),
        _ => None,
    }
}

/// An installed app, as its launcher (.desktop file) describes it
#[derive(Clone, Debug)]
pub struct App {
    pub id: String,
    pub title: String,
    /// A file, or a name in the icon theme. May be empty.
    pub icon: String,
    pub command: String,
    /// What its windows call themselves, if the launcher tells
    pub window_class: String,
    /// What kind of app it is, in the words of its launcher: `Network;WebBrowser;`
    pub categories: String,
}

impl App {
    /// An AI in the terminal, such as Grok CLI
    pub fn is_ai_tool(&self) -> bool {
        terminal::runs_ai(&self.command)
    }

    pub fn matches(&self, wanted: &str) -> bool {
        self.title.to_lowercase().contains(wanted) || self.id.contains(wanted)
    }
}

/// The apps AshlarOS comes with that are not packages, and can be removed in the App Store: their name there, their
/// launcher, and how a tile or a taskbar button starts them
pub const REMOVABLE: [(&str, &str, &[&str]); 13] = [
    ("localsend", "localsend", &["localsend"]),
    ("brave", "ashlar-brave", &["ashlar-browser"]),
    ("airborne", "ashlar-airborne", &["airborne-voice"]),
    ("brightguard", "ashlar-brightguard", &["ashlar-games", "launch", "brightguard"]),
    ("ember", "ashlar-emberos", &["ashlar-games", "launch", "ember"]),
    ("calculator", "ashlar-calculator", &["ashlar-tools", "calculator"]),
    ("notepad", "ashlar-notepad", &["ashlar-tools", "notepad"]),
    ("ashlar-files", "ashlar-files", &["ashlar-files"]),
    ("ashlar-pictures", "ashlar-pictures", &["ashlar-pictures"]),
    ("ashlar-player", "ashlar-player", &["ashlar-player"]),
    ("ashlar-terminal", "ashlar-terminal", &["ashlar-terminal"]),
    ("felt-solitaire", "io.github.wilsonsamiano.feltsolitaire", &["ashlar-play", "solitaire"]),
    ("tic-tac-toe", "io.github.wilsonsamiano.tictactoe", &["ashlar-play", "tic-tac-toe"]),
];

const REMOVED_APPS: &str = "/var/lib/ashlar/removed-apps";

/// The apps that have been removed. An update brings their launchers back, so they are on a list.
pub fn removed_apps() -> Vec<String> {
    let list = fs::read_to_string(REMOVED_APPS).unwrap_or_default();
    list.split_whitespace().map(String::from).collect()
}

/// The words of the command of a tile, taskbar button or launcher: without the folder of the program, and without the
/// switch to the desktop. None if it is not a plain command.
pub(crate) fn program_words(command: &str) -> Option<Vec<String>> {
    let mut words = split_words(command)?;
    if words.len() > 2 && words[0].ends_with("ashlar-desktop") && ["enter", "tile"].contains(&words[1].as_str()) {
        words.drain(..2);
    }
    if let Some(program) = words.first_mut() {
        *program = program.rsplit('/').next().unwrap_or_default().to_string();
    }
    Some(words)
}

/// The program with its folder, if a command names one: `env A=1 /usr/bin/vlc`
pub(crate) fn program_path(command: &str) -> Option<String> {
    split_words(command)?.into_iter().find(|word| word != "env" && !word.contains('=') && !word.ends_with("ashlar-desktop") && !["enter", "tile"].contains(&word.as_str())).filter(|word| word.starts_with('/'))
}

/// Which one of the REMOVABLE apps these `program_words` start
pub(crate) fn own_app(words: &[String]) -> Option<&'static str> {
    // A website with its own tile, like YouTube, still opens in another browser.
    let website = words.iter().any(|word| word.starts_with("--app="));
    // The terminal with a program in it is that program: an AI, for example.
    if words.len() > 1 && words[0] == "ashlar-terminal" {
        return None;
    }
    let is_start = |start: &[&str]| words.len() >= start.len() && words.iter().zip(start).all(|(word, wanted)| word == wanted);
    REMOVABLE.iter().find(|(_, _, start)| !website && is_start(start)).map(|(id, ..)| *id)
}

/// False if the app that a tile or taskbar button starts has been removed, or is not open for this account. In doubt, true.
pub fn launchable(command: &str, removed: &[String]) -> bool {
    guard::opens(command) && is_there(command, removed)
}

fn is_there(command: &str, removed: &[String]) -> bool {
    let Some(words) = program_words(command) else { return true };
    let Some(program) = words.first() else { return true };
    if own_app(&words).is_some_and(|own| removed.iter().any(|app| app == own)) {
        return false;
    }
    // /usr/local/bin has stand-ins with these names.
    !["foot", "thunar"].contains(&program.as_str()) || Path::new("/usr/bin").join(program).exists()
}

/// What a launcher starts, without places for files, like %U, and Flatpak's marks around them, @@u … @@
fn command_of(exec: &str) -> Option<String> {
    let words = split_words(exec)?.into_iter().filter(|word| !word.starts_with('%') && !word.starts_with("@@"));
    let mut words: Vec<String> = words.collect();
    // GParted cannot ask for administrator rights by itself, so AshlarOS has a script that does.
    if words.first().is_some_and(|program| program == "/usr/bin/gparted") {
        words[0] = "/usr/local/bin/gparted".into();
    }
    Some(words.iter().map(|word| quote_word(word)).collect::<Vec<_>>().join(" "))
}

/// What else an app offers in its launcher, such as a new private window: names and commands
fn actions_in(launcher: &str) -> Vec<(String, String)> {
    let mut actions: Vec<(String, String)> = Vec::new();
    let mut inside = false;
    for line in launcher.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line.starts_with("[Desktop Action ");
            if inside {
                actions.push(Default::default());
            }
        } else if inside && let (Some((key, value)), Some(action)) = (line.split_once('='), actions.last_mut()) {
            match key.trim() {
                "Name" => action.0 = value.trim().into(),
                "Exec" => action.1 = command_of(value.trim()).unwrap_or_default(),
                _ => {}
            }
        }
    }
    actions.retain(|(name, command)| !name.is_empty() && !command.is_empty());
    actions
}

/// The file with the launcher of this app. The user's own counts more than the system's.
pub fn launcher_file(id: &str) -> Option<PathBuf> {
    let is_it = |path: &PathBuf| {
        path.extension().is_some_and(|end| end == "desktop") && path.file_stem().is_some_and(|stem| stem.to_string_lossy().to_lowercase() == id)
    };
    launcher_folders().iter().rev().find_map(|folder| fs::read_dir(folder).ok()?.flatten().map(|entry| entry.path()).find(is_it))
}

pub fn actions(id: &str) -> Vec<(String, String)> {
    launcher_file(id).and_then(|file| fs::read_to_string(file).ok()).map(|text| actions_in(&text)).unwrap_or_default()
}

pub fn read_launcher(path: &Path) -> Option<App> {
    let text = String::from_utf8_lossy(&fs::read(path).ok()?).into_owned();
    let mut values = HashMap::new();
    let entry = text.lines().map(str::trim).skip_while(|line| *line != "[Desktop Entry]").skip(1);
    for (key, value) in entry.take_while(|line| !line.starts_with('[')).filter_map(|line| line.split_once('=')) {
        values.entry(key).or_insert(value.trim());
    }
    let get = |key| values.get(key).copied().unwrap_or("");
    let hidden = |key| get(key).eq_ignore_ascii_case("true");
    if get("Name").is_empty() || hidden("NoDisplay") || hidden("Hidden") {
        return None;
    }
    let command = command_of(get("Exec"))?;
    let id = path.file_stem()?.to_string_lossy().to_lowercase();
    (!command.is_empty()).then(|| App {
        icon: known_icon(&id).unwrap_or(get("Icon").to_string()),
        id,
        title: get("Name").to_string(),
        command,
        window_class: get("StartupWMClass").to_lowercase(),
        categories: get("Categories").to_string(),
    })
}

pub fn launcher_folders() -> [PathBuf; 4] {
    [
        "/usr/share/applications".into(),
        "/var/lib/flatpak/exports/share/applications".into(),
        home(".local/share/flatpak/exports/share/applications"),
        home(".local/share/applications"),
    ]
}

/// When apps were installed or removed the last time. Another answer means that the apps have to be read again.
pub fn last_change() -> Vec<Option<SystemTime>> {
    let changed = |path: &PathBuf| fs::metadata(path).ok()?.modified().ok();
    launcher_folders().iter().chain([&PathBuf::from(REMOVED_APPS), &PathBuf::from(Person::FILE)]).map(changed).collect()
}

/// All installed apps, by name
pub fn installed_apps() -> Vec<App> {
    let folders = launcher_folders();
    // The user's own launcher replaces the system's with the same name.
    let mut apps = HashMap::new();
    for entry in folders.iter().filter_map(|folder| fs::read_dir(folder).ok()).flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|end| end == "desktop") {
            match read_launcher(&path) {
                Some(app) => apps.insert(app.id.clone(), app),
                // A hidden one hides the system's.
                None => apps.remove(&path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase()),
            };
        }
    }
    for tool in crate::ai_apps::tools() {
        apps.entry(tool.id.clone()).or_insert(tool);
    }
    let rules = Person::me().rules;
    if rules.limits_apps() {
        // A launcher in the home folder could have the name of an approved app.
        if rules.apps == Apps::Chosen {
            let real = guard::for_everybody();
            apps = real.into_iter().map(|app| (app.id.clone(), app)).collect();
        }
        apps.retain(|id, _| rules.allows(id));
    }
    let removed = removed_apps();
    for (id, launcher, _) in REMOVABLE {
        if removed.iter().any(|app| app == id) {
            apps.remove(launcher);
        }
    }
    if apps.contains_key("localsend") {
        apps.remove("org.localsend.localsend_app"); // installed again from Flathub, which adds its own
    }
    let mut apps: Vec<_> = apps.into_values().collect();
    apps.sort_by_cached_key(|app| (app.title.to_lowercase(), app.id.clone()));
    apps
}

/// The apps with this in their name, in small letters. Those that begin with it come first.
pub fn matching<'a>(apps: &'a [App], wanted: &str) -> Vec<&'a App> {
    let mut found: Vec<_> = apps.iter().filter(|app| app.matches(wanted)).collect();
    found.sort_by_key(|app| !app.title.to_lowercase().starts_with(wanted));
    found
}

/// The icons of installed apps, by every name their windows may go by
pub struct Icons(HashMap<String, String>);

impl Icons {
    pub fn load() -> Icons {
        Icons::of_apps(&installed_apps())
    }

    pub fn of_apps(apps: &[App]) -> Icons {
        let mut icons = HashMap::new();
        for app in apps.iter().filter(|app| !app.icon.is_empty()) {
            let words = split_words(&app.command).unwrap_or_default();
            let program = words.first().map_or("", |word| word.rsplit('/').next().unwrap_or("")).to_lowercase();
            let starter = ["env", "flatpak", "sh", "bash", "python", "python3"].contains(&program.as_str());
            let program = if starter { String::new() } else { program };
            for name in [app.id.clone(), app.window_class.clone(), app.title.to_lowercase(), program] {
                if !name.is_empty() {
                    icons.entry(name).or_insert_with(|| app.icon.clone());
                }
            }
        }
        Icons(icons)
    }

    pub fn of_app(&self, app: &App) -> String {
        if app.icon.is_empty() { self.of_command(&app.id, &app.title, &app.command) } else { app.icon.clone() }
    }

    /// The icon of an app that is started with this command
    pub fn of_command(&self, app_id: &str, title: &str, command: &str) -> String {
        let command = command.to_lowercase();
        if command.contains("youtube.com") {
            return "youtube".into();
        }
        self.exact(app_id, title).unwrap_or_else(|| {
            let words = split_words(&command).unwrap_or_default();
            let programs = words.iter().rev().filter(|word| !word.starts_with('-'));
            let mut names = programs.map(|word| word.rsplit('/').next().unwrap_or(""));
            names.find_map(|name| known_icon(name).or_else(|| self.0.get(name).cloned())).unwrap_or(self.of(app_id, title))
        })
    }

    /// The icon of a window: a file, or a name in the icon theme
    pub fn of(&self, app_id: &str, title: &str) -> String {
        if let Some(icon) = self.exact(app_id, title) {
            return icon;
        }
        let (app, title) = (app_id.trim().to_lowercase(), title.trim().to_lowercase());
        let all = format!("{app} {title}");
        let parts = [
            ("brightguard", "brightguard"),
            ("ember", "ember"),
            ("localsend", "localsend"),
            ("airborne", "airborne"),
            ("ashlar settings", "settings"),
            ("ashlar-settings", "settings"),
            ("ashlar store", "store"),
            ("ashlar-store", "store"),
            ("thunar", "thunar"),
            ("brave", "brave"),
            ("foot", "foot"),
            ("keyboardpop", "keyboardpop"),
            ("desktop", "desktop"),
        ];
        let known = parts.iter().find(|(part, _)| all.contains(part)).and_then(|(_, name)| known_icon(name));
        known.unwrap_or(if app.is_empty() { "application-x-executable".into() } else { app })
    }

    fn exact(&self, app_id: &str, title: &str) -> Option<String> {
        let (app, title) = (app_id.trim().to_lowercase(), title.trim().to_lowercase());
        if title.contains("youtube") || app == "youtube" {
            return Some("youtube".into());
        }
        let last = app.rsplit_once('.').map_or("", |(_, last)| last);
        let installed = |name: &str| self.0.get(name).cloned();
        known_icon(&app)
            .or_else(|| known_icon(&title))
            .or_else(|| installed(&app))
            .or_else(|| installed(&title))
            .or_else(|| known_icon(last))
            .or_else(|| installed(last))
    }
}

/// The file of an icon that the icon theme does not know
pub fn icon_file(name: &str) -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = Vec::new();
    for folder in [ICONS, "/usr/share/pixmaps"] {
        places.extend(["", ".svg", ".png"].map(|end| Path::new(folder).join(format!("{name}{end}"))));
    }
    for size in ["256x256", "128x128", "64x64", "48x48", "scalable"] {
        let folder = home(".local/share/icons/hicolor").join(size).join("apps");
        places.extend(["png", "svg"].map(|end| folder.join(format!("{name}.{end}"))));
    }
    places.into_iter().find(|place| place.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_icon_of_a_window() {
        let icons = Icons(HashMap::from([("spotube".into(), "sp".into()), ("my notes".into(), "notes".into())]));
        for (app, title, icon) in [
            ("foot", "x", "foot"),
            ("brave-browser", "Cats - YouTube", "youtube"),
            ("com.example.Spotube", "", "sp"),
            ("", "My Notes", "notes"),
            ("com.ashlar.Store", "", "/usr/share/ashlar/icons/app-store.svg"),
            ("brave-abc-Default", "", "brave"),
            ("Some.Thing", "t", "some.thing"),
            ("", "", "application-x-executable"),
        ] {
            assert_eq!(icons.of(app, title), icon, "{app} {title}");
        }
    }
    #[test]
    fn finds_the_icon_of_a_command() {
        let icons = Icons(HashMap::from([("spotube".into(), "sp".into())]));
        assert_eq!(icons.of_command("x", "X", "/usr/bin/env A=1 /opt/Spotube --flag"), "sp");
        assert_eq!(icons.of_command("web", "Web", "b --app=https://www.youtube.com"), "youtube");
        assert_eq!(icons.of_command("x", "Brave tab", "unknown"), "brave");
    }

    #[test]
    fn knows_the_tiles_of_removed_apps() {
        let removed = ["brave".to_string(), "ember".to_string()];
        for (command, wanted) in [
            ("/usr/local/bin/ashlar-desktop enter /usr/local/bin/ashlar-browser", false),
            ("/usr/local/bin/ashlar-desktop tile /usr/local/bin/ashlar-browser --app=https://www.youtube.com", true),
            ("/usr/local/bin/ashlar-games launch ember", false),
            ("/usr/local/bin/ashlar-games launch brightguard", true),
            ("/usr/local/bin/ashlar-games launch ember --portrait", false),
            ("/usr/local/bin/ashlar-games launch brightguard --portrait", true),
            ("/usr/local/bin/ashlar-desktop enter", true),
            ("broken 'quote", true),
            ("", true),
        ] {
            assert_eq!(launchable(command, &removed), wanted, "{command}");
        }
    }

    #[test]
    fn finds_what_else_an_app_offers() {
        let launcher = "[Desktop Entry]\nName=Web\nExec=web %U\nActions=new;private;\n[Desktop Action new]\nName=New Window\nName[de]=Neues Fenster\nExec=web --new %U\n\n[Desktop Action private]\nName=New Private Window\nExec=web --private\n[Desktop Action broken]\nName=Nothing\n";
        let pair = |name: &str, command: &str| (name.to_string(), command.to_string());
        assert_eq!(actions_in(launcher), [pair("New Window", "web --new"), pair("New Private Window", "web --private")]);
        assert!(actions_in("[Desktop Entry]\nName=A\nExec=a").is_empty());
    }
}
