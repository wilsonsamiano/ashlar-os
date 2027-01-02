//! What the App Store knows: its catalog, what is installed, how each kind of app is installed and removed, and what
//! an installer's messages mean

use crate::apps::{REMOVABLE, removed_apps};
use crate::json::{Json, object};
use crate::recipes::{self, Result, delete, is_program, program, run, there_is};
use crate::{ai_apps, brave, home, output, quote_word, tiles, web_apps};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const UPDATER: &str = "/usr/local/sbin/ashlar-updater";
const LOCALSEND: &str = "org.localsend.localsend_app";

pub const CATEGORIES: [&str; 11] = [
    "All",
    "My Apps",
    "Essentials",
    "Gaming",
    "Media",
    "Productivity",
    "Creative",
    "Communication",
    "AI Apps",
    "Dev & AI",
    "Utilities",
];

/// The apps AshlarOS comes with. "builtin" ones are not packages.
const OWN_APPS: &str = r##"[
{"id":"localsend","name":"LocalSend","category":"Essentials","backend":"builtin","pkg":"localsend","desc":"Share files over Wi-Fi with iPhone, Android and PC","cmd":"/usr/local/bin/localsend","glyph":"📡","color":"#00697a","icon_name":"localsend"},
{"id":"brave","name":"Brave","category":"Essentials","backend":"builtin","pkg":"brave","desc":"Web browser with ad blocking and a password manager","cmd":"/usr/local/bin/ashlar-browser","glyph":"🌐","color":"#1f2937","icon_name":"brave"},
{"id":"files","name":"Thunar","category":"Essentials","backend":"pacman","pkg":"thunar","desc":"The file manager of Xfce","cmd":"thunar","glyph":"📁","color":"#1e6091","icon_name":"org.xfce.thunar"},
{"id":"terminal","name":"Foot","category":"Essentials","backend":"pacman","pkg":"foot","desc":"A very light terminal, without tabs","cmd":"foot","glyph":"❯_","color":"#1d1d1d","icon_name":"foot"},
{"id":"calculator","name":"Calculator","category":"Essentials","backend":"builtin","pkg":"calculator","desc":"Sums, functions and graphs","cmd":"ashlar-tools calculator","glyph":"🧮","color":"#1c3f66","icon_name":"/usr/share/ashlar/icons/app-calculator.svg"},
{"id":"notepad","name":"Notepad","category":"Essentials","backend":"builtin","pkg":"notepad","desc":"Write and change plain text","cmd":"ashlar-tools notepad","glyph":"📝","color":"#8a5a20","icon_name":"/usr/share/ashlar/icons/app-notepad.svg"},
{"id":"ashlar-files","name":"Ashlar Files","category":"Essentials","backend":"builtin","pkg":"ashlar-files","desc":"Our own file manager, with undo and a trash","cmd":"ashlar-files","glyph":"🗂","color":"#1f4f4a","icon_name":"/usr/share/ashlar/icons/app-files.svg"},
{"id":"ashlar-terminal","name":"Ashlar Terminal","category":"Essentials","backend":"builtin","pkg":"ashlar-terminal","desc":"Our own terminal, with tabs, in frosted glass","cmd":"ashlar-terminal","glyph":"❯_","color":"#24303c","icon_name":"/usr/share/ashlar/icons/app-terminal.svg"},
{"id":"ashlar-pictures","name":"Pictures","category":"Essentials","backend":"builtin","pkg":"ashlar-pictures","desc":"Look at photos: swipe, pinch and turn","cmd":"ashlar-pictures","glyph":"🖼","color":"#4a3b78","icon_name":"/usr/share/ashlar/icons/app-pictures.svg"},
{"id":"airborne","name":"Airborne","category":"AI Apps","backend":"builtin","pkg":"airborne","desc":"Voice assistant that uses your own AI subscriptions","cmd":"/usr/local/bin/airborne-voice open","glyph":"🎙","color":"#603cba","icon_name":"/usr/share/ashlar/icons/app-airborne.svg"},
{"id":"brightguard","name":"Brightguard","category":"Gaming","backend":"builtin","pkg":"brightguard","desc":"2D role-playing game","cmd":"/usr/local/bin/ashlar-games launch brightguard","glyph":"⚔","color":"#1a2232","icon_name":"/usr/share/ashlar/icons/brightguard-icon.png"},
{"id":"emberos","name":"Ember OS","category":"Gaming","backend":"builtin","pkg":"ember","desc":"Launcher for retro games","cmd":"/usr/local/bin/ashlar-games launch ember","glyph":"🎮","color":"#c84020","icon_name":"/usr/share/ashlar/icons/app-ember.svg"},
{"id":"felt-solitaire","name":"Felt Solitaire","category":"My Apps","backend":"builtin","pkg":"felt-solitaire","desc":"Classic Klondike solitaire, with a daily deal","cmd":"ashlar-play solitaire","glyph":"♠","color":"#0b5d2c","icon_name":"/usr/share/ashlar/icons/web-felt-solitaire.svg"},
{"id":"tic-tac-toe","name":"Tic-Tac-Toe","category":"My Apps","backend":"builtin","pkg":"tic-tac-toe","desc":"Against the device, or for two players","cmd":"ashlar-play tic-tac-toe","glyph":"⭕","color":"#1e293b","icon_name":"/usr/share/ashlar/icons/web-tic-tac-toe.png"},
{"id":"ashlar-player","name":"Player","category":"Media","backend":"builtin","pkg":"ashlar-player","desc":"Your music, videos and internet radio","cmd":"ashlar-player","glyph":"▶","color":"#2b5a66","icon_name":"/usr/share/ashlar/icons/app-player.svg"},
{"id":"mpv","name":"mpv","category":"Media","backend":"pacman","pkg":"mpv","desc":"Light video and music player","cmd":"mpv --player-operation-mode=pseudo-gui","glyph":"🎬","color":"#4a154b","icon_name":"mpv"},
{"id":"imv","name":"imv","category":"Media","backend":"pacman","pkg":"imv","desc":"Light picture viewer","cmd":"imv","glyph":"🖼","color":"#0f766e","icon_name":"image-viewer"},
{"id":"windows-programs","name":"Windows Programs","category":"Utilities","backend":"pacman","pkg":"wine wine-mono","desc":"Run many programs made for Windows, with Wine","cmd":"/usr/local/bin/ashlar-pkg-install --windows","glyph":"🪟","color":"#35506b","icon_name":"/usr/share/ashlar/icons/app-windows.svg"}
]"##;

