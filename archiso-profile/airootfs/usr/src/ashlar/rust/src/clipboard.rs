//! What was copied (Super+V): texts, pictures and files, and those of them that are kept as favorites. A thread of the shell
//! listens (`listen`), and its screen is bin/ashlar-shell-host/clipboard.rs.
//!
//! Each copy is a file of its own that never changes, named after when it was copied and what is in it. So two computers can
//! put theirs together without any conflict (`link_sync.rs`). A favorite is a second file, which stays when the history forgets
//! the first. What a password manager marks as secret is never kept, and what is deleted here is gone, not in the trash.

use crate::files::{self, Clash, Work};
use crate::lock::{Sha256, sha256};
use crate::share_desk::Keys;
use crate::wayfire::{Wayfire, open_windows};
use crate::wayland::{self, Connection, DISPLAY, REGISTRY, numbers, reader};
use crate::{PollFd, home, link, link_sync, now_s, settings, spawn, wait_for};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// In settings.json. On unless it says otherwise.
pub const ON: &str = "clipboard_history";
/// Below the home folder
pub const FOLDER: &str = ".local/share/ashlar-clipboard/";

/// The history keeps this many, for this long, and together this much. Favorites stay.
const MOST: usize = 200;
const LONGEST_MS: u64 = 30 * 86_400_000;
const MOST_BYTES: u64 = 300 << 20;
/// One text, one picture, and the files of one favorite
const TEXT: u64 = 2 << 20;
const PICTURE: u64 = 30 << 20;
const FILES: u64 = 200 << 20;

/// Password managers mark with it what nobody should keep.
const SECRET: &str = "x-kde-passwordManagerHint";
const ADDRESSES: &str = "text/uri-list";
const TEXTS: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];
const PICTURES: [(&str, &str); 5] = [("image/png", "png"), ("image/jpeg", "jpg"), ("image/webp", "webp"), ("image/gif", "gif"), ("image/bmp", "bmp")];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Text,
    Picture,
    Files,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    /// The same for the same content
    pub id: String,
    /// In milliseconds since 1970
    pub when: u64,
    pub kind: Kind,
    pub path: PathBuf,
    pub favorite: bool,
}

/// How it looks in the list
#[derive(Debug)]
pub struct Shown {
    pub clip: Clip,
    pub title: String,
    pub about: String,
    /// For the search, in small letters
    words: String,
}

pub struct Store(PathBuf);

/// Since 1970, as two computers compare it. `now_s` begins at the start of this one.
fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn told(error: io::Error) -> String {
    error.to_string()
}

impl Clip {
    /// "1798700000000-0123456789abcdef.txt"
    fn read(path: PathBuf, favorite: bool) -> Option<Clip> {
        let (when, rest) = path.file_name()?.to_str()?.split_once('-')?;
        let (id, end) = rest.split_once('.')?;
        let kind = match end {
            "txt" => Kind::Text,
            "uris" | "files" => Kind::Files,
            _ => PICTURES.iter().find(|(_, known)| *known == end).map(|_| Kind::Picture)?,
        };
        let is_id = id.len() == 16 && id.bytes().all(|c| c.is_ascii_hexdigit());
        Some(Clip { id: is_id.then(|| id.into())?, when: when.parse().ok()?, kind, path, favorite })
    }

    fn end(&self) -> &str {
        self.path.extension().and_then(|end| end.to_str()).unwrap_or_default()
    }

    /// The text, or the beginning of it
    pub fn text(&self, most: u64) -> String {
        let mut data = Vec::new();
        let _ = fs::File::open(&self.path).and_then(|file| file.take(most).read_to_end(&mut data));
        String::from_utf8_lossy(&data).trim_end_matches('\u{fffd}').into()
    }

    /// The copied files. Those of a favorite are copies of their own.
    pub fn files(&self) -> Vec<PathBuf> {
        if self.end() == "files" {
            let mut all: Vec<PathBuf> = fs::read_dir(&self.path).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
            all.sort();
            return all;
        }
        self.text(TEXT).lines().map(files::from_address).collect()
    }

