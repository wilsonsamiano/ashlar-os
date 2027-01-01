//! The color themes: their colors, and the style sheets made from them for the shell and for all GTK apps.

use std::collections::HashMap;

/// The height of every title bar, and the side of its square buttons
const BAR: i32 = 30;

/// The first line of our settings for mako. A file without it is the user's own.
pub const MESSAGES_MARK: &str = "# Written by ashlar-theme for the short messages";
const SHELL: &str = include_str!("theme/shell.css");
const CONTROLS: &str = include_str!("theme/controls.css");
/// The menus of GTK 4. Only what is in them gets a color: around it is the room for its shadow, which looked like a thick border.
const MENUS4: &str = include_str!("theme/menus.css");
/// GTK 3 draws the menu itself, without a shadow of its own. Nothing blurs what is behind it, so it is solid.
const MENUS3: &str = "popover > contents, menu, .menu { background-color: @view@; background-image: none; color: @fg@; border: 1px solid @edge@; border-radius: 8px; }\n";
const GTK4: &str = include_str!("theme/gtk4.css");
const GTK3: &str = include_str!("theme/gtk3.css");
const BUTTONS: &str = include_str!("theme/buttons.css");

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub start_bg: String,
    pub accent: String,
    /// The two halves of the glass, from top to bottom
    glass: [String; 4],
    trim: String,
    /// The title bars that Wayfire draws
    frame: String,
    /// What the user chose in Settings: 0 is clear glass, 1 is frosted glass that hides almost everything behind it.
    frost: f64,
    /// How solid the windows of AshlarOS are: 1 hides everything behind them.
    windows: f64,
}

/// Until the user chooses
pub const FROST: f64 = 0.35;
/// Solid enough to read on, and clear enough to see that it is glass. In percent, as the user sees it.
pub const WINDOWS: std::ops::RangeInclusive<f64> = 30.0..=100.0;
pub const USUAL_WINDOWS: f64 = 80.0;
/// In settings.json
pub const SAVED_WINDOWS: &str = "windows_solid";

/// How solid the windows are, in percent. Before all of them were glass, only the terminal had such a number.
pub fn windows_solid(settings: &crate::json::Json) -> f64 {
    let saved = settings.number(SAVED_WINDOWS).or_else(|| settings.number("terminal_solid"));
    saved.unwrap_or(USUAL_WINDOWS).clamp(*WINDOWS.start(), *WINDOWS.end())
}

/// What the slider in Settings has saved (`glass`, 0 to 100), from 0 to 1
pub fn frost(settings: &crate::json::Json) -> f64 {
    settings.number("glass").map_or(FROST, |glass| (glass / 100.0).clamp(0.0, 1.0))
}

const THEMES: [(&str, [&str; 9]); 6] = [
    ("crystal", ["Crystal Blue", "#0d1c26", "#3f7fbd", "rgba(212, 229, 241, 0.54)", "rgba(98, 132, 162, 0.48)", "rgba(31, 50, 69, 0.60)", "rgba(58, 90, 118, 0.54)", "rgba(205, 227, 238, 0.80)", "#2c5578"]),
    ("obsidian", ["Midnight Obsidian", "#161a23", "#5c93b0", "rgba(159, 169, 181, 0.44)", "rgba(51, 58, 68, 0.50)", "rgba(14, 17, 22, 0.64)", "rgba(32, 38, 47, 0.58)", "rgba(180, 195, 209, 0.70)", "#1b2836"]),
    ("emerald", ["Dark Emerald", "#0f2424", "#349080", "rgba(177, 219, 212, 0.52)", "rgba(63, 113, 108, 0.48)", "rgba(20, 44, 43, 0.60)", "rgba(37, 75, 72, 0.54)", "rgba(181, 223, 217, 0.78)", "#1a504a"]),
    ("amethyst", ["Royal Amethyst", "#342550", "#8066bd", "rgba(220, 205, 238, 0.52)", "rgba(115, 94, 150, 0.48)", "rgba(44, 32, 66, 0.60)", "rgba(74, 57, 104, 0.54)", "rgba(222, 208, 239, 0.76)", "#46307a"]),
    ("ruby", ["Ruby Sunset", "#3a1721", "#bb5469", "rgba(238, 203, 213, 0.52)", "rgba(138, 76, 94, 0.48)", "rgba(54, 25, 33, 0.60)", "rgba(93, 47, 61, 0.54)", "rgba(240, 209, 218, 0.76)", "#66273a"]),
    ("slate", ["Slate Frost", "#252b34", "#647d9b", "rgba(225, 232, 239, 0.50)", "rgba(110, 118, 128, 0.48)", "rgba(43, 49, 57, 0.58)", "rgba(71, 79, 89, 0.54)", "rgba(228, 236, 243, 0.78)", "#3c4a5c"]),
];

pub fn themes() -> Vec<Theme> {
    let theme = |(id, [name, start_bg, accent, a, b, c, d, trim, frame]): (&str, [&str; 9])| Theme {
        id: id.into(),
        name: name.into(),
        start_bg: start_bg.into(),
        accent: accent.into(),
        glass: [a, b, c, d].map(Into::into),
        trim: trim.into(),
        frame: frame.into(),
        frost: FROST,
        windows: USUAL_WINDOWS / 100.0,
    };
    THEMES.into_iter().map(theme).collect()
}

/// The theme with this name, or the blue one that the wallpaper was made for
pub fn named(id: &str) -> Theme {
    let mut all = themes();
    let at = all.iter().position(|theme| theme.id == id).unwrap_or(0);
    all.swap_remove(at)
}