/// When there is no catalog file
const FEW_APPS: &str = r##"[
{"id":"steam","name":"Steam","category":"Gaming","desc":"PC game library, Proton compatibility & Steam Input (via multilib)","backend":"pacman","pkg":"steam lib32-vulkan-intel lib32-mesa","cmd":"steam","glyph":"🎮","color":"#1b2838"},
{"id":"pcsx2","name":"PCSX2","category":"Gaming","desc":"PlayStation 2 emulator (Vulkan backend)","backend":"flatpak","pkg":"net.pcsx2.PCSX2","cmd":"flatpak run net.pcsx2.PCSX2","glyph":"🕹","color":"#094ab2"},
{"id":"vlc","name":"VLC Media Player","category":"Media","desc":"Play any video or audio format locally or over network","backend":"pacman","pkg":"vlc","cmd":"vlc","glyph":"🎬","color":"#da532c"},
{"id":"spotify","name":"Spotify","category":"Media","desc":"Music & podcast streaming client","backend":"flatpak","pkg":"com.spotify.Client","cmd":"flatpak run com.spotify.Client","glyph":"🎵","color":"#00a300"},
{"id":"libreoffice","name":"LibreOffice","category":"Productivity","desc":"Full office suite (Documents, Spreadsheets, Presentations)","backend":"pacman","pkg":"libreoffice-fresh","cmd":"libreoffice","glyph":"📄","color":"#2d89ef"}
]"##;

// ---- The catalog. Updates leave the file on the tablet alone, as it can hold apps added there, so old entries are
// ---- corrected here.

/// Words that an app needs so that it has no second set of window buttons
const OPTIONS: [(&str, &str); 1] = [("org.onlyoffice.desktopeditors", "--system-title-bar")];
const MOVED: [(&str, &str); 5] = [
    ("com.github.KRTirtho.Spotube", "org.spotube.spotube"),
    ("com.github.iwalton3.jellyfin-media-player", "org.jellyfin.JellyfinDesktop"),
    ("com.github.zadam.trilium", "org.triliumnotes.Trilium"),
    ("hu.kramo.Cartridges", "page.kramo.Cartridges"),
    ("org.zulip.Desktop", "org.zulip.Zulip"),
];
/// Arch no longer has it, but Flathub does
const TO_FLATHUB: [(&str, &str); 1] = [("qdirstat", "io.github.shundhammer.qdirstat")];
/// No longer on Flathub or in Arch, or withdrawn there. Pidgin is left on Flathub, but needs Xwayland.
const GONE: [&str; 6] = ["gemini-cli", "com.beeper.Beeper", "net.mullvad.MullvadVPN", "org.gnome.Pomodoro", "xyz.armcord.ArmCord", "pidgin"];
/// Curated apps added after older devices already wrote their store-catalog.json
const ADDED: &str = r##"[
{"id":"grok-bot","name":"Grok Bot","category":"AI Apps","desc":"Always-on AI teammates that work in your apps","backend":"ai","pkg":"grok-bot","cmd":"grok-bot","glyph":"🤖","color":"#111111","icon_name":"/usr/share/ashlar/icons/app-grok-bot.svg"},
{"id":"vacuumtube","name":"VacuumTube","category":"Media","desc":"Touch & TV-style YouTube client with sign-in, ad blocking & SponsorBlock","backend":"flatpak","pkg":"rocks.shy.VacuumTube","cmd":"flatpak run rocks.shy.VacuumTube --ozone-platform=wayland --enable-wayland-ime --wayland-text-input-version=3","glyph":"📺","color":"#9e2438","icon_name":"rocks.shy.VacuumTube"},
{"id":"pipeline","name":"Pipeline","category":"Media","desc":"Touch-friendly GTK4 YouTube & PeerTube subscription viewer","backend":"flatpak","pkg":"de.schmidhuberj.tubefeeder","cmd":"flatpak run de.schmidhuberj.tubefeeder","glyph":"▶","color":"#c0292d","icon_name":"de.schmidhuberj.tubefeeder"}
]"##;

fn catalog_file() -> PathBuf {
    home(".config/ashlar/store-catalog.json")
}

