//! Full-featured Ashlar OS cursor engine: styles, sizes, theme-matching colors, animated Xcursor
//! generation, live preview rendering, and Wayfire/GTK/Flatpak synchronization.
//!
//! Pure Rust with zero external crates: generates crisp multi-scale HiDPI Xcursor themes
//! (1x, 1.25x, 1.5x, 2x) with 2x2 supersampled SDF anti-aliasing, including animated Ashlar
//! sweeping-light `wait` and `progress` cursors.

use crate::app_look::write_whole;
use crate::json::Json;
use crate::theme::{self, Theme};
use crate::home;
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Size limits in logical pixels
pub const MIN_SIZE: u32 = 16;
pub const MAX_SIZE: u32 = 64;
pub const DEFAULT_SIZE: u32 = 24;

/// Preset sizes shown as quick buttons in Settings
pub const SIZE_PRESETS: [(u32, &str); 6] = [
    (20, "Small"),
    (24, "Normal"),
    (32, "Medium"),
    (40, "Large"),
    (48, "XL"),
    (64, "Huge"),
];

/// Built-in procedural Ashlar cursor styles: (id, display name, short description)
pub const STYLES: [(&str, &str, &str); 8] = [
    ("glass", "Ashlar Glass", "Luminous translucent glass with specular rim"),
    ("crystal", "Crystal Facet", "Sharp faceted stone dart with dual bevels"),
    ("classic", "Classic", "Clean balanced desktop arrow"),
    ("minimal", "Minimal", "Sleek tailless floating chevron"),
    ("aero", "Aero Gloss", "Sculpted glossy bevel with classic sheen"),
    ("precision", "Precision", "Slender needle pointer for fine detail"),
    ("soft", "Soft Pill", "Rounded touch-friendly high-visibility pointer"),
    ("ring", "Halo Ring", "Precision center dot inside a glowing glass ring"),
];

/// Color & theme-matching modes: (id, display name, short description)
pub const COLOR_MODES: [(&str, &str, &str); 7] = [
    ("theme_glass", "Theme Glass", "Translucent glass tinted by your active theme & Day/Night"),
    ("theme_filled", "Theme Filled", "Rich theme accent body with crisp contrast rim"),
    ("theme_outline", "Theme Outline", "Day/Night adaptive body framed in your theme color"),
    ("light", "Porcelain Light", "Crisp white pointer with dark outline"),
    ("dark", "Obsidian Dark", "Deep dark pointer with luminous white outline"),
    ("contrast", "High Contrast", "Bright gold with bold black outline for easy spotting"),
    ("custom", "Custom Colors", "Choose your own fill, outline, and glow colors"),
];

/// Matching compositor animation styles: (id, display name, short description)
pub const ANIMATIONS: [(&str, &str, &str); 8] = [
    ("theme", "Match Cursor Style", "Automatically pairs each cursor look with its signature animation"),
    ("glass_ripple", "Glass Ripple", "Expanding frosted-glass ring on click with subtle glint wake"),
    ("crystal_spark", "Crystal Spark", "Faceted Ashlar diamond glints bursting cleanly from clicks"),
    ("aurora", "Aurora Glide", "Velvety theme-blended aurora ribbon trailing pointer sweeps"),
    ("halo_pulse", "Halo Pulse", "Soft breathing ambient halo with crisp sonar click pulse"),
    ("soft_bloom", "Soft Bloom", "Gentle pearlescent bloom on click with floating dew trail"),
    ("crisp_ring", "Crisp Ring", "Understated precision click ring with zero motion trail"),
    ("none", "Off", "No click, trail, or motion animations"),
];

/// Animation pace presets: (id, label, speed multiplier)
pub const SPEEDS: [(&str, &str, f64); 3] = [
    ("calm", "Calm", 0.72),
    ("normal", "Normal", 1.0),
    ("snappy", "Snappy", 1.38),
];

/// Quick custom color palettes: (name, fill, border, glow)
pub const COLOR_PRESETS: [(&str, &str, &str, &str); 8] = [
    ("Crystal Ice", "#dff0ff", "#1c4a75", "#4ea8f5"),
    ("Emerald Mint", "#daf7f0", "#144d43", "#34c4a8"),
    ("Royal Violet", "#efe4ff", "#3b2369", "#9b74f0"),
    ("Ruby Rose", "#ffe4eb", "#6b1b32", "#e85d7c"),
    ("Solar Amber", "#fff2cc", "#4a3000", "#f5b82e"),
    ("Neon Cyan", "#d6fcff", "#093c47", "#22e0f0"),
    ("Pure White", "#f5f8fc", "#18212c", "#74a8e0"),
    ("Jet Black", "#161b24", "#eef4fc", "#6ea5d8"),
];

/// Prefix for generated cursor directories in `~/.local/share/icons`
pub const GENERATED_PREFIX: &str = "ashlar-cursor-";

/// Lines written into `wayfire.ini` for cursor settings (matched in `os_changes.rs` and `os_changes.py`)
pub const WAYFIRE_KEYS: [&str; 11] = [
    "cursor_theme =",
    "cursor_size =",
    "cursor_anim_style =",
    "cursor_anim_color =",
    "cursor_anim_accent =",
    "cursor_anim_click =",
    "cursor_anim_trail =",
    "cursor_anim_shake =",
    "cursor_anim_intensity =",
    "cursor_anim_speed =",
    "cursor_anim_size =",
];

/// Complete user cursor configuration read from `settings.json`
#[derive(Clone, Debug, PartialEq)]
pub struct CursorConfig {
    /// One of `STYLES` ids, or `"system:<ThemeName>"`
    pub style: String,
    /// Nominal cursor size in logical pixels (`16..=64`)
    pub size: u32,
    /// One of `COLOR_MODES` ids
    pub color_mode: String,
    /// Custom fill color (`#RRGGBB`)
    pub fill: String,
    /// Custom border color (`#RRGGBB`)
    pub border: String,
    /// Custom accent / glow color (`#RRGGBB`)
    pub glow: String,
    /// One of `ANIMATIONS` ids
    pub animation: String,
    pub click_effect: bool,
    pub trail_effect: bool,
    pub shake_locate: bool,
    /// Animation visual strength (`20..=100`)
    pub intensity: u32,
    /// `"calm"`, `"normal"`, or `"snappy"`
    pub speed: String,
}

impl Default for CursorConfig {
    fn default() -> Self {
        Self {
            style: "glass".into(),
            size: DEFAULT_SIZE,
            color_mode: "theme_glass".into(),
            fill: "#eef4fc".into(),
            border: "#182433".into(),
            glow: "#3f7fbd".into(),
            animation: "theme".into(),
            click_effect: true,
            trail_effect: true,
            shake_locate: true,
            intensity: 65,
            speed: "normal".into(),
        }
    }
}

/// Resolved RGBA palette ready for both Xcursor rendering and Wayfire compositor effects
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub fill: [f64; 3],
    pub fill_alpha: f64,
    pub border: [f64; 3],
    pub glow: [f64; 3],
    pub highlight: [f64; 3],
    pub specular: f64,
    pub shadow_alpha: f64,
}

/// Cursor shapes rendered procedurally
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Default,
    Pointer,
    Text,
    VerticalText,
    Crosshair,
    Cell,
    Grab,
    Grabbing,
    AllScroll,
    EwResize,
    NsResize,
    NwseResize,
    NeswResize,
    ColResize,
    RowResize,
    NotAllowed,
    Help,
    ContextMenu,
    Copy,
    Alias,
    ZoomIn,
    ZoomOut,
    Wait,
    Progress,
}

impl CursorConfig {
    /// Reads cursor settings from `settings.json`, falling back cleanly to Ashlar defaults.
    pub fn from_settings(saved: &Json) -> Self {
        let def = Self::default();
        let text = |key: &str, fallback: &str| {
            let value = saved.text(key).trim();
            if value.is_empty() { fallback.to_string() } else { value.to_string() }
        };
        let style = text("cursor_style", &def.style);
        let style = if style.starts_with("system:") || STYLES.iter().any(|(id, ..)| *id == style) {
            style
        } else {
            def.style.clone()
        };
        let size = saved
            .number("cursor_size")
            .map_or(def.size, |n| (n.round() as i64).clamp(i64::from(MIN_SIZE), i64::from(MAX_SIZE)) as u32);
        let color_mode = text("cursor_color_mode", &def.color_mode);
        let color_mode = if COLOR_MODES.iter().any(|(id, ..)| *id == color_mode) {
            color_mode
        } else {
            def.color_mode.clone()
        };
        let animation = text("cursor_anim", &def.animation);
        let animation = if ANIMATIONS.iter().any(|(id, ..)| *id == animation) {
            animation
        } else {
            def.animation.clone()
        };
        let speed = text("cursor_anim_speed", &def.speed);
        let speed = if SPEEDS.iter().any(|(id, ..)| *id == speed) {
            speed
        } else {
            def.speed.clone()
        };
        let intensity = saved
            .number("cursor_anim_intensity")
            .map_or(def.intensity, |n| (n.round() as i64).clamp(20, 100) as u32);
        Self {
            style,
            size,
            color_mode,
            fill: clean_hex(&text("cursor_fill", &def.fill), &def.fill),
            border: clean_hex(&text("cursor_border", &def.border), &def.border),
            glow: clean_hex(&text("cursor_glow", &def.glow), &def.glow),
            animation,
            click_effect: saved.flag("cursor_anim_click", def.click_effect),
            trail_effect: saved.flag("cursor_anim_trail", def.trail_effect),
            shake_locate: saved.flag("cursor_anim_shake", def.shake_locate),
            intensity,
            speed,
        }
    }

    /// System Xcursor theme name if a third-party/system theme is selected
    pub fn system_theme(&self) -> Option<&str> {
        self.style.strip_prefix("system:").filter(|name| !name.is_empty())
    }

