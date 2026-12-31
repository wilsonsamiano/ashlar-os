//! ashlar-theme — day and night mode, and the color themes
//!
//!   ashlar-theme apply [theme] [day|night]
//!   ashlar-theme custom [#RRGGBB] [day|night]
//!   ashlar-theme glass <0-100>    how frosted the glass is: 0 is clear
//!   ashlar-theme restore          writes the chosen theme again, after an update
//!   ashlar-theme list
//!   ashlar-theme apps             only the settings of other apps
//!   ashlar-theme terminal <day|night>   only the settings of the AIs in the terminal

use ashlar_native::app_look::{self, write_whole};
use ashlar_native::json::{Json, object};
use ashlar_native::png::{self, Picture, Pixels};
use ashlar_native::theme::{self, Theme, gray, shade};
use ashlar_native::{home, running_program, tell_shell};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const AURORA: &str = "/usr/share/ashlar/aurora.png";

fn settings_file() -> PathBuf {
    home(".config/ashlar/settings.json")
}

fn settings() -> Json {
    let saved = fs::read_to_string(settings_file()).ok().and_then(|text| Json::parse(&text));
    saved.filter(|saved| matches!(saved, Json::Object(_))).unwrap_or(object([]))
}

/// Writes a file that others may read. One that is the same already is left alone, as Wayfire and others watch theirs.
fn write(path: &Path, content: &str) {
    if fs::read_to_string(path).is_ok_and(|before| before == content) {
        return;
    }
    let is_new = !path.exists();
    match write_whole(path, content) {
        Ok(()) if is_new => drop(fs::set_permissions(path, fs::Permissions::from_mode(0o644))),
        Ok(()) => {}
        Err(error) => eprintln!("ashlar-theme: {}: {error}", path.display()),
    }
}

fn wallpaper_file() -> PathBuf {
    home(".config/ashlar/wallpaper.png")
}

/// The same, blurred: what is seen through the glass of Home. It is small, so that it takes no memory and no work.
fn soft_wallpaper_file() -> PathBuf {
    home(".config/ashlar/wallpaper-soft.png")
}

fn save_soft_wallpaper(picture: &Picture) {
    save_picture(&soft_wallpaper_file(), &picture.smaller(8).blurred(5).dimmed(120));
}

/// The wallpaper's color in this theme, without the calm. The original is blue already.
fn tinted(theme: &Theme, tints: &[[u8; 3]; 256], pixel: &[u8]) -> [u8; 3] {
    let color = [pixel[0], pixel[1], pixel[2]];
    if theme.id == "crystal" { color } else { tints[usize::from(gray(color))] }
}

/// Whether the wallpaper is one that this program made before there were the calmer colors, and nobody's own
fn has_old_wallpaper(theme: &Theme) -> bool {
    let Some(now) = png::read(&wallpaper_file(), Pixels::Rgb) else { return !wallpaper_file().exists() };
    let tints = theme.tints();
    png::read(Path::new(AURORA), Pixels::Rgb).is_some_and(|aurora| {
        aurora.pixels.len() == now.pixels.len()
            && aurora.pixels.chunks_exact(3).zip(now.pixels.chunks_exact(3)).step_by(997).all(|(from, now)| tinted(theme, &tints, from) == now)
    })
}

/// Colors the wallpaper to fit the theme, and shows it.
fn tint_wallpaper(theme: &Theme) {
    if let Some(mut picture) = png::read(Path::new(AURORA), Pixels::Rgb) {
        let tints = theme.tints();
        for pixel in picture.pixels.chunks_exact_mut(3) {
            pixel.copy_from_slice(&theme.calm(tinted(theme, &tints, pixel)));
        }
        save_picture(&wallpaper_file(), &picture);
        save_soft_wallpaper(&picture);
    }
    show_wallpaper();
}

fn show_wallpaper() {
    let quiet = |program: &mut Command| drop(program.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status());
    if let Some(pid) = running_program("ashlar-wallpaper.pid", "ashlar-wallpaper") {
        quiet(Command::new("kill").args(["-USR1", &pid.to_string()]));
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty()) {
        // The desktop was started before there was this program.
        let mut wallpaper = Command::new("/usr/local/bin/ashlar-wallpaper");
        let _ = wallpaper.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn();
    }
}

