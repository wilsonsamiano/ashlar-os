//! Gives every app the theme's title bar and colors instead of its own.
//!
//! Most apps follow the theme by themselves, and `ashlar-decoration` puts its frame around those that don't.
//! Some of those would then show two rows of window buttons. The ones with a setting for it are told here to
//! leave theirs out. A choice someone made in the app itself is never changed.

use crate::home;
use crate::json::{Json, object};
use crate::settings_text::{grok_follows, set, set_toml};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What apps from Flathub need to look and behave like the others
pub const FLATPAK_DEFAULTS: [&str; 12] = [
    "--filesystem=xdg-config/gtk-3.0:ro",
    "--filesystem=xdg-config/gtk-4.0:ro",
    "--filesystem=xdg-data/icons:ro",
    "--socket=wayland",
    "--env=MOZ_ENABLE_WAYLAND=1",
    "--env=MOZ_USE_XINPUT2=1",
    // Firefox, LibreWolf, Zen, Thunderbird and the like: a normal title bar above the tabs
    "--env=MOZ_GTK_TITLEBAR_DECORATION=none",
    "--env=ELECTRON_OZONE_PLATFORM_HINT=auto",
    "--env=QT_QPA_PLATFORM=wayland;xcb",
    "--env=QT_WAYLAND_DISABLE_WINDOWDECORATION=1",
    // The Craft apps from ArtCraft Launcher: no window buttons of their own. GridCraft has a switch of its own.
    "--env=CRAFT_TITLEBAR=system",
    "--env=GRIDCRAFT_SYSTEM_TITLEBAR=1",
];

/// VS Code and the editors made from it, and Obsidian: the program, its settings file, and the setting
const NATIVE_FRAME: [(&str, &str, &str); 7] = [
    ("/usr/bin/code", ".config/Code - OSS/User/settings.json", "window.titleBarStyle"),
    (".local/opt/cursor", ".config/Cursor/User/settings.json", "window.titleBarStyle"),
    (".local/opt/kiro", ".config/Kiro/User/settings.json", "window.titleBarStyle"),
    (".local/opt/antigravity-ide", ".config/Antigravity IDE/User/settings.json", "window.titleBarStyle"),
    (".local/opt/devin-desktop", ".config/Devin/User/settings.json", "window.titleBarStyle"),
    (".local/share/flatpak/app/com.vscodium.codium", ".var/app/com.vscodium.codium/config/VSCodium/User/settings.json", "window.titleBarStyle"),
    (".local/share/flatpak/app/md.obsidian.Obsidian", ".var/app/md.obsidian.Obsidian/config/obsidian/obsidian.json", "frame"),
];

/// The name of the wallpaper in Brave's own folder
const AURORA: &str = "ashlar-aurora.png";

/// Replaces a file in one go, so that nobody ever reads half of it. A link stays a link, and who may read it stays.
pub fn write_whole(path: &Path, content: impl AsRef<[u8]>) -> std::io::Result<()> {
    let path = &fs::canonicalize(path).unwrap_or(path.to_path_buf());
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mode = fs::metadata(path).map_or(0o600, |file| file.permissions().mode() & 0o777);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".ashlar");
    let new = path.with_file_name(name);
    let _ = fs::remove_file(&new);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&new)?;
    file.write_all(content.as_ref())?;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    fs::rename(new, path)
}

/// Changes a settings file, if there is something to change. One that cannot be read is never replaced.
fn edit(path: &Path, change: impl FnOnce(&str) -> Option<String>) {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return,
    };
    if let Some(changed) = change(&text) {
        let _ = write_whole(path, changed);
    }
}

// ---- Browsers

/// Whether a theme or color was picked in the browser
fn has_own_theme(settings: &Json) -> bool {
    let theme = |section: &str| settings.get(section)?.get("theme").cloned();
    theme("extensions").is_some_and(|theme| !theme.text("id").is_empty())
        || theme("browser").is_some_and(|theme| theme.number("user_color2").is_some_and(|color| color != 0.0))
}

