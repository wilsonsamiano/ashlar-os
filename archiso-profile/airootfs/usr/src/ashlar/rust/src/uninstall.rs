//! Uninstalling an app from Start or Home: which app of the App Store, package or download it is, and what removes it

use crate::json::{Json, object};
use crate::store::{self, Action, Installed, backend};
use crate::{apps, downloads, output, recipes, tiles, windows};
use std::fs;
use std::path::{Path, PathBuf};

/// Packages with a launcher that AshlarOS itself needs. What others need cannot be removed anyway.
const NEEDED: [&str; 5] = ["cups", "opensc", "v4l-utils", "xdg-desktop-portal-gtk", "xorg-xwayland"];

#[derive(Clone, Debug, PartialEq)]
enum Way {
    /// Like the App Store does it
    Store(Json),
    /// An app from Downloads: its launcher and its program
    Files(Vec<PathBuf>),
    /// A program for Windows
    Windows(String),
}

/// An app that can be uninstalled
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    way: Way,
    /// What its tile and its launcher start
    starts: Vec<Vec<String>>,
}

/// What a tile or a launcher starts, in a form that can be compared
fn words_of(command: &str) -> Vec<String> {
    // A tile made before we had our own terminal starts the same program in it. foot alone is foot.
    let in_ours = crate::terminal::in_ours(command);
    let words = apps::program_words(if in_ours.contains(" -e ") { &in_ours } else { command }).unwrap_or_default();
    match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        // Launchers have more options than the App Store's command. What comes after the app is for the app: a game in
        // Steam is not Steam.
        ["flatpak", "run", ref rest @ ..] => {
            let rest = rest.iter().skip_while(|word| word.starts_with('-'));
            let own = rest.clone().skip(1).filter(|word| !word.starts_with('-') && word.contains("://"));
            ["flatpak", "run"].iter().chain(rest.take(1)).chain(own).map(|word| word.to_string()).collect()
        }
        _ => words,
    }
}

/// The app of the App Store that is started like this
fn in_store<'a>(catalog: &'a [Json], words: &[String]) -> impl Iterator<Item = &'a Json> {
    let own = apps::own_app(words);
    catalog.iter().filter(move |item| match own {
        Some(id) => backend(item) == "builtin" && item.text("pkg") == id,
        None => backend(item) != "builtin" && !words.is_empty() && words_of(item.text("cmd")) == words,
    })
}

fn package(name: &str, kind: &str) -> Json {
    object([("id", name.into()), ("name", name.into()), ("backend", kind.into()), ("pkg", name.into())])
}

/// The Arch package this launcher belongs to, if the user can do without it
fn arch_package(launcher: &str) -> Option<String> {
    let is_it = |path: &PathBuf| path.file_stem().is_some_and(|stem| stem.to_string_lossy().to_lowercase() == launcher);
    let files = fs::read_dir("/usr/share/applications").ok()?.flatten().map(|entry| entry.path());
    let file = files.filter(|path| path.extension().is_some_and(|end| end == "desktop")).find(is_it)?;
    let (owned, name) = output(10, &["pacman", "-Qqo", "--", &file.to_string_lossy()]);
    // What only came along with another package is not an app that somebody chose.
    let chosen = |name: &str| output(10, &["pacman", "-Qqe", "--", name]).0;
    (owned && !name.is_empty() && !NEEDED.contains(&&*name) && chosen(&name)).then_some(name)
}

/// The app behind a launcher or tile with this id, title and command. None if it belongs to AshlarOS, or is no app.
/// Asks the package managers, so it is not for the thread that draws.
pub fn find(id: &str, title: &str, command: &str) -> Option<Found> {
    let words = words_of(command);
    let found = |item: &Json| {
        let starts = [words.clone(), words_of(item.text("cmd"))].into_iter().filter(|words| !words.is_empty()).collect();
        // Its own name, as one package can have several launchers
        Found { name: item.text("name").to_string(), way: Way::Store(item.clone()), starts }
    };
    let catalog = store::catalog();
    let installed = Installed::read();
    // Some of Wilson's games have a launcher before they are downloaded. That can go as well.
    if let Some(item) = in_store(&catalog, &words).find(|item| backend(item) == "web" || installed.has(item)) {
        return Some(found(item));
    }
    if let [flatpak, run, app] = &words[..]
        && (flatpak.as_str(), run.as_str()) == ("flatpak", "run")
    {
        let mut item = package(app, "flatpak");
        item.set("name", title.into());
        return installed.has(&item).then(|| found(&item));
    }
    if let Some(files) = downloads::files_of(command) {
        return Some(Found { name: title.into(), way: Way::Files(files), starts: vec![words] });
    }
    if let Some((id, starts)) = windows::find(command) {
        return Some(Found { name: title.into(), way: Way::Windows(id), starts: starts.iter().map(|start| words_of(start)).collect() });
    }
    let name = arch_package(id)?;
    let known = catalog.iter().find(|item| backend(item) == "pacman" && item.text("pkg").split_whitespace().next() == Some(&*name));
    Some(found(&known.cloned().unwrap_or_else(|| {
        let mut item = package(&name, "pacman");
        item.set("name", title.into());
        item
    })))
}

impl Found {
    /// Whether it came from a file in Downloads, and not from the App Store or a package manager
    pub fn is_download(&self) -> bool {
        matches!(self.way, Way::Files(_) | Way::Windows(_))
    }