/// Whether the user picked a picture, which a theme must not replace
fn has_own_wallpaper(saved: &Json) -> bool {
    saved.text("wallpaper") == "own" && wallpaper_file().exists()
}

/// Shows a PNG file as the wallpaper until `restore_wallpaper`.
fn take_wallpaper(file: &Path) -> bool {
    let Some(picture) = png::read(file, Pixels::Rgb) else { return false };
    save_picture(&wallpaper_file(), &picture);
    save_soft_wallpaper(&picture);
    let mut saved = settings();
    saved.set("wallpaper", "own".into());
    write(&settings_file(), &saved.pretty());
    show_wallpaper();
    tell_shell("css", "reload");
    app_look::set_up_apps();
    true
}

/// Goes back to the wallpaper in the colors of the theme.
fn restore_wallpaper(theme: &Theme) {
    let mut saved = settings();
    saved.set("wallpaper", "theme".into());
    write(&settings_file(), &saved.pretty());
    tint_wallpaper(theme);
    tell_shell("css", "reload");
    app_look::set_up_apps();
}

fn save_picture(path: &Path, picture: &Picture) {
    let new = path.with_extension("tmp.png");
    if png::write(&new, picture).is_none() || fs::rename(&new, path).is_err() {
        eprintln!("ashlar-theme: could not save the wallpaper");
    }
}

