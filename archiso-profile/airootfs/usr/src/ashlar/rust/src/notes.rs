//! The files of Notepad: plain text, read and written so that nothing is lost. The window is in
//! bin/ashlar-tools/notepad.rs.

use crate::json::{Json, object};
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

/// How many of these words there are, and the text with others in their place
pub fn replace_all(text: &str, words: &str, with: &str) -> (String, usize) {
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let (all, wanted): (Vec<char>, Vec<char>) = (text.chars().collect(), words.chars().map(lower).collect());
    let (mut out, mut at, mut count) = (String::with_capacity(text.len()), 0, 0);
    while at < all.len() {
        let is_here = !wanted.is_empty() && all[at..].len() >= wanted.len() && all[at..].iter().zip(&wanted).all(|(c, wanted)| lower(*c) == *wanted);
        if is_here {
            out.push_str(with);
            at += wanted.len();
            count += 1;
        } else {
            out.push(all[at]);
            at += 1;
        }
    }
    (out, count)
}

const OPEN: &str = "☐ ";
const DONE: &str = "☑ ";

/// Lines as a list to tick off: first each one gets a box, then it is ticked, and then open again.
pub fn tick(lines: &str) -> String {
    let all: Vec<&str> = lines.split('\n').collect();
    let has_box = |line: &str| line.trim_start().starts_with(OPEN) || line.trim_start().starts_with(DONE);
    let some = |line: &&str| !line.trim().is_empty() || all.len() == 1;
    let make = all.iter().filter(|line| some(line)).any(|line| !has_box(line));
    let finish = all.iter().any(|line| line.trim_start().starts_with(OPEN));
    let change = |line: &&str| {
        let (room, rest) = line.split_at(line.len() - line.trim_start().len());
        match (make, finish) {
            (true, _) if some(line) && !has_box(line) => format!("{room}{OPEN}{rest}"),
            (false, true) => format!("{room}{}", rest.strip_prefix(OPEN).map_or(rest.to_string(), |rest| format!("{DONE}{rest}"))),
            (false, false) => format!("{room}{}", rest.strip_prefix(DONE).map_or(rest.to_string(), |rest| format!("{OPEN}{rest}"))),
            _ => line.to_string(),
        }
    };
    all.iter().map(change).collect::<Vec<String>>().join("\n")
}

/// What the tab of a text is called that has no file yet: its first words
pub fn tab_name(text: &str) -> String {
    let start: String = text.chars().take(400).collect();
    name_for(&start).trim_end_matches(".txt").to_string()
}

// ---- What is kept without being saved

/// A tab as it was left
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    pub id: u64,
    pub path: Option<PathBuf>,
    /// The text, if it is not the same as in its file
    pub draft: Option<String>,
    pub style: Style,
    /// When its file was changed last, as far as Notepad knows
    pub changed: Option<SystemTime>,
    /// Where the cursor was, in letters
    pub cursor: usize,
}

/// The tabs of Notepad, in a folder that only the user can read. Each text that is not saved is a file of its own there.
pub struct Keeper {
    folder: PathBuf,
}

const LIST: &str = "tabs.json";

/// Writes a file so that there is never half of it, also when the battery runs out.
fn write_private(file: &Path, text: &str) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let new = file.with_extension("new");
    let mut out = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
    out.write_all(text.as_bytes())?;
    out.sync_all()?;
    fs::rename(new, file)
}

impl Keeper {
    pub fn new(folder: PathBuf) -> Keeper {
        Keeper { folder }
    }

    fn draft(&self, id: u64) -> PathBuf {
        self.folder.join(format!("{id}.txt"))
    }

