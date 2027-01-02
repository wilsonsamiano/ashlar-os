//! The tiles of Home: reading and saving them, and where each of them goes

use crate::accounts::{Apps, Person};
use crate::apps::{App, installed_apps, launchable};
use crate::home;
use crate::json::{Json, object};
use std::fs;
use std::io::Result;

/// A tile of size 1 by 1, and the space between tiles
pub const UNIT: i32 = 74;
pub const GAP: i32 = 8;

const DEFAULT_TILES: &str = r##"[
{"id":"desktop","title":"Desktop","glyph":"◫","icon":"/usr/share/ashlar/icons/app-desktop.svg","color":"#0078d7","cmd":"/usr/local/bin/ashlar-desktop enter"},
{"id":"brave","title":"Brave","glyph":"🌐","icon_name":"brave","color":"#da532c","cmd":"/usr/local/bin/ashlar-desktop enter /usr/local/bin/ashlar-browser"},
{"id":"youtube","title":"YouTube","glyph":"▶","icon_name":"youtube","color":"#b91d47","cmd":"/usr/local/bin/ashlar-desktop enter /usr/local/bin/ashlar-browser --app=https://www.youtube.com"},
{"id":"airborne","title":"Airborne","glyph":"🎙","icon":"/usr/share/ashlar/icons/app-airborne.svg","color":"#603cba","cmd":"/usr/local/bin/airborne-voice open"},
{"id":"brightguard","title":"Brightguard","glyph":"⚔","icon":"/usr/share/ashlar/icons/brightguard-icon.png","color":"#008299","cmd":"/usr/local/bin/ashlar-games launch brightguard"},
{"id":"emberos","title":"Ember OS","glyph":"🎮","icon":"/usr/share/ashlar/icons/app-ember.svg","color":"#d24726","cmd":"/usr/local/bin/ashlar-games launch ember"},
{"id":"files","title":"Files","glyph":"📁","icon":"/usr/share/ashlar/icons/app-files.svg","color":"#2d89ef","cmd":"/usr/local/bin/ashlar-desktop enter ashlar-files"},
{"id":"terminal","title":"Terminal","glyph":"❯_","icon":"/usr/share/ashlar/icons/app-terminal.svg","color":"#24303c","cmd":"/usr/local/bin/ashlar-desktop enter ashlar-terminal"},
{"id":"settings","title":"Settings","glyph":"⚙","icon":"/usr/share/ashlar/icons/app-settings.svg","color":"#5133ab","cmd":"/usr/local/bin/ashlar-settings"},
{"id":"blackout","title":"Screen Off","glyph":"🌙","icon":"/usr/share/ashlar/icons/app-blackout.svg","color":"#094ab2","cmd":"/usr/local/bin/ashlar-blackout"}
]"##;

/// The tiles as they are in the file, with everything in them, because the App Store writes them too
pub fn load(removed_apps: &[String]) -> Vec<Json> {
    let read = |text: &str| Json::parse(text).map(|tiles| tiles.list().to_vec()).unwrap_or_default();
    let mut tiles = read(&fs::read_to_string(home(".config/ashlar/tiles.json")).unwrap_or_default());
    if tiles.is_empty() {
        tiles = read(DEFAULT_TILES);
    }
    tiles.retain(|tile| matches!(tile, Json::Object(_)) && launchable(tile.text("cmd"), removed_apps));
    // Who has only a few approved apps finds all of them here, also those that were approved just now.
    if Person::me().rules.apps == Apps::Chosen {
        for app in installed_apps() {
            if find(&tiles, &app).is_none() {
                tiles.push(tile_of(&app, &app.icon));
            }
        }
    }
    tiles
}

/// Writes a new file and puts it in place of the old one, so that there is never half a file.
pub fn save(tiles: &[Json]) -> Result<()> {
    let file = home(".config/ashlar/tiles.json");
    let new = file.with_extension("json.new");
    fs::create_dir_all(home(".config/ashlar"))?;
    fs::write(&new, Json::List(tiles.to_vec()).pretty())?;
    fs::rename(new, file)
}