fn apply(theme: &Theme, day: bool, restoring: bool) {
    let mut saved = settings();
    saved.set("theme", theme.id.as_str().into());
    if theme.id == "custom" {
        saved.set("custom_hex", theme.accent.as_str().into());
    }
    saved.set("color_mode", if day { "day" } else { "night" }.into());
    let start = if day { shade(&theme.accent, 0.34) } else { theme.start_bg.clone() };
    saved.set("start_bg", start.as_str().into());
    saved.set("accent", theme.accent.as_str().into());
    // Once after the update that brought the calmer colors
    let renew = !has_own_wallpaper(&saved) && (!restoring || (saved.text("wallpaper_look") != "calm" && has_old_wallpaper(theme)));
    saved.set("wallpaper_look", "calm".into());
    write(&settings_file(), &saved.pretty());

    let icons = if day { "Papirus" } else { "Papirus-Dark" };
    let ini = format!(
        "[Settings]\ngtk-application-prefer-dark-theme={}\ngtk-icon-theme-name={icons}\ngtk-decoration-layout=menu:minimize,maximize,close\n",
        u8::from(!day)
    );
    for (folder, css) in [(".config/gtk-3.0", theme.gtk3_css(day)), (".config/gtk-4.0", theme.gtk4_css(day))] {
        let folder = home(folder);
        for icon in fs::read_dir("/usr/share/ashlar/icons").into_iter().flatten().flatten() {
            let name = icon.file_name().to_string_lossy().into_owned();
            if name.starts_with("win-") && name.ends_with(".svg")
                && let Ok(symbol) = fs::read_to_string(icon.path())
            {
                write(&folder.join("ashlar").join(name), &symbol);
            }
        }
        write(&folder.join("gtk.css"), &css);
        write(&folder.join("settings.ini"), &ini);
    }
    write(&home(".config/ashlar/theme.css"), &theme.shell_css());
    let keyboard = home(".config/ashlar/colors.toml");
    if !keyboard.exists() {
        // The first time: before there were these colors, AshlarOS set the keyboard to its plain grey ones.
        let settings = home(".config/keyboardpop/keyboardpop.conf");
        if let Ok(before) = fs::read_to_string(&settings) {
            write(&settings, &before.replace("style=classic", "style=omarchy"));
        }
    }
    write(&keyboard, &theme.keyboard(day));
    let messages = home(".config/mako/config");
    if fs::read_to_string(&messages).map_or(true, |before| before.starts_with(theme::MESSAGES_MARK)) {
        write(&messages, &theme.messages(day));
        let _ = Command::new("makoctl").arg("reload").stdout(Stdio::null()).stderr(Stdio::null()).status();
    }

    let wayfire = home(".config/wayfire.ini");
    if let Ok(before) = fs::read_to_string(&wayfire) {
        write(&wayfire, &theme.wayfire(&before));
    }
    if !renew && !soft_wallpaper_file().exists()
        && let Some(picture) = png::read(&wallpaper_file(), Pixels::Rgb)
    {
        save_soft_wallpaper(&picture);
    }
    tell_shell("css", "reload");

    // None of these needs another one.
    std::thread::scope(|all| {
        all.spawn(|| {
            for (key, value) in [("color-scheme", if day { "default" } else { "prefer-dark" }), ("icon-theme", icons)] {
                let mut gsettings = Command::new("gsettings");
                let gsettings = gsettings.args(["set", "org.gnome.desktop.interface", key, value]);
                let _ = gsettings.stdout(Stdio::null()).stderr(Stdio::null()).status();
            }
        });
        all.spawn(app_look::set_up_flatpak);
        all.spawn(|| {
            if renew {
                tint_wallpaper(theme);
            }
            app_look::set_up_apps(); // after the wallpaper, of which Brave gets a copy
        });
        all.spawn(|| {
            app_look::set_up_ais(day);
            if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty()) {
                app_look::switch_terminals(day);
            }
        });
    });
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let saved = settings();
    let kept = |key: &str, otherwise: &str| Some(saved.text(key)).filter(|text| !text.is_empty()).unwrap_or(otherwise).to_string();
    let word = |at: usize, key, otherwise| words.get(at).map_or_else(|| kept(key, otherwise), |word| word.to_string());
    let custom = |color: &str| theme::custom(color).with_frost(theme::frost(&saved));
    let find = |id: &str| if id == "custom" { custom(&kept("custom_hex", "#47857c")) } else { theme::named(id).with_frost(theme::frost(&saved)) };
    match words.first().copied().unwrap_or("list") {
        "list" => {
            let entry = |theme: Theme| {
                let about = [("name", theme.name.as_str().into()), ("start_bg", theme.start_bg.as_str().into()), ("accent", theme.accent.as_str().into())];
                (theme.id, object(about))
            };
            print!("{}", Json::Object(theme::themes().into_iter().map(entry).collect()).pretty());
        }
        "glass" => {
            let Some(glass) = words.get(1).and_then(|word| word.parse::<f64>().ok()).filter(|glass| (0.0..=100.0).contains(glass)) else {
                eprintln!("Usage: ashlar-theme glass <0-100>");
                return ExitCode::FAILURE;
            };
            let mut new = settings();
            new.set("glass", glass.round().into());
            write(&settings_file(), &new.pretty());
            let theme = find(&kept("theme", "crystal")).with_frost(glass / 100.0);
            apply(&theme, kept("color_mode", "day") == "day", true);
        }
        "wallpaper" => match words.get(1).copied() {
            Some("theme") => restore_wallpaper(&find(&kept("theme", "crystal"))),
            Some(file) if take_wallpaper(Path::new(file)) => {}
            _ => {
                eprintln!("Usage: ashlar-theme wallpaper <picture.png | theme>. Settings also takes other kinds of pictures.");
                return ExitCode::FAILURE;
            }
        },
        "restore" => apply(&find(&kept("theme", "crystal")), kept("color_mode", "day") == "day", true),
        "custom" => {
            let (color, mode) = (word(1, "custom_hex", "#47857c"), word(2, "color_mode", "day"));
            apply(&custom(&color), mode == "day", false);
            println!("Applied custom color '{color}' in {mode} mode.");
        }
        "apply" => {
            let (id, mode) = (word(1, "theme", "crystal"), word(2, "color_mode", "day"));
            apply(&find(&id), mode == "day", false);
            println!("Applied theme '{id}' in {mode} mode.");
        }
        "apps" => app_look::set_up_apps(),
        "flatpak" => app_look::set_up_flatpak(),
        "terminal" => app_look::set_up_ais(words.get(1) == Some(&"day")),
        _ => {
            eprintln!("Usage: ashlar-theme <apply [theme] [day|night] | custom <#RRGGBB> [day|night] | glass <0-100> | wallpaper <picture.png | theme> | restore | list | apps | flatpak | terminal <day|night>>");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
