//! The color themes: their colors, and the style sheets made from them for the shell and for all GTK apps.

use std::collections::HashMap;

/// The height of every title bar, and the side of its square buttons
const BAR: i32 = 30;

const SHELL: &str = include_str!("theme/shell.css");
const CONTROLS: &str = include_str!("theme/controls.css");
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
    /// The title bars that Wayfire draws, with how much of them shows
    frame: String,
}

const THEMES: [(&str, [&str; 9]); 6] = [
    ("crystal", ["Crystal Blue", "#001f33", "#0078d7", "rgba(198, 232, 255, 0.54)", "rgba(66, 134, 194, 0.48)", "rgba(12, 50, 88, 0.60)", "rgba(28, 92, 148, 0.54)", "rgba(188, 232, 255, 0.80)", "#1b4d7e9e"]),
    ("obsidian", ["Midnight Obsidian", "#0f172a", "#38bdf8", "rgba(148, 168, 192, 0.44)", "rgba(42, 56, 76, 0.50)", "rgba(10, 16, 26, 0.64)", "rgba(24, 36, 54, 0.58)", "rgba(165, 196, 224, 0.70)", "#1522369e"]),
    ("emerald", ["Dark Emerald", "#042f2e", "#0d9488", "rgba(156, 240, 226, 0.52)", "rgba(38, 138, 128, 0.48)", "rgba(8, 56, 54, 0.60)", "rgba(18, 94, 88, 0.54)", "rgba(160, 244, 232, 0.78)", "#0e5a569e"]),
    ("amethyst", ["Royal Amethyst", "#2e1065", "#7c3aed", "rgba(218, 188, 255, 0.52)", "rgba(108, 66, 178, 0.48)", "rgba(38, 16, 82, 0.60)", "rgba(68, 34, 128, 0.54)", "rgba(220, 192, 255, 0.76)", "#3d1d789e"]),
    ("ruby", ["Ruby Sunset", "#4c0519", "#e11d48", "rgba(255, 186, 206, 0.52)", "rgba(168, 46, 82, 0.48)", "rgba(68, 10, 28, 0.60)", "rgba(116, 24, 52, 0.54)", "rgba(255, 194, 212, 0.76)", "#6e132f9e"]),
    ("slate", ["Slate Frost", "#1e293b", "#64748b", "rgba(218, 232, 246, 0.50)", "rgba(100, 118, 138, 0.48)", "rgba(36, 48, 64, 0.58)", "rgba(62, 78, 98, 0.54)", "rgba(220, 236, 250, 0.78)", "#384b619e"]),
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
    };
    THEMES.into_iter().map(theme).collect()
}

/// The theme with this name, or the blue one that the wallpaper was made for
pub fn named(id: &str) -> Theme {
    let mut all = themes();
    let at = all.iter().position(|theme| theme.id == id).unwrap_or(0);
    all.swap_remove(at)
}

/// A theme made from one color, such as "#0d9488"
pub fn custom(color: &str) -> Theme {
    let hex = color.trim().trim_start_matches('#').to_lowercase();
    let hex = if hex.len() == 6 && hex.bytes().all(|c| c.is_ascii_hexdigit()) { hex } else { "0d9488".into() };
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
        frame: solid(0.24, 0.88) + "9e",
    }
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