/// The apps in the file. An error when there is a file, but no list of apps in it.
fn read_catalog() -> Result<Vec<Json>> {
    let Ok(text) = fs::read_to_string(catalog_file()) else { return Ok(Vec::new()) };
    match Json::parse(&text) {
        Some(Json::List(items)) => Ok(items),
        _ => Err(format!("{} is not a list in JSON", catalog_file().display())),
    }
}

fn list(text: &str) -> Vec<Json> {
    Json::parse(text).map(|items| items.list().to_vec()).unwrap_or_default()
}

/// The apps AshlarOS came with
pub fn own_apps() -> Vec<Json> {
    list(OWN_APPS)
}

/// Everything the Store shows: the apps AshlarOS came with, and the catalog
pub fn catalog() -> Vec<Json> {
    let mut own = own_apps();
    let others = read_catalog().ok().filter(|items| !items.is_empty()).unwrap_or_else(|| list(FEW_APPS));
    let others: Vec<Json> = others.into_iter().filter(|item| own.iter().all(|app| app.text("id") != item.text("id"))).collect();
    own.extend(others.into_iter().filter_map(corrected));
    for extra in list(ADDED) {
        if own.iter().all(|app| app.text("id") != extra.text("id")) {
            let anchor = match extra.text("id") {
                "vacuumtube" => "freetube",
                "pipeline" => "vacuumtube",
                _ => "cursor",
            };
            let after = own.iter().position(|app| app.text("id") == anchor).map(|at| at + 1);
            match after {
                Some(at) => own.insert(at, extra),
                None => own.push(extra),
            }
        }
    }
    own
}

fn corrected(mut item: Json) -> Option<Json> {
    let package = item.text("pkg").to_string();
    // Bluebubbles was a second Ferdium.
    // The list on a tablet may still be older than our own terminal.
    let in_ours = crate::terminal::in_ours(item.text("cmd"));
    if matches!(item, Json::Object(_)) && in_ours != item.text("cmd") {
        item.set("cmd", in_ours.as_str().into());
    }
    if !matches!(item, Json::Object(_)) || GONE.contains(&package.as_str()) || item.text("id") == "bluebubbles" {
        return None;
    }
    if let Some((_, new)) = MOVED.iter().find(|(old, _)| *old == package) {
        let command = item.text("cmd").replace(&package, new);
        if item.text("icon_name") == package {
            item.set("icon_name", (*new).into());
        }
        item.set("pkg", (*new).into());
        item.set("cmd", command.as_str().into());
    }
    if item.text("backend") == "pacman"
        && let Some((_, new)) = TO_FLATHUB.iter().find(|(old, _)| *old == package)
    {
        for (key, value) in [("backend", "flatpak"), ("pkg", new), ("icon_name", new)] {
            item.set(key, value.into());
        }
        item.set("cmd", format!("flatpak run {new}").as_str().into());
    }
    if let Some((_, words)) = OPTIONS.iter().find(|(app, _)| *app == package)
        && item.text("cmd") == format!("flatpak run {package}")
    {
        item.set("cmd", format!("flatpak run {package} {words}").as_str().into());
    }
    if item.text("id") == "cursor" && item.text("name") == "Cursor" {
        item.set("name", "Grok Build (Cursor)".into());
        item.set("desc", "Grok coding app & IDE, formerly called Cursor".into());
    }
    Some(item)
}

fn save_catalog(items: Vec<Json>) -> Result {
    let new = catalog_file().with_extension("json.new");
    recipes::write(&new, &Json::List(items).pretty())?;
    fs::rename(&new, catalog_file()).map_err(|error| error.to_string())
}

/// `ashlar-store --add`: puts an app into the catalog, or changes it there. The answer says what was done.
pub fn add(entry: &str) -> Result<String> {
    let entry = Json::parse(entry).ok_or("that is not valid JSON")?;
    let missing: Vec<_> = ["id", "name", "backend", "pkg"].into_iter().filter(|key| entry.text(key).trim().is_empty()).collect();
    if !missing.is_empty() {
        return Err(format!("missing required keys: {}", missing.join(", ")));
    }
    let get = |key: &str| entry.text(key).trim().to_string();
    let or = |key: &str, otherwise: String| if get(key).is_empty() { otherwise } else { get(key) };
    let (id, name, backend, package) = (get("id"), get("name"), get("backend").to_lowercase(), get("pkg"));
    let command = match backend.as_str() {
        "flatpak" => format!("flatpak run {package}"),
        _ => package.split_whitespace().next().unwrap_or_default().to_string(),
    };
    let values = [
        ("id", id.clone()),
        ("name", name.clone()),
        ("category", or("category", "Utilities".into())),
        ("desc", or("desc", format!("{name} application"))),
        ("backend", backend),
        ("pkg", package),
        ("cmd", or("cmd", command)),
        ("glyph", or("glyph", "📦".into())),
        ("color", or("color", "#0078d7".into())),
    ];
    let mut item = object(values.map(|(key, value)| (key, value.as_str().into())));
    if !get("icon_name").is_empty() {
        item.set("icon_name", get("icon_name").as_str().into());
    }
    let mut items = read_catalog()?; // A broken file may be somebody's work, so it is not replaced.
    let before = items.iter().position(|other| other.text("id") == id);
    match before {
        Some(at) => items[at] = item,
        None => items.insert(0, item),
    }
    let count = items.len();
    save_catalog(items)?;
    let done = if before.is_some() { "Updated" } else { "Added" };
    Ok(format!("{done} '{name}' ({id}) in {} ({count} total apps).", catalog_file().display()))
}

