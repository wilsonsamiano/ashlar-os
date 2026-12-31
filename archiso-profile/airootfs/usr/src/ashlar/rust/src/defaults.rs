//! Which app opens what: pictures, websites, folders and so on. The choices are in ~/.config/mimeapps.list, which every
//! program reads.

use crate::apps::{launcher_folders, read_launcher};
use crate::output;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Something that an app can be chosen for
pub struct Kind {
    pub name: &'static str,
    /// What tells which app is chosen, and which ones can do it
    main: &'static str,
    /// What else belongs to it. "image/" is everything that begins like this.
    others: &'static [&'static str],
}

pub const KINDS: [Kind; 8] = [
    Kind { name: "Pictures", main: "image/jpeg", others: &["image/"] },
    Kind { name: "Videos", main: "video/mp4", others: &["video/"] },
    Kind { name: "Music", main: "audio/mpeg", others: &["audio/"] },
    Kind { name: "Websites", main: "x-scheme-handler/https", others: &["x-scheme-handler/http", "text/html"] },
    Kind { name: "Mail", main: "x-scheme-handler/mailto", others: &[] },
    Kind { name: "Folders", main: "inode/directory", others: &[] },
    Kind { name: "PDF files", main: "application/pdf", others: &[] },
    Kind {
        name: "Text files",
        main: "text/plain",
        others: &["text/markdown", "text/x-log", "text/csv", "text/css", "text/x-python", "text/rust", "application/json", "application/x-shellscript", "application/toml"],
    },
];

/// An app that opens files or addresses
#[derive(Clone, Debug, PartialEq)]
pub struct Opener {
    /// The name of its launcher: `ashlar-pictures.desktop`
    pub launcher: String,
    pub title: String,
    types: Vec<String>,
}

/// The apps for one kind, and which of them is chosen
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub apps: Vec<Opener>,
    pub chosen: Option<usize>,
}

impl Kind {
    /// Those of these types that belong to this kind
    fn types_of<'a>(&self, app: &'a Opener) -> Vec<&'a str> {
        let is_one = |kind: &str| kind == self.main || self.others.iter().any(|other| kind == *other || (other.ends_with('/') && kind.starts_with(other)));
        app.types.iter().map(String::as_str).filter(|kind| is_one(kind)).collect()
    }

    fn choice(&self, all: &[Opener], chosen: &str) -> Choice {
        let apps: Vec<Opener> = all.iter().filter(|app| app.types.iter().any(|kind| kind == self.main)).cloned().collect();
        let chosen = apps.iter().position(|app| app.launcher == chosen);
        Choice { apps, chosen }
    }

    /// Makes this app open everything of this kind that it can. Not for the thread that draws.
    pub fn choose(&self, app: &Opener) -> bool {
        let words = [&["xdg-mime", "default", &app.launcher], &self.types_of(app)[..]].concat();
        output(10, &words).0
    }
}

fn types_in(launcher: &Path) -> Vec<String> {
    let text = String::from_utf8_lossy(&fs::read(launcher).unwrap_or_default()).into_owned();
    let entry = text.lines().map(str::trim).skip_while(|line| *line != "[Desktop Entry]").skip(1).take_while(|line| !line.starts_with('['));
    let types = entry.filter_map(|line| line.split_once('=')).find(|(key, _)| key.trim() == "MimeType").map_or("", |(_, types)| types);
    types.split(';').map(str::trim).filter(|kind| !kind.is_empty()).map(String::from).collect()
}

/// The apps in these folders that open something. A launcher in a later folder replaces one with the same name.
fn openers(folders: &[impl AsRef<Path>]) -> Vec<Opener> {
    let mut found = BTreeMap::new();
    for path in folders.iter().filter_map(|folder| fs::read_dir(folder).ok()).flatten().flatten().map(|entry| entry.path()) {
        if path.extension().is_none_or(|end| end != "desktop") {
            continue;
        }
        let launcher = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        match read_launcher(&path) {
            Some(app) => found.insert(launcher.clone(), Opener { launcher, title: app.title, types: types_in(&path) }),
            None => found.remove(&launcher),
        };
    }
    let mut apps: Vec<Opener> = found.into_values().filter(|app| !app.types.is_empty()).collect();
    apps.sort_by_cached_key(|app| app.title.to_lowercase());
    apps
}

/// What can be chosen for each of the KINDS. Not for the thread that draws.
pub fn choices() -> Vec<Choice> {
    let apps = openers(&launcher_folders());
    let ask = |kind: &Kind| output(5, &["xdg-mime", "query", "default", kind.main]).1;
    std::thread::scope(|scope| {
        let asked: Vec<_> = KINDS.iter().map(|kind| scope.spawn(move || ask(kind))).collect();
        KINDS.iter().zip(asked).map(|(kind, chosen)| kind.choice(&apps, &chosen.join().unwrap_or_default())).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::Workplace;

    #[test]
    fn finds_the_apps_for_a_kind() {
        let work = Workplace::new(&std::env::temp_dir()).unwrap();
        let (system, own) = (work.0.join("system"), work.0.join("own"));
        let write = |folder: &Path, name: &str, title: &str, more: &str| {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join(name), format!("[Desktop Entry]\nName={title}\nExec=x %U\n{more}\n[Desktop Action a]\nMimeType=audio/mpeg;\n")).unwrap();
        };
        write(&system, "Viewer.desktop", "Viewer", "MimeType=image/png;image/jpeg;video/mp4;application/pdf;");
        write(&system, "gone.desktop", "Gone", "MimeType=image/jpeg;");
        write(&own, "gone.desktop", "Gone", "MimeType=image/jpeg;\nHidden=true");
        write(&own, "a.desktop", "Album", "MimeType=image/jpeg;");
        write(&own, "none.desktop", "None", "");
        let apps = openers(&[system, own]);
        assert_eq!(apps.iter().map(|app| app.title.as_str()).collect::<Vec<_>>(), ["Album", "Viewer"]);

        let pictures = KINDS[0].choice(&apps, "Viewer.desktop");
        assert_eq!((pictures.apps.len(), pictures.chosen), (2, Some(1)));
        assert_eq!(KINDS[0].types_of(&apps[1]), ["image/png", "image/jpeg"]); // and not its videos
        let music = KINDS[2].choice(&apps, "Viewer.desktop");
        assert_eq!((music.apps.len(), music.chosen), (0, None));
    }
}