    pub fn mime(&self) -> &'static str {
        PICTURES.iter().find(|(_, end)| *end == self.end()).map_or("text/plain;charset=utf-8", |(kind, _)| kind)
    }

    pub fn show(self) -> Shown {
        let ago = ago(self.when, now_ms());
        let (title, about, words) = match self.kind {
            Kind::Text => {
                let text = self.text(4000);
                let title: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect();
                (title, ago, text)
            }
            Kind::Picture => ("Picture".into(), ago, "picture image".into()),
            Kind::Files => {
                let all = self.files();
                let names: Vec<String> = all.iter().map(|path| files::name_of(path)).collect();
                let missing = all.iter().filter(|path| !path.exists()).count();
                let count = if all.len() == 1 { "1 file".into() } else { format!("{} files", all.len()) };
                let gone = if missing == 0 { "" } else { "  ·  Not on this computer" };
                (names.join(", "), format!("{count}  ·  {ago}{gone}"), names.join(" "))
            }
        };
        Shown { clip: self, title, about, words: words.to_lowercase() }
    }
}

impl Shown {
    /// Whether all of these words are in it
    pub fn fits(&self, typed: &str) -> bool {
        typed.to_lowercase().split_whitespace().all(|word| self.words.contains(word))
    }
}

fn ago(when: u64, now: u64) -> String {
    let minutes = now.saturating_sub(when) / 60_000;
    let some = |count: u64, what: &str| format!("{count} {what}{} ago", if count == 1 { "" } else { "s" });
    match minutes {
        0 => "Just now".into(),
        1..60 => some(minutes, "minute"),
        60..1440 => some(minutes / 60, "hour"),
        _ => some(minutes / 1440, "day"),
    }
}

/// The part before the point and the file's own end
fn name(when: u64, id: &str, end: &str) -> String {
    format!("{when:013}-{id}.{end}")
}

impl Store {
    pub fn own() -> Store {
        Store(home(FOLDER.trim_end_matches('/')))
    }

    pub fn folder(&self, favorites: bool) -> PathBuf {
        self.0.join(if favorites { "favorites" } else { "recent" })
    }

    pub fn prepare(&self) -> io::Result<()> {
        for favorites in [false, true] {
            fs::DirBuilder::new().recursive(true).mode(0o700).create(self.folder(favorites))?;
        }
        Ok(())
    }

    fn read(&self, favorites: bool) -> Vec<Clip> {
        let entries = fs::read_dir(self.folder(favorites)).into_iter().flatten().flatten();
        let mut all: Vec<Clip> = entries.filter_map(|entry| Clip::read(entry.path(), favorites)).collect();
        all.sort_by(|one, other| other.path.file_name().cmp(&one.path.file_name()));
        all
    }

    /// The newest first, and each content once: two computers may have copied the same.
    pub fn all(&self, favorites: bool) -> Vec<Clip> {
        let kept: HashSet<String> = self.read(true).into_iter().map(|clip| clip.id).collect();
        let mut seen = HashSet::new();
        let mut all = self.read(favorites);
        all.retain(|clip| seen.insert(clip.id.clone()));
        all.iter_mut().for_each(|clip| clip.favorite = kept.contains(&clip.id));
        all
    }

