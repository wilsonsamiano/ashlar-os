//! The files of Notepad: plain text, read and written so that nothing is lost. The window is in
//! bin/ashlar-tools/notepad.rs.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Larger files make the window slow.
const MOST_BYTES: u64 = 8 * 1024 * 1024;

/// How a file was written, to write it the same way again
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    /// Lines end as on Windows
    windows: bool,
    /// It begins with the mark that Windows puts there
    mark: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Opened {
    pub text: String,
    pub style: Style,
    /// When it was changed last, to notice when another program does
    pub changed: Option<SystemTime>,
}

const MARK: &str = "\u{feff}";

pub fn changed(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|file| file.modified()).ok()
}

pub fn open(path: &Path) -> Result<Opened, String> {
    let about = fs::metadata(path).map_err(|error| why(&error))?;
    if !about.is_file() {
        return Err("this is not a file".into());
    }
    if about.len() > MOST_BYTES {
        return Err("it is too large for Notepad".into());
    }
    let bytes = fs::read(path).map_err(|error| why(&error))?;
    let text = String::from_utf8(bytes).ok().filter(|text| !text.contains('\0')).ok_or("it is not plain text")?;
    let style = Style { windows: text.contains("\r\n"), mark: text.starts_with(MARK) };
    let text = text.strip_prefix(MARK).unwrap_or(&text);
    // Only a file that has nothing else, or its other line ends would change
    let windows = style.windows && text.matches('\n').count() == text.matches("\r\n").count();
    let text = if windows { text.replace("\r\n", "\n") } else { text.to_string() };
    Ok(Opened { text, style: Style { windows, ..style }, changed: about.modified().ok() })
}

/// Writes the whole file next to the old one first: an empty battery, or a full drive, never costs the old one.
pub fn save(path: &Path, text: &str, style: Style) -> Result<(), String> {
    let text = if style.windows { text.replace('\n', "\r\n") } else { text.to_string() };
    let text = if style.mark { format!("{MARK}{text}") } else { text };
    // A link stays one: what it leads to is written.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = path.file_name().ok_or("this is not a file")?.to_string_lossy().into_owned();
    let new = path.with_file_name(format!(".{name}.{}.new", std::process::id()));
    let before = fs::metadata(&path).ok();
    if before.as_ref().is_some_and(|file| file.permissions().readonly()) {
        return Err("it can only be read".into());
    }
    let write = || -> io::Result<()> {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&new)?;
        if let Some(before) = &before {
            // A memory card has no permissions to set.
            let _ = file.set_permissions(before.permissions());
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&new, &path)
    };
    write().map_err(|error| {
        let _ = fs::remove_file(&new);
        why(&error)
    })
}

pub fn why(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => "it is not there any more".into(),
        io::ErrorKind::PermissionDenied => "you may not do that here".into(),
        io::ErrorKind::StorageFull => "there is no room left on the drive".into(),
        io::ErrorKind::ReadOnlyFilesystem => "the drive can only be read".into(),
        _ => error.to_string(),
    }
}

/// The name for a new file: its first words, as far as a file can be called that
pub fn name_for(text: &str) -> String {
    let line = text.lines().find(|line| !line.trim().is_empty()).unwrap_or("");
    let words: String = line.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { ' ' }).take(40).collect();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}.txt", if words.is_empty() { "Untitled" } else { &words })
}

/// With .txt, unless there is an ending already
pub fn with_ending(path: PathBuf) -> PathBuf {
    if path.extension().is_some() || path.exists() { path } else { path.with_extension("txt") }
}

pub fn count(text: &str) -> String {
    let (words, lines) = (text.split_whitespace().count(), text.matches('\n').count() + 1);
    let many = |count: usize, one: &str| format!("{count} {one}{}", if count == 1 { "" } else { "s" });
    format!("{} · {} · {}", many(lines, "line"), many(words, "word"), many(text.chars().count(), "character"))
}

/// Where the words are the next time after this letter, or from the beginning again. In letters, whatever their case.
pub fn find(text: &str, words: &str, after: usize, back: bool) -> Option<(usize, usize)> {
    let lower = |text: &str| text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect::<Vec<char>>();
    let (text, words) = (lower(text), lower(words));
    if words.is_empty() || words.len() > text.len() {
        return None;
    }
    let is_there = |at: &usize| text[*at..].starts_with(&words);
    let all = 0..=text.len() - words.len();
    let at = if back {
        all.clone().rev().filter(|at| *at + words.len() <= after).find(is_there).or_else(|| all.rev().find(is_there))
    } else {
        all.clone().filter(|at| *at >= after).find(is_there).or_else(|| all.clone().find(is_there))
    };
    at.map(|at| (at, at + words.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("ashlar-notes-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn a_file_stays_as_it_was_written() {
        let folder = folder("style");
        let file = folder.join("a.txt");
        for content in ["one\ntwo\n", "one\r\ntwo\r\n", "\u{feff}one\r\n", "mixed\r\nends\n", "", "ä 漢字"] {
            fs::write(&file, content).unwrap();
            let opened = open(&file).unwrap();
            assert!(!opened.text.starts_with(MARK));
            save(&file, &opened.text, opened.style).unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), content);
        }
        fs::write(&file, "one\r\n").unwrap();
        assert_eq!(open(&file).unwrap().text, "one\n");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn saving_keeps_links_and_permissions_and_leaves_nothing_behind() {
        let folder = folder("save");
        let (file, link) = (folder.join("a.sh"), folder.join("link"));
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
        symlink(&file, &link).unwrap();
        save(&link, "new", Style::default()).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!((fs::read_to_string(&file).unwrap().as_str(), fs::metadata(&file).unwrap().permissions().mode() & 0o777), ("new", 0o750));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        assert!(save(&folder.join("no/such.txt"), "x", Style::default()).is_err());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o440)).unwrap();
        assert!(save(&file, "other", Style::default()).is_err() && fs::read_to_string(&file).unwrap() == "new");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn refuses_what_is_no_text() {
        let folder = folder("refuse");
        let file = folder.join("a.bin");
        for bytes in [&b"\xff\xfe\x00"[..], b"a\0b"] {
            fs::write(&file, bytes).unwrap();
            assert_eq!(open(&file), Err("it is not plain text".into()));
        }
        assert!(open(&folder).is_err() && open(&folder.join("none")).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn names_and_counts() {
        assert_eq!([name_for("\n  Buy: milk / eggs!\nand"), name_for("../../etc"), name_for("")], ["Buy milk eggs.txt", "etc.txt", "Untitled.txt"]);
        assert_eq!([with_ending("/no/a".into()), with_ending("/no/a.md".into())], [PathBuf::from("/no/a.txt"), "/no/a.md".into()]);
        assert_eq!([count(""), count("one two\nthree\n")], ["1 line · 0 words · 0 characters", "3 lines · 3 words · 14 characters"]);
    }

    #[test]
    fn finds_words() {
        let text = "Über alles, über";
        assert_eq!([find(text, "über", 0, false), find(text, "über", 1, false), find(text, "über", 13, false)], [Some((0, 4)), Some((12, 16)), Some((0, 4))]);
        assert_eq!([find(text, "über", 12, true), find(text, "über", 0, true), find(text, "nie", 0, false), find("", "a", 0, false)], [Some((0, 4)), Some((12, 16)), None, None]);
    }
}