/// `ashlar-store --remove`: takes an app out of the catalog.
pub fn forget(id: &str) -> Result<String> {
    let mut items = read_catalog()?;
    let before = items.len();
    items.retain(|item| item.text("id") != id);
    if items.len() == before {
        return Err(format!("'{id}' not found."));
    }
    let count = items.len();
    save_catalog(items)?;
    Ok(format!("Removed '{id}' from {} ({count} remaining apps).", catalog_file().display()))
}

// ---- What is installed

/// The packages of Arch and the Flatpak apps that are installed
#[derive(Default)]
pub struct Installed {
    arch: HashSet<String>,
    flatpak: HashSet<String>,
}

impl Installed {
    pub fn read() -> Installed {
        let list = |words: &'static [&'static str]| {
            let lines = |(worked, printed): (bool, String)| if worked { printed } else { String::new() };
            lines(output(10, words)).lines().map(|line| line.trim().to_string()).filter(|line| !line.is_empty()).collect()
        };
        let arch = std::thread::spawn(move || list(&["pacman", "-Qq"]));
        let flatpak = list(&["flatpak", "list", "--columns=application"]);
        Installed { arch: arch.join().unwrap_or_default(), flatpak }
    }

    pub fn has(&self, item: &Json) -> bool {
        let Some(first) = item.text("pkg").split_whitespace().next() else { return false };
        match backend(item) {
            "pacman" => self.arch.contains(first),
            "flatpak" => self.flatpak.contains(first),
            "ai" => ai_apps::installed(first),
            "web" => web_apps::installed(first),
            "builtin" => own_app_installed(first),
            _ => false,
        }
    }
}

pub fn backend(item: &Json) -> &str {
    let backend = item.text("backend");
    if backend.is_empty() { "pacman" } else { backend }
}

fn is_flatpak(name: &str) -> bool {
    output(20, &["flatpak", "info", name]).0
}

fn own_app_installed(id: &str) -> bool {
    if removed_apps().iter().any(|app| app == id) {
        return false;
    }
    match id {
        "localsend" => Path::new("/opt/localsend/localsend_app").exists() || is_flatpak(LOCALSEND),
        "brave" => brave::is_installed(),
        _ => REMOVABLE.iter().any(|(app, ..)| *app == id), // the games download themselves when they are first opened
    }
}

// ---- Installing and removing

/// `ashlar-store --own install <app>`. An update of AshlarOS brings the launchers of its own apps back, so the updater
/// keeps a list of the removed ones.
pub fn install_own(id: &str) -> Result {
    let run = |words: &[&str]| run(&mut program(words));
    match id {
        "localsend" if !Path::new("/opt/localsend/localsend_app").exists() => {
            recipes::add_flathub()?;
            run(&["flatpak", "install", "--user", "-y", "flathub", LOCALSEND])?;
        }
        "localsend" | "felt-solitaire" | "tic-tac-toe" => {}
        "brave" => run(&["sudo", UPDATER, "brave"])?,
        "airborne" => run(&["/usr/local/bin/ashlar-agents", "setup-voice"])?,
        "brightguard" | "ember" => run(&["/usr/local/bin/ashlar-games", "update", id])?,
        _ => return Err(format!("unknown app: {id}")),
    }
    run(&["sudo", UPDATER, "restore-app", id])
}