const PIN_COLORS: [&str; 8] =
    ["#4d7ca8", "#437a85", "#4c7f55", "#96566a", "#a56b54", "#75659c", "#5f86a8", "#665c94"];

/// The tile of an app. It keeps its color, whoever pins it.
pub fn tile_of(app: &App, icon: &str) -> Json {
    let color = app.id.bytes().fold(7_usize, |sum, byte| sum.wrapping_mul(31).wrapping_add(byte.into()));
    object([
        ("id", app.id.as_str().into()),
        ("title", app.title.chars().take(16).collect::<String>().as_str().into()),
        ("glyph", app.title.chars().take(1).collect::<String>().to_uppercase().as_str().into()),
        ("color", PIN_COLORS[color % PIN_COLORS.len()].into()),
        ("cmd", app.command.as_str().into()),
        (if icon.starts_with('/') { "icon" } else { "icon_name" }, icon.into()),
    ])
}

/// Where this app is on Home. Its tile may have been there from the start, with a name of its own.
pub fn find(tiles: &[Json], app: &App) -> Option<usize> {
    let started = |command: &str| {
        let command = command.strip_prefix("/usr/local/bin/ashlar-desktop enter ").unwrap_or(command);
        command.strip_prefix("/usr/local/bin/").unwrap_or(command).to_string()
    };
    tiles.iter().position(|tile| tile.text("id") == app.id || started(tile.text("cmd")) == started(&app.command))
}

/// Puts an app on Home, or takes it off.
pub fn turn(app: &App, icon: &str) -> Result<()> {
    // Also those that are hidden, as their app was removed, or they would be lost
    let mut tiles = load(&[]);
    match find(&tiles, app) {
        Some(at) => drop(tiles.remove(at)),
        None => tiles.push(tile_of(app, icon)),
    }
    save(&tiles)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub name: &'static str,
    pub columns: usize,
    pub rows: usize,
    pub icon: i32,
}

const SIZES: [Size; 5] = [
    Size { name: "small", columns: 1, rows: 1, icon: 32 },
    Size { name: "medium", columns: 2, rows: 2, icon: 52 },
    Size { name: "wide", columns: 4, rows: 2, icon: 58 },
    Size { name: "tall", columns: 3, rows: 4, icon: 68 },
    Size { name: "large", columns: 4, rows: 4, icon: 82 },
];

fn size_number(tile: &Json) -> usize {
    let name = tile.text("size").to_lowercase();
    SIZES.iter().position(|size| size.name == name).unwrap_or(1)
}

pub fn size(tile: &Json) -> Size {
    SIZES[size_number(tile)]
}

pub fn next_size(tile: &Json) -> Size {
    SIZES[(size_number(tile) + 1) % SIZES.len()]
}

/// Pixels that this many units take
pub fn length(units: usize) -> i32 {
    units as i32 * (UNIT + GAP) - GAP
}

/// How many columns fit on a screen of this width: 14 in landscape, and fewer in portrait
pub fn columns(screen_width: i32) -> usize {
    ((screen_width - 88 + GAP) / (UNIT + GAP)).clamp(4, 14) as usize
}

/// The column and row of each tile: the first place where it fits. And how many rows that takes.
pub fn arrange(sizes: &[Size], columns: usize) -> (Vec<(usize, usize)>, usize) {
    let mut taken: Vec<Vec<bool>> = Vec::new();
    let mut place = |size: &Size| {
        for row in 0.. {
            while taken.len() < row + size.rows {
                taken.push(vec![false; columns]);
            }
            let free = |column: &usize| {
                taken[row..row + size.rows].iter().all(|cells| cells[*column..column + size.columns].iter().all(|t| !t))
            };
            if let Some(column) = (0..=columns.saturating_sub(size.columns)).find(free) {
                for cells in &mut taken[row..row + size.rows] {
                    cells[column..column + size.columns].fill(true);
                }
                return (column, row);
            }
        }
        unreachable!("there is always another row")
    };
    let places = sizes.iter().map(&mut place).collect();
    let rows = taken.iter().rposition(|cells| cells.contains(&true)).map_or(1, |last| last + 1);
    (places, rows)
}