/// Shows the wallpaper on Brave's new tab page, unless a background was picked there, and keeps its copy current.
fn new_tab_wallpaper(profile: &Path, wallpapers: &[PathBuf]) {
    let settings = profile.join("Preferences");
    let Some(saved) = fs::read_to_string(&settings).ok().and_then(|text| Json::parse(&text)) else { return };
    let page = saved.get("brave").and_then(|brave| brave.get("new_tab_page")).cloned().unwrap_or(object([]));
    let mut images = page.get("custom_background_image_list").map_or(Vec::new(), |images| images.list().to_vec());
    let is_ours = images.contains(&AURORA.into());
    let has_background = page.get("background").is_some();
    if has_background && !is_ours {
        return;
    }
    let Some(picture) = wallpapers.iter().find_map(|file| fs::read(file).ok()) else { return };
    let copy = profile.join("sanitized_background_images").join(AURORA);
    if fs::read(&copy).ok().as_ref() != Some(&picture) && write_whole(&copy, picture).is_err() {
        return;
    }
    if !has_background {
        if !is_ours {
            images.push(AURORA.into());
        }
        let background = object([("type", "custom_image".into()), ("random", false.into()), ("selected_value", AURORA.into())]);
        edit(&settings, |text| {
            let text = set(text, &["brave", "new_tab_page", "custom_background_image_list"], &Json::List(images), true)?;
            set(&text, &["brave", "new_tab_page", "background"], &background, false)
        });
    }
}

/// A browser writes its settings when it closes, over anything that was changed in the meantime.
fn is_running(profiles: &Path) -> bool {
    let Ok(lock) = fs::read_link(profiles.join("SingletonLock")) else { return false };
    let Some(pid) = lock.to_string_lossy().rsplit('-').next().and_then(|pid| pid.parse::<u32>().ok()) else { return false };
    // Inside of Flatpak the number belongs to the sandbox, so it says nothing here: assume that it is open.
    profiles.components().any(|part| part.as_os_str() == ".var") || Path::new(&format!("/proc/{pid}")).exists()
}

/// A browser: its folder with profiles, its setting for the system's title bar, and what it takes from the theme
struct Browser<'a> {
    folder: PathBuf,
    title_bar: (&'a [&'a str], bool),
    gtk_colors: bool,
    wallpapers: &'a [PathBuf],
}

fn set_up_browser(browser: &Browser) {
    if is_running(&browser.folder) {
        return;
    }
    let mut profiles = vec![browser.folder.join("Default")];
    for entry in fs::read_dir(&browser.folder).into_iter().flatten().flatten() {
        if entry.path().join("Preferences").is_file() && !profiles.contains(&entry.path()) {
            profiles.push(entry.path());
        }
    }
    for profile in profiles {
        let settings = profile.join("Preferences");
        let (keys, value) = browser.title_bar;
        edit(&settings, |text| set(text, keys, &value.into(), false));
        let saved = fs::read_to_string(&settings).ok().and_then(|text| Json::parse(&text));
        if browser.gtk_colors && saved.is_some_and(|saved| !has_own_theme(&saved)) {
            edit(&settings, |text| set(text, &["extensions", "theme", "system_theme"], &1.0.into(), false));
        }
        if !browser.wallpapers.is_empty() {
            new_tab_wallpaper(&profile, browser.wallpapers);
        }
    }
}

/// Tells the apps with a setting for it to use the system's title bar and the theme's colors.
pub fn set_up_apps() {
    let chrome: (&[&str], bool) = (&["browser", "custom_chrome_frame"], false);
    let wallpapers = [home(".config/ashlar/wallpaper.png"), "/usr/share/ashlar/aurora.png".into()];
    if Path::new("/usr/bin/chromium").exists() {
        set_up_browser(&Browser { folder: home(".config/chromium"), title_bar: chrome, gtk_colors: true, wallpapers: &[] });
    }
    if Path::new("/opt/brave-bin").exists() {
        let folder = home(".config/BraveSoftware/Brave-Browser");
        set_up_browser(&Browser { folder, title_bar: chrome, gtk_colors: true, wallpapers: &wallpapers });
    }
    if home(".local/share/flatpak/app/com.vivaldi.Vivaldi").exists() {
        let folder = home(".var/app/com.vivaldi.Vivaldi/config/vivaldi");
        let title_bar: (&[&str], bool) = (&["vivaldi", "windows", "use_native_decoration"], true);
        set_up_browser(&Browser { folder, title_bar, gtk_colors: false, wallpapers: &[] });
    }
    for (program, settings, key) in NATIVE_FRAME {
        // home() keeps a path that is already a full one.
        if home(program).exists() {
            edit(&home(settings), |text| set(text, &[key], &"native".into(), false));
        }
    }
    // Grok Build (Cursor 3.37+) keeps drawing its own window buttons even with titleBarStyle=native unless controlsStyle=hidden.
    if home(".local/opt/cursor").exists() {
        edit(&home(".config/Cursor/User/settings.json"), |text| set(text, &["window.controlsStyle"], &"hidden".into(), false));
    }
    let notecraft = "com.alientechsoftware.notecraft";
    if home(".local/share/flatpak/app").join(notecraft).exists() {
        let settings = home(".var/app").join(notecraft).join("config/notecraft/settings.toml");
        edit(&settings, |text| set_toml(text, "window_frame", "system"));
    }
}