    /// Effective animation style after resolving `"theme"` ("Match Cursor Style")
    pub fn effective_animation(&self) -> &'static str {
        match self.animation.as_str() {
            "theme" => match self.style.as_str() {
                "glass" => "glass_ripple",
                "crystal" => "crystal_spark",
                "aero" => "aurora",
                "ring" => "halo_pulse",
                "soft" => "soft_bloom",
                "minimal" | "precision" => "crisp_ring",
                _ => "glass_ripple",
            },
            "glass_ripple" => "glass_ripple",
            "crystal_spark" => "crystal_spark",
            "aurora" => "aurora",
            "halo_pulse" => "halo_pulse",
            "soft_bloom" => "soft_bloom",
            "crisp_ring" => "crisp_ring",
            "none" => "none",
            _ => "glass_ripple",
        }
    }

    /// Human-readable name of the active resolved animation
    pub fn effective_animation_name(&self) -> &'static str {
        let id = self.effective_animation();
        ANIMATIONS.iter().find(|(k, ..)| *k == id).map_or("Glass Ripple", |(_, name, _)| *name)
    }

    /// Effective speed multiplier for the Wayfire plugin
    pub fn speed_factor(&self) -> f64 {
        SPEEDS.iter().find(|(id, ..)| *id == self.speed).map_or(1.0, |(_, _, factor)| *factor)
    }

    /// Resolves the active cursor & animation color palette from the OS theme and Day/Night mode.
    pub fn palette(&self, active_theme: &Theme, day: bool) -> Palette {
        let acc = hex_rgb(&active_theme.accent);
        let acc_light = hex_rgb(&theme::shade(&active_theme.accent, if day { 0.88 } else { 0.78 }));
        let acc_mid = hex_rgb(&theme::shade(&active_theme.accent, if day { 0.44 } else { 0.58 }));
        let acc_deep = hex_rgb(&theme::shade(&active_theme.accent, 0.16));
        let acc_glow = hex_rgb(&theme::shade(&active_theme.accent, if day { 0.52 } else { 0.68 }));

        let glass_alpha = if self.style == "glass" || self.style == "aero" || self.style == "ring" {
            0.84
        } else {
            0.94
        };

        match self.color_mode.as_str() {
            "theme_filled" => Palette {
                fill: acc_mid,
                fill_alpha: if self.style == "glass" { 0.90 } else { 0.98 },
                border: if day { [0.97, 0.99, 1.0] } else { [0.94, 0.97, 1.0] },
                glow: acc_glow,
                highlight: mix_rgb(acc_light, [1.0, 1.0, 1.0], 0.55),
                specular: 0.72,
                shadow_alpha: 0.42,
            },
            "theme_outline" => Palette {
                fill: if day { [0.97, 0.98, 1.0] } else { [0.10, 0.14, 0.19] },
                fill_alpha: if self.style == "glass" { 0.88 } else { 0.98 },
                border: acc_mid,
                glow: acc_glow,
                highlight: mix_rgb(acc_light, [1.0, 1.0, 1.0], 0.60),
                specular: if day { 0.62 } else { 0.58 },
                shadow_alpha: 0.40,
            },
            "light" => Palette {
                fill: [0.96, 0.98, 1.0],
                fill_alpha: if self.style == "glass" { 0.88 } else { 0.99 },
                border: [0.10, 0.14, 0.19],
                glow: [0.80, 0.88, 0.98],
                highlight: [1.0, 1.0, 1.0],
                specular: 0.65,
                shadow_alpha: 0.38,
            },
            "dark" => Palette {
                fill: [0.10, 0.13, 0.18],
                fill_alpha: if self.style == "glass" { 0.88 } else { 0.99 },
                border: [0.95, 0.97, 1.0],
                glow: [0.68, 0.78, 0.90],
                highlight: [0.78, 0.85, 0.94],
                specular: 0.48,
                shadow_alpha: 0.44,
            },
            "contrast" => Palette {
                fill: [1.0, 0.86, 0.16],
                fill_alpha: 1.0,
                border: [0.03, 0.04, 0.06],
                glow: [1.0, 0.88, 0.25],
                highlight: [1.0, 0.98, 0.75],
                specular: 0.45,
                shadow_alpha: 0.52,
            },
            "custom" => {
                let fill = hex_rgb(&self.fill);
                let border = hex_rgb(&self.border);
                let glow = hex_rgb(&self.glow);
                Palette {
                    fill,
                    fill_alpha: if self.style == "glass" { 0.86 } else { 0.98 },
                    border,
                    glow,
                    highlight: mix_rgb(fill, [1.0, 1.0, 1.0], 0.58),
                    specular: 0.68,
                    shadow_alpha: 0.40,
                }
            }
            // "theme_glass" (default): luminous frosted glass tinted with active theme & Day/Night
            _ => {
                if day {
                    Palette {
                        fill: mix_rgb([0.96, 0.98, 1.0], acc_light, 0.42),
                        fill_alpha: glass_alpha,
                        border: mix_rgb(acc_deep, [0.09, 0.14, 0.20], 0.35),
                        glow: acc_glow,
                        highlight: [1.0, 1.0, 1.0],
                        specular: 0.82,
                        shadow_alpha: 0.36,
                    }
                } else {
                    Palette {
                        fill: mix_rgb([0.14, 0.19, 0.26], acc, 0.36),
                        fill_alpha: glass_alpha,
                        border: mix_rgb(acc_light, [0.96, 0.98, 1.0], 0.42),
                        glow: acc_glow,
                        highlight: mix_rgb(acc_light, [1.0, 1.0, 1.0], 0.68),
                        specular: 0.84,
                        shadow_alpha: 0.46,
                    }
                }
            }
        }
    }

    /// Stable short fingerprint identifying the generated Xcursor bitmaps on disk.
    /// Changing style, size, color mode, colors, active theme accent, or Day/Night mode
    /// produces a new theme name so Wayfire, GTK, and Electron all reload live.
    pub fn theme_dir_name(&self, active_theme: &Theme, day: bool) -> String {
        if let Some(sys) = self.system_theme() {
            return sys.to_string();
        }
        let pal = self.palette(active_theme, day);
        let key = format!(
            "v1|{}|{}|{}|{:.3},{:.3},{:.3},{:.3}|{:.3},{:.3},{:.3}|{:.3},{:.3},{:.3}|{}",
            self.style,
            self.size,
            self.color_mode,
            pal.fill[0], pal.fill[1], pal.fill[2], pal.fill_alpha,
            pal.border[0], pal.border[1], pal.border[2],
            pal.glow[0], pal.glow[1], pal.glow[2],
            u8::from(day),
        );
        format!("{GENERATED_PREFIX}{:08x}", fnv1a_32(key.as_bytes()))
    }
}

/// Discovers installed system/user Xcursor themes (e.g. `Adwaita`, `Bibata`, etc.),
/// excluding Ashlar's own generated directories and `default`.
pub fn system_themes() -> Vec<String> {
    let mut found = BTreeSet::new();
    let dirs = [
        PathBuf::from("/usr/share/icons"),
        home(".local/share/icons"),
        home(".icons"),
    ];
    for dir in dirs {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == "default" || name.starts_with(GENERATED_PREFIX) || name.starts_with('.') {
                continue;
            }
            let cursors = entry.path().join("cursors");
            if cursors.is_dir() && (cursors.join("default").exists() || cursors.join("left_ptr").exists()) {
                found.insert(name);
            }
        }
    }
    found.into_iter().collect()
}

/// Resolves the active Ashlar `Theme` and Day/Night mode from `settings.json`
pub fn active_theme(saved: &Json) -> (Theme, bool) {
    let day = saved.text("color_mode") != "night";
    let id = match saved.text("theme") {
        "" => "crystal",
        other => other,
    };
    let found = match id {
        "custom" => {
            let hex = match saved.text("custom_hex") {
                "" => "#47857c",
                other => other,
            };
            theme::custom(hex).as_saved(saved)
        }
        "auto" => {
            let acc = match saved.text("accent") {
                "" => "#5b8a47",
                other => other,
            };
            theme::automatic(acc).as_saved(saved)
        }
        id => theme::named(id).as_saved(saved),
    };
    (found, day)
}

/// Exact HiDPI buffer sizes embedded in each generated Xcursor file for `size`:
/// 1.0x, 1.25x (EliteBook), 1.5x (Surface Go 2), and 2.0x (4K screens).
pub fn hidpi_sizes(size: u32) -> Vec<u32> {
    let base = size.clamp(MIN_SIZE, MAX_SIZE);
    let mut set = BTreeSet::new();
    for scaled in [base, (base * 5 + 2) / 4, (base * 3 + 1) / 2, base * 2] {
        set.insert(scaled.clamp(16, 160));
    }
    set.into_iter().collect()
}

// ---- Xcursor generation & OS application