/// The size that is closest to this many pixels, for a finger that pulls the corner of a tile
pub fn nearest_size(width: f64, height: f64) -> Size {
    let off = |size: &Size| (f64::from(length(size.columns)) - width).abs() + (f64::from(length(size.rows)) - height).abs();
    SIZES.into_iter().min_by(|a, b| off(a).total_cmp(&off(b))).unwrap_or(SIZES[1])
}

/// Where in the order the tile `i` has to be, so that it lands as close as it can to this column and row
pub fn best_place(sizes: &[Size], i: usize, columns: usize, (column, row): (f64, f64)) -> usize {
    let mut others = sizes.to_vec();
    let own = others.remove(i);
    let off = |place: usize| {
        let mut order = others.clone();
        order.insert(place, own);
        // What comes later in the order does not change where this one is.
        let (x, y) = arrange(&order[..=place], columns).0[place];
        (x as f64 - column).powi(2) + (y as f64 - row).powi(2)
    };
    let places = (0..sizes.len()).map(|place| (off(place), place.abs_diff(i), place));
    places.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))).map_or(i, |(.., place)| place)
}

/// What belongs together on Home, in this order: the internet, AI, work and media, games, and the tablet itself
fn group(tile: &Json, apps: &[App]) -> usize {
    const AI: [&str; 11] = [
        "airborne", "claude", "chatgpt", "gemini", "grok", "codex", "antigravity", "cursor", "ashlar-ai", "opencode", "artcraft",
    ];
    const GAMES: [&str; 5] = ["ashlar-games", "ashlar-play", "steam", "hex-isle", "aetherwake"];
    const TABLET: [&str; 11] =
        ["ashlar-store", "ashlar-settings", "ashlar-blackout", "ashlar-link", "ashlar-terminal", "foot", "ashlar-files", "thunar", "gparted", "alacritty", "localsend"];
    let (id, command) = (tile.text("id").to_lowercase(), tile.text("cmd").to_lowercase());
    let has = |names: &[&str]| names.iter().any(|name| id.contains(name) || command.contains(name));
    if id == "desktop" {
        return 0; // stays at the top
    }
    if has(&AI) {
        return 2;
    }
    if has(&GAMES) {
        return 4;
    }
    if has(&TABLET) {
        return 5;
    }
    let title = tile.text("title");
    let same_name = |app: &App| !title.is_empty() && app.title.starts_with(title);
    let app = apps.iter().find(|app| app.id == id || app.command.to_lowercase() == command);
    let app = app.or_else(|| apps.iter().find(|app| same_name(app)));
    let kinds: Vec<&str> = app.map_or(vec![], |app| app.categories.split(';').collect());
    let is = |names: &[&str]| kinds.iter().any(|kind| names.contains(kind));
    if is(&["Game"]) {
        4
    } else if is(&["Office", "AudioVideo", "Audio", "Video", "Graphics", "Education", "TextEditor"]) {
        3
    } else if is(&["Network", "WebBrowser", "Email", "InstantMessaging"]) || command.contains("--app") || has(&["browser"]) {
        1
    } else if is(&["System", "Settings", "Utility", "TerminalEmulator", "Monitor"]) {
        5
    } else {
        3
    }
}

/// Puts what belongs together side by side, big tiles first, so that the small ones fill the gaps. The tiles keep
/// their sizes. The answer is where each one was before.
pub fn organized(tiles: &[Json], apps: &[App]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..tiles.len()).collect();
    order.sort_by_cached_key(|&i| {
        let size = size(&tiles[i]);
        (group(&tiles[i], apps), std::cmp::Reverse(size.columns * size.rows), tiles[i].text("title").to_lowercase())
    });
    order
}

/// How far a tile gets towards its place in this time. It is quick at first, and can change its mind on the way.
pub fn follow(at: f64, goal: f64, ms: f64) -> f64 {
    let next = goal + (at - goal) * (-ms / 70.0).exp();
    if (next - goal).abs() < 0.5 { goal } else { next }
}