pub fn set_up_flatpak() {
    let mut flatpak = Command::new("flatpak");
    let flatpak = flatpak.args(["override", "--user"]).args(FLATPAK_DEFAULTS);
    let _ = flatpak.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

// ---- The terminal, and the AIs in it

/// The same theme for the other mode ("dark-daltonized" and "light-daltonized"). Others stay as they are.
pub fn twin(name: &str, day: bool) -> String {
    let (old, new) = if day { ("dark", "light") } else { ("light", "dark") };
    if name == old {
        return new.into();
    }
    // Only themes that have both versions
    for theme in ["daltonized", "ansi", "colorblind-friendly", "solarized"] {
        if name == format!("{old}-{theme}") {
            return format!("{new}-{theme}");
        }
        if name == format!("{theme} {old}") {
            return format!("{theme} {new}");
        }
    }
    name.into()
}

/// Brings the settings of the AIs along: agy, Claude Code and Grok.
pub fn set_up_ais(day: bool) {
    for (file, key) in [(".gemini/antigravity-cli/settings.json", "colorScheme"), (".claude/settings.json", "theme")] {
        let file = home(file);
        let Some(saved) = fs::read_to_string(&file).ok().and_then(|text| Json::parse(&text)) else { continue };
        let name = saved.text(key);
        let wanted = twin(name, day);
        if wanted != name {
            edit(&file, |text| set(text, &[key], &wanted.as_str().into(), true));
        }
    }
    let grok = home(".grok/config.toml");
    if grok.exists() {
        edit(&grok, grok_follows); // it can follow the terminal by itself
    }
}

/// The name and parent of every process
type Processes = HashMap<u32, (String, u32)>;

fn processes() -> Processes {
    let me = fs::metadata("/proc/self").map_or(0, |own| own.uid());
    let mut found = Processes::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse().ok()) else { continue };
        if !entry.metadata().is_ok_and(|folder| folder.uid() == me) {
            continue;
        }
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else { continue };
        let Some((head, rest)) = stat.rsplit_once(')') else { continue };
        let parent = rest.split_whitespace().nth(1).and_then(|parent| parent.parse().ok());
        if let (Some((_, name)), Some(parent)) = (head.split_once('('), parent) {
            found.insert(pid, (name.to_string(), parent));
        }
    }
    found
}

const SHELLS: [&str; 5] = ["bash", "sh", "zsh", "fish", "dash"];

/// Whether this process and all below it are shells, whose text follows when the colors of the terminal change
pub fn only_shells(pid: u32) -> bool {
    fn all(pid: u32, processes: &Processes) -> bool {
        let is_shell = processes.get(&pid).is_none_or(|(name, _)| SHELLS.contains(&name.as_str()));
        is_shell && processes.iter().filter(|(_, (_, parent))| *parent == pid).all(|(child, _)| all(*child, processes))
    }
    all(pid, &processes())
}

/// Terminals whose content can switch. Other apps keep the colors they started with, unreadable on the other background.
fn switchable(processes: &Processes) -> Vec<u32> {
    const FOLLOW: [&str; 7] = ["bash", "sh", "zsh", "fish", "dash", "grok", "grok-linux-x86_"];
    fn all_follow(pid: u32, processes: &Processes) -> bool {
        let mut children = processes.iter().filter(|(_, (_, parent))| *parent == pid);
        children.all(|(child, (name, _))| FOLLOW.contains(&name.as_str()) && all_follow(*child, processes))
    }
    let terminals = processes.iter().filter(|(_, (name, _))| name == "foot").map(|(pid, _)| *pid);
    let mut found: Vec<u32> = terminals.filter(|pid| all_follow(*pid, processes)).collect();
    found.sort();
    found
}