/// Standard freedesktop/Wayland/X11 cursor symlinks pointing to our rendered canonical shapes
const SYMLINKS: [(&str, &str); 47] = [
    ("left_ptr", "default"),
    ("arrow", "default"),
    ("top_left_arrow", "default"),
    ("dnd-move", "default"),
    ("hand2", "pointer"),
    ("pointing_hand", "pointer"),
    ("hand1", "grab"),
    ("openhand", "grab"),
    ("closedhand", "grabbing"),
    ("xterm", "text"),
    ("ibeam", "text"),
    ("watch", "wait"),
    ("left_ptr_watch", "progress"),
    ("half-busy", "progress"),
    ("question_arrow", "help"),
    ("dnd-ask", "context-menu"),
    ("dnd-copy", "copy"),
    ("dnd-link", "alias"),
    ("no-drop", "not-allowed"),
    ("dnd-no-drop", "not-allowed"),
    ("dnd-none", "not-allowed"),
    ("forbidden", "not-allowed"),
    ("crossed_circle", "not-allowed"),
    ("circle", "not-allowed"),
    ("X_cursor", "not-allowed"),
    ("cross", "crosshair"),
    ("cross_reverse", "crosshair"),
    ("diamond_cross", "crosshair"),
    ("tcross", "crosshair"),
    ("plus", "cell"),
    ("fleur", "all-scroll"),
    ("all-resize", "all-scroll"),
    ("move", "all-scroll"),
    ("size_all", "all-scroll"),
    ("sb_h_double_arrow", "ew-resize"),
    ("size_hor", "ew-resize"),
    ("e-resize", "ew-resize"),
    ("w-resize", "ew-resize"),
    ("left_side", "ew-resize"),
    ("right_side", "ew-resize"),
    ("sb_v_double_arrow", "ns-resize"),
    ("size_ver", "ns-resize"),
    ("n-resize", "ns-resize"),
    ("s-resize", "ns-resize"),
    ("top_side", "ns-resize"),
    ("bottom_side", "ns-resize"),
    ("bd_double_arrow", "nwse-resize"),
];

const EXTRA_SYMLINKS: [(&str, &str); 11] = [
    ("size_fdiag", "nwse-resize"),
    ("nw-resize", "nwse-resize"),
    ("se-resize", "nwse-resize"),
    ("top_left_corner", "nwse-resize"),
    ("bottom_right_corner", "nwse-resize"),
    ("fd_double_arrow", "nesw-resize"),
    ("size_bdiag", "nesw-resize"),
    ("ne-resize", "nesw-resize"),
    ("sw-resize", "nesw-resize"),
    ("top_right_corner", "nesw-resize"),
    ("bottom_left_corner", "nesw-resize"),
];

const CANONICAL_SHAPES: [(&str, Shape, usize); 24] = [
    ("default", Shape::Default, 1),
    ("pointer", Shape::Pointer, 1),
    ("text", Shape::Text, 1),
    ("vertical-text", Shape::VerticalText, 1),
    ("crosshair", Shape::Crosshair, 1),
    ("cell", Shape::Cell, 1),
    ("grab", Shape::Grab, 1),
    ("grabbing", Shape::Grabbing, 1),
    ("all-scroll", Shape::AllScroll, 1),
    ("ew-resize", Shape::EwResize, 1),
    ("ns-resize", Shape::NsResize, 1),
    ("nwse-resize", Shape::NwseResize, 1),
    ("nesw-resize", Shape::NeswResize, 1),
    ("col-resize", Shape::ColResize, 1),
    ("row-resize", Shape::RowResize, 1),
    ("not-allowed", Shape::NotAllowed, 1),
    ("help", Shape::Help, 1),
    ("context-menu", Shape::ContextMenu, 1),
    ("copy", Shape::Copy, 1),
    ("alias", Shape::Alias, 1),
    ("zoom-in", Shape::ZoomIn, 1),
    ("zoom-out", Shape::ZoomOut, 1),
    ("wait", Shape::Wait, 16),
    ("progress", Shape::Progress, 16),
];