/// The same color, but never a loud one: this is as colorful as anything large gets.
pub fn quiet(color: &str) -> String {
    let (hue, light, saturation) = to_hls(parts(color));
    hex(to_rgb(hue, light, saturation.min(0.55)))
}

/// A theme made from one color, such as "#47857c". A loud one is made quiet.
pub fn custom(color: &str) -> Theme {
    let hex = color.trim().trim_start_matches('#').to_lowercase();
    let hex = if hex.len() == 6 && hex.bytes().all(|c| c.is_ascii_hexdigit()) { hex } else { "47857c".into() };
    let hex = quiet(&hex).trim_start_matches('#').to_string();
    let (hue, _, saturation) = to_hls(parts(&hex));
    let tone = |light: f64, times: f64| to_rgb(hue, light.clamp(0.04, 0.95), (saturation * times).clamp(0.0, 1.0)).map(|part| (part * 255.0) as u8);
    let glass = |light, times, alpha: f64| {
        let [r, g, b] = tone(light, times);
        format!("rgba({r}, {g}, {b}, {alpha:.2})")
    };
    let solid = |light, times| {
        let [r, g, b] = tone(light, times);
        format!("#{r:02x}{g:02x}{b:02x}")
    };
    Theme {
        id: "custom".into(),
        name: format!("Custom (#{})", hex.to_uppercase()),
        start_bg: solid(0.11, 0.92),
        accent: format!("#{hex}"),
        glass: [glass(0.84, 0.80, 0.54), glass(0.46, 0.85, 0.48), glass(0.16, 0.92, 0.62), glass(0.28, 0.88, 0.56)],
        trim: glass(0.84, 0.75, 0.80),
        frame: solid(0.26, 1.0),
        frost: FROST,
        windows: USUAL_WINDOWS / 100.0,
    }
}

/// The theme in the colors of the wallpaper. `color` is its `main_color`.
pub fn automatic(color: &str) -> Theme {
    Theme { id: "auto".into(), name: "From the background".into(), ..custom(color) }
}

/// The color that a picture is remembered by: the hue that most of its colorful parts have, as light as the other themes
pub fn main_color(picture: &crate::png::Picture) -> String {
    const HUES: usize = 36;
    let small = picture.smaller((picture.width / 120).max(1));
    // Hue, how colorful, and how much it counts
    let colors: Vec<(f64, f64, f64)> = small.pixels.chunks_exact(3).map(|pixel| {
        let color = [0, 1, 2].map(|part| f64::from(pixel[part]) / 255.0);
        let colorful = color.iter().copied().fold(0.0, f64::max) - color.iter().copied().fold(1.0, f64::min);
        (to_hls(color).0, colorful, colorful * colorful)
    }).collect();
    let mut hues = [0.0; HUES];
    for (hue, _, counts) in &colors {
        hues[(hue * HUES as f64) as usize % HUES] += counts;
    }
    let around = |at: usize| {
        let sum: f64 = [(34, 0.5), (35, 1.0), (0, 1.0), (1, 1.0), (2, 0.5)].iter().map(|(step, times)| hues[(at + step) % HUES] * times).sum();
        // Sand, wood, skin and evening light are in most pictures, and brown windows are nobody's wish.
        if (2..7).contains(&at) { sum * 0.5 } else { sum }
    };
    let most = (0..HUES).fold(0, |most, at| if around(at) > around(most) { at } else { most });
    let middle = (most as f64 + 0.5) / HUES as f64;
    let far = |hue: f64| (hue - middle + 0.5).rem_euclid(1.0) - 0.5;
    let near = || colors.iter().filter(|(hue, ..)| far(*hue).abs() < 2.5 / HUES as f64);
    let all: f64 = near().map(|(.., counts)| counts).sum();
    if all < colors.len() as f64 * 0.0004 {
        return named("slate").accent; // a picture without colors
    }
    let mut hue = (middle + near().map(|(hue, _, counts)| far(*hue) * counts).sum::<f64>() / all).rem_euclid(1.0);
    let mut saturation = (near().map(|(_, colorful, counts)| colorful * counts).sum::<f64>() / all * 1.1).clamp(0.28, 0.55);
    // Leaves in the sun are closer to yellow than anybody remembers them: as a theme that would be khaki.
    if (0.125..0.278).contains(&hue) {
        (hue, saturation) = (0.278 + (hue - 0.125) * 0.36, saturation.max(0.32));
    }
    // Blue looks darker than yellow, so the same number would not be the same light.
    let light = (20..80).map(|light| f64::from(light) / 100.0).find(|light| gray(to_rgb(hue, *light, saturation).map(|part| (part * 255.0) as u8)) >= 115);
    hex(to_rgb(hue, light.unwrap_or(0.5), saturation))
}

// ---- Colors

/// Red, green and blue of "#0078d7", from 0 to 1
fn parts(color: &str) -> [f64; 3] {
    bytes(color).map(|part| f64::from(part) / 255.0)
}

pub fn bytes(color: &str) -> [u8; 3] {
    let hex = color.trim_start_matches('#');
    [0, 2, 4].map(|at| hex.get(at..at + 2).and_then(|part| u8::from_str_radix(part, 16).ok()).unwrap_or(0))
}

