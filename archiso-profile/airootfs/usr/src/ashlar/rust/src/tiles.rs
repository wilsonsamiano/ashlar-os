//! The tiles of Home: reading and saving them, and where each of them goes

use crate::apps::launchable;
use crate::home;
use crate::json::Json;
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
{"id":"files","title":"Files","glyph":"📁","icon_name":"org.xfce.thunar","color":"#2d89ef","cmd":"/usr/local/bin/ashlar-desktop enter thunar"},
{"id":"terminal","title":"Terminal","glyph":"❯_","icon_name":"foot","color":"#1d1d1d","cmd":"/usr/local/bin/ashlar-desktop enter foot"},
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

/// Opening Home closes the taskbar, so an app that is started from Home brings it back.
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
}