/// `ashlar-store --own remove <app>`. Saved games, Brave's profile and AI sign-ins stay, for when the app is installed
/// again.
pub fn remove_own(id: &str) -> Result {
    if !REMOVABLE.iter().any(|(app, ..)| *app == id) {
        return Err(format!("unknown app: {id}"));
    }
    run(&mut program(&["sudo", UPDATER, "remove-app", id]))?;
    let games = home(".local/share/ashlar-games");
    match id {
        "localsend" if is_flatpak(LOCALSEND) => run(&mut program(&["flatpak", "uninstall", "--user", "-y", LOCALSEND])),
        "airborne" => {
            let _ = run(&mut program(&["/usr/local/bin/airborne-voice", "close"]));
            let _ = run(&mut program(&["/usr/local/bin/ashlar-agents", "stop-web"]));
            delete(&home(".local/share/airborne")) // the voice engine, about 150 MB
        }
        "brightguard" => ["brightguard", "brightguard.build"].iter().try_for_each(|name| delete(&games.join(name))),
        "ember" => delete(&games.join("emberos")),
        _ => Ok(()),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Install,
    Remove,
}

/// The program that installs or removes this app, with its words
fn command_for(item: &Json, action: Action) -> Vec<String> {
    let package = if item.text("pkg").is_empty() { item.text("id") } else { item.text("pkg") };
    let packages: Vec<&str> = package.split_whitespace().collect();
    let first = packages.first().copied().unwrap_or_default();
    let verb = if action == Action::Install { "install" } else { "remove" };
    let words: Vec<&str> = match (backend(item), action) {
        ("pacman", Action::Install) => [&["sudo", UPDATER, "install"], &packages[..]].concat(),
        ("pacman", Action::Remove) => vec!["sudo", "pacman", "-Rns", "--noconfirm", first],
        ("ai", _) => vec!["/usr/local/bin/ashlar-ai", verb, first],
        ("web", _) => vec!["/usr/local/bin/ashlar-webapp", verb, first],
        ("builtin", _) => vec!["/usr/local/bin/ashlar-store", "--own", verb, first],
        (_, Action::Install) => vec!["flatpak", "install", "--user", "-y", "flathub", first],
        (_, Action::Remove) => vec!["flatpak", "uninstall", "--user", "-y", first],
    };
    words.into_iter().map(String::from).collect()
}

/// Installs or removes an app, and tells what it is doing: "Downloading…". Not for the thread that draws.
pub fn work(item: &Json, action: Action, tell: impl Fn(&str)) -> Result {
    let words = command_for(item, action);
    let tool = if backend(item) == "pacman" { "pacman" } else { &words[0] };
    if !there_is(tool) && !is_program(Path::new(tool)) {
        return Err(format!("{tool} is not installed on this system."));
    }
    if backend(item) == "flatpak" && action == Action::Install {
        let _ = output(15, &["flatpak", "remote-add", "--if-not-exists", "--user", "flathub", recipes::FLATHUB]);
        let _ = output(20, &["/usr/local/bin/ashlar-theme", "flatpak"]);
    }
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (mut last, mut phase) = (Vec::new(), "");
    let code = crate::each_line(&words, |line| {
        if last.len() > 40 {
            last.remove(0);
        }
        last.push(line.to_string());
        if let Some(now) = phase_of(line).filter(|now| action == Action::Install && *now != phase) {
            phase = now;
            tell(now);
        }
    });
    match code {
        Ok(Some(0)) => {}
        Ok(_) => return Err(reason(&last)),
        Err(error) => return Err(error.to_string()),
    }
    if action == Action::Install {
        let _ = output(60, &["/usr/local/bin/ashlar-theme", "apps"]);
    }
    Ok(())
}

/// What an installer's line says it is doing now
fn phase_of(line: &str) -> Option<&'static str> {
    let line = line.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| line.contains(word));
    if has(&["download", "retriev", "fetching"]) {
        return Some("Downloading…");
    }
    let first = line.trim_start_matches(|c: char| !c.is_alphabetic()).split(|c: char| !c.is_alphanumeric()).next();
    let installs = ["installing", "installer", "reinstalling", "reinstaller"].contains(&first.unwrap_or_default());
    (installs || has(&["unpack", "upgrading", "running the installer"])).then_some("Installing…")
}

/// One line a person can act on, from what an installer printed
pub(crate) fn reason(printed: &[String]) -> String {
    let text = printed.join("\n");
    let small = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| small.contains(word));
    if has(&[
        "resolve host",
        "name resolution",
        "could not connect",
        "failed to connect",
        "unable to connect",
        "network is unreachable",
        "connection timed out",
        "operation too slow",
        "failed retrieving file",
        "enotfound",
        "eai_again",
    ]) {
        return "Check the internet connection, then try again.".into();
    }
    let name = |rest: &str| rest.split(|c: char| !c.is_alphanumeric() && !"_.+-".contains(c)).next().unwrap_or_default().to_string();
    let mut needs: Vec<String> = text.split("required by ").skip(1).map(name).filter(|name| !name.is_empty()).collect();
    needs.sort();
    needs.dedup();
    if !needs.is_empty() {
        return format!("Another app needs it: {}.", needs.join(", ").chars().take(120).collect::<String>());
    }
    if has(&["no space left", "not enough disk space", "not enough free disk space"]) {
        return "There isn't enough free space.".into();
    }
    let last = printed.iter().rev().map(|line| line.trim()).find(|line| !line.is_empty());
    let last = last.unwrap_or("The installer stopped without saying why.");
    let own = ["ashlar-ai: ", "ashlar-webapp: ", "ashlar-store: "].iter().find_map(|name| last.strip_prefix(name));
    own.unwrap_or(last).chars().take(160).collect()
}

// ---- Around the installed apps

/// Adds a tile for this app to Home, unless it has one.
pub fn pin(item: &Json) {
    let mut tiles = tiles::load(&removed_apps());
    let id = item.text("id");
    if tiles.iter().any(|tile| tile.text("id") == id) {
        return;
    }
    let or = |key: &str, otherwise: &str| if item.text(key).is_empty() { otherwise.to_string() } else { item.text(key).to_string() };
    let title: String = or("name", id).chars().take(40).collect();
    let mut tile = object([
        ("id", id.into()),
        ("title", title.as_str().into()),
        ("size", "medium".into()),
        ("glyph", or("glyph", "📦").as_str().into()),
        ("color", or("color", "#0078d7").as_str().into()),
        ("cmd", or("cmd", id).as_str().into()),
    ]);
    if !item.text("icon_name").is_empty() {
        tile.set("icon_name", item.text("icon_name").into());
    }
    tiles.push(tile);
    if let Err(error) = tiles::save(&tiles) {
        eprintln!("ashlar-store: could not add a tile: {error}");
    }
}