fn to_hls([r, g, b]: [f64; 3]) -> (f64, f64, f64) {
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let (sum, range) = (most + least, most - least);
    let light = sum / 2.0;
    if range == 0.0 {
        return (0.0, light, 0.0);
    }
    let saturation = if light <= 0.5 { range / sum } else { range / (2.0 - most - least) };
    let far = |part: f64| (most - part) / range;
    let hue = if r == most {
        far(b) - far(g)
    } else if g == most {
        2.0 + far(r) - far(b)
    } else {
        4.0 + far(g) - far(r)
    };
    ((hue / 6.0).rem_euclid(1.0), light, saturation)
}

fn to_rgb(hue: f64, light: f64, saturation: f64) -> [f64; 3] {
    if saturation == 0.0 {
        return [light; 3];
    }
    let high = if light <= 0.5 { light * (1.0 + saturation) } else { light + saturation - light * saturation };
    let low = 2.0 * light - high;
    [hue + 1.0 / 3.0, hue, hue - 1.0 / 3.0].map(|hue| match hue.rem_euclid(1.0) {
        hue if hue < 1.0 / 6.0 => low + (high - low) * hue * 6.0,
        hue if hue < 0.5 => high,
        hue if hue < 2.0 / 3.0 => low + (high - low) * (2.0 / 3.0 - hue) * 6.0,
        _ => low,
    })
}