    /// A file for something that is still coming in. The history and other computers do not see it.
    fn part(&self) -> io::Result<(PathBuf, fs::File)> {
        self.prepare()?;
        let path = self.0.join(format!("{}-{}.part", std::process::id(), now_ms()));
        let file = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path)?;
        Ok((path, file))
    }

    /// Takes the file over. The same content that was there already only becomes the newest. False if it is that already.
    fn add(&self, part: &Path, hash: &str, end: &str) -> io::Result<bool> {
        let id = &hash[..16];
        let before = self.read(false);
        if before.first().is_some_and(|newest| newest.id == id) {
            fs::remove_file(part)?;
            return Ok(false);
        }
        // Later than all others, also when the clock was wrong before
        let when = now_ms().max(before.first().map_or(0, |newest| newest.when + 1));
        fs::rename(part, self.folder(false).join(name(when, id, end)))?;
        for old in before.iter().filter(|old| old.id == id) {
            let _ = fs::remove_file(&old.path);
        }
        self.forget_old();
        Ok(true)
    }

    pub fn add_data(&self, data: &[u8], end: &str) -> io::Result<bool> {
        let (part, mut file) = self.part()?;
        file.write_all(data)?;
        self.add(&part, &sha256(data), end)
    }

    fn forget_old(&self) {
        let (mut bytes, now) = (0, now_ms());
        for (place, clip) in self.read(false).into_iter().enumerate() {
            bytes += clip.path.metadata().map_or(0, |about| about.len());
            if place > 0 && (place >= MOST || bytes > MOST_BYTES || now.saturating_sub(clip.when) > LONGEST_MS) {
                let _ = fs::remove_file(&clip.path);
            }
        }
    }

    /// Keeps it for good, or no longer. The files of a favorite are copied, so that it still works when they are gone.
    pub fn favor(&self, clip: &Clip, keep: bool) -> Result<(), String> {
        self.prepare().map_err(told)?;
        if !keep {
            // It stays in the history, if it can be there.
            if clip.end() != "files" && !self.read(false).iter().any(|other| other.id == clip.id) {
                let _ = fs::copy(&clip.path, self.folder(false).join(name(clip.when, &clip.id, clip.end())));
            }
            return self.delete_in(true, &clip.id);
        }
        if self.read(true).iter().any(|other| other.id == clip.id) {
            return Ok(());
        }
        let place = |end: &str| self.folder(true).join(name(now_ms(), &clip.id, end));
        if clip.kind != Kind::Files {
            let (part, _) = self.part().map_err(told)?;
            fs::copy(&clip.path, &part).map_err(told)?;
            return fs::rename(&part, place(clip.end())).map_err(told);
        }
        let all = clip.files();
        if all.is_empty() || all.iter().any(|path| !path.exists()) {
            return Err("These files are not on this computer.".into());
        }
        if files::measure(&all, &AtomicBool::new(false)).0 > FILES {
            return Err("They are too large to keep a copy, more than 200 MB.".into());
        }
        // Below a hidden name until everything is there
        let part = self.0.join(format!("{}-{}.files.part", std::process::id(), now_ms()));
        fs::create_dir(&part).map_err(told)?;
        let copied = files::bring_all(&all, &part, false, Clash::KeepBoth, &Work::default());
        let whole = fs::read_dir(&part).map_or(0, |entries| entries.count()) == all.len();
        if let Some(why) = copied.errors.first().cloned().or_else(|| (!whole).then(|| "Not all files could be copied.".into())) {
            let _ = fs::remove_dir_all(&part);
            return Err(why);
        }
        fs::rename(&part, place("files")).map_err(told)
    }

    fn delete_in(&self, favorites: bool, id: &str) -> Result<(), String> {
        for clip in self.read(favorites).into_iter().filter(|clip| clip.id == id) {
            if clip.path.is_dir() { fs::remove_dir_all(&clip.path) } else { fs::remove_file(&clip.path) }.map_err(told)?;
        }
        Ok(())
    }

    /// Everywhere, also as a favorite
    pub fn delete(&self, clip: &Clip) -> Result<(), String> {
        self.delete_in(false, &clip.id)?;
        self.delete_in(true, &clip.id)
    }

    /// Empties the history. Favorites stay.
    pub fn clear(&self) {
        for clip in self.read(false) {
            let _ = fs::remove_file(clip.path);
        }
    }
}

/// After every change: the other computers get it right away, if the user wants that.
pub fn tell_others() {
    if settings::load().flag(link_sync::WITH_CLIPBOARD, false) && !link::devices().is_empty() {
        spawn(&[link::PROGRAM, "sync", "--clipboard"]);
    }
}

// ---- Listening

/// What to take of all the kinds that something is offered in, and the end of its file's name
fn best(kinds: &[String]) -> Option<(&str, &'static str)> {
    let has = |kind: &str| kinds.iter().find(|other| other.eq_ignore_ascii_case(kind)).map(String::as_str);
    if has(SECRET).is_some() {
        return None;
    }
    // Browsers also offer an address for a link, so this is only for files: `keep` looks.
    if let Some(kind) = has(ADDRESSES).filter(|_| has(files::CLIPBOARD).is_some() || TEXTS.iter().all(|text| has(text).is_none())) {
        return Some((kind, "uris"));
    }
    let text = TEXTS.iter().find_map(|kind| has(kind)).map(|kind| (kind, "txt"));
    text.or_else(|| PICTURES.iter().find_map(|(kind, end)| has(kind).map(|kind| (kind, *end))))
}