/// Takes the tile of a removed app off Home, as it would open nothing. One that the user made for something else stays,
/// and those of AshlarOS's own apps are hidden by Home itself.
pub fn unpin(item: &Json) {
    let mut tiles = tiles::load(&removed_apps());
    let before = tiles.len();
    tiles.retain(|tile| !is_tile_of(tile, item));
    if tiles.len() < before
        && let Err(error) = tiles::save(&tiles)
    {
        eprintln!("ashlar-store: could not take a tile away: {error}");
    }
}

fn is_tile_of(tile: &Json, item: &Json) -> bool {
    backend(item) != "builtin" && !item.text("cmd").is_empty() && ["id", "cmd"].iter().all(|key| tile.text(key) == item.text(key))
}

/// Makes Start, search and All Apps open Flathub apps with the Store's own command.
///
/// Some apps only work here with extra words (VPN Unlimited needs "-platform wayland", as X11 breaks its window), and
/// the launcher they ship leaves those out.
pub fn sync_launchers(catalog: &[Json]) {
    let exports = home(".local/share/flatpak/exports/share/applications");
    if let Err(error) = write_launchers(catalog, &exports, &home(".local/share/applications")) {
        eprintln!("ashlar-store: could not write a launcher: {error}");
    }
}

/// Only launchers with this mark are ever replaced or deleted, never one the user made.
const MARK: &str = "X-Ashlar-Store=true";

fn write_launchers(catalog: &[Json], exports: &Path, launchers: &Path) -> std::io::Result<()> {
    let mut wanted = HashMap::new();
    for item in catalog.iter().filter(|item| backend(item) == "flatpak") {
        let (package, command) = (item.text("pkg"), item.text("cmd"));
        let name = format!("{package}.desktop");
        if !command.starts_with(&format!("flatpak run {package} ")) {
            continue;
        }
        if let Ok(shipped) = fs::read(exports.join(&name)) {
            wanted.insert(name, with_command(&String::from_utf8_lossy(&shipped), command));
        }
    }
    for entry in fs::read_dir(launchers).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".desktop") {
            continue;
        }
        let Ok(text) = fs::read(entry.path()) else { continue };
        let text = String::from_utf8_lossy(&text);
        if !text.lines().any(|line| line == MARK) || wanted.get(&name).is_some_and(|new| *new == text) {
            wanted.remove(&name);
        } else if !wanted.contains_key(&name) {
            fs::remove_file(entry.path())?;
        }
    }
    for (name, text) in wanted {
        fs::create_dir_all(launchers)?;
        fs::write(launchers.join(name), text)?;
    }
    Ok(())
}

/// The launcher with another command for the app itself
fn with_command(launcher: &str, command: &str) -> String {
    let (mut out, mut main) = (String::new(), false);
    for line in launcher.lines() {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
        }
        if main && let Some(shipped) = line.strip_prefix("Exec=") {
            // The places for files stay, such as "%U" or "@@u %U @@", so that opening a document still works.
            let words: Vec<&str> = shipped.split(' ').collect();
            let is_place = |word: &str| word.len() == 2 && word.starts_with('%');
            let places = match words[..] {
                [.., open @ ("@@" | "@@u"), place, "@@"] if is_place(place) => format!(" {open} {place} @@"),
                [.., place] if is_place(place) => format!(" {place}"),
                _ => String::new(),
            };
            out += &format!("Exec={command}{places}\n");
        } else {
            out += &format!("{line}\n");
        }
        if line == "[Desktop Entry]" {
            out += &format!("{MARK}\n");
        }
    }
    out
}

// ---- Searching online, and updates

/// Apps on Flathub and in Arch with these words, as entries like those in the catalog
pub fn search_online(words: &str) -> Vec<Json> {
    let mut found = Vec::new();
    if there_is("flatpak") {
        let _ = output(15, &["flatpak", "remote-add", "--if-not-exists", "--user", "flathub", recipes::FLATHUB]);
        let (worked, printed) = output(20, &["flatpak", "search", "--columns=name,application,description", "--", words]);
        found.extend(worked.then(|| flathub_results(&printed)).into_iter().flatten());
    }
    if there_is("pacman") {
        let _ = output(120, &["sudo", UPDATER, "prepare"]);
        let (worked, printed) = output(15, &["pacman", "-Ss", "--", words]);
        found.extend(worked.then(|| arch_results(&printed)).into_iter().flatten());
    }
    found
}

fn result(category: &str, backend: &str, name: &str, package: &str, about: &str) -> Json {
    let (command, glyph, color) = match backend {
        "flatpak" => (format!("flatpak run {}", quote_word(package)), "📦", "#0078d7"),
        _ => (package.to_string(), "⚙", "#2d89ef"),
    };
    object([
        ("id", package.to_lowercase().as_str().into()),
        ("name", name.into()),
        ("category", category.into()),
        ("desc", about.into()),
        ("backend", backend.into()),
        ("pkg", package.into()),
        ("cmd", command.as_str().into()),
        ("glyph", glyph.into()),
        ("color", color.into()),
    ])
}

fn flathub_results(printed: &str) -> Vec<Json> {
    let entry = |line: &str| {
        let parts: Vec<&str> = line.split('\t').map(str::trim).collect();
        let app = parts.get(1).filter(|app| !app.is_empty())?;
        Some(result("Flathub", "flatpak", parts[0], app, parts.get(2).unwrap_or(&"Flathub application")))
    };
    printed.lines().take(15).filter_map(entry).collect()
}