    pub fn write_draft(&self, id: u64, text: &str) -> Result<(), String> {
        use std::os::unix::fs::DirBuilderExt;
        let made = fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.folder);
        made.and_then(|()| write_private(&self.draft(id), text)).map_err(|error| why(&error))
    }

    /// Which tabs there are, in their order, and which one is in front. Texts of tabs that are gone are deleted.
    pub fn write_list(&self, tabs: &[Kept], shown: usize) -> Result<(), String> {
        let time = |time: SystemTime| {
            let since = time.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
            format!("{}.{:09}", since.as_secs(), since.subsec_nanos())
        };
        let entry = |tab: &Kept| {
            let path = tab.path.as_ref().map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
            object([
                ("id", (tab.id as f64).into()),
                ("path", path.as_str().into()),
                ("draft", tab.draft.is_some().into()),
                ("windows", tab.style.windows.into()),
                ("mark", tab.style.mark.into()),
                ("changed", tab.changed.map(time).unwrap_or_default().as_str().into()),
                ("cursor", (tab.cursor as f64).into()),
            ])
        };
        let list = object([("shown", (shown as f64).into()), ("tabs", Json::List(tabs.iter().map(entry).collect()))]);
        fs::create_dir_all(&self.folder).and_then(|()| write_private(&self.folder.join(LIST), &list.pretty())).map_err(|error| why(&error))?;
        for (id, file) in self.drafts() {
            if !tabs.iter().any(|tab| tab.id == id && tab.draft.is_some()) {
                let _ = fs::remove_file(file);
            }
        }
        Ok(())
    }

    fn drafts(&self) -> Vec<(u64, PathBuf)> {
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten().map(|entry| entry.path());
        let mut found: Vec<_> = files.filter(|file| file.extension().is_some_and(|end| end == "txt")).filter_map(|file| Some((file.file_stem()?.to_str()?.parse().ok()?, file))).collect();
        found.sort();
        found
    }

    /// The tabs from the last time, and which one was in front. A text that is there without being in the list comes back,
    /// too: the device may have been switched off in between.
    pub fn load(&self) -> (Vec<Kept>, usize) {
        let list = fs::read_to_string(self.folder.join(LIST)).ok().and_then(|text| Json::parse(&text)).unwrap_or(Json::Null);
        let time = |text: &str| {
            let (seconds, parts) = text.split_once('.')?;
            SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::new(seconds.parse().ok()?, parts.parse().ok()?))
        };
        let mut drafts = self.drafts();
        let mut tabs = Vec::new();
        for entry in list.get("tabs").map(Json::list).unwrap_or_default() {
            let id = entry.number("id").unwrap_or(0.0) as u64;
            let at = drafts.iter().position(|(draft, _)| *draft == id);
            let draft = at.map(|at| drafts.remove(at).1).and_then(|file| fs::read_to_string(file).ok());
            let path = Some(entry.text("path")).filter(|path| !path.is_empty()).map(PathBuf::from);
            tabs.push(Kept {
                id,
                path,
                draft,
                style: Style { windows: entry.flag("windows", false), mark: entry.flag("mark", false) },
                changed: time(entry.text("changed")),
                cursor: entry.number("cursor").unwrap_or(0.0) as usize,
            });
        }
        tabs.extend(drafts.into_iter().filter_map(|(id, file)| Some(Kept { id, draft: Some(fs::read_to_string(file).ok()?), ..Kept::default() })));
        let shown = (list.number("shown").unwrap_or(0.0) as usize).min(tabs.len().saturating_sub(1));
        (tabs, shown)
    }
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

    #[test]
    fn replaces_words_whatever_their_case() {
        assert_eq!(replace_all("Milk, milk and MILK", "milk", "tea"), ("tea, tea and tea".into(), 3));
        assert_eq!(replace_all("aaa", "aa", "b"), ("ba".into(), 1));
        assert_eq!((replace_all("Über", "ü", "U"), replace_all("same", "", "x")), (("Uber".into(), 1), ("same".into(), 0)));
    }

    #[test]
    fn lines_become_a_list_to_tick_off() {
        let once = tick("milk\n\n  eggs");
        assert_eq!(once, "☐ milk\n\n  ☐ eggs");
        assert_eq!((tick(&once), tick(&tick(&once))), ("☑ milk\n\n  ☑ eggs".into(), once));
        assert_eq!((tick(""), tick("☑ milk\neggs")), ("☐ ".into(), "☑ milk\n☐ eggs".into()));
    }

    #[test]
    fn tabs_come_back_without_being_saved() {
        let folder = folder("tabs");
        let keeper = Keeper::new(folder.join("kept"));
        assert_eq!(keeper.load(), (vec![], 0));
        let file = folder.join("a.txt");
        fs::write(&file, "saved").unwrap();
        let note = Kept { id: 1, draft: Some("only here\n漢字".into()), cursor: 4, ..Kept::default() };
        let style = Style { windows: true, mark: false };
        let edited = Kept { id: 2, path: Some(file.clone()), draft: Some("changed".into()), style, changed: changed(&file), cursor: 0 };
        let saved = Kept { id: 3, path: Some(file.clone()), changed: changed(&file), ..Kept::default() };
        for tab in [&note, &edited] {
            keeper.write_draft(tab.id, tab.draft.as_ref().unwrap()).unwrap();
        }
        let all = vec![note.clone(), edited.clone(), saved.clone()];
        keeper.write_list(&all, 1).unwrap();
        assert_eq!(keeper.load(), (all, 1));
        assert_eq!(fs::read_to_string(&file).unwrap(), "saved", "the file itself is only written when the user saves");
        assert_eq!(fs::metadata(folder.join("kept/1.txt")).unwrap().permissions().mode() & 0o777, 0o600);
        // A tab that was closed is gone for good.
        keeper.write_list(&[edited.clone()], 0).unwrap();
        assert!(!folder.join("kept/1.txt").exists() && keeper.load().0 == [edited]);
        // Switched off before the list was written, or with a broken one: no text is lost.
        keeper.write_draft(9, "late").unwrap();
        assert_eq!(keeper.load().0.last().unwrap().draft.as_deref(), Some("late"));
        fs::write(folder.join("kept/tabs.json"), "{").unwrap();
        assert_eq!(keeper.load().0.iter().map(|tab| tab.draft.as_deref().unwrap()).collect::<Vec<_>>(), ["changed", "late"]);
        fs::remove_dir_all(folder).unwrap();
    }
}