/// How many pixels to scroll in a second while a tile is held this far from the top of a page this high
pub fn scroll_speed(y: f64, height: f64) -> f64 {
    const EDGE: f64 = 80.0;
    let near = |distance: f64| ((EDGE - distance) / EDGE).clamp(0.0, 1.0);
    (near(height - y) - near(y)) * 900.0
}

const GLIDE_MS: f64 = 380.0;

/// Where a tile is while the tiles glide in from the right, one pair of columns after the other: from 0 to
/// 1, at its place. `ms` is the time since Home opened.
pub fn glide(ms: f64, column: usize) -> f64 {
    ease((ms - 35.0 * (column / 2).min(5) as f64) / GLIDE_MS)
}

/// Whether all tiles have arrived
pub fn glided(ms: f64) -> bool {
    ms >= GLIDE_MS + 5.0 * 35.0
}

/// The curve that all of the shell moves along, cubic-bezier(0.1, 0.9, 0.2, 1) in CSS
fn ease(time: f64) -> f64 {
    if time <= 0.0 || time >= 1.0 {
        return time.clamp(0.0, 1.0);
    }
    let bezier = |s: f64, a: f64, b: f64| 3.0 * (1.0 - s) * (1.0 - s) * s * a + 3.0 * (1.0 - s) * s * s * b + s * s * s;
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..20 {
        let middle = (low + high) / 2.0;
        if bezier(middle, 0.1, 0.2) < time { low = middle } else { high = middle }
    }
    bezier(low, 0.9, 1.0)
}

const DESKTOP: &str = "/usr/local/bin/ashlar-desktop";