fn hex(color: [f64; 3]) -> String {
    let [r, g, b] = color.map(|part| (part * 255.0).round_ties_even() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The same hue, this light (0 to 1)
pub fn shade(color: &str, light: f64) -> String {
    let (hue, _, saturation) = to_hls(parts(color));
    hex(to_rgb(hue, light, saturation))
}

fn mixed(color: &str, other: &str, how_much: f64) -> String {
    let (a, b) = (bytes(color), bytes(other));
    let [r, g, b] = [0, 1, 2].map(|i| (f64::from(a[i]) * (1.0 - how_much) + f64::from(b[i]) * how_much).round_ties_even() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

// ---- Style sheets

type Words = HashMap<&'static str, String>;

/// The template with every @name@ replaced
fn fill(template: &str, words: &Words) -> String {
    let mut out = String::with_capacity(template.len() * 2);
    let mut rest = template;
    while let Some(start) = rest.find('@') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let word = after.find('@').and_then(|end| Some((words.get(&after[..end])?, end)));
        match word {
            Some((text, end)) => {
                out.push_str(text);
                rest = &after[end + 1..];
            }
            None => {
                out.push('@'); // such as @define-color
                rest = after;
            }
        }
    }
    out + rest
}

/// A button's face, with a mild step in the middle
fn face(colors: [&str; 4]) -> String {
    let [a, b, c, d] = colors;
    gradient([a, &mixed(b, c, 0.36), &mixed(c, b, 0.36), d], [48, 50])
}

fn gradient(colors: [&str; 4], middle: [u32; 2]) -> String {
    let [a, b, c, d] = colors;
    format!("linear-gradient(180deg, {a} 0%, {b} {}%, {c} {}%, {d} 100%)", middle[0], middle[1])
}

/// How solid a piece of glass is: this much when it is clear, and that much when it is frosted
pub fn solid(frost: f64, clear: f64, frosted: f64) -> f64 {
    ((clear + (frosted - clear) * frost.clamp(0.0, 1.0)) * 1000.0).round() / 1000.0
}

/// "rgba(1, 2, 3, 0.5)" with its last number times this
fn thinner(color: &str, times: f64) -> String {
    let parts = color.trim_end_matches(')').rsplit_once(',').and_then(|(start, alpha)| Some((start, alpha.trim().parse::<f64>().ok()?)));
    parts.map_or_else(|| color.into(), |(start, alpha)| format!("{start}, {:.3})", (alpha * times).min(0.96)))
}

/// Light that only the strip of clear glass around something catches, at two opposite corners, as if it came at 45 degrees:
/// how bright it is, and after how many pixels along the beam. It is soft, as hard streaks looked like striped tape on Home.
/// The same as in `deco-theme.cpp`.
const LIGHT: [(f64, f64); 4] = [(4.0, 0.10), (26.0, 0.80), (34.0, 0.80), (84.0, 0.0)];

/// One picture for each side of the strip, over the glass itself, which comes after them. `LIT` puts them in place.
pub fn lights() -> String {
    let beam = |angle: u32| {
        let stops = LIGHT.map(|(at, light)| format!("rgba(255,255,255,{light:.2}) {at}px")).join(", ");
        format!("linear-gradient({angle}deg, {stops})")
    };
    [beam(135), beam(135), beam(315), beam(315)].join(", ")
}

/// Top, left, bottom and right side of a strip of 4 pixels, and the glass inside of it
pub const LIT: &str = "background-size: 100% 4px, 4px 100%, 100% 4px, 4px 100%, cover; \
     background-position: 0 0, 0 0, 100% 100%, 100% 100%, center; background-repeat: no-repeat; \
     background-origin: border-box, border-box, border-box, border-box, padding-box; \
     background-clip: border-box, border-box, border-box, border-box, padding-box";

impl Theme {
    pub fn with_frost(self, frost: f64) -> Theme {
        Theme { frost, ..self }
    }

    /// The glass and the windows as they are in settings.json
    pub fn as_saved(self, settings: &crate::json::Json) -> Theme {
        Theme { windows: windows_solid(settings) / 100.0, ..self.with_frost(frost(settings)) }
    }

    fn solid(&self, clear: f64, frosted: f64) -> f64 {
        solid(self.frost, clear, frosted)
    }

    fn words(&self) -> Words {
        let [top_a, top_b, bot_a, bot_b] = self.glass.each_ref().map(|color| thinner(color, self.solid(0.40, 1.50)));
        let shade = |light| shade(&self.accent, light);
        HashMap::from([
            ("name", self.name.clone()),
            ("acc", self.accent.clone()),
            ("trim", self.trim.clone()),
            // The strip of glass around windows, menus and tiles: always clear, whatever the slider says, with a line of light
            // on both sides
            ("strip", "rgba(255,255,255,0.02)".into()),
            ("rim", "rgba(255,255,255,0.62)".into()),
            ("lights", lights()),
            ("lit", LIT.into()),
            ("side_light", lights().split_once("px), ").map(|(first, _)| format!("{first}px)")).unwrap_or_default()),
            ("under", format!("alpha({}, {})", shade(0.20), self.solid(0.10, 0.80))),
            ("top_a", top_a),
            ("top_b", top_b),
            ("bot_a", bot_a),
            ("bot_b", bot_b),
            ("bar", BAR.to_string()),
            ("bar_1", (BAR + 1).to_string()),
        ])
    }

    /// For the taskbar, Start, the side panels and the window switchers
    pub fn shell_css(&self) -> String {
        let shade = |light| shade(&self.accent, light);
        let mut words = self.words();
        let glass = ["top_a", "top_b", "bot_a", "bot_b"].map(|name| words[name].clone());
        let [key, key_hot, key_red] = self.button_faces();
        words.extend([
            ("key", key),
            ("key_hot", key_hot),
            ("key_red", key_red),
            ("glass", gradient(glass.each_ref().map(String::as_str), [47, 50])),
            ("dark", shade(0.22)),
            ("deep", shade(0.11)),
            ("glow", shade(0.72)),
            ("glow_hi", shade(0.88)),
            ("shade_acc_0_40", shade(0.40)),
            ("shade_acc_0_55", shade(0.55)),
            ("shade_acc_0_62", shade(0.62)),
            ("shade_acc_0_7", shade(0.7)),
            ("shade_acc_0_72", shade(0.72)),
        ]);
        // The frosted glass of the menus is made for this softness already. It keeps its marks until then.
        let (hue, _, saturation) = to_hls(parts(&self.accent));
        let frost = |light: f64, times: f64, alpha: f64| format!("alpha({}, {alpha})", hex(to_rgb(hue, light, saturation * times)));
        let frost = HashMap::from([
            ("frost", format!("linear-gradient(180deg, {} 0%, {} 100%)", frost(0.27, 0.85, self.solid(0.24, 0.84)), frost(0.12, 0.80, self.solid(0.44, 0.92)))),
            // The side rail is clearer than the menus: it has only icons with a word or two.
            ("clear", format!("linear-gradient(180deg, {} 0%, {} 100%)", frost(0.27, 0.85, self.solid(0.20, 0.72)), frost(0.12, 0.80, self.solid(0.32, 0.82)))),
            ("frost_text", "#eef1f3".into()),
        ]);
        fill(&soften(&fill(SHELL, &words)), &frost)
    }

    /// The colors of the on-screen keyboard, which it reads from colors.toml. The last two digits are how solid they are:
    /// it is of the same glass as the menus.
    pub fn keyboard(&self, day: bool) -> String {
        let (hue, _, saturation) = to_hls(parts(&self.accent));
        let tone = |light: f64, times: f64| hex(to_rgb(hue, light, saturation.min(0.55) * times * 1.2));
        let last = |clear, frosted| format!("{:02x}", (self.solid(clear, frosted) * 255.0) as u8);
        let (base, keys) = (last(0.26, 0.90), last(0.40, 0.96));
        // Night, day
        let colors = [
            ("background", (0.13, 0.45), (0.88, 0.45), ""),
            ("foreground", (0.93, 0.30), (0.16, 0.45), ""),
            ("keyboard", (0.13, 0.50), (0.84, 0.50), base.as_str()),
            ("strip", (0.40, 0.50), (0.97, 0.50), "38"),
            ("key_top", (0.36, 0.45), (0.98, 0.50), keys.as_str()),
            ("key_bottom", (0.27, 0.45), (0.92, 0.50), keys.as_str()),
            ("action_top", (0.25, 0.50), (0.80, 0.45), keys.as_str()),
            ("action_bottom", (0.19, 0.50), (0.74, 0.45), keys.as_str()),
            ("pressed_top", (0.52, 0.55), (0.72, 0.60), ""),
            ("pressed_bottom", (0.44, 0.55), (0.66, 0.60), ""),
            ("key_edge", (0.06, 0.50), (0.55, 0.40), "b0"),
            ("gloss", (0.95, 0.30), (1.00, 0.00), "38"),
            ("dark_foreground", (0.70, 0.35), (0.40, 0.35), ""),
            ("accent", (0.60, 0.85), (0.38, 1.00), ""),
        ];
        let line = |(name, night, bright, alpha): (&str, (f64, f64), (f64, f64), &str)| {
            let (light, times) = if day { bright } else { night };
            format!("{name} = \"{}{alpha}\"\n", tone(light, times))
        };
        format!("# Written by ashlar-theme for KeyboardPOP\n{}", colors.map(line).concat())
    }

    /// The settings of mako, which shows the short messages, in the same colors as the keyboard
    pub fn messages(&self, day: bool) -> String {
        let keyboard = self.keyboard(day);
        let color = |name: &str| keyboard.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(" = ")).unwrap_or("").trim_matches('"').to_string();
        format!(
            "{MESSAGES_MARK}\nfont=Adwaita Sans 11\nbackground-color={}\ntext-color={}\nborder-color={}\nprogress-color={}\nborder-size=1\nborder-radius=12\npadding=12\ndefault-timeout=3500\nmargin=18\n",
            color("keyboard"), color("foreground"), color("accent"), color("pressed_bottom")
        )
    }

    /// What the styles for GTK 3 and GTK 4 share, so that every window looks the same
    fn window_words(&self, day: bool) -> Words {
        let shade = |light| shade(&self.accent, light);
        let acc = &self.accent;
        let mut words = self.words();
        let list: [(&str, String); 15] = if day {
            [
                ("win", "#f0f4f9".into()),
                ("view", "#ffffff".into()),
                ("fg", "#000000".into()),
                ("dim", "#36414c".into()),
                ("side", "linear-gradient(180deg, #fcfdfe 0%, #dfe9f5 100%)".into()),
                ("bar_glass", face(["#ffffff", "#e8eff8", "#d5e1f0", "#e4edf8"])),
                ("btn", "linear-gradient(180deg, #fbfcfd 0%, #e9edf2 100%)".into()),
                ("btn_hot", "linear-gradient(180deg, #f2f9fe 0%, #d3e9f8 100%)".into()),
                ("btn_down", "linear-gradient(180deg, #bfe0f3 0%, #a3d0ea 100%)".into()),
                ("line", "#8e98a3".into()),
                ("soft", "#c9d3de".into()),
                ("hot_line", "#3c7fb1".into()),
                ("gloss", "rgba(255,255,255,0.85)".into()),
                ("sel", format!("linear-gradient(180deg, alpha({acc}, 0.12) 0%, alpha({acc}, 0.32) 100%)")),
                ("sel_line", format!("alpha({acc}, 0.65)")),
            ]
        } else {
            [
                ("win", "#1b232e".into()),
                ("view", "#121921".into()),
                ("fg", "#eef4fc".into()),
                ("dim", "#b9c6d4".into()),
                ("side", "linear-gradient(180deg, #26313f 0%, #1a222d 100%)".into()),
                ("bar_glass", face(["#3a4859", "#2b3745", "#1d2733", "#283442"])),
                ("btn", "linear-gradient(180deg, #43526a 0%, #364459 100%)".into()),
                ("btn_hot", "linear-gradient(180deg, #536580 0%, #43536b 100%)".into()),
                ("btn_down", format!("linear-gradient(180deg, {} 0%, {} 100%)", shade(0.24), shade(0.30))),
                ("line", "#0c1219".into()),
                ("soft", "#3a4859".into()),
                ("hot_line", shade(0.62)),
                ("gloss", "rgba(255,255,255,0.20)".into()),
                ("sel", format!("linear-gradient(180deg, alpha({acc}, 0.35) 0%, alpha({acc}, 0.60) 100%)")),
                ("sel_line", shade(0.60)),
            ]
        };
        words.extend(list);
        let pick = |on_day: &str, at_night: &str| if day { on_day } else { at_night }.to_string();
        words.extend([
            ("mode_name", pick("Day Mode", "Night Mode")),
            ("card_bg", pick("#ffffff", "rgba(255, 255, 255, 0.065)")),
            ("card_bd", pick("rgba(16, 28, 42, 0.12)", "rgba(180, 220, 255, 0.14)")),
            ("log_bg", pick("#ffffff", "#0d1219")),
            ("log_fg", pick("#000000", "#d6e8ff")),
            // Where the next letter goes has to be seen on every glass.
            ("caret", pick("#000000", "#ffffff")),
            ("edge", pick("rgba(40, 58, 78, 0.26)", "rgba(190, 212, 236, 0.20)")),
            // Frosted glass for the menus of windows. There is writing below them, so they are never as clear as the slider
            // allows for the shell.
            ("menu", if day {
                format!("linear-gradient(180deg, rgba(252,253,255,{a}) 0%, rgba(236,242,249,{b}) 100%)", a = self.solid(0.72, 0.94), b = self.solid(0.80, 0.96))
            } else {
                format!("linear-gradient(180deg, alpha({}, {}) 0%, alpha({}, {}) 100%)", mixed("#33435a", &shade(0.30), 0.35), self.solid(0.66, 0.92), mixed("#18212d", &shade(0.14), 0.35), self.solid(0.76, 0.95))
            }),
            ("menu_edge", pick("rgba(60, 84, 110, 0.30)", "rgba(214, 230, 246, 0.34)")),
            ("menu_light", pick("rgba(255,255,255,0.90)", "rgba(255,255,255,0.22)")),
            ("accent_text", shade(if day { 0.38 } else { 0.70 })),
            ("heading", shade(if day { 0.27 } else { 0.78 })),
            ("shade_acc_0_24", shade(0.24)),
            // A quiet tint: the main button is seen, but does not shine
            ("primary", if day { gradient([&shade(0.44), &shade(0.41), &shade(0.39), &shade(0.36)], [48, 50]) } else { gradient([&shade(0.36), &shade(0.32), &shade(0.30), &shade(0.27)], [48, 50]) }),
            ("danger", pick("linear-gradient(180deg, #b4574d 0%, #9c4138 100%)", "linear-gradient(180deg, #7c3c36 0%, #642c27 100%)")),
        ]);
        words
    }

    /// The square minimize, maximize and close buttons that fill the title bar.
    ///
    /// The symbols are next to the style sheet, because apps from Flathub cannot see /usr/share/ashlar. They are
    /// drawn as backgrounds, because GTK takes the usual ones from the icon theme, where they are thin and tiny.
    /// The faces of minimize, maximize and close, which all buttons of the shell have, too: at rest, under the pointer, and
    /// under the pointer for what closes something. All three look alike at rest.
    fn button_faces(&self) -> [String; 3] {
        let (hue, _, saturation) = to_hls(parts(&self.accent));
        let saturation = saturation.min(0.72);
        let tone = |light: f64, times: f64| hex(to_rgb(hue, light, (saturation * times).min(1.0)));
        let red = ["#ffcfc8", "#f0685b", "#be1a14", "#e63c2d"].map(|color| mixed(color, &self.accent, 0.14));
        [
            gradient([&tone(0.62, 0.85), &tone(0.48, 1.0), &tone(0.36, 1.0), &tone(0.42, 1.0)], [46, 50]),
            gradient([&tone(0.72, 0.90), &tone(0.58, 1.08), &tone(0.46, 1.05), &tone(0.52, 1.08)], [46, 50]),
            gradient([&red[0], &red[1], &red[2], &red[3]], [46, 50]),
        ]
    }

    fn window_buttons(&self, button: &str) -> String {
        let [at_rest, hover, close_hover] = self.button_faces();
        let size = format!("min-width: {BAR}px; min-height: {BAR}px; padding: 0px; margin: 0px");
        let mut css = fill(BUTTONS, &HashMap::from([("button", button.into()), ("size", size)]));
        let mut face = |which: &str, symbol: &str, color: &str| {
            css.push_str(&format!("{which} {{ background-image: url(\"ashlar/win-{symbol}.svg\"), {color}; }}\n"));
        };
        for name in ["minimize", "maximize", "close"] {
            face(&format!("{button}.{name}"), name, &at_rest);
            face(&format!("{button}.{name}:hover"), name, if name == "close" { &close_hover } else { &hover });
        }
        face(&format!("window.maximized {button}.maximize"), "restore", &at_rest);
        face(&format!("window.maximized {button}.maximize:hover"), "restore", &hover);
        css
    }

    fn gtk_css(&self, day: bool, template: &str, button: &str, prefix: &str, rows: &str, menus: &str) -> String {
        let mut words = self.window_words(day);
        let plain = "button:not(.flat):not(.titlebutton):not(.close):not(.minimize):not(.maximize)";
        let [_, _, key_red] = self.button_faces();
        words.extend([("key_red", key_red), ("plain", format!("{prefix}{plain}")), ("rows", rows.into())]);
        words.insert("menus", fill(menus, &words));
        words.insert("controls", fill(CONTROLS, &words));
        words.insert("buttons", self.window_buttons(button));
        // The panes of our own windows are made for this softness already, and have the colors of the terminal.
        let ground = if day { crate::terminal::DAY.ground } else { crate::terminal::NIGHT.ground };
        let part = |clear: f64| solid(self.windows, clear, 1.0);
        let panes = HashMap::from([
            ("pane", format!("alpha({ground}, {:.3})", self.windows)),
            ("pane_side", if day { "alpha(#ffffff, 0.22)".into() } else { "alpha(#ffffff, 0.035)".to_string() }),
            ("pane_card", if day { format!("alpha(#ffffff, {:.3})", part(0.30) * 0.7) } else { "alpha(#ffffff, 0.065)".into() }),
            ("pane_field", if day { format!("alpha(#ffffff, {:.3})", part(0.55)) } else { format!("alpha(#0c1118, {:.3})", part(0.45)) }),
            ("pane_line", if day { "alpha(#000000, 0.34)".into() } else { "alpha(#ffffff, 0.30)".to_string() }),
        ]);
        fill(&soften(&fill(template, &words)), &panes)
    }

    pub fn gtk4_css(&self, day: bool) -> String {
        let rows = "listview > row:selected, gridview > child:selected, row:selected, .navigation-sidebar > row:selected";
        self.gtk_css(day, GTK4, "headerbar windowcontrols > button", "window.csd ", rows, MENUS4)
    }

    pub fn gtk3_css(&self, day: bool) -> String {
        let rows = "treeview.view:selected, iconview:selected, .view:selected, row:selected, menuitem:hover, menu menuitem:hover";
        self.gtk_css(day, GTK3, "headerbar button.titlebutton", "", rows, MENUS3)
    }

    /// wayfire.ini with the title bars in this theme's color, and the blur of this glass
    pub fn wayfire(&self, ini: &str) -> String {
        let [r, g, b] = soft(parts(&self.frame));
        let gray = (r + g + b) / 3.0;
        let [x, y, z] = [r, g, b].map(|part| gray + (part - gray) * 0.4 + 0.06);
        let new = [
            ("active_color =", format!("{r:.3} {g:.3} {b:.3} {:.3}", self.solid(0.22, 0.84))),
            ("inactive_color =", format!("{x:.3} {y:.3} {z:.3} {:.3}", self.solid(0.26, 0.80))),
            ("kawase_offset =", format!("{:.2}", self.solid(1.8, 3.4))),
        ];
        let line = |line: &str| new.iter().find(|(name, _)| line.starts_with(name)).map_or_else(|| line.into(), |(name, value)| format!("{name} {value}"));
        ini.lines().map(line).collect::<Vec<String>>().join("\n") + "\n"
    }

    /// This color of the wallpaper: a little grayer and darker, so that it stays behind everything
    pub fn calm(&self, color: [u8; 3]) -> [u8; 3] {
        self.calmer(color, 0.92, 0.86)
    }

    /// `colors` is how much of the color stays, and `light` how much of the light.
    pub fn calmer(&self, color: [u8; 3], colors: f64, light: f64) -> [u8; 3] {
        let (hue, _, saturation) = to_hls(parts(&self.accent));
        let dark = to_rgb(hue, 0.106, saturation * 0.25);
        let gray = f64::from(gray(color)) / 255.0;
        std::array::from_fn(|i| {
            let part = gray + (f64::from(color[i]) / 255.0 - gray) * colors;
            ((dark[i] + (part - dark[i]) * light) * 255.0).round() as u8
        })
    }

    /// The color for each of the 256 shades of gray, from almost black over the theme's color to almost white
    pub fn tints(&self) -> [[u8; 3]; 256] {
        let [black, middle, white] = [shade(&self.accent, 0.05), self.accent.clone(), shade(&self.accent, 0.82)].map(|color| bytes(&color));
        std::array::from_fn(|gray| {
            std::array::from_fn(|i| {
                let [black, middle, white] = [black, middle, white].map(|color| i32::from(color[i]));
                let gray = gray as i32;
                let color = match gray {
                    ..127 => black + (gray * (middle - black)).div_euclid(127),
                    255 => white,
                    _ => middle + ((gray - 127) * (white - middle)).div_euclid(128),
                };
                color as u8
            })
        })
    }
}

// ---- Easier on the eyes

/// The color, a little grayer, and never quite black or quite white
fn soft(color: [f64; 3]) -> [f64; 3] {
    let (hue, light, saturation) = to_hls(color);
    to_rgb(hue, 0.055 + light * 0.875, saturation * 0.88)
}

/// The style sheet with all its colors made softer. White that only shines through a little, the gloss, gets
/// weaker instead.
fn soften(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find(['#', 'r']) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let (new, length) = soft_hex(rest).or_else(|| soft_rgba(rest)).unwrap_or((rest[..1].into(), 1));
        out.push_str(&new);
        rest = &rest[length..];
    }
    out + rest
}

/// The softer color for a text that starts with one such as "#0078d7", and how long that was
fn soft_hex(text: &str) -> Option<(String, usize)> {
    let digits = text.strip_prefix('#')?.bytes().take_while(u8::is_ascii_hexdigit).count();
    (digits == 6).then(|| (hex(soft(parts(&text[..7]))), 7))
}

/// The same for "rgba(1, 2, 3, 0.5)"
fn soft_rgba(text: &str) -> Option<(String, usize)> {
    let inside = text.strip_prefix("rgba(")?.split_once(')')?.0;
    let numbers: Vec<f64> = inside.split(',').map_while(|part| part.trim().parse().ok()).collect();
    let [r, g, b, alpha] = numbers[..] else { return None };
    let length = "rgba()".len() + inside.len();
    if r.min(g).min(b) >= 250.0 {
        return Some((format!("rgba(255, 255, 255, {:.3})", alpha * 0.85), length));
    }
    let [r, g, b] = soft([r, g, b].map(|part| part / 255.0)).map(|part| (part * 255.0).round() as u8);
    Some((format!("rgba({r}, {g}, {b}, {alpha})"), length))
}

/// How bright this color looks
pub fn gray([r, g, b]: [u8; 3]) -> u8 {
    ((u32::from(r) * 19595 + u32::from(g) * 38470 + u32::from(b) * 7471 + 0x8000) >> 16) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_sheet_is_complete() {
        for theme in themes().into_iter().chain([custom("#Ff8800"), custom("no color")]) {
            for css in [theme.shell_css(), theme.gtk4_css(true), theme.gtk4_css(false), theme.gtk3_css(true), theme.gtk3_css(false)] {
                let words = css.split('@').skip(1).filter(|word| !["define-color", "keyframes"].iter().any(|rule| word.starts_with(rule)));
                assert_eq!(words.count(), 0, "{}", theme.id);
                assert_eq!(css.matches('{').count(), css.matches('}').count());
                assert!(css.contains(&hex(soft(parts(&theme.accent)))) && !css.replace("alpha(#ffffff", "").contains("#ffffff"));
            }
        }
    }

    #[test]
    fn colors_keep_their_hue() {
        assert_eq!(shade("#0078d7", 0.5), "#008eff");
        assert_eq!((shade("#808080", 0.2), custom("nonsense").accent), ("#333333".into(), "#47857c".into()));
        assert_eq!((custom("#47857C").accent, custom("#0d9488").accent), ("#47857c".into(), quiet("#0d9488")));
        assert_eq!((named("ruby").name, named("unknown").id), ("Ruby Sunset".into(), "crystal".into()));
    }

    #[test]
    fn colors_are_easy_on_the_eyes() {
        assert_eq!(soften("a { color: #ffffff; } #name { color: red; } /* #12 */"), "a { color: #ededed; } #name { color: red; } /* #12 */");
        assert_eq!(soften("x: rgba(255,255,255,0.5), rgba(0, 0, 0, 0.4), #000000 100%"), "x: rgba(255, 255, 255, 0.425), rgba(14, 14, 14, 0.4), #0e0e0e 100%");
        let calm = named("emerald").calm([255; 3]);
        assert!(calm.iter().all(|part| (200..230).contains(part)), "{calm:?}");
    }

    #[test]
    fn the_keyboard_can_be_read_in_every_theme() {
        for theme in themes().into_iter().chain([custom("#ff0000")]) {
            for day in [false, true] {
                let text = theme.keyboard(day);
                let color = |name: &str| {
                    let line = text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(" = \"#")).unwrap();
                    i32::from(gray(bytes(&line[..6])))
                };
                for key in ["key_top", "key_bottom", "action_top", "action_bottom", "keyboard"] {
                    assert!((color("foreground") - color(key)).abs() > 110, "{} {day} {key}", theme.id);
                }
                assert!((color("accent") - color("keyboard")).abs() > 80, "{} {day}", theme.id);
                let messages = theme.messages(day);
                assert!(messages.starts_with(MESSAGES_MARK));
                for line in messages.lines().filter(|line| line.contains("-color=")) {
                    assert!(line.split_once("=#").is_some_and(|(_, color)| matches!(color.len(), 6 | 8)), "{line}");
                }
            }
        }
    }

    #[test]
    fn a_picture_gives_the_theme_its_color() {
        let picture = |most: [u8; 3], rest: [u8; 3]| {
            let pixels = (0..240 * 160).flat_map(|i| if i % 240 < 150 { most } else { rest }).collect();
            crate::png::Picture { width: 240, height: 160, pixels }
        };
        let hue = |most, rest| (to_hls(parts(&main_color(&picture(most, rest)))).0 * 360.0).round() as i32;
        assert!((200..220).contains(&hue([60, 120, 200], [40, 40, 40])));
        assert!((95..125).contains(&hue([110, 115, 50], [240, 235, 220])), "leaves are green");
        assert!((195..225).contains(&hue([240, 205, 165], [30, 80, 140])), "not the sand");
        assert!(!(20..340).contains(&hue([200, 40, 50], [0, 0, 0])), "red is on both ends");
        assert_eq!(main_color(&picture([128; 3], [20; 3])), named("slate").accent);
        for color in [[255, 0, 0], [255, 255, 0], [0, 255, 0], [0, 0, 255], [255, 0, 255], [255, 140, 0]] {
            let theme = automatic(&main_color(&picture(color, [90; 3])));
            assert!((108..126).contains(&gray(bytes(&theme.accent))) && to_hls(parts(&theme.accent)).2 < 0.57, "{color:?} {}", theme.accent);
            assert_eq!(automatic(&theme.accent), theme, "it is read from the settings again");
        }
    }

    #[test]
    fn no_theme_is_loud() {
        for theme in themes().into_iter().chain([custom("#1a5fb4"), custom("#ff0000")]) {
            assert!(to_hls(parts(&theme.accent)).2 < 0.56, "{}", theme.id);
        }
        assert_eq!((quiet("#707b88"), quiet("#ff0000")), ("#707b88".into(), "#c63939".into()));
    }

    #[test]
    fn the_tint_goes_from_dark_to_light() {
        let theme = named("emerald");
        let tints = theme.tints();
        assert_eq!(tints[127], bytes(&theme.accent));
        assert_eq!((tints[0], tints[255]), (bytes(&shade(&theme.accent, 0.05)), bytes(&shade(&theme.accent, 0.82))));
        assert_eq!((gray([255; 3]), gray([0; 3])), (255, 0));
    }

    #[test]
    fn windows_are_as_solid_as_the_user_wants() {
        let saved = |text| windows_solid(&crate::json::Json::parse(text).unwrap());
        assert_eq!([saved("{}"), saved(r#"{"terminal_solid": 50}"#), saved(r#"{"terminal_solid": 50, "windows_solid": 64}"#), saved(r#"{"windows_solid": 3}"#)], [USUAL_WINDOWS, 50.0, 64.0, 30.0]);
        let theme = named("crystal").as_saved(&crate::json::Json::parse(r#"{"windows_solid": 64, "glass": 10}"#).unwrap());
        assert_eq!((theme.windows, theme.frost), (0.64, 0.1));
        assert!(theme.gtk4_css(true).contains("alpha(#fbfcfe, 0.640)") && theme.gtk4_css(false).contains("alpha(#11171f, 0.640)"));
    }

    #[test]
    fn frosted_glass_hides_more_than_clear_glass() {
        let ini = "a = 1\nactive_color = 0 0 0 1\ninactive_color = 0 0 0 1\nkawase_offset = 1\nb";
        let last = |theme: &Theme, name: &str| -> f64 {
            let made = theme.wayfire(ini);
            assert_eq!((made.lines().count(), made.lines().next(), made.lines().last()), (5, Some("a = 1"), Some("b")));
            made.lines().find_map(|line| line.strip_prefix(name)).unwrap().rsplit(' ').next().unwrap().parse().unwrap()
        };
        let [clear, usual, frosted] = [0.0, FROST, 1.0].map(|frost| named("emerald").with_frost(frost));
        for name in ["active_color =", "inactive_color =", "kawase_offset ="] {
            let [clear, usual, frosted] = [&clear, &usual, &frosted].map(|theme| last(theme, name));
            assert!(clear < usual && usual < frosted, "{name} {clear} {usual} {frosted}");
        }
        assert!(clear.shell_css() != frosted.shell_css() && clear.gtk4_css(true) != frosted.gtk4_css(true) && clear.keyboard(true) != frosted.keyboard(true));
        assert_eq!((thinner("rgba(1, 2, 3, 0.5)", 0.5), thinner("rgba(1, 2, 3, 0.9)", 2.0)), ("rgba(1, 2, 3, 0.250)".into(), "rgba(1, 2, 3, 0.960)".into()));
        let saved = |text| frost(&crate::json::Json::parse(text).unwrap());
        assert_eq!([saved("{}"), saved(r#"{"glass": 0}"#), saved(r#"{"glass": 80}"#), saved(r#"{"glass": 900}"#)], [FROST, 0.0, 0.8, 1.0]);
    }
}