/// Reads what an app gives, for as long as it goes on giving, and keeps it.
fn keep(store: &Store, mut from: io::PipeReader, end: &str) -> io::Result<bool> {
    let most = match end {
        "txt" | "uris" => TEXT,
        _ => PICTURE,
    };
    let (part, mut file) = store.part()?;
    let (mut hash, mut size, mut buffer, mut text) = (Sha256::new(), 0, vec![0; 1 << 16], Vec::new());
    let mut read = || -> io::Result<bool> {
        loop {
            if !wait_for(&mut [PollFd::readable(from.as_raw_fd())], 3000) {
                return Ok(false); // The app does not answer.
            }
            let count = from.read(&mut buffer)?;
            if count == 0 {
                return Ok(size > 0);
            }
            size += count as u64;
            if size > most {
                return Ok(false);
            }
            if most == TEXT {
                text.extend(&buffer[..count]);
            } else {
                hash.add(&buffer[..count]);
                file.write_all(&buffer[..count])?;
            }
        }
    };
    let whole = read();
    let done = match whole {
        Ok(true) if most == TEXT => {
            let text = String::from_utf8_lossy(&text);
            let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
            // Some programs offer the addresses of files as text.
            if !lines.is_empty() && lines.iter().all(|line| line.starts_with("file:///")) {
                store.add_data(lines.join("\n").as_bytes(), "uris")
            } else if text.trim_matches(|c: char| c.is_whitespace() || c == '\0').is_empty() {
                Ok(false)
            } else {
                store.add_data(if end == "uris" { text.trim() } else { &text }.as_bytes(), "txt")
            }
        }
        Ok(true) => return store.add(&part, &hash.text(), end),
        Ok(false) => Ok(false),
        Err(error) => Err(error),
    };
    let _ = fs::remove_file(&part);
    done
}

/// Listens to the clipboard until the desktop is gone.
pub fn listen(store: &Store, changed: &dyn Fn()) -> Option<()> {
    const MANAGER: &str = "zwlr_data_control_manager_v1";
    const NOTHING: u32 = 0;
    let _ = store.prepare();
    let mut desktop = Connection::open()?;
    let (mut globals, done) = (HashMap::new(), desktop.new_id());
    desktop.send(DISPLAY, 0, &numbers(&[done])); // sync
    'all: loop {
        for (object, event, content) in desktop.receive()? {
            let mut content = reader(&content);
            if object == done {
                break 'all;
            }
            if (object, event) == (REGISTRY, 0)
                && let (Some(number), Some(interface)) = (content.number(), content.text())
            {
                globals.insert(interface, number);
            }
        }
    }
    let seat = desktop.bind(*globals.get("wl_seat")?, "wl_seat", 1);
    let manager = desktop.bind(*globals.get(MANAGER)?, MANAGER, 1);
    let device = desktop.new_id();
    desktop.send(manager, 1, &numbers(&[device, seat]));
    let mut offers: HashMap<u32, Vec<String>> = HashMap::new();
    // What was in the clipboard before was kept already, and `add` notices that.
    loop {
        for (object, event, content) in desktop.receive()? {
            let mut content = reader(&content);
            if object == device {
                let offer = content.number().unwrap_or(NOTHING);
                match event {
                    0 => {
                        offers.insert(offer, Vec::new());
                    }
                    1 => {
                        let kinds = offers.get(&offer).cloned().unwrap_or_default();
                        if settings::load().flag(ON, true)
                            && let Some((kind, end)) = best(&kinds)
                            && let Ok((from, to)) = io::pipe()
                        {
                            desktop.send_file(offer, 0, &wayland::text(kind), to.as_raw_fd());
                            drop(to); // or reading would never end
                            if keep(store, from, end).unwrap_or(false) {
                                changed();
                            }
                        }
                        for old in offers.drain().map(|(old, _)| old) {
                            desktop.send(old, 1, &[]); // destroy
                        }
                    }
                    2 => return None,
                    _ => {}
                }
            } else if event == 0
                && let (Some(kinds), Some(kind)) = (offers.get_mut(&object), content.text())
            {
                kinds.push(kind);
            }
        }
    }
}