/// An app that is started from Home opens on the desktop, with the taskbar.
pub fn with_taskbar(command: &str) -> String {
    // Tiles from before the taskbar stayed on
    if let Some(app) = command.strip_prefix(DESKTOP).and_then(|rest| rest.strip_prefix(" tile ")) {
        return format!("{DESKTOP} enter {app}");
    }
    let program = command.split_whitespace().next().and_then(|word| word.rsplit('/').next()).unwrap_or("");
    // Old tiles saved --portrait, which locked rotation and gestures; let them follow the screen.
    if program == "ashlar-games" {
        return command.strip_suffix(" --portrait").unwrap_or(command).to_string();
    }
    // These are full-screen, or not an app.
    let without = ["", "ashlar-desktop", "ashlar-games", "ashlar-blackout", "ashlar-lock", "ashlar-rail"];
    if without.contains(&program) { command.to_string() } else { format!("{DESKTOP} enter; {command}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_tiles_are_valid() {
        let tiles = Json::parse(DEFAULT_TILES).unwrap();
        assert_eq!(tiles.list().len(), 10);
        assert!(tiles.list().iter().all(|tile| !tile.text("cmd").is_empty() && !tile.text("title").is_empty()));
    }

    #[test]
    fn tiles_fill_the_first_gap() {
        let [small, medium, wide, tall, large] = SIZES;
        assert_eq!(arrange(&[tall, wide, small, small, medium], 7), (vec![(0, 0), (3, 0), (3, 2), (4, 2), (5, 2)], 4));
        assert_eq!(arrange(&[large, large], 4), (vec![(0, 0), (0, 4)], 8));
        assert_eq!(arrange(&[], 14), (vec![], 1));
        assert_eq!([columns(1280), columns(853), columns(200)], [14, 9, 4]);
    }

    #[test]
    fn a_tile_goes_where_the_finger_is() {
        let [small, medium, wide, ..] = SIZES;
        // Four medium ones in a row of eight: the first is dragged onto the third.
        assert_eq!(best_place(&[medium; 4], 0, 8, (4.1, 0.2)), 2);
        assert_eq!(best_place(&[medium; 4], 3, 8, (0.0, 0.0)), 0);
        assert_eq!(best_place(&[medium; 4], 1, 8, (2.3, 0.3)), 1); // hardly moved
        assert_eq!(best_place(&[medium; 4], 0, 4, (1.8, 9.0)), 3); // far below: to the end
        assert_eq!(best_place(&[small], 0, 4, (3.0, 3.0)), 0);
        // One that has grown stays close to where it was.
        let sizes = [medium, medium, medium, medium, wide, medium];
        let place = best_place(&sizes, 4, 8, (0.0, 2.0));
        assert_eq!(place, 4);
        assert_eq!(nearest_size(80.0, 70.0).name, "small");
        assert_eq!(nearest_size(300.0, 160.0).name, "wide");
        assert_eq!(nearest_size(900.0, 900.0).name, "large");
    }

    #[test]
    fn organizing_groups_the_tiles_and_loses_none() {
        let tiles = Json::parse(DEFAULT_TILES).unwrap().list().to_vec();
        let order = organized(&tiles, &[]);
        let ids: Vec<_> = order.iter().map(|&i| tiles[i].text("id")).collect();
        assert_eq!(ids, ["desktop", "brave", "youtube", "airborne", "brightguard", "emberos", "files", "blackout", "settings", "terminal"]);
        let sorted: Vec<_> = order.iter().map(|&i| tiles[i].clone()).collect();
        assert_eq!(organized(&sorted, &[]), (0..10).collect::<Vec<_>>()); // a second time changes nothing
    }

    #[test]
    fn tiles_follow_and_the_page_scrolls_at_its_ends() {
        let mut at = 0.0;
        for _ in 0..60 {
            at = follow(at, 200.0, 16.0);
        }
        assert_eq!(at, 200.0);
        assert!(scroll_speed(5.0, 600.0) < -800.0 && scroll_speed(300.0, 600.0) == 0.0 && scroll_speed(640.0, 600.0) == 900.0);
    }

    #[test]
    fn tiles_glide_to_their_places() {
        assert_eq!((glide(0.0, 0), glide(170.0, 13)), (0.0, 0.0)); // the last columns wait longer
        assert!((glide(95.0, 0) - 0.8629).abs() < 0.03, "{}", glide(95.0, 0));
        assert!(glided(555.0) && glide(555.0, 13) == 1.0 && !glided(554.0));
        assert!((0..555).all(|ms| glide(f64::from(ms), 4) <= glide(f64::from(ms + 1), 4)));
    }

    #[test]
    fn sizes_go_round() {
        let mut tile = Json::parse(r#"{"size":"Large"}"#).unwrap();
        assert_eq!((size(&tile).name, next_size(&tile).name), ("large", "small"));
        tile.set("size", "?".into());
        assert_eq!((size(&tile).name, length(size(&tile).columns)), ("medium", 156));
    }

    #[test]
    fn apps_bring_the_taskbar_back() {
        for (command, wanted) in [
            ("steam", "/usr/local/bin/ashlar-desktop enter; steam"),
            ("/usr/local/bin/ashlar-desktop tile foot", "/usr/local/bin/ashlar-desktop enter foot"),
            ("/usr/local/bin/ashlar-games launch ember", "/usr/local/bin/ashlar-games launch ember"),
            ("/usr/local/bin/ashlar-games launch ember --portrait", "/usr/local/bin/ashlar-games launch ember"),
            ("/usr/local/bin/ashlar-games launch brightguard --portrait", "/usr/local/bin/ashlar-games launch brightguard"),
            ("", ""),
        ] {
            assert_eq!(with_taskbar(command), wanted);
        }
    }

    #[test]
    fn finds_the_tile_of_an_app() {
        let app = |id: &str, command: &str| App { id: id.into(), title: "Files".into(), icon: String::new(), command: command.into(), window_class: String::new(), categories: String::new() };
        let tiles = Json::parse(DEFAULT_TILES).unwrap().list().to_vec();
        assert_eq!(find(&tiles, &app("ashlar-files", "ashlar-files")).map(|at| tiles[at].text("id")), Some("files"));
        assert_eq!(find(&tiles, &app("gimp", "gimp")), None);
        let made = tile_of(&app("gimp", "gimp"), "gimp");
        assert_eq!((made.text("icon_name"), made.text("glyph"), find(&[made.clone()], &app("gimp", "x"))), ("gimp", "F", Some(0)));
    }
}