/// Generates the complete Xcursor theme directory under `icons_root/<theme_name>` if not already cached.
pub fn generate_theme(icons_root: &Path, config: &CursorConfig, active_theme: &Theme, day: bool) -> std::io::Result<String> {
    let theme_name = config.theme_dir_name(active_theme, day);
    if config.system_theme().is_some() {
        return Ok(theme_name);
    }
    let final_dir = icons_root.join(&theme_name);
    let stamp = final_dir.join(".ready");
    if stamp.is_file() {
        return Ok(theme_name);
    }
    fs::create_dir_all(icons_root)?;
    let tmp_dir = icons_root.join(format!(".tmp-{theme_name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    let cursors_dir = tmp_dir.join("cursors");
    fs::create_dir_all(&cursors_dir)?;

    let palette = config.palette(active_theme, day);
    let sizes = hidpi_sizes(config.size);
    let style = config.style.as_str();

    // Render all 24 shapes in parallel across available cores for instant response (< 40ms).
    let mut rendered: Vec<(&str, Vec<u8>)> = Vec::with_capacity(CANONICAL_SHAPES.len());
    let chunks = 4usize;
    let per = CANONICAL_SHAPES.len().div_ceil(chunks);
    let results: Vec<Vec<(&str, Vec<u8>)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = CANONICAL_SHAPES
            .chunks(per)
            .map(|batch| {
                let sizes = &sizes;
                scope.spawn(move || {
                    batch
                        .iter()
                        .map(|&(name, shape, frames)| {
                            let bytes = encode_xcursor(shape, style, &palette, sizes, frames);
                            (name, bytes)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    for part in results {
        rendered.extend(part);
    }

    for (name, bytes) in rendered {
        let path = cursors_dir.join(name);
        fs::write(&path, bytes)?;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o644));
    }
    for &(alias, target) in SYMLINKS.iter().chain(EXTRA_SYMLINKS.iter()) {
        let link = cursors_dir.join(alias);
        let _ = fs::remove_file(&link);
        symlink(target, &link)?;
    }

    let index = format!(
        "[Icon Theme]\nName=Ashlar Cursor ({})\nComment=Generated by Ashlar OS\nInherits=Adwaita\n",
        style
    );
    fs::write(tmp_dir.join("index.theme"), index)?;
    fs::write(tmp_dir.join(".ready"), b"ok\n")?;

    let _ = fs::remove_dir_all(&final_dir);
    fs::rename(&tmp_dir, &final_dir)?;

    // Clean up older generated cursor directories (keep only the newly built one)
    prune_old_themes(icons_root, &theme_name);
    Ok(theme_name)
}

fn prune_old_themes(icons_root: &Path, keep: &str) {
    for entry in fs::read_dir(icons_root).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(GENERATED_PREFIX) && name != keep {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Writes `~/.local/share/icons/default/index.theme` and `~/.icons/default/index.theme`
/// so XWayland, Qt, SDL, and non-GTK apps inherit the active cursor theme.
fn write_default_inheritance(theme_name: &str) {
    let content = format!("[Icon Theme]\nName=Default\nInherits={theme_name}\n");
    for rel in [".local/share/icons/default/index.theme", ".icons/default/index.theme"] {
        let path = home(rel);
        let _ = write_whole(&path, &content);
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o644));
    }
    // Mirror our generated cursor directory inside ~/.icons too for legacy libXcursor lookup
    if theme_name.starts_with(GENERATED_PREFIX) {
        let target = home(".local/share/icons").join(theme_name);
        let legacy_root = home(".icons");
        let _ = fs::create_dir_all(&legacy_root);
        let legacy_link = legacy_root.join(theme_name);
        let _ = fs::remove_file(&legacy_link);
        let _ = fs::remove_dir_all(&legacy_link);
        let _ = symlink(&target, &legacy_link);
        for entry in fs::read_dir(&legacy_root).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(GENERATED_PREFIX) && name != theme_name {
                let _ = fs::remove_file(entry.path());
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// Updates `wayfire.ini` text with the active cursor theme, size, and `[ashlar-cursor]` animation options.
pub fn wayfire_ini(ini: &str, config: &CursorConfig, theme_name: &str, active_theme: &Theme, day: bool) -> String {
    let pal = config.palette(active_theme, day);
    let color_str = |[r, g, b]: [f64; 3], a: f64| format!("{r:.3} {g:.3} {b:.3} {a:.3}");
    let anim_style = config.effective_animation();
    let intensity = f64::from(config.intensity) / 100.0;
    let speed = config.speed_factor();

    let input_updates = [
        ("cursor_theme", format!("cursor_theme = {theme_name}")),
        ("cursor_size", format!("cursor_size = {}", config.size)),
    ];
    let anim_updates = [
        ("cursor_anim_style", format!("cursor_anim_style = {anim_style}")),
        ("cursor_anim_color", format!("cursor_anim_color = {}", color_str(pal.glow, 1.0))),
        ("cursor_anim_accent", format!("cursor_anim_accent = {}", color_str(pal.highlight, 1.0))),
        ("cursor_anim_click", format!("cursor_anim_click = {}", config.click_effect)),
        ("cursor_anim_trail", format!("cursor_anim_trail = {}", config.trail_effect)),
        ("cursor_anim_shake", format!("cursor_anim_shake = {}", config.shake_locate)),
        ("cursor_anim_intensity", format!("cursor_anim_intensity = {intensity:.2}")),
        ("cursor_anim_speed", format!("cursor_anim_speed = {speed:.2}")),
        ("cursor_anim_size", format!("cursor_anim_size = {}", config.size)),
    ];

    let mut lines: Vec<String> = ini.lines().map(String::from).collect();
    upsert_section(&mut lines, "[input]", &input_updates);
    upsert_section(&mut lines, "[ashlar-cursor]", &anim_updates);
    lines.join("\n") + "\n"
}

fn upsert_section(lines: &mut Vec<String>, header: &str, entries: &[(&str, String)]) {
    let start = lines.iter().position(|line| line.trim() == header);
    let Some(start) = start else {
        if lines.last().is_some_and(|line| !line.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(header.into());
        for (_, rendered) in entries {
            lines.push(rendered.clone());
        }
        return;
    };
    let end = ((start + 1)..lines.len())
        .find(|&i| lines[i].trim_start().starts_with('['))
        .unwrap_or(lines.len());
    let mut insert_at = end;
    while insert_at > start + 1 && lines[insert_at - 1].trim().is_empty() {
        insert_at -= 1;
    }
    for (key, rendered) in entries {
        let prefix = format!("{key} =");
        let alt = format!("{key}=");
        if let Some(pos) = (start + 1..insert_at).find(|&i| {
            let trimmed = lines[i].trim_start();
            trimmed.starts_with(&prefix) || trimmed.starts_with(&alt)
        }) {
            lines[pos] = rendered.clone();
        } else {
            lines.insert(insert_at, rendered.clone());
            insert_at += 1;
        }
    }
}

/// Generates (or reuses cached) cursor theme files and updates default inheritance links.
/// Returns the active Xcursor theme name to write into Wayfire, GTK, and gsettings.
pub fn prepare_theme(config: &CursorConfig, active_theme: &Theme, day: bool) -> String {
    let icons_root = home(".local/share/icons");
    let theme_name = match generate_theme(&icons_root, config, active_theme, day) {
        Ok(name) => name,
        Err(error) => {
            eprintln!("ashlar-cursor: could not generate cursor theme: {error}");
            "Adwaita".into()
        }
    };
    write_default_inheritance(&theme_name);
    theme_name
}

/// Applies cursor theme, size, and compositor animations live across Wayfire, GTK3/4, gsettings,
/// XWayland, and systemd/D-Bus activation environment.
/// Returns the active Xcursor theme name that was applied.
pub fn apply(saved: &Json, active_theme: &Theme, day: bool) -> String {
    let config = CursorConfig::from_settings(saved);
    let theme_name = prepare_theme(&config, active_theme, day);

    // Update GTK3 and GTK4 settings.ini
    for folder in [".config/gtk-3.0", ".config/gtk-4.0"] {
        let path = home(folder).join("settings.ini");
        if let Ok(before) = fs::read_to_string(&path) {
            let updated = update_gtk_ini(&before, &theme_name, config.size);
            if updated != before {
                let _ = write_whole(&path, &updated);
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o644));
            }
        }
    }

    // Update Wayfire config (triggers instant inotify hot-reload of both Xcursor and ashlar-cursor plugin!)
    let wf_path = home(".config/wayfire.ini");
    if let Ok(before) = fs::read_to_string(&wf_path) {
        let updated = wayfire_ini(&before, &config, &theme_name, active_theme, day);
        if updated != before {
            let _ = write_whole(&wf_path, &updated);
            let _ = fs::set_permissions(&wf_path, fs::Permissions::from_mode(0o644));
            let _ = fs::File::options().append(true).open(&wf_path);
        }
    }

    // Update live gsettings + activation environment for GTK4/GTK3/Electron/Chromium/new apps
    let size_text = config.size.to_string();
    for (key, value) in [("cursor-theme", theme_name.as_str()), ("cursor-size", size_text.as_str())] {
        let _ = Command::new("gsettings")
            .args(["set", "org.gnome.desktop.interface", key, value])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|v| !v.is_empty()) {
        let _ = Command::new("dbus-update-activation-environment")
            .args(["--systemd", &format!("XCURSOR_THEME={theme_name}"), &format!("XCURSOR_SIZE={size_text}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    theme_name
}

/// Inserts or replaces `gtk-cursor-theme-name` and `gtk-cursor-theme-size` inside a GTK `settings.ini`.
pub fn update_gtk_ini(ini: &str, theme_name: &str, size: u32) -> String {
    let mut lines: Vec<String> = ini
        .lines()
        .filter(|line| !line.starts_with("gtk-cursor-theme-name=") && !line.starts_with("gtk-cursor-theme-size="))
        .map(String::from)
        .collect();
    lines.push(format!("gtk-cursor-theme-name={theme_name}"));
    lines.push(format!("gtk-cursor-theme-size={size}"));
    lines.join("\n") + "\n"
}

// ---- Live Preview Rendering (for Ashlar Settings, premultiplied RGBA bytes)

/// Renders a crisp live preview of any cursor shape & style in premultiplied RGBA bytes
/// (ready for `gtk::texture_from_pixels`). `phase` in `[0.0, 1.0)` drives animated shapes.
pub fn render_preview_rgba(
    shape: Shape,
    style: &str,
    palette: &Palette,
    size: u32,
    phase: f64,
) -> (usize, usize, Vec<u8>) {
    let side = size.clamp(16, 160) as usize;
    let (_, _, argb) = render_shape_argb(shape, style, palette, side as u32, phase);
    let mut rgba = Vec::with_capacity(side * side * 4);
    for px in argb {
        let a = ((px >> 24) & 0xff) as u8;
        let r = ((px >> 16) & 0xff) as u8;
        let g = ((px >> 8) & 0xff) as u8;
        let b = (px & 0xff) as u8;
        rgba.extend_from_slice(&[r, g, b, a]);
    }
    (side, side, rgba)
}

// ---- Binary Xcursor Encoder (`Xcur` v1.0)

const XCUR_IMAGE_TYPE: u32 = 0xfffd_0002;
const XCUR_IMAGE_VERSION: u32 = 1;

fn encode_xcursor(shape: Shape, style: &str, palette: &Palette, sizes: &[u32], frames: usize) -> Vec<u8> {
    let frames = frames.max(1);
    let delay_ms = 50u32;
    let total_images = sizes.len() * frames;
    let header_size = 16usize;
    let toc_size = total_images * 12;
    let mut chunks: Vec<(u32, u32, u32, u32, u32, Vec<u32>)> = Vec::with_capacity(total_images);

    for &sz in sizes {
        for frame in 0..frames {
            let phase = frame as f64 / frames as f64;
            let (xhot, yhot, pixels) = render_shape_argb(shape, style, palette, sz, phase);
            chunks.push((sz, xhot, yhot, delay_ms, sz, pixels));
        }
    }

    let total_bytes: usize = header_size + toc_size + chunks.iter().map(|c| 36 + c.5.len() * 4).sum::<usize>();
    let mut out = Vec::with_capacity(total_bytes);

    // File header
    out.extend_from_slice(b"Xcur");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&0x0001_0000u32.to_le_bytes());
    out.extend_from_slice(&(total_images as u32).to_le_bytes());

    // TOC
    let mut offset = (header_size + toc_size) as u32;
    for chunk in &chunks {
        out.extend_from_slice(&XCUR_IMAGE_TYPE.to_le_bytes());
        out.extend_from_slice(&chunk.0.to_le_bytes()); // nominal size
        out.extend_from_slice(&offset.to_le_bytes());
        offset += 36 + (chunk.5.len() as u32) * 4;
    }

    // Image chunks
    for (nominal, xhot, yhot, delay, side, pixels) in chunks {
        out.extend_from_slice(&36u32.to_le_bytes());
        out.extend_from_slice(&XCUR_IMAGE_TYPE.to_le_bytes());
        out.extend_from_slice(&nominal.to_le_bytes());
        out.extend_from_slice(&XCUR_IMAGE_VERSION.to_le_bytes());
        out.extend_from_slice(&side.to_le_bytes());
        out.extend_from_slice(&side.to_le_bytes());
        out.extend_from_slice(&xhot.min(side - 1).to_le_bytes());
        out.extend_from_slice(&yhot.min(side - 1).to_le_bytes());
        out.extend_from_slice(&delay.to_le_bytes());
        for px in pixels {
            out.extend_from_slice(&px.to_le_bytes());
        }
    }
    out
}

// ---- Analytic 2D SDF Procedural Cursor Renderer

/// Renders one cursor frame into premultiplied ARGB `u32` pixels + `(xhot, yhot)`.
fn render_shape_argb(shape: Shape, style: &str, pal: &Palette, size: u32, phase: f64) -> (u32, u32, Vec<u32>) {
    let s = size.max(16) as usize;
    let sf = s as f64;
    let (hx, hy) = hotspot_norm(shape, style);
    let xhot = (hx * sf).round().clamp(0.0, sf - 1.0) as u32;
    let yhot = (hy * sf).round().clamp(0.0, sf - 1.0) as u32;

    const OFFSETS: [(f64, f64); 4] = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];
    let px_unit = 1.0 / sf;
    let mut pixels = vec![0u32; s * s];

    for y in 0..s {
        for x in 0..s {
            let mut acc = [0.0f64; 4]; // premultiplied R, G, B, A
            for &(ox, oy) in &OFFSETS {
                let u = (x as f64 + ox) / sf;
                let v = (y as f64 + oy) / sf;
                let sample = eval_shape(shape, style, pal, u, v, px_unit, phase);
                acc[0] += sample[0];
                acc[1] += sample[1];
                acc[2] += sample[2];
                acc[3] += sample[3];
            }
            let a = (acc[3] * 0.25).clamp(0.0, 1.0);
            let r = (acc[0] * 0.25).clamp(0.0, a);
            let g = (acc[1] * 0.25).clamp(0.0, a);
            let b = (acc[2] * 0.25).clamp(0.0, a);
            let au = (a * 255.0).round() as u32;
            let ru = (r * 255.0).round() as u32;
            let gu = (g * 255.0).round() as u32;
            let bu = (b * 255.0).round() as u32;
            pixels[y * s + x] = (au << 24) | (ru << 16) | (gu << 8) | bu;
        }
    }
    (xhot, yhot, pixels)
}

fn hotspot_norm(shape: Shape, style: &str) -> (f64, f64) {
    match shape {
        Shape::Default | Shape::Help | Shape::ContextMenu | Shape::Copy | Shape::Alias | Shape::Progress => {
            if style == "ring" { (0.50, 0.50) } else { (0.15, 0.08) }
        }
        Shape::Pointer => {
            if style == "ring" { (0.50, 0.50) } else { (0.37, 0.11) }
        }
        Shape::ZoomIn | Shape::ZoomOut => (0.42, 0.42),
        _ => (0.50, 0.50),
    }
}

/// Evaluates one subpixel in premultiplied RGBA `[r, g, b, a]`
fn eval_shape(shape: Shape, style: &str, pal: &Palette, u: f64, v: f64, px: f64, phase: f64) -> [f64; 4] {
    match shape {
        Shape::Default => eval_pointer_arrow(style, pal, u, v, px),
        Shape::Pointer => eval_hand_pointer(style, pal, u, v, px),
        Shape::Text => eval_ibeam(pal, u, v, px, false),
        Shape::VerticalText => eval_ibeam(pal, u, v, px, true),
        Shape::Crosshair => eval_crosshair(pal, u, v, px),
        Shape::Cell => eval_cell_plus(pal, u, v, px),
        Shape::Grab => eval_grab_hand(pal, u, v, px, false),
        Shape::Grabbing => eval_grab_hand(pal, u, v, px, true),
        Shape::AllScroll => eval_four_way(pal, u, v, px),
        Shape::EwResize => eval_double_arrow(pal, u, v, px, 0.0),
        Shape::NsResize => eval_double_arrow(pal, u, v, px, std::f64::consts::FRAC_PI_2),
        Shape::NwseResize => eval_double_arrow(pal, u, v, px, std::f64::consts::FRAC_PI_4),
        Shape::NeswResize => eval_double_arrow(pal, u, v, px, -std::f64::consts::FRAC_PI_4),
        Shape::ColResize => eval_split_resize(pal, u, v, px, false),
        Shape::RowResize => eval_split_resize(pal, u, v, px, true),
        Shape::NotAllowed => eval_not_allowed(pal, u, v, px),
        Shape::Help => {
            let base = eval_pointer_arrow(style, pal, u, v, px);
            let badge = eval_badge_help(pal, u, v, px);
            over(badge, base)
        }
        Shape::ContextMenu => {
            let base = eval_pointer_arrow(style, pal, u, v, px);
            let badge = eval_badge_menu(pal, u, v, px);
            over(badge, base)
        }
        Shape::Copy => {
            let base = eval_pointer_arrow(style, pal, u, v, px);
            let badge = eval_badge_copy(pal, u, v, px);
            over(badge, base)
        }
        Shape::Alias => {
            let base = eval_pointer_arrow(style, pal, u, v, px);
            let badge = eval_badge_alias(pal, u, v, px);
            over(badge, base)
        }
        Shape::ZoomIn => eval_zoom(pal, u, v, px, true),
        Shape::ZoomOut => eval_zoom(pal, u, v, px, false),
        Shape::Wait => eval_wait_pulse(pal, u, v, px, phase),
        Shape::Progress => {
            let base = eval_pointer_arrow(style, pal, u, v, px);
            let bar = eval_progress_bar(pal, u, v, px, phase);
            over(bar, base)
        }
    }
}

/// Renders the primary arrow pointer in any of the 8 signature Ashlar styles
fn eval_pointer_arrow(style: &str, pal: &Palette, u: f64, v: f64, px: f64) -> [f64; 4] {
    if style == "ring" {
        return eval_halo_ring_pointer(pal, u, v, px, false);
    }

    let (d, shadow_d, facet_side, gloss_band) = pointer_sdf(style, u, v);
    let border_w = (0.046_f64).max(px * 1.15);
    let aa = (px * 0.72).max(0.008);

    let mut out = [0.0; 4];
    let shadow_alpha = smooth_cov(shadow_d, 0.068) * pal.shadow_alpha;
    if shadow_alpha > 0.001 {
        out = over(premul([0.02, 0.05, 0.10], shadow_alpha), out);
    }

    if matches!(style, "glass" | "crystal" | "aero") {
        let glow_alpha = smooth_cov(d - 0.032, 0.062) * 0.24 * pal.specular;
        if glow_alpha > 0.001 {
            out = over(premul(pal.glow, glow_alpha), out);
        }
    }

    let outer_cov = smooth_cov(d - border_w, aa);
    if outer_cov > 0.001 {
        let border_col = if style == "glass" {
            let tip_light = (1.0 - hypot(u - 0.18, v - 0.14) * 1.6).clamp(0.0, 1.0);
            mix_rgb(pal.border, pal.highlight, tip_light * 0.28)
        } else {
            pal.border
        };
        out = over(premul(border_col, outer_cov * 0.96), out);
    }

    let inner_cov = smooth_cov(d, aa);
    if inner_cov > 0.001 {
        let grad_t = ((v - 0.08) / 0.76).clamp(0.0, 1.0);
        let mut col = mix_rgb(
            mix_rgb(pal.fill, pal.highlight, 0.26),
            mix_rgb(pal.fill, pal.glow, 0.26),
            grad_t,
        );

        match style {
            "glass" => {
                let rim = smooth_cov((d + 0.024).abs() - 0.016, aa * 1.3);
                let top_left_beam = (1.0 - ((u - 0.16) * 0.9 + (v - 0.10) * 1.1)).clamp(0.0, 1.0);
                col = mix_rgb(col, pal.highlight, rim * (0.28 + 0.42 * top_left_beam) * pal.specular);
                let sheen = ((0.44 - v - (u - 0.16) * 0.45) * 3.8).clamp(0.0, 1.0);
                col = mix_rgb(col, pal.highlight, sheen * 0.24 * pal.specular);
            }
            "crystal" => {
                let left_plane = mix_rgb(pal.fill, pal.highlight, 0.40);
                let right_plane = mix_rgb(pal.fill, pal.glow, 0.42);
                let blend = (0.5 + facet_side / (px * 2.2).max(0.02)).clamp(0.0, 1.0);
                col = mix_rgb(right_plane, left_plane, blend);
                let ridge = (1.0 - facet_side.abs() / (px * 2.5).max(0.022)).clamp(0.0, 1.0);
                col = mix_rgb(col, pal.highlight, ridge * 0.48 * pal.specular);
            }
            "aero" => {
                let top_half = mix_rgb(pal.fill, pal.highlight, 0.36);
                let bot_half = mix_rgb(pal.fill, pal.glow, 0.34);
                col = mix_rgb(bot_half, top_half, gloss_band);
                let rim = smooth_cov((d + 0.022).abs() - 0.015, aa * 1.2);
                col = mix_rgb(col, pal.highlight, rim * 0.50 * pal.specular);
            }
            "precision" => {
                let tip_glow = (1.0 - hypot(u - 0.16, v - 0.12) * 4.5).clamp(0.0, 1.0);
                col = mix_rgb(col, pal.glow, tip_glow * 0.52);
            }
            "soft" => {
                let pillow = (-d / 0.18).clamp(0.0, 1.0);
                let top_light = (1.0 - ((u - 0.20) + (v - 0.18)) * 1.1).clamp(0.0, 1.0);
                col = mix_rgb(col, pal.highlight, pillow * top_light * 0.35 * pal.specular);
            }
            "minimal" => {
                let rim = smooth_cov((d + 0.022).abs() - 0.014, aa * 1.2);
                col = mix_rgb(col, pal.highlight, rim * 0.32 * pal.specular);
            }
            _ => {
                let sheen = (1.0 - grad_t) * 0.14 * pal.specular;
                col = mix_rgb(col, pal.highlight, sheen);
            }
        }

        let fill_a = if style == "glass" { pal.fill_alpha } else { pal.fill_alpha.max(0.95) };
        out = over(premul(col, inner_cov * fill_a), out);
    }
    out
}

/// Returns `(signed_distance, shadow_signed_distance, crystal_spine_signed, aero_gloss_factor)`
fn pointer_sdf(style: &str, u: f64, v: f64) -> (f64, f64, f64, f64) {
    const GLASS_POLY: [(f64, f64); 7] = [
        (0.15, 0.08),
        (0.15, 0.78),
        (0.32, 0.62),
        (0.47, 0.90),
        (0.57, 0.85),
        (0.43, 0.58),
        (0.68, 0.56),
    ];
    const CLASSIC_POLY: [(f64, f64); 7] = [
        (0.15, 0.08),
        (0.15, 0.79),
        (0.31, 0.64),
        (0.44, 0.90),
        (0.53, 0.86),
        (0.40, 0.60),
        (0.66, 0.60),
    ];
    const CRYSTAL_POLY: [(f64, f64); 6] = [
        (0.15, 0.08),
        (0.19, 0.79),
        (0.38, 0.62),
        (0.55, 0.88),
        (0.48, 0.57),
        (0.74, 0.51),
    ];
    const MINIMAL_POLY: [(f64, f64); 4] = [
        (0.15, 0.08),
        (0.20, 0.79),
        (0.42, 0.56),
        (0.76, 0.47),
    ];
    const AERO_POLY: [(f64, f64); 7] = [
        (0.15, 0.08),
        (0.15, 0.77),
        (0.33, 0.60),
        (0.46, 0.89),
        (0.58, 0.84),
        (0.45, 0.56),
        (0.69, 0.54),
    ];
    const PRECISION_POLY: [(f64, f64); 7] = [
        (0.15, 0.08),
        (0.18, 0.75),
        (0.31, 0.61),
        (0.42, 0.90),
        (0.49, 0.87),
        (0.38, 0.58),
        (0.57, 0.53),
    ];
    const SOFT_POLY: [(f64, f64); 4] = [
        (0.20, 0.14),
        (0.23, 0.74),
        (0.43, 0.59),
        (0.69, 0.51),
    ];

    let eval_at = |x: f64, y: f64| match style {
        "crystal" => sdf_polygon(x, y, &CRYSTAL_POLY),
        "classic" => sdf_polygon(x, y, &CLASSIC_POLY),
        "minimal" => {
            let poly = sdf_polygon(x, y, &MINIMAL_POLY);
            let scoop = 0.20 - hypot(x - 0.55, y - 0.72);
            poly.max(scoop) - 0.012
        }
        "aero" => sdf_polygon(x, y, &AERO_POLY) - 0.008,
        "precision" => sdf_polygon(x, y, &PRECISION_POLY),
        "soft" => sdf_polygon(x, y, &SOFT_POLY) - 0.056,
        _ => sdf_polygon(x, y, &GLASS_POLY) - 0.006,
    };

    let d = eval_at(u, v);
    let sd = eval_at(u - 0.032, v - 0.048);
    let (ax, ay, bx, by) = (0.15, 0.08, 0.44, 0.66);
    let spine = ((bx - ax) * (v - ay) - (by - ay) * (u - ax)) / hypot(bx - ax, by - ay);
    let gloss = smoothstep(0.48, 0.34, v + (u - 0.15) * 0.25);
    (d, sd, spine, gloss)
}

/// Halo Ring style pointer: precision glass ring + glowing center dot
fn eval_halo_ring_pointer(pal: &Palette, u: f64, v: f64, px: f64, interactive: bool) -> [f64; 4] {
    let aa = (px * 0.75).max(0.01);
    let r = hypot(u - 0.5, v - 0.5);
    let r_shadow = hypot(u - 0.52, v - 0.54);
    let outer_r = if interactive { 0.36 } else { 0.31 };
    let ring_w = if interactive { 0.072 } else { 0.060 };

    let mut out = [0.0; 4];
    let sh = smooth_cov((r_shadow - outer_r).abs() - ring_w * 0.6, 0.055) * pal.shadow_alpha * 0.75;
    out = over(premul([0.02, 0.05, 0.10], sh), out);

    let glow = smooth_cov((r - outer_r).abs() - ring_w * 0.9, 0.095) * 0.32 * pal.specular;
    out = over(premul(pal.glow, glow), out);

    let disc = smooth_cov(r - (outer_r - ring_w * 0.4), aa);
    if disc > 0.001 {
        let interior = mix_rgb(pal.fill, pal.glow, if interactive { 0.36 } else { 0.18 });
        out = over(premul(interior, disc * if interactive { 0.32 } else { 0.18 }), out);
    }

    let border_cov = smooth_cov((r - outer_r).abs() - ring_w * 0.75, aa);
    out = over(premul(pal.border, border_cov * 0.92), out);

    let ring_cov = smooth_cov((r - outer_r).abs() - ring_w * 0.42, aa);
    if ring_cov > 0.001 {
        let top_left = (0.5 - ((u - 0.5) + (v - 0.5)) * 1.1).clamp(0.0, 1.0);
        let col = mix_rgb(if interactive { pal.glow } else { pal.fill }, pal.highlight, top_left * 0.75 * pal.specular);
        out = over(premul(col, ring_cov * 0.95), out);
    }

    let dot_r = if interactive { 0.088 } else { 0.068 };
    let dot_bd = smooth_cov(r - (dot_r + 0.028), aa);
    out = over(premul(pal.border, dot_bd * 0.95), out);
    let dot_in = smooth_cov(r - dot_r, aa);
    out = over(premul(if interactive { pal.highlight } else { pal.glow }, dot_in), out);
    out
}

/// Sculpted pointing hand (`pointer` / `hand2`)
fn eval_hand_pointer(style: &str, pal: &Palette, u: f64, v: f64, px: f64) -> [f64; 4] {
    if style == "ring" {
        return eval_halo_ring_pointer(pal, u, v, px, true);
    }
    let aa = (px * 0.75).max(0.01);
    let hand_sdf = |x: f64, y: f64| {
        let index = sdf_capsule(x, y, 0.37, 0.14, 0.37, 0.54, 0.072);
        let middle = sdf_capsule(x, y, 0.50, 0.37, 0.50, 0.56, 0.066);
        let ring = sdf_capsule(x, y, 0.62, 0.40, 0.62, 0.58, 0.063);
        let pinky = sdf_capsule(x, y, 0.73, 0.46, 0.73, 0.62, 0.056);
        let thumb = sdf_capsule(x, y, 0.22, 0.47, 0.34, 0.63, 0.068);
        let palm = sdf_rounded_box(x - 0.52, y - 0.67, 0.22, 0.16, 0.11);
        index.min(middle).min(ring).min(pinky).min(thumb).min(palm)
    };
    let d = hand_sdf(u, v);
    let sd = hand_sdf(u - 0.03, v - 0.045);
    let border_w = (0.044_f64).max(px * 1.1);

    let mut out = [0.0; 4];
    out = over(premul([0.02, 0.05, 0.10], smooth_cov(sd, 0.06) * pal.shadow_alpha), out);
    out = over(premul(pal.border, smooth_cov(d - border_w, aa) * 0.96), out);
    let inner = smooth_cov(d, aa);
    if inner > 0.001 {
        let grad = ((v - 0.12) / 0.72).clamp(0.0, 1.0);
        let mut col = mix_rgb(mix_rgb(pal.fill, pal.highlight, 0.24), mix_rgb(pal.fill, pal.glow, 0.24), grad);
        let cuff = smoothstep(0.73, 0.80, v);
        col = mix_rgb(col, pal.glow, cuff * 0.45);
        out = over(premul(col, inner * pal.fill_alpha.max(0.92)), out);
    }
    for &fx in &[0.435, 0.56, 0.675] {
        let groove = sdf_capsule(u, v, fx, 0.44, fx, 0.58, 0.012);
        out = over(premul(pal.border, smooth_cov(groove, aa) * 0.45), out);
    }
    out
}

/// Crisp I-beam text cursor (horizontal or vertical)
fn eval_ibeam(pal: &Palette, u: f64, v: f64, px: f64, vertical: bool) -> [f64; 4] {
    let (x, y) = if vertical { (v, u) } else { (u, v) };
    let aa = (px * 0.72).max(0.009);
    let stem = sdf_capsule(x, y, 0.5, 0.16, 0.5, 0.84, 0.036);
    let top_l = sdf_capsule(x, y, 0.34, 0.15, 0.50, 0.17, 0.034);
    let top_r = sdf_capsule(x, y, 0.50, 0.17, 0.66, 0.15, 0.034);
    let bot_l = sdf_capsule(x, y, 0.34, 0.85, 0.50, 0.83, 0.034);
    let bot_r = sdf_capsule(x, y, 0.50, 0.83, 0.66, 0.85, 0.034);
    let d = stem.min(top_l).min(top_r).min(bot_l).min(bot_r);
    let border_w = (0.044_f64).max(px * 1.15);

    let mut out = [0.0; 4];
    out = over(premul(pal.border, smooth_cov(d - border_w, aa) * 0.95), out);
    let inner = smooth_cov(d, aa);
    let caps = smoothstep(0.32, 0.16, (y - 0.5).abs() * 2.0);
    let col = mix_rgb(pal.glow, pal.fill, caps * 0.75);
    out = over(premul(col, inner), out);
    out
}

/// Precision crosshair with open center + glowing dot
fn eval_crosshair(pal: &Palette, u: f64, v: f64, px: f64) -> [f64; 4] {
    let aa = (px * 0.72).max(0.009);
    let arm_w = (0.032_f64).max(px * 0.85);
    let arms = sdf_capsule(u, v, 0.14, 0.5, 0.40, 0.5, arm_w)
        .min(sdf_capsule(u, v, 0.60, 0.5, 0.86, 0.5, arm_w))
        .min(sdf_capsule(u, v, 0.5, 0.14, 0.5, 0.40, arm_w))
        .min(sdf_capsule(u, v, 0.5, 0.60, 0.5, 0.86, arm_w));
    let dot = hypot(u - 0.5, v - 0.5) - 0.038;
    let border_w = (0.038_f64).max(px * 1.0);

    let mut out = [0.0; 4];
    out = over(premul(pal.border, smooth_cov(arms.min(dot) - border_w, aa) * 0.94), out);
    out = over(premul(pal.fill, smooth_cov(arms, aa)), out);
    out = over(premul(pal.glow, smooth_cov(dot, aa)), out);
    out
}

/// Spreadsheet cell thick plus
fn eval_cell_plus(pal: &Palette, u: f64, v: f64, px: f64) -> [f64; 4] {
    let aa = (px * 0.72).max(0.009);
    let h = sdf_rounded_box(u - 0.5, v - 0.5, 0.34, 0.095, 0.03);
    let vt = sdf_rounded_box(u - 0.5, v - 0.5, 0.095, 0.34, 0.03);
    let d = h.min(vt);
    let border_w = (0.044_f64).max(px * 1.15);

    let mut out = [0.0; 4];
    out = over(premul(pal.border, smooth_cov(d - border_w, aa) * 0.96), out);
    out = over(premul(pal.fill, smooth_cov(d, aa)), out);
    out
}

/// Open / closed grab hand
fn eval_grab_hand(pal: &Palette, u: f64, v: f64, px: f64, closed: bool) -> [f64; 4] {
    let aa = (px * 0.75).max(0.01);
    let f_top = if closed { 0.34 } else { 0.21 };
    let sdf = |x: f64, y: f64| {
        let f1 = sdf_capsule(x, y, 0.33, f_top + 0.04, 0.34, 0.54, 0.062);
        let f2 = sdf_capsule(x, y, 0.46, f_top, 0.46, 0.54, 0.064);
        let f3 = sdf_capsule(x, y, 0.59, f_top + 0.02, 0.58, 0.55, 0.062);
        let f4 = sdf_capsule(x, y, 0.71, f_top + 0.08, 0.69, 0.58, 0.056);
        let thumb = if closed {
            sdf_capsule(x, y, 0.26, 0.46, 0.40, 0.56, 0.064)
        } else {
            sdf_capsule(x, y, 0.20, 0.45, 0.34, 0.62, 0.064)
        };
        let palm = sdf_rounded_box(x - 0.50, y - 0.65, 0.21, 0.16, 0.11);
        f1.min(f2).min(f3).min(f4).min(thumb).min(palm)
    };
    let d = sdf(u, v);
    let sd = sdf(u - 0.028, v - 0.042);
    let border_w = (0.044_f64).max(px * 1.1);

    let mut out = [0.0; 4];
    out = over(premul([0.02, 0.05, 0.10], smooth_cov(sd, 0.06) * pal.shadow_alpha), out);
    out = over(premul(pal.border, smooth_cov(d - border_w, aa) * 0.96), out);
    let inner = smooth_cov(d, aa);
    let col = mix_rgb(pal.fill, pal.glow, if closed { 0.22 } else { 0.10 });
    out = over(premul(col, inner * pal.fill_alpha.max(0.92)), out);
    out
}

/// 4-way move/scroll compass arrow
fn eval_four_way(pal: &Palette, u: f64, v: f64, px: f64) -> [f64; 4] {
    let aa = (px * 0.72).max(0.009);
    let d = double_arrow_sdf(u, v, 0.0).min(double_arrow_sdf(u, v, std::f64::consts::FRAC_PI_2));
    let border_w = (0.042_f64).max(px * 1.1);
    let mut out = [0.0; 4];
    out = over(premul(pal.border, smooth_cov(d - border_w, aa) * 0.96), out);
    out = over(premul(pal.fill, smooth_cov(d, aa) * pal.fill_alpha.max(0.94)), out);
    let core = smooth_cov(hypot(u - 0.5, v - 0.5) - 0.062, aa);
    out = over(premul(pal.glow, core), out);
    out
}

fn double_arrow_sdf(u: f64, v: f64, angle: f64) -> f64 {
    let (ca, sa) = (angle.cos(), angle.sin());
    let dx = u - 0.5;
    let dy = v - 0.5;
    let rx = dx * ca + dy * sa;
    let ry = -dx * sa + dy * ca;
    let x = rx.abs();
    let y = ry.abs();
    let shaft = sdf_rounded_box(x, y, 0.24, 0.046, 0.015);
    let head = sdf_polygon(x, y, &[(0.40, 0.0), (0.20, 0.17), (0.20, 0.0)]);
    shaft.min(head)
}

fn eval_double_arrow(pal: &Palette, u: f64, v: f64, px: f64, angle: f64) -> [f64; 4] {
    let aa = (px * 0.72).max(0.009);
    let d = double_arrow_sdf(u, v, angle);
    let sd = double_arrow_sdf(u - 0.025, v - 0.035, angle);
    let border_w = (0.042_f64).max(px * 1.1);
    let mut out = [0.0; 4];
    out = over(premul([0.02, 0.05, 0.10], smooth_cov(sd, 0.055) * pal.shadow_alpha), out);
    out = over(premul(pal.border, smooth_cov(d - border_w, aa) * 0.96), out);
    let col = mix_rgb(pal.fill, pal.highlight, 0.18);
    out = over(premul(col, smooth_cov(d, aa) * pal.fill_alpha.max(0.94)), out);
    out
}

fn eval_split_resize(pal: &Palette, u: f64, v: f64, px: f64, horizontal_bar: bool) -> [f64; 4] {
    let (x, y) = if horizontal_bar { (v, u) } else { (u, v) };
    let aa = (px * 0.72).max(0.009);
    let bar = sdf_rounded_box(x - 0.5, y - 0.5, 0.036, 0.34, 0.018);
    let arrows = double_arrow_sdf(x, y, 0.0);
    let d = bar.min(arrows);
    let border_w = (0.040_f64).max(px * 1.05);
    let mut out = [0.0; 4];
    out = over(premul(pal.border, smooth_cov(d - border_w, aa) * 0.96), out);
    out = over(premul(pal.fill, smooth_cov(arrows, aa)), out);
    out = over(premul(pal.glow, smooth_cov(bar, aa)), out);
    out
}

/// Prohibited / Not-allowed glass disc with crisp diagonal slash
fn eval_not_allowed(pal: &Palette, u: f64, v: f64, px: f64) -> [f64; 4] {
    let aa = (px * 0.75).max(0.01);
    let r = hypot(u - 0.5, v - 0.5);
    let ring = (r - 0.31).abs() - 0.056;
    let slash = sdf_capsule(u, v, 0.28, 0.28, 0.72, 0.72, 0.052);
    let d = ring.min(slash);
    let border_w = (0.038_f64).max(px * 1.0);
    let red = [0.90, 0.28, 0.32];

    let mut out = [0.0; 4];
    out = over(premul([0.02, 0.04, 0.08], smooth_cov(r - 0.34, 0.06) * pal.shadow_alpha * 0.6), out);
    out = over(premul([0.96, 0.98, 1.0], smooth_cov(d - border_w, aa) * 0.96), out);
    out = over(premul(red, smooth_cov(d, aa)), out);
    out
}

/// Zoom-in / Zoom-out frosted glass magnifier
fn eval_zoom(pal: &Palette, u: f64, v: f64, px: f64, zoom_in: bool) -> [f64; 4] {
    let aa = (px * 0.75).max(0.01);
    let r = hypot(u - 0.42, v - 0.42);
    let ring = (r - 0.25).abs() - 0.048;
    let handle = sdf_capsule(u, v, 0.61, 0.61, 0.84, 0.84, 0.062);
    let frame = ring.min(handle);
    let border_w = (0.038_f64).max(px * 1.0);

    let mut out = [0.0; 4];
    let lens = smooth_cov(r - 0.22, aa);
    out = over(premul(mix_rgb(pal.fill, pal.highlight, 0.45), lens * 0.38), out);
    out = over(premul(pal.border, smooth_cov(frame - border_w, aa) * 0.96), out);
    out = over(premul(pal.fill, smooth_cov(frame, aa)), out);
    let hbar = sdf_capsule(u, v, 0.31, 0.42, 0.53, 0.42, 0.034);
    let sign = if zoom_in { hbar.min(sdf_capsule(u, v, 0.42, 0.31, 0.42, 0.53, 0.034)) } else { hbar };
    out = over(premul(pal.border, smooth_cov(sign - 0.022, aa) * 0.9), out);
    out = over(premul(pal.glow, smooth_cov(sign, aa)), out);
    out
}

/// Animated Ashlar `wait` cursor: frosted glass ring with a smooth sweeping Aurora light wave
fn eval_wait_pulse(pal: &Palette, u: f64, v: f64, px: f64, phase: f64) -> [f64; 4] {
    let aa = (px * 0.75).max(0.01);
    let dx = u - 0.5;
    let dy = v - 0.5;
    let r = hypot(dx, dy);
    let breathe = 0.022 * (phase * std::f64::consts::TAU).sin();
    let ring_r = 0.30 + breathe;
    let ring_d = (r - ring_r).abs() - 0.068;

    let mut out = [0.0; 4];
    let aura = smooth_cov(r - (ring_r + 0.12), 0.12) * (0.20 + 0.12 * (phase * std::f64::consts::TAU).cos());
    out = over(premul(pal.glow, aura), out);

    let inner = smooth_cov(r - (ring_r - 0.04), aa);
    out = over(premul(mix_rgb(pal.fill, pal.glow, 0.25), inner * 0.26), out);

    let border = smooth_cov(ring_d - (0.034_f64).max(px * 0.95), aa);
    out = over(premul(pal.border, border * 0.88), out);

    let cov = smooth_cov(ring_d, aa);
    if cov > 0.001 {
        let angle = dy.atan2(dx).rem_euclid(std::f64::consts::TAU);
        let head = phase * std::f64::consts::TAU;
        let diff = (angle - head + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
        let wave = (-diff * diff * 1.45).exp();
        let col = mix_rgb(mix_rgb(pal.fill, pal.glow, 0.45), pal.highlight, wave * 0.92);
        let alpha = 0.58 + 0.42 * wave;
        out = over(premul(col, cov * alpha), out);
    }

    let diamond = (dx.abs() + dy.abs()) - (0.095 + breathe * 0.7);
    out = over(premul(pal.border, smooth_cov(diamond - 0.025, aa) * 0.85), out);
    let jewel_col = mix_rgb(pal.glow, pal.highlight, 0.5 + 0.35 * (phase * std::f64::consts::TAU).sin());
    out = over(premul(jewel_col, smooth_cov(diamond, aa)), out);
    out
}

/// Animated Ashlar `progress` badge: compact frosted pill with Ashlar's signature sweeping thin light bar
fn eval_progress_bar(pal: &Palette, u: f64, v: f64, px: f64, phase: f64) -> [f64; 4] {
    let aa = (px * 0.75).max(0.01);
    let cx = 0.70;
    let cy = 0.78;
    let hw = 0.22;
    let hh = 0.085;
    let pill = sdf_rounded_box(u - cx, v - cy, hw, hh, hh);
    let border_w = (0.032_f64).max(px * 0.9);

    let mut out = [0.0; 4];
    out = over(premul(pal.border, smooth_cov(pill - border_w, aa) * 0.92), out);
    let cov = smooth_cov(pill, aa);
    if cov > 0.001 {
        let sweep = -1.3 + phase * 2.6;
        let local_x = (u - cx) / hw;
        let dist = (local_x - sweep).abs();
        let beam = (-dist * dist * 4.2).exp();
        let col = mix_rgb(mix_rgb(pal.fill, pal.glow, 0.40), pal.highlight, beam * 0.95);
        out = over(premul(col, cov * (0.68 + 0.32 * beam)), out);
    }
    out
}

fn eval_badge_disc(pal: &Palette, tint: [f64; 3], u: f64, v: f64, px: f64) -> ([f64; 4], f64, f64) {
    let aa = (px * 0.75).max(0.01);
    let (cx, cy, rad) = (0.72, 0.74, 0.19);
    let r = hypot(u - cx, v - cy);
    let mut out = [0.0; 4];
    out = over(premul([0.02, 0.05, 0.10], smooth_cov(r - (rad + 0.03), 0.05) * 0.35), out);
    out = over(premul(pal.border, smooth_cov(r - (rad + 0.034), aa) * 0.95), out);
    let inner = smooth_cov(r - rad, aa);
    let col = mix_rgb(tint, pal.highlight, (0.5 - (v - cy) * 2.0).clamp(0.0, 0.45));
    out = over(premul(col, inner), out);
    (out, u - cx, v - cy)
}

fn eval_badge_copy(pal: &Palette, u: f64, v: f64, px: f64) -> [f64; 4] {
    let aa = (px * 0.75).max(0.01);
    let (mut out, dx, dy) = eval_badge_disc(pal, [0.22, 0.68, 0.48], u, v, px);
    let plus = sdf_capsule(dx, dy, -0.09, 0.0, 0.09, 0.0, 0.028)
        .min(sdf_capsule(dx, dy, 0.0, -0.09, 0.0, 0.09, 0.028));
    out = over(premul([1.0, 1.0, 1.0], smooth_cov(plus, aa)), out);
    out
}

fn eval_badge_alias(pal: &Palette, u: f64, v: f64, px: f64) -> [f64; 4] {
    let aa = (px * 0.75).max(0.01);
    let (mut out, dx, dy) = eval_badge_disc(pal, pal.glow, u, v, px);
    let stem = sdf_capsule(dx, dy, -0.07, 0.07, 0.07, -0.07, 0.026);
    let h1 = sdf_capsule(dx, dy, -0.02, -0.07, 0.07, -0.07, 0.024);
    let h2 = sdf_capsule(dx, dy, 0.07, -0.07, 0.07, 0.02, 0.024);
    out = over(premul([1.0, 1.0, 1.0], smooth_cov(stem.min(h1).min(h2), aa)), out);
    out
}

fn eval_badge_help(pal: &Palette, u: f64, v: f64, px: f64) -> [f64; 4] {
    let aa = (px * 0.75).max(0.01);
    let (mut out, dx, dy) = eval_badge_disc(pal, pal.glow, u, v, px);
    let arc = ((hypot(dx, dy + 0.04) - 0.055).abs() - 0.022).max(if dy > -0.02 && dx < 0.0 { 0.1 } else { -1.0 });
    let stem = sdf_capsule(dx, dy, 0.0, 0.01, 0.0, 0.045, 0.022);
    let dot = hypot(dx, dy - 0.105) - 0.024;
    out = over(premul([1.0, 1.0, 1.0], smooth_cov(arc.min(stem).min(dot), aa)), out);
    out
}

fn eval_badge_menu(pal: &Palette, u: f64, v: f64, px: f64) -> [f64; 4] {
    let aa = (px * 0.75).max(0.01);
    let (mut out, dx, dy) = eval_badge_disc(pal, pal.glow, u, v, px);
    let l1 = sdf_capsule(dx, dy, -0.08, -0.06, 0.08, -0.06, 0.020);
    let l2 = sdf_capsule(dx, dy, -0.08, 0.00, 0.08, 0.00, 0.020);
    let l3 = sdf_capsule(dx, dy, -0.08, 0.06, 0.08, 0.06, 0.020);
    out = over(premul([1.0, 1.0, 1.0], smooth_cov(l1.min(l2).min(l3), aa)), out);
    out
}

// ---- Math & SDF Primitives

#[inline]
fn hypot(x: f64, y: f64) -> f64 {
    (x * x + y * y).sqrt()
}

#[inline]
fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn smooth_cov(d: f64, aa: f64) -> f64 {
    smoothstep(aa, -aa, d)
}

#[inline]
fn premul([r, g, b]: [f64; 3], a: f64) -> [f64; 4] {
    let a = a.clamp(0.0, 1.0);
    [r * a, g * a, b * a, a]
}

#[inline]
fn over(src: [f64; 4], dst: [f64; 4]) -> [f64; 4] {
    let inv = 1.0 - src[3];
    [
        src[0] + dst[0] * inv,
        src[1] + dst[1] * inv,
        src[2] + dst[2] * inv,
        src[3] + dst[3] * inv,
    ]
}

#[inline]
fn mix_rgb(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn sdf_capsule(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64, r: f64) -> f64 {
    let (pax, pay) = (px - ax, py - ay);
    let (bax, bay) = (bx - ax, by - ay);
    let denom = bax * bax + bay * bay;
    let h = if denom > 1e-12 { ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0) } else { 0.0 };
    hypot(pax - bax * h, pay - bay * h) - r
}

fn sdf_rounded_box(px: f64, py: f64, bx: f64, by: f64, r: f64) -> f64 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    hypot(qx.max(0.0), qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// Exact signed distance to a simple closed polygon (negative inside, positive outside)
fn sdf_polygon(px: f64, py: f64, verts: &[(f64, f64)]) -> f64 {
    let n = verts.len();
    let mut min_d2 = f64::INFINITY;
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (ax, ay) = verts[i];
        let (bx, by) = verts[j];
        let (ex, ey) = (bx - ax, by - ay);
        let (wx, wy) = (px - ax, py - ay);
        let denom = ex * ex + ey * ey;
        let t = if denom > 1e-12 { ((wx * ex + wy * ey) / denom).clamp(0.0, 1.0) } else { 0.0 };
        let (dx, dy) = (wx - ex * t, wy - ey * t);
        let d2 = dx * dx + dy * dy;
        if d2 < min_d2 {
            min_d2 = d2;
        }
        if ((ay > py) != (by > py)) && (px < (bx - ax) * (py - ay) / (by - ay) + ax) {
            inside = !inside;
        }
        j = i;
    }
    let dist = min_d2.sqrt();
    if inside { -dist } else { dist }
}

fn clean_hex(text: &str, fallback: &str) -> String {
    let trimmed = text.trim().trim_start_matches('#');
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!("#{}", trimmed.to_lowercase())
    } else {
        fallback.to_string()
    }
}

pub fn hex_rgb(color: &str) -> [f64; 3] {
    theme::bytes(color).map(|part| f64::from(part) / 255.0)
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash = 0x811c_9dc5u32;
    for &byte in bytes {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_hidpi_xcursor_theme_for_every_style_and_color_mode() {
        let dir = std::env::temp_dir().join(format!("ashlar-cursor-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let theme = theme::named("crystal");
        let cfg = CursorConfig {
            style: "glass".into(),
            size: 24,
            color_mode: "theme_glass".into(),
            ..CursorConfig::default()
        };
        let name = generate_theme(&dir, &cfg, &theme, true).unwrap();
        assert!(name.starts_with(GENERATED_PREFIX));
        let default_bytes = fs::read(dir.join(&name).join("cursors/default")).unwrap();
        assert_eq!(&default_bytes[..4], b"Xcur");
        let ntoc = u32::from_le_bytes(default_bytes[12..16].try_into().unwrap());
        assert_eq!(ntoc, 4, "1x, 1.25x, 1.5x, 2x sizes");
        let wait_bytes = fs::read(dir.join(&name).join("cursors/wait")).unwrap();
        assert_eq!(u32::from_le_bytes(wait_bytes[12..16].try_into().unwrap()), 64);
        let progress_bytes = fs::read(dir.join(&name).join("cursors/progress")).unwrap();
        assert_eq!(u32::from_le_bytes(progress_bytes[12..16].try_into().unwrap()), 64);
        assert!(dir.join(&name).join("cursors/left_ptr").is_symlink());
        assert!(dir.join(&name).join("cursors/hand2").is_symlink());
        assert!(fs::read_to_string(dir.join(&name).join("index.theme")).unwrap().contains("Inherits=Adwaita"));

        for (style, ..) in STYLES {
            for (mode, ..) in COLOR_MODES {
                let c = CursorConfig { style: style.into(), color_mode: mode.into(), ..CursorConfig::default() };
                let pal = c.palette(&theme, false);
                let (w, h, rgba) = render_preview_rgba(Shape::Default, style, &pal, 32, 0.0);
                assert_eq!((w, h, rgba.len()), (32, 32, 32 * 32 * 4));
                assert!(rgba.chunks_exact(4).any(|px| px[3] > 200), "{style} {mode}");
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn updates_wayfire_and_gtk_configs_cleanly() {
        let base_ini = "[core]\nplugins = ashlar-cursor\n\n[input]\ntap_to_click = true\n\n[animate]\nduration = 220ms\n";
        let cfg = CursorConfig {
            style: "crystal".into(),
            size: 32,
            animation: "theme".into(),
            ..CursorConfig::default()
        };
        let theme = theme::named("emerald");
        let updated = wayfire_ini(base_ini, &cfg, "ashlar-cursor-12345678", &theme, false);
        assert!(updated.contains("cursor_theme = ashlar-cursor-12345678\n"));
        assert!(updated.contains("cursor_size = 32\n"));
        assert!(updated.contains("[ashlar-cursor]\n"));
        assert!(updated.contains("cursor_anim_style = crystal_spark\n"));
        let second = wayfire_ini(&updated, &CursorConfig { size: 48, ..cfg }, "ashlar-cursor-deadbeef", &theme, true);
        assert_eq!(second.matches("[ashlar-cursor]").count(), 1);
        assert_eq!(second.matches("cursor_size =").count(), 1);
        assert!(second.contains("cursor_size = 48\n"));
        assert!(second.contains("cursor_theme = ashlar-cursor-deadbeef\n"));

        let gtk = update_gtk_ini("[Settings]\ngtk-icon-theme-name=Papirus\ngtk-cursor-theme-size=24\n", "ashlar-cursor-deadbeef", 48);
        assert_eq!(gtk.matches("gtk-cursor-theme-size=").count(), 1);
        assert!(gtk.contains("gtk-cursor-theme-name=ashlar-cursor-deadbeef\n"));
        assert!(gtk.contains("gtk-cursor-theme-size=48\n"));
    }

    #[test]
    fn theme_animation_matches_each_cursor_style() {
        let check = |style: &str, wanted: &str| {
            let c = CursorConfig { style: style.into(), animation: "theme".into(), ..CursorConfig::default() };
            assert_eq!(c.effective_animation(), wanted);
        };
        check("glass", "glass_ripple");
        check("crystal", "crystal_spark");
        check("aero", "aurora");
        check("ring", "halo_pulse");
        check("soft", "soft_bloom");
        check("minimal", "crisp_ring");
    }
}