impl Theme {
    fn words(&self) -> Words {
        let [top_a, top_b, bot_a, bot_b] = self.glass.clone();
        HashMap::from([
            ("name", self.name.clone()),
            ("acc", self.accent.clone()),
            ("trim", self.trim.clone()),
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
        let [top_a, top_b, bot_a, bot_b] = &self.glass;
        let mut words = self.words();
        words.extend([
            ("glare", "linear-gradient(135deg, transparent 10%, rgba(255,255,255,0.24) 16%, transparent 22%, transparent 48%, rgba(255,255,255,0.18) 54%, transparent 60%)".into()),
            ("glass", gradient([top_a, top_b, bot_a, bot_b], [47, 50])),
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
            ("frost", format!("linear-gradient(180deg, {} 0%, {} 100%)", frost(0.27, 0.60, 0.56), frost(0.114, 0.56, 0.66))),
            ("frost_text", "#eef1f3".into()),
        ]);
        fill(&soften(&fill(SHELL, &words)), &frost)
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
                ("fg", "#1a1a1a".into()),
                ("dim", "#5a6672".into()),
                ("side", "linear-gradient(180deg, #fcfdfe 0%, #dfe9f5 100%)".into()),
                ("bar_glass", face(["#ffffff", "#e8eff8", "#d5e1f0", "#e4edf8"])),
                ("btn", face(["#f6f6f6", "#ebebeb", "#dddddd", "#cfcfcf"])),
                ("btn_hot", face(["#eaf6fd", "#d9f0fc", "#bee6fd", "#a7d9f5"])),
                ("btn_down", face(["#c2e4f6", "#a9d9f2", "#90cbeb", "#72b3da"])),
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
                ("dim", "#a5b4c5".into()),
                ("side", "linear-gradient(180deg, #26313f 0%, #1a222d 100%)".into()),
                ("bar_glass", face(["#3a4859", "#2b3745", "#1d2733", "#283442"])),
                ("btn", face(["#4a596b", "#38465a", "#263242", "#314053"])),
                ("btn_hot", face(["#5c6d82", "#48586d", "#344356", "#425368"])),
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
            ("log_fg", pick("#101c2a", "#d6e8ff")),
            ("accent_text", shade(if day { 0.38 } else { 0.70 })),
            ("heading", shade(if day { 0.27 } else { 0.78 })),
            ("under_glass", shade(0.20)),
            ("shade_acc_0_24", shade(0.24)),
            ("primary", face([&shade(0.66), &shade(0.50), &shade(0.34), &shade(0.46)])),
        ]);
        words
    }