    /// AshlarOS's own apps keep their tile in the file: it is hidden, and comes back with the app.
    fn keeps_tile(&self) -> bool {
        matches!(&self.way, Way::Store(item) if backend(item) == "builtin")
    }

    fn is_tile(&self, tile: &Json) -> bool {
        !self.keeps_tile() && self.starts.contains(&words_of(tile.text("cmd")))
    }

    /// Uninstalls it and takes its tile off Home. An error is a sentence for the user. Not for the thread that draws.
    pub fn uninstall(&self) -> recipes::Result {
        match &self.way {
            Way::Store(item) => {
                store::work(item, Action::Remove, |_| {})?;
                store::sync_launchers(&store::catalog());
            }
            Way::Windows(id) => windows::uninstall(id)?,
            Way::Files(files) => files.iter().try_for_each(|file| recipes::delete(file))?,
        }
        let mut tiles = tiles::load(&apps::removed_apps());
        let before = tiles.len();
        tiles.retain(|tile| !self.is_tile(tile));
        if tiles.len() < before {
            tiles::save(&tiles).map_err(|error| format!("Its tile could not be taken off Home: {error}"))?;
        }
        Ok(())
    }
}

/// Whether this launcher is a website that was installed in the browser, which only the browser can remove
pub fn is_website(command: &str) -> bool {
    apps::program_words(command).is_some_and(|words| {
        let program = words.first().map(|program| Path::new(program).file_name().unwrap_or_default().to_string_lossy().into_owned());
        program.is_some() && words.iter().any(|word| word.starts_with("--app-id="))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(command: &str) -> String {
        words_of(command).join(" ")
    }

    #[test]
    fn launchers_and_tiles_start_the_same() {
        assert_eq!(words("/usr/local/bin/ashlar-desktop enter thunar"), "thunar");
        assert_eq!(words("/usr/bin/flatpak run --branch=stable --command=vlc --file-forwarding org.videolan.VLC"), "flatpak run org.videolan.VLC");
        assert_eq!(words("flatpak run org.onlyoffice.desktopeditors --system-title-bar"), "flatpak run org.onlyoffice.desktopeditors");
        assert_eq!(words("flatpak run com.valvesoftware.Steam steam://rungameid/1"), "flatpak run com.valvesoftware.Steam steam://rungameid/1");
    }

    #[test]
    fn knows_the_app_behind_a_command() {
        let entry = |id: &str, kind: &str, package: &str, command: &str| {
            object([("id", id.into()), ("backend", kind.into()), ("pkg", package.into()), ("cmd", command.into())])
        };
        let mut catalog = store::own_apps();
        catalog.push(entry("claude-code", "ai", "claude-code", "ashlar-terminal -e ashlar-ai run claude-code"));
        catalog.push(entry("antigravity", "ai", "antigravity", "antigravity"));
        catalog.push(entry("vlc", "flatpak", "org.videolan.VLC", "flatpak run org.videolan.VLC"));
        for (command, wanted) in [
            ("/usr/local/bin/ashlar-desktop enter /usr/local/bin/ashlar-browser", "brave"),
            ("/usr/local/bin/ashlar-games launch ember", "emberos"),
            ("thunar", "files"),
            ("/usr/local/bin/ashlar-desktop enter ashlar-files", "ashlar-files"),
            ("foot", "terminal"),
            ("/usr/local/bin/ashlar-desktop enter ashlar-terminal", "ashlar-terminal"),
            ("ashlar-terminal -e ashlar-ai run claude-code", "claude-code"),
            ("ashlar-terminal -e htop", ""),
            ("foot -e ashlar-ai run claude-code", "claude-code"),
            ("/home/ashlar/.local/bin/antigravity", "antigravity"),
            ("/usr/bin/flatpak run --arch=x86_64 org.videolan.VLC", "vlc"),
            // These are no apps of their own, or belong to AshlarOS.
            ("/usr/local/bin/ashlar-browser --app=https://www.youtube.com", ""),
            ("/opt/brave-bin/brave --profile-directory=Default --app-id=abc", ""),
            ("/usr/local/bin/ashlar-desktop enter", ""),
            ("/usr/local/bin/ashlar-settings", ""),
            ("/usr/local/bin/ashlar-store", ""),
            ("foot -e htop", ""),
            ("", ""),
        ] {
            let ids: Vec<_> = in_store(&catalog, &words_of(command)).map(|item| item.text("id")).collect();
            assert_eq!(ids.join(" "), wanted, "{command}");
        }
    }

    #[test]
    fn only_tiles_of_the_app_go() {
        let tile = |command: &str| object([("cmd", command.into())]);
        let app = |kind: &str| Found {
            name: "VLC".into(),
            way: Way::Store(package("vlc", kind)),
            starts: vec![words_of("vlc")],
        };
        assert!(app("pacman").is_tile(&tile("/usr/local/bin/ashlar-desktop enter vlc")));
        assert!(!app("pacman").is_tile(&tile("vlc ~/film.mkv")) && !app("pacman").is_tile(&tile("")));
        assert!(!app("builtin").is_tile(&tile("vlc")));
    }

    #[test]
    fn knows_websites() {
        assert!(is_website("/opt/brave-bin/brave --profile-directory=Default --app-id=abc"));
        assert!(!is_website("/usr/local/bin/ashlar-browser") && !is_website(""));
    }
}