/// Pacman prints two lines for each package: "extra/name 1.0 [installed]", and what it is.
fn arch_results(printed: &str) -> Vec<Json> {
    let lines: Vec<&str> = printed.lines().collect();
    let entry = |pair: &[&str]| {
        let name = pair[0].split_once('/')?.1.split_whitespace().next()?;
        Some(result("Arch Repo", "pacman", name, name, pair.get(1).map_or("", |about| about.trim())))
    };
    lines.chunks(2).take(15).filter_map(entry).collect()
}

/// Everything "Update All" runs, one after the other
pub fn update_steps() -> Vec<(&'static str, &'static [&'static str])> {
    let mut steps: Vec<(&str, &[&str])> = Vec::new();
    if Path::new(UPDATER).exists() {
        steps.push(("AshlarOS", &["sudo", UPDATER, "os"]));
        steps.push(("system packages, Brave and games", &["sudo", UPDATER, "apply"]));
    }
    if there_is("flatpak") {
        steps.push(("Flathub apps", &["flatpak", "update", "--user", "-y"]));
    }
    steps.push(("AI apps", &["/usr/local/bin/ashlar-ai", "update"]));
    steps.push(("your own apps", &["/usr/local/bin/ashlar-webapp", "update"]));
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The catalog that new tablets get, next to this code in the repository as on a tablet
    fn shipped_catalog() -> Vec<Json> {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../../home/ashlar/.config/ashlar/store-catalog.json");
        Json::parse(&fs::read_to_string(file).unwrap()).unwrap().list().to_vec()
    }

    #[test]
    fn every_entry_has_a_recipe_and_starts_it() {
        let catalog = shipped_catalog();
        let ids: HashSet<&str> = catalog.iter().map(|item| item.text("id")).collect();
        assert_eq!(ids.len(), catalog.len());
        let of = |kind| catalog.iter().filter(move |item| item.text("backend") == kind);
        let packages = |kind| of(kind).map(|item| item.text("pkg")).collect::<HashSet<_>>();
        assert_eq!(packages("ai"), ai_apps::all().into_iter().collect());
        for item in of("ai") {
            let app = item.text("pkg");
            let command = ai_apps::command_of(app);
            let in_terminal = !ai_apps::has_window(app);
            assert_eq!(item.text("cmd"), if in_terminal { format!("ashlar-terminal -e ashlar-ai run {app}") } else { command });
        }
        assert_eq!(packages("web"), web_apps::APPS.iter().map(|app| app.id).collect());
        for (item, app) in of("web").filter_map(|item| Some((item, web_apps::app(item.text("pkg")).ok()?))) {
            assert_eq!(item.text("cmd"), format!("ashlar-webapp run {}", app.id));
            assert_eq!(item.text("icon_name"), app.icon());
        }
    }

    #[test]
    fn own_apps_can_all_be_removed() {
        let own = Json::parse(OWN_APPS).unwrap();
        let ids: HashSet<&str> = own.list().iter().filter(|item| backend(item) == "builtin").map(|item| item.text("pkg")).collect();
        assert_eq!(ids, REMOVABLE.iter().map(|(app, ..)| *app).collect());
        assert_eq!(Json::parse(FEW_APPS).unwrap().list().len(), 5);
    }

    #[test]
    fn old_entries_are_corrected() {
        let item = |id: &str, package: &str| {
            let command = format!("flatpak run {package}");
            object([("id", id.into()), ("pkg", package.into()), ("cmd", command.as_str().into()), ("icon_name", package.into())])
        };
        let moved = corrected(item("a", "hu.kramo.Cartridges")).unwrap();
        assert_eq!(["pkg", "cmd", "icon_name"].map(|key| moved.text(key)), ["page.kramo.Cartridges", "flatpak run page.kramo.Cartridges", "page.kramo.Cartridges"]);
        let office = corrected(item("b", "org.onlyoffice.desktopeditors")).unwrap();
        assert_eq!(office.text("cmd"), "flatpak run org.onlyoffice.desktopeditors --system-title-bar");
        let mut arch = item("qdirstat", "qdirstat");
        arch.set("backend", "pacman".into());
        let arch = corrected(arch).unwrap();
        assert_eq!((backend(&arch), arch.text("pkg")), ("flatpak", "io.github.shundhammer.qdirstat"));
        assert_eq!(arch.text("cmd"), "flatpak run io.github.shundhammer.qdirstat");
        assert!(corrected(item("c", "com.beeper.Beeper")).is_none() && corrected("text".into()).is_none());
        let mut cursor = item("cursor", "cursor");
        cursor.set("name", "Cursor".into());
        let cursor = corrected(cursor).unwrap();
        assert_eq!(cursor.text("name"), "Grok Build (Cursor)");
        let added = list(ADDED);
        assert_eq!(added.iter().map(|app| app.text("id")).collect::<Vec<_>>(), ["grok-bot", "vacuumtube", "pipeline"]);
        assert!(added[1].text("cmd").contains("--ozone-platform=wayland"));
        assert!(added[1].text("cmd").contains("--wayland-text-input-version=3"));
    }

    #[test]
    fn flathub_apps_with_extra_words_start_the_same_everywhere() {
        let place = recipes::Workplace::new(&std::env::temp_dir()).unwrap();
        let (exports, launchers) = (place.0.join("exports"), place.0.join("launchers"));
        let app = |package: &str, words: &str| {
            let shipped = "[Desktop Entry]\nName=X\nExec=shipped @@u %U @@\n[Desktop Action new]\nExec=shipped --new\n";
            recipes::write(&exports.join(format!("{package}.desktop")), shipped).unwrap();
            let command = format!("flatpak run {package}{words}");
            object([("backend", "flatpak".into()), ("pkg", package.into()), ("cmd", command.as_str().into())])
        };
        let catalog = [app("org.x.Vpn", " -platform wayland"), app("org.x.Plain", ""), app("org.x.Own", " --flag")];
        let mine = "[Desktop Entry]\nExec=mine\n";
        recipes::write(&launchers.join("org.x.Own.desktop"), mine).unwrap();
        let sync = || write_launchers(&catalog, &exports, &launchers).unwrap();
        let read = |name: &str| fs::read_to_string(launchers.join(name)).ok();
        sync();
        sync();
        let made = "[Desktop Entry]\nX-Ashlar-Store=true\nName=X\nExec=flatpak run org.x.Vpn -platform wayland @@u %U @@\n\
                    [Desktop Action new]\nExec=shipped --new\n";
        assert_eq!(read("org.x.Vpn.desktop").as_deref(), Some(made));
        assert_eq!(read("org.x.Plain.desktop"), None);
        fs::remove_file(exports.join("org.x.Vpn.desktop")).unwrap(); // the app was removed
        sync();
        assert_eq!((read("org.x.Vpn.desktop"), read("org.x.Own.desktop").as_deref()), (None, Some(mine)));
        for (shipped, wanted) in [("a %F", "Exec=b %F\n"), ("a", "Exec=b\n"), ("a --x @@ %f @@", "Exec=b @@ %f @@\n")] {
            assert!(with_command(&format!("[Desktop Entry]\nExec={shipped}"), "b").ends_with(wanted), "{shipped}");
        }
    }

    #[test]
    fn tells_what_an_installer_does_and_why_it_failed() {
        for (line, wanted) in [
            (" steam-1.0 downloading...", Some("Downloading…")),
            ("(3/9) installing foo", Some("Installing…")),
            ("Installing 2/3… 45%", Some("Installing…")),
            ("==> Unpacking...", Some("Installing…")),
            ("(1/2) upgrading foo", Some("Installing…")),
            ("the installed size", None),
            ("checking keys", None),
        ] {
            assert_eq!(phase_of(line), wanted, "{line}");
        }
        for (printed, wanted) in [
            ("curl: (6) Could not resolve host: x.y\nashlar-ai: curl did not finish", "Check the internet connection, then try again."),
            (":: removing a breaks dependency 'a' required by b-c\nrequired by a2", "Another app needs it: a2, b-c."),
            ("x\nerror: not enough free disk space\n", "There isn't enough free space."),
            ("one\nashlar-ai: unknown app: x\n\n", "unknown app: x"),
            ("", "The installer stopped without saying why."),
        ] {
            assert_eq!(reason(&printed.lines().map(String::from).collect::<Vec<_>>()), wanted);
        }
    }

    #[test]
    fn only_the_tile_of_the_removed_app_goes() {
        let entry = |id: &str, command: &str, backend: &str| object([("id", id.into()), ("cmd", command.into()), ("backend", backend.into())]);
        let app = entry("vlc", "vlc", "pacman");
        assert!(is_tile_of(&entry("vlc", "vlc", ""), &app));
        assert!(!is_tile_of(&entry("vlc", "vlc ~/my-film.mkv", ""), &app));
        assert!(!is_tile_of(&entry("other", "vlc", ""), &app));
        assert!(!is_tile_of(&entry("brave", "x", ""), &entry("brave", "x", "builtin")));
    }

    #[test]
    fn picks_the_right_program() {
        let item = |backend: &str, package: &str| object([("backend", backend.into()), ("pkg", package.into())]);
        let words = |backend, package, action| command_for(&item(backend, package), action).join(" ");
        use Action::{Install, Remove};
        assert_eq!(words("", "steam lib32-mesa", Install), "sudo /usr/local/sbin/ashlar-updater install steam lib32-mesa");
        assert_eq!(words("pacman", "steam lib32-mesa", Remove), "sudo pacman -Rns --noconfirm steam");
        assert_eq!(words("flatpak", "a.B", Install), "flatpak install --user -y flathub a.B");
        assert_eq!(words("flatpak", "a.B", Remove), "flatpak uninstall --user -y a.B");
        assert_eq!(words("builtin", "brave", Remove), "/usr/local/bin/ashlar-store --own remove brave");
    }

    #[test]
    fn reads_search_results() {
        let found = flathub_results("VLC\torg.videolan.VLC\tPlayer\nbroken\nX\ta.X\n");
        assert_eq!(found.iter().map(|item| (item.text("id"), item.text("desc"))).collect::<Vec<_>>(), [("org.videolan.vlc", "Player"), ("a.x", "Flathub application")]);
        let found = arch_results("extra/vlc 3.0-1 [installed]\n    Media player\ncore/x 1\n    About");
        assert_eq!(found.iter().map(|item| (item.text("pkg"), item.text("desc"))).collect::<Vec<_>>(), [("vlc", "Media player"), ("x", "About")]);
    }
}