/// Switches the terminals that are open.
pub fn switch_terminals(day: bool) {
    for pid in switchable(&processes()) {
        let signal = if day { "-USR2" } else { "-USR1" };
        let _ = Command::new("kill").args([signal, &pid.to_string()]).stderr(Stdio::null()).status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("ashlar-look-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("Default")).unwrap();
        folder
    }

    #[test]
    fn a_browser_takes_the_theme_colors_unless_another_look_was_picked() {
        let folder = folder("colors");
        let settings = folder.join("Default/Preferences");
        let after = |saved: &str| {
            fs::write(&settings, saved).unwrap();
            set_up_browser(&Browser { folder: folder.clone(), title_bar: (&["browser", "custom_chrome_frame"], false), gtk_colors: true, wallpapers: &[] });
            let saved = Json::parse(&fs::read_to_string(&settings).unwrap()).unwrap();
            assert!(!saved.get("browser").unwrap().flag("custom_chrome_frame", true));
            saved.get("extensions").and_then(|section| section.get("theme")?.number("system_theme"))
        };
        assert_eq!(after("{}"), Some(1.0));
        assert_eq!(after(r#"{"extensions":{"theme":{"id":"","system_theme":0}}}"#), Some(0.0));
        assert_eq!(after(r#"{"extensions":{"theme":{"id":"sometheme"}}}"#), None);
        assert_eq!(after(r#"{"browser":{"theme":{"user_color2":-123}}}"#), None);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_new_tab_shows_the_wallpaper_unless_another_was_picked() {
        let folder = folder("tab");
        let (settings, copy) = (folder.join("Preferences"), folder.join("sanitized_background_images").join(AURORA));
        let wallpapers = [folder.join("tinted.png"), folder.join("wall.png")];
        fs::write(&wallpapers[1], "blue").unwrap();
        let after = |page: &str| {
            fs::write(&settings, format!(r#"{{"brave":{{"new_tab_page":{page}}}}}"#)).unwrap();
            new_tab_wallpaper(&folder, &wallpapers);
            let saved = Json::parse(&fs::read_to_string(&settings).unwrap()).unwrap();
            saved.get("brave").unwrap().get("new_tab_page").unwrap().clone()
        };
        for picked in [r##"{"background":{"type":"color","selected_value":"#fff"}}"##, r#"{"background":{"type":"brave"},"custom_background_image_list":["mine.png"]}"#] {
            assert_eq!(after(picked), Json::parse(picked).unwrap());
            assert!(!copy.exists());
        }
        let page = after(r#"{"custom_background_image_list":["mine.png"]}"#);
        assert_eq!(page.get("custom_background_image_list").unwrap().list(), ["mine.png".into(), AURORA.into()]);
        assert_eq!(page.get("background").unwrap().text("selected_value"), AURORA);
        assert_eq!(fs::read(&copy).unwrap(), b"blue");
        fs::write(&wallpapers[0], "green").unwrap(); // another theme
        assert_eq!(after(&page.to_string()), page);
        assert_eq!(fs::read(&copy).unwrap(), b"green");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_settings_file_keeps_its_rights_and_its_link() {
        let folder = folder("rights");
        let (real, link) = (folder.join("real"), folder.join("link"));
        fs::write(&real, "{}").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        edit(&link, |text| set(text, &["a"], &true.into(), false));
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "{\"a\": true}");
        assert_eq!(fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o640);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_apps_keep_their_theme_in_the_other_version() {
        for (dark, light) in [("dark-daltonized", "light-daltonized"), ("dark", "light"), ("colorblind-friendly dark", "colorblind-friendly light")] {
            assert_eq!((twin(dark, true), twin(light, false), twin(light, true)), (light.into(), dark.into(), light.into()));
        }
        for other in ["auto", "tokyo night", "custom:my-dark", "one dark", ""] {
            assert_eq!(twin(other, true), other);
        }
    }

    #[test]
    fn only_windows_that_stay_readable_switch() {
        let all = [(1, "systemd", 0), (10, "foot", 1), (11, "bash", 10), (20, "foot", 1), (21, "bash", 20), (22, "claude", 21), (30, "foot", 1), (31, "agy", 30), (40, "foot", 1), (41, "grok", 40)];
        let all = all.into_iter().map(|(pid, name, parent)| (pid, (name.to_string(), parent))).collect();
        assert_eq!(switchable(&all), [10, 40]);
    }
}