    /// The square minimize, maximize and close buttons that fill the title bar.
    ///
    /// The symbols are next to the style sheet, because apps from Flathub cannot see /usr/share/ashlar. They are
    /// drawn as backgrounds, because GTK takes the usual ones from the icon theme, where they are thin and tiny.
    fn window_buttons(&self, button: &str) -> String {
        let (hue, _, saturation) = to_hls(parts(&self.accent));
        let saturation = saturation.min(0.72);
        let tone = |light: f64, times: f64| hex(to_rgb(hue, light, (saturation * times).min(1.0)));
        let at_rest = gradient([&tone(0.78, 0.85), &tone(0.50, 1.0), &tone(0.22, 1.0), &tone(0.42, 1.0)], [46, 50]);
        let hover = gradient([&tone(0.88, 0.90), &tone(0.64, 1.08), &tone(0.34, 1.05), &tone(0.56, 1.08)], [46, 50]);
        // All three look alike at rest. Close glows red under the pointer.
        let red = ["#ffcfc8", "#f0685b", "#be1a14", "#e63c2d"].map(|color| mixed(color, &self.accent, 0.14));
        let close_hover = gradient([&red[0], &red[1], &red[2], &red[3]], [46, 50]);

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

    fn gtk_css(&self, day: bool, template: &str, button: &str, prefix: &str, rows: &str) -> String {
        let mut words = self.window_words(day);
        let plain = "button:not(.flat):not(.titlebutton):not(.close):not(.minimize):not(.maximize)";
        words.extend([("plain", format!("{prefix}{plain}")), ("rows", rows.into())]);
        words.insert("controls", fill(CONTROLS, &words));
        words.insert("buttons", self.window_buttons(button));
        soften(&fill(template, &words))
    }

    pub fn gtk4_css(&self, day: bool) -> String {
        let rows = "listview > row:selected, gridview > child:selected, row:selected, .navigation-sidebar > row:selected";
        self.gtk_css(day, GTK4, "headerbar windowcontrols > button", "window.csd ", rows)
    }

    pub fn gtk3_css(&self, day: bool) -> String {
        let rows = "treeview.view:selected, iconview:selected, .view:selected, row:selected, menuitem:hover, menu menuitem:hover";
        self.gtk_css(day, GTK3, "headerbar button.titlebutton", "", rows)
    }

    /// wayfire.ini with the title bars in this theme's color
    pub fn wayfire(&self, ini: &str) -> String {
        let alpha = self.frame.get(7..9).and_then(|part| u8::from_str_radix(part, 16).ok()).unwrap_or(255);
        let [r, g, b] = soft(parts(&self.frame));
        let color = format!("active_color = {r:.3} {g:.3} {b:.3} {:.3}", f64::from(alpha) / 255.0);
        ini.lines().map(|line| if line.starts_with("active_color =") { &color } else { line }).collect::<Vec<_>>().join("\n") + "\n"
    }

    /// This color of the wallpaper: a little grayer and darker, so that it stays behind everything
    pub fn calm(&self, color: [u8; 3]) -> [u8; 3] {
        let (hue, _, saturation) = to_hls(parts(&self.accent));
        let dark = to_rgb(hue, 0.106, saturation * 0.25);
        let gray = f64::from(gray(color)) / 255.0;
        std::array::from_fn(|i| {
            let part = gray + (f64::from(color[i]) / 255.0 - gray) * 0.72;
            ((dark[i] + (part - dark[i]) * 0.8) * 255.0).round() as u8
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
    to_rgb(hue, 0.055 + light * 0.875, saturation * 0.68)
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
        return Some((format!("rgba(255, 255, 255, {:.3})", alpha * 0.55), length));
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
                let words = css.split('@').skip(1).filter(|word| !word.starts_with("define-color"));
                assert_eq!(words.count(), 0, "{}", theme.id);
                assert_eq!(css.matches('{').count(), css.matches('}').count());
                assert!(css.contains(&hex(soft(parts(&theme.accent)))) && !css.contains("#ffffff"));
            }
        }
    }

    #[test]
    fn colors_keep_their_hue() {
        assert_eq!(shade("#0078d7", 0.5), "#008eff");
        assert_eq!((shade("#808080", 0.2), custom("nonsense").accent), ("#333333".into(), "#0d9488".into()));
        assert_eq!(custom("#0D9488").accent, "#0d9488");
        assert_eq!((named("ruby").name, named("unknown").id), ("Ruby Sunset".into(), "crystal".into()));
    }

    #[test]
    fn colors_are_easy_on_the_eyes() {
        assert_eq!(soften("a { color: #ffffff; } #name { color: red; } /* #12 */"), "a { color: #ededed; } #name { color: red; } /* #12 */");
        assert_eq!(soften("x: rgba(255,255,255,0.5), rgba(0, 0, 0, 0.4), #000000 100%"), "x: rgba(255, 255, 255, 0.275), rgba(14, 14, 14, 0.4), #0e0e0e 100%");
        let calm = named("emerald").calm([255; 3]);
        assert!(calm.iter().all(|part| (200..230).contains(part)), "{calm:?}");
    }

    #[test]
    fn the_tint_goes_from_dark_to_light() {
        let theme = named("emerald");
        let tints = theme.tints();
        assert_eq!(tints[127], bytes(&theme.accent));
        assert_eq!((tints[0], tints[255]), (bytes(&shade(&theme.accent, 0.05)), bytes(&shade(&theme.accent, 0.82))));
        assert_eq!((gray([255; 3]), gray([0; 3])), (255, 0));
        assert_eq!(theme.wayfire("a = 1\nactive_color = 0 0 0 1\nb"), "a = 1\nactive_color = 0.117 0.349 0.337 0.620\nb\n");
    }
}