// ---- Pasting

/// Terminals have another key for it.
pub fn is_terminal(app: &str) -> bool {
    let app = app.to_lowercase();
    ["foot", "footclient", "alacritty", "kitty", "ghostty", "xterm", "com.mitchellh.ghostty"].contains(&app.as_str())
        || ["terminal", "konsole", "wezterm", "ptyxis", "org.gnome.console"].iter().any(|name| app.contains(name))
}

/// Presses Ctrl+V in the window that is in front, once the clipboard has gone from the screen.
pub fn paste() {
    std::thread::sleep(Duration::from_millis(280));
    let mut front = Wayfire::default();
    let Some(window) = open_windows(&mut front).into_iter().flatten().find(|window| window.activated && !window.minimized) else { return };
    // Letters where everybody's apps look for them, whatever the user's own layout is
    const LAYOUT: &str = "xkb_keymap { xkb_keycodes { include \"evdev+aliases(qwerty)\" }; xkb_types { include \"complete\" }; \
                          xkb_compat { include \"complete\" }; xkb_symbols { include \"pc+us+inet(evdev)\" }; };\0";
    const CTRL: u32 = 29;
    const SHIFT: u32 = 42;
    const V: u32 = 47;
    let Some(mut keys) = Keys::connect() else { return };
    let shift = is_terminal(&window.app_id);
    let ms = || now_s() * 1000.0;
    keys.layout(LAYOUT.as_bytes());
    keys.press(CTRL, true, ms());
    if shift {
        keys.press(SHIFT, true, ms());
    }
    keys.modifiers([4 | u32::from(shift), 0, 0, 0]);
    keys.press(V, true, ms());
    keys.press(V, false, ms());
    if shift {
        keys.press(SHIFT, false, ms());
    }
    keys.press(CTRL, false, ms());
    keys.modifiers([0; 4]);
    keys.finish();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> Store {
        let folder = std::env::temp_dir().join(format!("ashlar-clipboard-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let store = Store(folder);
        store.prepare().unwrap();
        store
    }

    fn texts(store: &Store, favorites: bool) -> Vec<String> {
        store.all(favorites).iter().map(|clip| clip.text(100)).collect()
    }

    #[test]
    fn the_newest_is_first_and_nothing_is_there_twice() {
        let store = store("order");
        for (text, new) in [("one", true), ("two", true), ("two", false), ("one", true)] {
            assert_eq!(store.add_data(text.as_bytes(), "txt").unwrap(), new);
        }
        assert_eq!(texts(&store, false), ["one", "two"]);
        assert!(store.all(false)[0].when > 1_700_000_000_000, "the date, not how long the computer is on");
        // The same from another computer
        let two = store.all(false)[1].clone();
        fs::copy(&two.path, store.folder(false).join(name(two.when + 100_000, &two.id, "txt"))).unwrap();
        assert_eq!(texts(&store, false), ["two", "one"]);
        store.delete(&two).unwrap();
        assert_eq!(texts(&store, false), ["one"]);
        assert_eq!(fs::read_dir(&store.0).unwrap().count(), 2, "nothing is left over");
        fs::remove_dir_all(store.0).unwrap();
    }

    #[test]
    fn favorites_stay() {
        let store = store("favorites");
        store.add_data(b"keep me", "txt").unwrap();
        store.favor(&store.all(false)[0], true).unwrap();
        for number in 0..MOST + 5 {
            store.add_data(number.to_string().as_bytes(), "txt").unwrap();
        }
        assert_eq!((store.all(false).len(), texts(&store, true)), (MOST, vec!["keep me".to_string()]));
        store.clear();
        assert_eq!((store.all(false).len(), store.all(true).len()), (0, 1));
        // Not a favorite anymore: back to the history
        store.favor(&store.all(true)[0], false).unwrap();
        assert_eq!((texts(&store, false), store.all(true).len()), (vec!["keep me".to_string()], 0));
        assert!(!store.all(false)[0].favorite);
        fs::remove_dir_all(store.0).unwrap();
    }

    #[test]
    fn favorite_files_outlive_the_original() {
        let store = store("files");
        let place = store.0.join("place");
        fs::create_dir_all(place.join("sub")).unwrap();
        fs::write(place.join("a b.txt"), "a").unwrap();
        fs::write(place.join("sub/c"), "c").unwrap();
        let list = [place.join("a b.txt"), place.join("sub")].map(|path| files::address(&path)).join("\n");
        store.add_data(list.as_bytes(), "uris").unwrap();
        let clip = store.all(false)[0].clone();
        assert_eq!((clip.kind, clip.files().len()), (Kind::Files, 2));
        store.favor(&clip, true).unwrap();
        fs::remove_dir_all(&place).unwrap();
        assert!(clip.clone().show().about.ends_with("Not on this computer"));
        let kept = store.all(true)[0].clone();
        let all = kept.files();
        assert_eq!((fs::read_to_string(&all[0]).unwrap(), fs::read_to_string(all[1].join("c")).unwrap()), ("a".into(), "c".into()));
        assert!(kept.show().title.contains("a b.txt"));
        assert!(store.all(false)[0].favorite);
        fs::remove_dir_all(store.0).unwrap();
    }

    #[test]
    fn takes_what_is_most_useful_and_no_secrets() {
        let best = |kinds: &[&str]| best(&kinds.iter().map(|kind| kind.to_string()).collect::<Vec<_>>()).map(|(kind, end)| (kind.to_string(), end));
        assert_eq!(best(&["text/html", "image/png", "text/plain", "text/plain;charset=utf-8"]), Some(("text/plain;charset=utf-8".into(), "txt")));
        assert_eq!(best(&["text/html", "image/jpeg", "image/png"]), Some(("image/png".into(), "png")));
        assert_eq!(best(&["text/uri-list", files::CLIPBOARD, "text/plain"]), Some(("text/uri-list".into(), "uris")));
        assert_eq!(best(&["text/uri-list", "text/plain"]), Some(("text/plain".into(), "txt")));
        assert_eq!(best(&["text/plain", SECRET]), None);
        assert_eq!(best(&["application/x-thing"]), None);
    }

    #[test]
    fn keeps_only_what_is_whole() {
        let store = store("whole");
        let give = |data: &[u8], end: &str| {
            let (from, mut to) = io::pipe().unwrap();
            let data = data.to_vec();
            let writer = std::thread::spawn(move || to.write_all(&data));
            let kept = keep(&store, from, end).unwrap();
            let _ = writer.join();
            kept
        };
        assert!(give(b"hello", "txt") && give(&[7; 200_000], "png") && !give(b" \n", "txt") && !give(b"", "png"));
        assert!(give(b"file:///a%20b\r\nfile:///c\r\n", "uris") && give(b"https://example.org\r\n", "uris"));
        assert!(!give(&vec![b'x'; TEXT as usize + 1], "txt"));
        assert_eq!(store.all(false).iter().map(|clip| clip.kind).collect::<Vec<_>>(), [Kind::Text, Kind::Files, Kind::Picture, Kind::Text]);
        assert_eq!(store.all(false)[1].files(), [Path::new("/a b"), Path::new("/c")]);
        assert_eq!(fs::read_dir(&store.0).unwrap().count(), 2, "nothing is left over");
        fs::remove_dir_all(store.0).unwrap();
    }

    #[test]
    fn finds_and_tells_when() {
        let store = store("find");
        store.add_data("Größe  of\nthe Garden".as_bytes(), "txt").unwrap();
        let shown = store.all(false)[0].clone().show();
        assert_eq!((shown.title.as_str(), shown.about.as_str()), ("Größe of the Garden", "Just now"));
        assert!(shown.fits("GARDEN größe") && shown.fits("") && !shown.fits("garden x"));
        assert_eq!([90_000, 7_200_000, 200_000_000].map(|age| ago(0, age)), ["1 minute ago", "2 hours ago", "2 days ago"]);
        assert!(is_terminal("foot") && is_terminal("org.gnome.Terminal") && !is_terminal("org.gnome.Nautilus") && !is_terminal("football"));
        fs::remove_dir_all(store.0).unwrap();
    }
}
