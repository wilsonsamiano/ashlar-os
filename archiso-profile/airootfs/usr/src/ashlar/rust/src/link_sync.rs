//! The same files and AI chats on the user's own computers, so that work goes on at another one. It is a part of Ashlar
//! Link: everything goes over its connection, straight from one computer to the other.
//!
//! Each two computers remember what both had when they last met (`Known`). Whatever is different from that was changed,
//! and on which side is then clear. Nothing is ever overwritten that was not looked at just before: every change names what
//! it expects to find. What was changed on both sides is kept twice, and what was deleted goes to the trash there.
//!
//! The one that starts (`run`) decides, and the other one (`answer`) only knows a few commands, for paths below `FILES` and
//! `CHATS`. It works while the screen is locked as well: people walk over to the other computer after locking this one.

use crate::files::{self, rename_new};
use crate::json::{Json, object};
use crate::lock::{Sha256, sha256, write_whole};
use crate::{clipboard, clock, link, settings};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// In settings.json. Both computers need them.
pub const WITH_FILES: &str = "link_files";
pub const WITH_CHATS: &str = "link_chats";
pub const WITH_CLIPBOARD: &str = "link_clipboard";

/// Those that end with a slash are folders.
pub const FILES: [&str; 6] = ["Documents/", "Desktop/", "Pictures/", "Music/", "Videos/", "Projects/"];
/// What was said to the AIs and what they remember. Their sign-ins are in other files, and stay where they are.
const CHATS: [&str; 13] = [
    ".claude/projects/", ".claude/history.jsonl", ".claude/plans/", ".codex/sessions/",
    ".gemini/antigravity/conversations/", ".gemini/antigravity/brain/", ".gemini/antigravity/annotations/",
    ".gemini/antigravity-cli/conversations/", ".gemini/antigravity-cli/brain/", ".gemini/antigravity-cli/annotations/",
    ".gemini/antigravity-ide/conversations/", ".gemini/antigravity-ide/brain/", ".gemini/antigravity-ide/annotations/",
];

/// A file that was changed less than so many seconds ago may still be written.
const QUIET: u64 = 3;
/// So often computers meet although nothing was changed here
const MEET: u64 = 600;
/// Replaced files are kept for so many days.
const KEPT_DAYS: i64 = 14;
/// From so many deleted files on, if they are half of a folder, the user is asked first.
const MANY: usize = 20;

const WAIT: Duration = Duration::from_secs(60);

const PART: &str = ".ashlar-link-";
const BUSY: &str = "It is busy with another computer. Try again in a moment.";
const CHANGED: &str = "It was changed in the meantime.";

type Result<T = ()> = std::result::Result<T, String>;

fn told(error: io::Error) -> String {
    error.to_string()
}

fn now() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

// ---- What is in a file, and what is in all of them

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    hash: String,
    /// It is a program.
    runs: bool,
}

/// What both computers had, by path below the home folder
type Known = BTreeMap<String, State>;

#[derive(Clone, Debug, PartialEq)]
struct Item {
    state: State,
    size: u64,
    /// In nanoseconds
    changed: u64,
    mode: u32,
}

fn write_state(state: Option<&State>) -> String {
    state.map_or("-".into(), |state| format!("{}{}", state.hash, if state.runs { 'x' } else { '.' }))
}

fn read_state(text: &str) -> Option<Option<State>> {
    if text == "-" {
        return Some(None);
    }
    let runs = text.ends_with('x');
    let hash = text.strip_suffix(['x', '.'])?;
    let fine = hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
    fine.then(|| Some(State { hash: hash.into(), runs }))
}

impl Item {
    fn line(&self) -> String {
        format!("{}\t{}\t{}\t{}", write_state(Some(&self.state)), self.size, self.changed, self.mode)
    }

    fn read(words: &[&str]) -> Option<Item> {
        let [state, size, changed, mode] = words else { return None };
        Some(Item { state: read_state(state)??, size: size.parse().ok()?, changed: changed.parse().ok()?, mode: mode.parse().ok()? })
    }

    /// For text that is put together here
    fn of(data: &[u8], like: &Item) -> Item {
        Item { state: State { hash: sha256(data), runs: like.state.runs }, size: data.len() as u64, ..like.clone() }
    }
}

#[derive(Default, Debug)]
struct Found {
    items: BTreeMap<String, Item>,
    /// Files and folders that are left alone, and why, if the user should know
    held: BTreeMap<String, String>,
}

/// Whether this path or a folder that it is in is there
fn covers(all: &BTreeMap<String, String>, path: &str) -> bool {
    all.contains_key(path) || path.match_indices('/').any(|(at, _)| all.contains_key(&path[..at]))
}

/// What programs make for themselves, and can make again
fn is_passing(name: &str) -> bool {
    ["node_modules", "__pycache__", ".venv", "lost+found"].contains(&name)
        || [".part", ".crdownload", ".swp", "-wal", "-shm", "-journal"].iter().any(|end| name.ends_with(end))
        || [PART, ".~lock.", "~$", ".Trash-"].iter().any(|start| name.starts_with(start))
}

fn is_in(root: &str, path: &str) -> bool {
    if root.ends_with('/') { path.len() > root.len() && path.starts_with(root) } else { path == root }
}

fn is_chat(path: &str) -> bool {
    CHATS.iter().any(|root| is_in(root, path))
}

/// What was copied: each is a file that never changes, and what was deleted has to be gone.
fn is_copied(path: &str) -> bool {
    is_in(clipboard::FOLDER, path)
}

/// What was hashed before, so that only changed files are read again
#[derive(Default)]
struct Index {
    all: HashMap<String, (Mark, String)>,
    changed: bool,
}

type Mark = (u64, i128, i128, u64);

fn mark(about: &fs::Metadata) -> Mark {
    let nanoseconds = |seconds: i64, rest: i64| i128::from(seconds) * 1_000_000_000 + i128::from(rest);
    (about.len(), nanoseconds(about.mtime(), about.mtime_nsec()), nanoseconds(about.ctime(), about.ctime_nsec()), about.ino())
}

fn open(path: &Path) -> io::Result<fs::File> {
    const NO_LINK_NO_WAIT: i32 = 0o400_000 | 0o4000;
    fs::OpenOptions::new().read(true).custom_flags(NO_LINK_NO_WAIT).open(path)
}

fn hash_of(path: &Path, size: u64) -> io::Result<String> {
    let (mut hash, mut from) = (Sha256::new(), open(path)?.take(size));
    let mut buffer = vec![0; 1 << 16];
    loop {
        match from.read(&mut buffer)? {
            0 => return Ok(hash.text()),
            read => hash.add(&buffer[..read]),
        }
    }
}

impl Index {
    fn load(file: &Path) -> Index {
        let text = fs::read_to_string(file).unwrap_or_default();
        let read = |line: &str| {
            let [size, changed, touched, number, hash, path] = line.splitn(6, '\t').collect::<Vec<_>>()[..] else { return None };
            let mark = (size.parse().ok()?, changed.parse().ok()?, touched.parse().ok()?, number.parse().ok()?);
            Some((path.to_string(), (mark, hash.to_string())))
        };
        Index { all: text.lines().filter_map(read).collect(), ..Index::default() }
    }

    fn save(&mut self, file: &Path) -> io::Result<()> {
        if std::mem::take(&mut self.changed) {
            let line = |(path, ((size, changed, touched, number), hash)): (&String, &(Mark, String))| format!("{size}\t{changed}\t{touched}\t{number}\t{hash}\t{path}\n");
            write_whole(file, &self.all.iter().map(line).collect::<String>())?;
        }
        Ok(())
    }

    /// The hash of the file as it is now
    fn hash(&mut self, home: &Path, path: &str, about: &fs::Metadata) -> io::Result<String> {
        let mark = mark(about);
        if let Some((_, hash)) = self.all.get(path).filter(|(before, _)| *before == mark) {
            return Ok(hash.clone());
        }
        let hash = hash_of(&home.join(path), about.len())?;
        // Two changes right after each other can have the same time.
        if now().as_nanos() as i128 - mark.1.max(mark.2) > 2_000_000_000 {
            self.all.insert(path.into(), (mark, hash.clone()));
            self.changed = true;
        }
        Ok(hash)
    }
}

// ---- What has to be done

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// Both have the same already, or both do not have it anymore.
    Same,
    Send,
    Get,
    RemoveHere,
    RemoveThere,
    Both,
}

fn step(known: Option<&State>, here: Option<&State>, there: Option<&State>) -> Step {
    if here == there {
        Step::Same
    } else if here == known {
        if there.is_some() { Step::Get } else { Step::RemoveHere }
    } else if there == known {
        if here.is_some() { Step::Send } else { Step::RemoveThere }
    } else if here.is_none() {
        Step::Get // Changed there after it was deleted here
    } else if there.is_none() {
        Step::Send
    } else {
        Step::Both
    }
}

/// What happens when many files were deleted at once
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Deleted {
    #[default]
    Ask,
    /// Delete them on the other one, too.
    Agree,
    /// Bring them back.
    Undo,
}

/// The Git project that this file belongs to, if it is one of Git's own
fn project(path: &str) -> Option<&str> {
    path.find("/.git/").map(|at| &path[..at])
}

/// Git writes these again when it only looks at a project.
fn says_little(path: &str) -> bool {
    path.ends_with("/.git/index") || path.ends_with("/.git/FETCH_HEAD")
}

/// Puts the steps in order, and holds back what must not be done without the user.
#[allow(clippy::type_complexity)]
fn plan(known: &Known, here: &Found, there: &Found, names: (&str, &str), roots: &[&str], deleted: Deleted) -> (Vec<(String, Step)>, BTreeMap<String, String>, Vec<String>) {
    let paths: BTreeSet<&String> = known.keys().chain(here.items.keys()).chain(there.items.keys()).collect();
    let mut steps: Vec<(String, Step)> = Vec::new();
    for path in paths {
        let is_shared = roots.iter().any(|root| is_in(root, path));
        if is_shared && !covers(&here.held, path) && !covers(&there.held, path) {
            let state = |found: &Found| found.items.get(path).map(|item| item.state.clone());
            steps.push((path.clone(), step(known.get(path), state(here).as_ref(), state(there).as_ref())));
        }
    }

    // Git's own files only fit together as a whole, so a project that went on in both places is not mixed.
    let mut ways: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    for (path, step) in &steps {
        if let Some(name) = project(path).filter(|_| !says_little(path)) {
            let way = ways.entry(name.into()).or_default();
            way.0 |= matches!(step, Step::Send | Step::RemoveThere | Step::Both);
            way.1 |= matches!(step, Step::Get | Step::RemoveHere | Step::Both);
        }
    }
    let mut held: BTreeMap<String, String> = BTreeMap::new();
    for (name, way) in &ways {
        if *way == (true, true) {
            held.insert(name.clone(), "this Git project was changed on both. Push it on one and pull it on the other".into());
        }
    }
    steps.retain(|(path, _)| !covers(&held, path));
    for (path, step) in &mut steps {
        if *step == Step::Both && says_little(path) {
            let newer = |found: &Found| found.items.get(path).map_or(0, |item| item.changed);
            *step = match project(path).and_then(|name| ways.get(name)) {
                Some((true, _)) => Step::Send,
                Some((_, true)) => Step::Get,
                _ if newer(here) >= newer(there) => Step::Send,
                _ => Step::Get,
            };
        }
    }

    // A folder that is suddenly empty is more often an accident than a wish.
    let mut many = Vec::new();
    for root in roots {
        for (way, instead) in [(Step::RemoveHere, Step::Send), (Step::RemoveThere, Step::Get)] {
            let is_one = |(path, step): &&mut (String, Step)| *step == way && is_in(root, path);
            let count = steps.iter_mut().filter(is_one).count();
            if count < MANY || *root == clipboard::FOLDER || count * 2 < known.keys().filter(|path| is_in(root, path)).count() {
                continue;
            }
            match deleted {
                Deleted::Agree => {}
                Deleted::Undo => steps.iter_mut().filter(is_one).for_each(|(_, step)| *step = instead),
                Deleted::Ask => {
                    let place = if way == Step::RemoveHere { names.1 } else { names.0 };
                    many.push(format!("{count} files in {} were deleted on {place}", root.trim_end_matches('/')));
                    steps.retain(|(path, step)| *step != way || !is_in(root, path));
                }
            }
        }
    }

    // What is new comes first, so that a moved file is still there to be copied. Git's names come after what they name.
    steps.sort_by_key(|(path, step)| {
        let removes = matches!(step, Step::RemoveHere | Step::RemoveThere);
        (removes, project(path).is_some() && !path.contains("/.git/objects/"))
    });
    (steps, held, many)
}

/// "Letter (Tablet, 2026-12-31 14.20).odt"
fn second_name(path: &str, computer: &str, changed: u64, is_taken: impl Fn(&str) -> bool) -> String {
    let (folder, name) = path.rfind('/').map_or(("", path), |at| path.split_at(at + 1));
    let (start, end) = name.split_at(files::stem_length(name).min(name.len()));
    let computer: String = computer.chars().filter(|c| !"/()".contains(*c) && !c.is_control()).collect();
    let when = clock::text_at((changed / 1_000_000_000) as i64, "%Y-%m-%d %H.%M");
    let names = std::iter::once(String::new()).chain((2..).map(|number| format!(", {number}")));
    let mut names = names.map(|number| format!("{folder}{start} ({computer}, {when}{number}){end}"));
    names.find(|name| !is_taken(name)).unwrap_or_default()
}

/// Lists that only grow: what both have, then what is new in one and in the other
fn all_lines(one: &str, other: &str) -> String {
    let same = one.lines().zip(other.lines()).take_while(|(a, b)| a == b).count();
    let there: HashSet<&str> = one.lines().collect();
    let more = other.lines().skip(same).filter(|line| !there.contains(line));
    one.lines().chain(more).flat_map(|line| [line, "\n"]).collect()
}

/// A chat that went on in both places becomes two. Its number is its name, and is in each of its lines.
fn other_chat(path: &str, text: &str) -> Option<(String, String)> {
    let name = path.rsplit('/').next()?.strip_suffix(".jsonl")?;
    let is_number = name.len() == 36 && name.bytes().enumerate().all(|(at, c)| if [8, 13, 18, 23].contains(&at) { c == b'-' } else { c.is_ascii_hexdigit() });
    let hash = is_number.then(|| sha256(text.as_bytes()))?;
    let number = format!("{}-{}-4{}-8{}-{}", &hash[..8], &hash[8..12], &hash[12..15], &hash[15..18], &hash[18..30]);
    Some((path.replace(name, &number), text.replace(name, &number)))
}

// ---- One of the two computers

pub struct Side {
    home: PathBuf,
    /// What is remembered. It is in no snapshot, and never published.
    folder: PathBuf,
    name: String,
    files: bool,
    chats: bool,
    clipboard: bool,
    /// Moves a file to the trash. Tests have one of their own.
    trash: fn(&Path) -> Result,
}

/// How it went the last time, for the window
pub struct Last {
    /// In seconds since 1970
    pub when: u64,
    pub text: String,
    /// What the user has to look at, one per line
    pub problems: String,
    /// Many files were deleted at once, and nothing happened yet.
    pub asks: bool,
    pending: String,
}

impl Side {
    pub fn own() -> Side {
        let own = settings::load();
        Side {
            home: crate::home(""),
            folder: link::folder().join("sync"),
            name: link::own_name(),
            files: own.flag(WITH_FILES, false),
            chats: own.flag(WITH_CHATS, false),
            clipboard: own.flag(WITH_CLIPBOARD, false),
            trash: |path| files::to_trash(path).map(|_| ()),
        }
    }

    pub fn is_on(&self) -> bool {
        self.files || self.chats || self.clipboard
    }

    fn kinds(&self) -> String {
        [(self.files, "files"), (self.chats, "chats"), (self.clipboard, "clipboard")].iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect::<Vec<_>>().join(",")
    }

    /// Only what both computers want
    fn with(&mut self, kinds: &str) {
        self.files &= kinds.split(',').any(|kind| kind == "files");
        self.chats &= kinds.split(',').any(|kind| kind == "chats");
        self.clipboard &= kinds.split(',').any(|kind| kind == "clipboard");
    }

    fn roots(&self) -> Vec<&'static str> {
        let (files, chats) = (FILES.iter().filter(|_| self.files), CHATS.iter().filter(|_| self.chats));
        files.chain(chats).copied().chain(self.clipboard.then_some(clipboard::FOLDER)).collect()
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }

    /// Only one at a time. None if there is another one, even after waiting that long.
    pub fn lock(&self, wait: Duration) -> Result<Option<fs::File>> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.folder).map_err(told)?;
        let file = fs::OpenOptions::new().create(true).truncate(false).write(true).open(self.file("lock")).map_err(told)?;
        let start = Instant::now();
        while file.try_lock().is_err() {
            if start.elapsed() >= wait {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(Some(file))
    }

    fn known(&self, other: &str) -> Known {
        let text = fs::read_to_string(self.file(&format!("known-{other}"))).unwrap_or_default();
        let read = |line: &str| line.split_once('\t').and_then(|(state, path)| Some((path.to_string(), read_state(state)??)));
        text.lines().filter_map(read).collect()
    }

    fn remember(&self, other: &str, known: &Known) -> Result {
        write_whole(&self.file(&format!("known-{other}")), &known_text(known)).map_err(told)
    }

    pub fn last(&self, other: &str) -> Option<Last> {
        let last = Json::parse(&fs::read_to_string(self.file(&format!("last-{other}.json"))).ok()?)?;
        Some(Last {
            when: last.number("when")? as u64,
            text: last.text("text").into(),
            problems: last.text("problems").into(),
            asks: last.flag("asks", false),
            pending: last.text("pending").into(),
        })
    }

    fn note(&self, other: &str, last: &Last) -> Result {
        let last = object([
            ("when", (last.when as f64).into()),
            ("text", last.text.as_str().into()),
            ("problems", last.problems.as_str().into()),
            ("asks", last.asks.into()),
            ("pending", last.pending.as_str().into()),
        ]);
        write_whole(&self.file(&format!("last-{other}.json")), &last.pretty()).map_err(told)
    }

    // ---- Looking

    /// Everything there is. `at_once` also takes files that were changed a moment ago.
    fn look(&self, index: &mut Index, at_once: bool) -> Found {
        let mut found = Found::default();
        let mut saved = Instant::now();
        for root in self.roots() {
            let path = root.trim_end_matches('/');
            if !self.is_plain(path) {
                found.held.insert(path.into(), "it is a link to another place".into());
            } else if let Ok(about) = self.home.join(path).symlink_metadata() {
                if about.is_dir() == root.ends_with('/') {
                    self.look_at(path, &about, index, at_once, &mut found, &mut saved);
                } else {
                    found.held.insert(path.into(), String::new());
                }
            }
        }
        // What is gone does not have to be remembered.
        let before = index.all.len();
        let roots = self.roots();
        index.all.retain(|path, _| found.items.contains_key(path) || covers(&found.held, path) || !roots.iter().any(|root| is_in(root, path)));
        index.changed |= index.all.len() != before;
        let _ = index.save(&self.file("index"));
        found
    }

    fn look_at(&self, path: &str, about: &fs::Metadata, index: &mut Index, at_once: bool, found: &mut Found, saved: &mut Instant) {
        let place = self.home.join(path);
        let mut hold = |path: &str, why: &str| {
            found.held.insert(path.into(), why.into());
        };
        if about.is_file() {
            let age = now().as_secs().checked_sub(about.mtime().max(0) as u64);
            if !at_once && !is_chat(path) && !is_copied(path) && age.is_some_and(|age| age < QUIET) {
                return hold(path, "");
            }
            let Ok(hash) = index.hash(&self.home, path, about) else { return hold(path, "it cannot be read") };
            // A chat only grows, and what was read is its beginning. Anything else has to be as it was before.
            let after = place.symlink_metadata();
            if !path.ends_with(".jsonl") && !after.is_ok_and(|after| mark(&after) == mark(about)) {
                return hold(path, "");
            }
            let state = State { hash, runs: about.mode() & 0o100 != 0 };
            let changed = (about.mtime().max(0) as u64) * 1_000_000_000 + about.mtime_nsec() as u64;
            found.items.insert(path.into(), Item { state, size: about.len(), changed, mode: about.mode() & 0o777 });
            // The first time, reading everything can take long, and may be ended.
            if saved.elapsed() > Duration::from_secs(30) {
                let _ = index.save(&self.file("index"));
                *saved = Instant::now();
            }
            return;
        }
        if !about.is_dir() {
            return hold(path, ""); // A link, or something that is no file at all
        }
        let Ok(entries) = fs::read_dir(&place).and_then(Iterator::collect::<io::Result<Vec<_>>>) else { return hold(path, "it cannot be read") };
        let names: BTreeSet<_> = entries.iter().map(fs::DirEntry::file_name).collect();
        let has = |name: String| names.contains(std::ffi::OsStr::new(&name));
        if has("CACHEDIR.TAG".into()) {
            return hold(path, "");
        }
        if place.join(".git/index.lock").exists() {
            return hold(path, "Git is working in it");
        }
        for name in &names {
            // Names that do not fit into a line of text stay where they are.
            let Some(name) = name.to_str().filter(|name| !name.contains(char::is_control)) else { continue };
            let inner = format!("{path}/{name}");
            if is_passing(name) {
                self.clear_part(&inner, name);
                continue;
            }
            let is_open = has(format!(".~lock.{name}#")) || has(format!(".{name}.swp"));
            let is_used = has(format!("{name}-wal")) || has(format!("{name}-journal"));
            if is_open || is_used {
                found.held.insert(inner, if is_open { "it is open in an app" } else { "an app is using it" }.into());
                continue;
            }
            match self.home.join(&inner).symlink_metadata() {
                Ok(about) => self.look_at(&inner, &about, index, at_once, found, saved),
                Err(_) => {
                    found.held.insert(inner, String::new());
                }
            }
        }
    }

    /// Removes what is left of a file that did not arrive.
    fn clear_part(&self, path: &str, name: &str) {
        let place = self.home.join(path);
        let is_old = |about: fs::Metadata| about.is_file() && about.modified().is_ok_and(|time| time.elapsed().is_ok_and(|age| age.as_secs() > 86_400));
        if name.starts_with(PART) && name.ends_with(".part") && place.symlink_metadata().is_ok_and(is_old) {
            let _ = fs::remove_file(place);
        }
    }

    /// Whether no folder on the way there leads somewhere else, and neither does the path itself
    fn is_plain(&self, path: &str) -> bool {
        let ends = path.match_indices('/').map(|(at, _)| at).chain([path.len()]);
        ends.into_iter().all(|end| !self.home.join(&path[..end]).is_symlink())
    }

    /// The place of a path that came from the other computer
    fn place(&self, path: &str) -> Result<PathBuf> {
        let is_fine = |part: &str| !part.is_empty() && part != "." && part != ".." && !is_passing(part);
        let fine = path.split('/').all(is_fine) && !path.contains(char::is_control) && self.roots().iter().any(|root| is_in(root, path));
        if !fine || !self.is_plain(path) {
            return Err("That does not belong to what is shared.".into());
        }
        Ok(self.home.join(path))
    }

    fn state_now(&self, index: &mut Index, path: &str) -> Result<Option<State>> {
        match self.home.join(path).symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(told(error)),
            Ok(about) if !about.is_file() => Err("There is something else with this name.".into()),
            Ok(about) => Ok(Some(State { hash: index.hash(&self.home, path, &about).map_err(told)?, runs: about.mode() & 0o100 != 0 })),
        }
    }

    // ---- Changing

    /// Saves a file, if what is there is what was expected. Always takes all of it from `from`.
    fn put(&self, index: &mut Index, path: &str, expected: Option<&State>, item: &Item, from: &mut dyn Read) -> Result {
        let mut from = from.take(item.size);
        let saved = self.put_from(index, path, expected, item, &mut from);
        if from.limit() > 0 {
            io::copy(&mut from, &mut io::sink()).map_err(told)?;
        }
        // It was hashed while it came in, and does not have to be read again.
        if saved.is_ok() && let Ok(about) = self.home.join(path).symlink_metadata() {
            index.all.insert(path.into(), (mark(&about), item.state.hash.clone()));
            index.changed = true;
        }
        saved
    }

    fn put_from(&self, index: &mut Index, path: &str, expected: Option<&State>, item: &Item, from: &mut dyn Read) -> Result {
        static NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let place = self.place(path)?;
        let folder = place.parent().ok_or(CHANGED)?;
        let mode = if is_chat(path) || is_copied(path) { 0o700 } else { 0o755 };
        fs::DirBuilder::new().recursive(true).mode(mode).create(folder).map_err(told)?;
        let number = NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let part = folder.join(format!("{PART}{}-{number}.part", std::process::id()));
        let mut save = || -> Result {
            let mut to = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part).map_err(told)?;
            let (mut hash, mut buffer) = (Sha256::new(), vec![0; 1 << 16]);
            loop {
                match from.read(&mut buffer).map_err(told)? {
                    0 => break,
                    read => {
                        hash.add(&buffer[..read]);
                        to.write_all(&buffer[..read]).map_err(told)?;
                    }
                }
            }
            if hash.text() != item.state.hash {
                return Err(CHANGED.into());
            }
            to.set_permissions(fs::Permissions::from_mode(item.mode & 0o777)).map_err(told)?;
            to.set_modified(UNIX_EPOCH + Duration::from_nanos(item.changed)).map_err(told)?;
            if expected.is_some() {
                to.sync_data().map_err(told)?;
            }
            drop(to);
            if self.state_now(index, path)?.as_ref() != expected {
                return Err(CHANGED.into());
            }
            if expected.is_none() {
                return rename_new(&part, &place).map_err(told);
            }
            if !is_chat(path) && !is_copied(path) && project(path).is_none() {
                self.keep(path, &place)?;
            }
            fs::rename(&part, &place).map_err(told)
        };
        let saved = save();
        if saved.is_err() {
            let _ = fs::remove_file(&part);
        }
        saved
    }

    /// Keeps the first version of each day of a file that is replaced.
    fn keep(&self, path: &str, place: &Path) -> Result {
        let kept = self.replaced().join(clock::text("%Y-%m-%d")).join(path);
        if kept.exists() {
            return Ok(());
        }
        if let Some(folder) = kept.parent() {
            fs::create_dir_all(folder).map_err(told)?;
        }
        fs::hard_link(place, &kept).or_else(|_| fs::copy(place, &kept).map(|_| ())).map_err(told)
    }

    /// The versions that were replaced here, by day
    pub fn replaced(&self) -> PathBuf {
        self.file("replaced")
    }

    fn forget_old(&self) {
        let first = clock::text_at(now().as_secs() as i64 - KEPT_DAYS * 86_400, "%Y-%m-%d");
        for day in fs::read_dir(self.replaced()).into_iter().flatten().flatten() {
            let name = day.file_name().to_string_lossy().into_owned();
            if name.len() == 10 && name.starts_with("20") && name < first {
                let _ = fs::remove_dir_all(day.path());
            }
        }
    }

    fn remove(&self, index: &mut Index, path: &str, expected: &State) -> Result {
        let place = self.place(path)?;
        if self.state_now(index, path)?.as_ref() != Some(expected) {
            return Err(CHANGED.into());
        }
        // A file that was only moved or renamed is at its new place already, and needs no copy in the trash.
        let twins: Vec<String> = index.all.iter().filter(|(other, (_, hash))| *hash == expected.hash && *other != path).map(|(other, _)| other.clone()).collect();
        let is_moved = twins.iter().any(|twin| self.state_now(index, twin).is_ok_and(|state| state.is_some_and(|state| state.hash == expected.hash)));
        if is_moved || is_copied(path) { fs::remove_file(&place).map_err(told)? } else { (self.trash)(&place)? }
        index.all.remove(path);
        index.changed = true;
        // Folders that are empty now, up to the shared one. Others cannot be removed this way.
        let ends: Vec<usize> = path.match_indices('/').map(|(at, _)| at).collect();
        for end in ends.into_iter().rev() {
            let folder = &path[..end];
            if !self.roots().iter().any(|root| is_in(root, folder)) || fs::remove_dir(self.home.join(folder)).is_err() {
                break;
            }
        }
        Ok(())
    }

    /// A file here with this content
    fn twin(&self, index: &Index, hash: &str) -> Option<String> {
        index.all.iter().find(|(path, (_, other))| other == hash && self.place(path).is_ok()).map(|(path, _)| path.clone())
    }

    /// Writes exactly so many bytes, also when the file has become shorter. The hash does not fit then.
    fn give(&self, path: &str, size: u64, to: &mut dyn Write) -> Result {
        let mut from = open(&self.home.join(path)).map_err(told)?.take(size);
        let given = io::copy(&mut from, to).map_err(told)?;
        io::copy(&mut io::repeat(0).take(size - given), to).map_err(told)?;
        Ok(())
    }

    // ---- The one that answers

    /// Does what the other computer asks for, until it ends the line. It must be locked, and `with` the kinds of both.
    pub fn answer(&self, other: &str, at_once: bool, note: bool, from: &mut dyn BufRead, to: &mut dyn Write, tell: &dyn Fn()) -> Result {
        let mut index = Index::load(&self.file("index"));
        let mut known = self.known(other);
        let found = self.look(&mut index, at_once);
        let mut last = Last { when: now().as_secs(), text: "Everything is the same".into(), problems: String::new(), asks: false, pending: String::new() };
        let done = self.answer_all(&mut index, &mut known, &found, &mut last, from, to, tell);
        let _ = index.save(&self.file("index"));
        self.remember(other, &known)?;
        self.forget_old();
        if done.is_ok() && note {
            last.pending = pending(&known, &self.look(&mut index, false), &self.roots());
            self.note(other, &last)?;
        }
        done
    }

    #[allow(clippy::too_many_arguments)]
    fn answer_all(&self, index: &mut Index, known: &mut Known, found: &Found, last: &mut Last, from: &mut dyn BufRead, to: &mut dyn Write, tell: &dyn Fn()) -> Result {
        writeln!(to, "kinds\t{}\nknown\t{}", self.kinds(), sha256(known_text(known).as_bytes())).map_err(told)?;
        for (path, item) in &found.items {
            writeln!(to, "item\t{}\t{path}", item.line()).map_err(told)?;
        }
        for (path, why) in &found.held {
            writeln!(to, "held\t{why}\t{path}").map_err(told)?;
        }
        writeln!(to, "end").and_then(|()| to.flush()).map_err(told)?;
        let strange = || "The other computer asked for something strange.".to_string();
        while let Some(line) = read_line(from)? {
            let words: Vec<&str> = line.split('\t').collect();
            let done = match words[..] {
                ["known"] => {
                    to.write_all(known_text(known).as_bytes()).map_err(told)?;
                    writeln!(to, "end").and_then(|()| to.flush()).map_err(told)?;
                    continue;
                }
                ["same", state, path] => {
                    set(known, path, read_state(state).ok_or_else(strange)?);
                    continue;
                }
                ["get", size, path] => {
                    let size = size.parse().map_err(|_| strange())?;
                    let is_there = self.place(path).and_then(|place| open(&place).map_err(told)).map(|_| ());
                    if is_there.is_ok() {
                        writeln!(to, "ok").map_err(told)?;
                        self.give(path, size, to)?;
                        to.flush().map_err(told)?;
                        continue;
                    }
                    is_there
                }
                ["put", expected, ref item @ .., path] => {
                    let item = Item::read(item).ok_or_else(strange)?;
                    self.put(index, path, read_state(expected).ok_or_else(strange)?.as_ref(), &item, from)
                }
                // The content is here already.
                ["copy", expected, ref item @ .., path] => {
                    let item = Item::read(item).ok_or_else(strange)?;
                    let expected = read_state(expected).ok_or_else(strange)?;
                    self.copy(index, path, expected.as_ref(), &item)
                }
                ["remove", expected, path] => self.remove(index, path, &read_state(expected).flatten().ok_or_else(strange)?),
                // How it went, so that both windows say the same
                ["last", text, problems, asks] => {
                    (last.text, last.problems, last.asks) = (text.into(), problems.replace('\u{1f}', "\n"), asks == "asks");
                    continue;
                }
                ["carry on"] => {
                    tell();
                    Ok(())
                }
                _ => return Err(strange()),
            };
            match done {
                Ok(()) => writeln!(to, "ok"),
                Err(why) => writeln!(to, "no\t{}", why.replace(char::is_control, " ")),
            }
            .and_then(|()| to.flush())
            .map_err(told)?;
        }
        Ok(())
    }

    fn copy(&self, index: &mut Index, path: &str, expected: Option<&State>, item: &Item) -> Result {
        let twin = self.twin(index, &item.state.hash).ok_or("It is not here.")?;
        let mut from = open(&self.place(&twin)?).map_err(told)?;
        self.put(index, path, expected, item, &mut from)
    }
}

fn known_text(known: &Known) -> String {
    known.iter().map(|(path, state)| format!("{}\t{path}\n", write_state(Some(state)))).collect()
}

fn set(known: &mut Known, path: &str, state: Option<State>) {
    match state {
        Some(state) => known.insert(path.into(), state),
        None => known.remove(path),
    };
}

fn read_line(from: &mut dyn BufRead) -> Result<Option<String>> {
    let mut line = String::new();
    from.take(20_000).read_line(&mut line).map_err(told)?;
    if line.is_empty() {
        return Ok(None);
    }
    line.strip_suffix('\n').map(|line| Some(line.to_string())).ok_or_else(|| "The connection ended.".into())
}

/// A short sign for what is different here from what the other one had last. Empty if nothing is.
fn pending(known: &Known, here: &Found, roots: &[&str]) -> String {
    let mut text = String::new();
    for path in known.keys().chain(here.items.keys().filter(|path| !known.contains_key(*path))) {
        let state = here.items.get(path).map(|item| &item.state);
        if state != known.get(path) && !covers(&here.held, path) && roots.iter().any(|root| is_in(root, path)) {
            text += &format!("{}\t{path}\n", write_state(state));
        }
    }
    if text.is_empty() { text } else { sha256(text.as_bytes()) }
}

// ---- The one that starts

/// How it went
#[derive(Default, Debug)]
pub struct Outcome {
    pub sent: usize,
    pub got: usize,
    pub removed: usize,
    /// Changed on both: both versions are there now.
    pub twice: Vec<String>,
    /// Left alone, and why
    pub held: Vec<String>,
    /// Many deleted files, which the user has to decide about
    pub many: Vec<String>,
}

impl Outcome {
    pub fn text(&self) -> String {
        Self::words(self.sent, self.got, self.removed)
    }

    /// As the other one sees it
    fn text_there(&self) -> String {
        Self::words(self.got, self.sent, self.removed)
    }

    fn words(sent: usize, got: usize, removed: usize) -> String {
        let files = |count: usize| if count == 1 { "1 file".to_string() } else { format!("{count} files") };
        let parts = [(sent, "sent"), (got, "received"), (removed, "deleted")];
        let parts: Vec<String> = parts.iter().filter(|(count, _)| *count > 0).map(|(count, what)| format!("{} {what}", files(*count))).collect();
        if parts.is_empty() { "Everything was the same already".into() } else { parts.join(", ") }
    }

    pub fn problems(&self) -> String {
        let twice = self.twice.iter().map(|path| format!("{path} was changed on both. Both versions are there."));
        let many = self.many.iter().map(|what| format!("{what}. Nothing happened to them on the other computer yet."));
        twice.chain(many).chain(self.held.iter().cloned()).collect::<Vec<_>>().join("\n")
    }
}

/// The line to the other computer
struct There<'a> {
    from: BufReader<Box<dyn Read + 'a>>,
    to: BufWriter<Box<dyn Write + 'a>>,
}

/// The line itself broke, or only this one thing did not work.
enum Trouble {
    Line(String),
    One(String),
}

fn broken(error: io::Error) -> Trouble {
    Trouble::Line(format!("The connection ended ({error})."))
}

impl There<'_> {
    fn line(&mut self) -> std::result::Result<String, Trouble> {
        read_line(&mut self.from).map_err(Trouble::Line)?.ok_or_else(|| Trouble::Line("The connection ended.".into()))
    }

    fn answer(&mut self) -> std::result::Result<(), Trouble> {
        self.to.flush().map_err(broken)?;
        match self.line()?.split_once('\t') {
            None => Ok(()),
            Some((_, why)) => Err(Trouble::One(why.into())),
        }
    }

    fn all(&mut self) -> Result<(Found, String, String)> {
        let (mut found, mut kinds, mut known) = (Found::default(), String::new(), String::new());
        while let Some(line) = read_line(&mut self.from)? {
            let words: Vec<&str> = line.split('\t').collect();
            match words[..] {
                ["end"] => return Ok((found, kinds, known)),
                ["kinds", all] => kinds = all.into(),
                ["known", hash] => known = hash.into(),
                ["item", ref item @ .., path] => {
                    found.items.insert(path.into(), Item::read(item).ok_or("The other computer answered something strange.")?);
                }
                ["held", why, path] => {
                    found.held.insert(path.into(), why.into());
                }
                _ => return Err("The other computer answered something strange.".into()),
            }
        }
        Err("The connection ended.".into())
    }

    /// What it remembers, if that is not the same as here
    fn known(&mut self) -> Result<Known> {
        writeln!(self.to, "known").and_then(|()| self.to.flush()).map_err(told)?;
        let mut known = Known::new();
        while let Some(line) = read_line(&mut self.from)?.filter(|line| line != "end") {
            let (state, path) = line.split_once('\t').ok_or("The other computer answered something strange.")?;
            set(&mut known, path, read_state(state).flatten());
        }
        Ok(known)
    }
}

pub struct How {
    /// The user waits for it: files that were changed a moment ago go as well, and the other one says that it is ready.
    pub carry_on: bool,
    /// Until another one is done
    pub wait: bool,
    /// Only what was copied, which should be there at once. How they met is not noted then.
    pub only_clipboard: bool,
    pub deleted: Deleted,
}

struct Run<'a> {
    side: &'a Side,
    other: &'a str,
    index: Index,
    known: Known,
    here: Found,
    there: Found,
    line: There<'a>,
}

type Tried = std::result::Result<(), Trouble>;

impl Run<'_> {
    /// Both have it like this now.
    fn both_have(&mut self, path: &str, state: Option<State>) -> Tried {
        writeln!(self.line.to, "same\t{}\t{path}", write_state(state.as_ref())).map_err(broken)?;
        set(&mut self.known, path, state);
        Ok(())
    }

    /// Sends the file at `from` here to `path` there.
    fn send(&mut self, from: &str, item: &Item, path: &str, expected: Option<&State>) -> Tried {
        // It may be there under another name.
        if item.size > 4096 && self.there.items.values().any(|other| other.state.hash == item.state.hash) {
            writeln!(self.line.to, "copy\t{}\t{}\t{path}", write_state(expected), item.line()).map_err(broken)?;
            match self.line.answer() {
                Err(Trouble::One(_)) => {}
                done => return done,
            }
        }
        // Not after the announcement: then something has to follow.
        open(&self.side.home.join(from)).map_err(|error| Trouble::One(told(error)))?;
        writeln!(self.line.to, "put\t{}\t{}\t{path}", write_state(expected), item.line()).map_err(broken)?;
        self.side.give(from, item.size, &mut self.line.to).map_err(Trouble::Line)?;
        self.line.answer()
    }

    fn send_text(&mut self, data: &[u8], item: &Item, path: &str, expected: Option<&State>) -> Tried {
        writeln!(self.line.to, "put\t{}\t{}\t{path}", write_state(expected), item.line()).map_err(broken)?;
        self.line.to.write_all(data).map_err(broken)?;
        self.line.answer()
    }

    /// Gets the file at `from` there to `path` here.
    fn get(&mut self, from: &str, item: &Item, path: &str, expected: Option<&State>) -> Tried {
        if item.size > 4096 && self.side.copy(&mut self.index, path, expected, item).is_ok() {
            return Ok(());
        }
        writeln!(self.line.to, "get\t{}\t{from}", item.size).map_err(broken)?;
        self.line.answer()?;
        self.side.put(&mut self.index, path, expected, item, &mut self.line.from).map_err(Trouble::One)
    }

    fn get_text(&mut self, path: &str, item: &Item) -> std::result::Result<String, Trouble> {
        writeln!(self.line.to, "get\t{}\t{path}", item.size).map_err(broken)?;
        self.line.answer()?;
        let mut data = vec![0; item.size as usize];
        self.line.from.read_exact(&mut data).map_err(broken)?;
        let text = String::from_utf8(data).ok().filter(|text| sha256(text.as_bytes()) == item.state.hash);
        text.ok_or_else(|| Trouble::One(CHANGED.into()))
    }

    fn put_text(&mut self, text: &str, item: &Item, path: &str, expected: Option<&State>) -> Tried {
        self.side.put(&mut self.index, path, expected, item, &mut text.as_bytes()).map_err(Trouble::One)
    }

    /// It was changed on both. True if there are two of it now.
    fn join(&mut self, path: &str, here: &Item, there: &Item) -> std::result::Result<bool, Trouble> {
        let mine_wins = here.changed >= there.changed;
        let is_list = path == ".claude/history.jsonl" || path.ends_with("/MEMORY.md");
        if is_chat(path) && (is_list || path.ends_with(".jsonl")) && here.size.max(there.size) < 1 << 28 {
            let mut mine = Vec::new();
            let read = open(&self.side.home.join(path)).and_then(|file| file.take(here.size).read_to_end(&mut mine));
            read.map_err(|error| Trouble::One(told(error)))?;
            let mine = String::from_utf8(mine).ok().filter(|text| sha256(text.as_bytes()) == here.state.hash);
            let mine = mine.ok_or_else(|| Trouble::One(CHANGED.into()))?;
            let others = self.get_text(path, there)?;
            // One of them only went on where the other one stopped.
            if mine.starts_with(&others) {
                self.send(path, here, path, Some(&there.state))?;
                return self.both_have(path, Some(here.state.clone())).map(|()| false);
            }
            if others.starts_with(&mine) {
                self.put_text(&others, there, path, Some(&here.state))?;
                return self.both_have(path, Some(there.state.clone())).map(|()| false);
            }
            if is_list {
                let all = all_lines(&mine, &others);
                let item = Item::of(all.as_bytes(), if mine_wins { here } else { there });
                self.put_text(&all, &item, path, Some(&here.state))?;
                self.send_text(all.as_bytes(), &item, path, Some(&there.state))?;
                return self.both_have(path, Some(item.state)).map(|()| false);
            }
            let (loser, like) = if mine_wins { (&others, there) } else { (&mine, here) };
            if let Some((name, text)) = other_chat(path, loser) {
                let item = Item::of(text.as_bytes(), like);
                self.put_text(&text, &item, &name, None)?;
                self.send_text(text.as_bytes(), &item, &name, None)?;
                self.both_have(&name, Some(item.state))?;
                return self.newer_wins(path, here, there).map(|()| true);
            }
        }
        // Only the right to run it is different.
        if here.state.hash != there.state.hash {
            let (computer, item) = if mine_wins { (self.other, there) } else { (self.side.name.as_str(), here) };
            let name = second_name(path, computer, item.changed, |name| self.here.items.contains_key(name) || self.there.items.contains_key(name));
            if mine_wins {
                self.get(path, item, &name, None)?;
            } else {
                let mut from = open(&self.side.home.join(path)).map_err(|error| Trouble::One(told(error)))?;
                self.side.put(&mut self.index, &name, None, item, &mut from).map_err(Trouble::One)?;
            }
            self.send(&name, item, &name, None)?;
            self.both_have(&name, Some(item.state.clone()))?;
        }
        self.newer_wins(path, here, there).map(|()| here.state.hash != there.state.hash)
    }

    fn newer_wins(&mut self, path: &str, here: &Item, there: &Item) -> Tried {
        let wins = if here.changed >= there.changed {
            self.send(path, here, path, Some(&there.state))?;
            here
        } else {
            self.get(path, there, path, Some(&here.state))?;
            there
        };
        self.both_have(path, Some(wins.state.clone()))
    }

    fn all(&mut self, steps: &[(String, Step)], outcome: &mut Outcome, progress: &dyn Fn(f64)) -> Result {
        let size = |found: &Found, path: &str| found.items.get(path).map_or(0, |item| item.size) + 1000;
        let weigh = |path: &str, step: Step, run: &Self| match step {
            Step::Send | Step::Both => size(&run.here, path),
            Step::Get => size(&run.there, path),
            _ => 0,
        };
        let whole: u64 = steps.iter().map(|(path, step)| weigh(path, *step, self)).sum();
        let mut part = 0;
        for (path, step) in steps {
            let (here, there) = (self.here.items.get(path).cloned(), self.there.items.get(path).cloned());
            let expected = |item: &Option<Item>| item.as_ref().map(|item| item.state.clone());
            let done = match (step, &here, &there) {
                (Step::Same, ..) if self.known.get(path) == expected(&here).as_ref() => Ok(()),
                (Step::Same, ..) => self.both_have(path, expected(&here)),
                (Step::Send, Some(item), _) => self.send(path, item, path, expected(&there).as_ref()).and_then(|()| {
                    outcome.sent += 1;
                    self.both_have(path, Some(item.state.clone()))
                }),
                (Step::Get, _, Some(item)) => self.get(path, item, path, expected(&here).as_ref()).and_then(|()| {
                    outcome.got += 1;
                    self.both_have(path, Some(item.state.clone()))
                }),
                (Step::RemoveHere, Some(item), _) => {
                    self.side.remove(&mut self.index, path, &item.state).map_err(Trouble::One).and_then(|()| {
                        outcome.removed += 1;
                        self.both_have(path, None)
                    })
                }
                (Step::RemoveThere, _, Some(item)) => {
                    let asked = writeln!(self.line.to, "remove\t{}\t{path}", write_state(Some(&item.state))).map_err(broken);
                    asked.and_then(|()| self.line.answer()).and_then(|()| {
                        outcome.removed += 1;
                        self.both_have(path, None)
                    })
                }
                (Step::Both, Some(here), Some(there)) => self.join(path, here, there).map(|twice| {
                    outcome.sent += 1;
                    if twice {
                        outcome.twice.push(path.clone());
                    }
                }),
                _ => Ok(()),
            };
            match done {
                Err(Trouble::Line(why)) => return Err(why),
                // The next time it is as it should be.
                Err(Trouble::One(why)) if why == CHANGED => {}
                Err(Trouble::One(why)) => outcome.held.push(format!("{path}: {why}")),
                Ok(()) => {}
            }
            part += weigh(path, *step, self);
            progress(part as f64 / whole.max(1) as f64);
        }
        Ok(())
    }
}

impl Side {
    /// Makes both the same. It must be locked, and the other one listening on this line.
    pub fn run(
        &mut self, id: &str, name: &str, how: &How, from: impl Read, to: impl Write, progress: &dyn Fn(f64),
    ) -> Result<Outcome> {
        let mut index = Index::load(&self.file("index"));
        // Both look at the same time.
        let mut here = self.look(&mut index, how.carry_on);
        let mut line = There { from: BufReader::new(Box::new(from)), to: BufWriter::new(Box::new(to)) };
        let (there, kinds, digest) = line.all()?;
        self.with(&kinds);
        let roots = self.roots();
        here.items.retain(|path, _| roots.iter().any(|root| is_in(root, path)));
        let mut known = self.known(id);
        if sha256(known_text(&known).as_bytes()) != digest {
            // The last time ended early. What only one of them remembers does not count.
            let others = line.known()?;
            known.retain(|path, state| others.get(path) == Some(state));
            let gone: Vec<&String> = others.keys().filter(|path| !known.contains_key(*path)).collect();
            for path in gone {
                writeln!(line.to, "same\t-\t{path}").map_err(told)?;
            }
        }
        let (steps, held, many) = plan(&known, &here, &there, (&self.name, name), &roots, how.deleted);
        let mut outcome = Outcome { many, ..Outcome::default() };
        let mut why = |path: &str, why: &str| {
            if !why.is_empty() {
                outcome.held.push(format!("{path}: {why}"));
            }
        };
        held.iter().chain(&here.held).chain(&there.held).for_each(|(path, reason)| why(path, reason));
        outcome.held.dedup();

        let mut run = Run { side: self, other: name, index, known, here, there, line };
        let mut done = run.all(&steps, &mut outcome, progress);
        if done.is_ok() && how.carry_on {
            done = writeln!(run.line.to, "carry on").map_err(told).and_then(|()| match run.line.answer() {
                Ok(()) => Ok(()),
                Err(Trouble::Line(why) | Trouble::One(why)) => Err(why),
            });
        }
        let problems: String = outcome.problems().replace('\n', "\u{1f}").chars().filter(|c| *c == '\u{1f}' || !c.is_control()).take(4000).collect();
        let _ = writeln!(run.line.to, "last\t{}\t{problems}\t{}", outcome.text_there(), if outcome.many.is_empty() { "" } else { "asks" });
        let _ = run.line.to.flush();
        let Run { mut index, known, line, .. } = run;
        drop(line); // The other one ends, too.
        let _ = index.save(&self.file("index"));
        self.remember(id, &known)?;
        self.forget_old();
        done?;
        if how.only_clipboard {
            return Ok(outcome);
        }
        let pending = pending(&known, &self.look(&mut index, false), &roots);
        let last = Last { when: now().as_secs(), text: outcome.text(), problems: outcome.problems(), asks: !outcome.many.is_empty(), pending };
        self.note(id, &last)?;
        Ok(outcome)
    }

    /// Whether it is time to meet this computer: something was changed here, or it was long ago.
    fn is_due(&self, id: &str, found: &Found) -> bool {
        let Some(last) = self.last(id) else { return true };
        let is_old = now().as_secs().abs_diff(last.when) >= MEET;
        let pending = pending(&self.known(id), found, &self.roots());
        is_old || (!pending.is_empty() && pending != last.pending)
    }
}

/// Why it did not work
pub enum Failed {
    /// Later it may work.
    Away(String),
    /// One of them is still at it, and it works in a moment.
    Busy(String),
    Other(String),
}

/// Meets a paired computer.
pub fn meet(device: &link::Device, how: &How, progress: &dyn Fn(f64)) -> std::result::Result<Outcome, Failed> {
    let mut side = Side::own();
    if how.only_clipboard {
        side.with("clipboard");
    }
    if !side.is_on() {
        return Err(Failed::Other("Switch on first what should be the same on your computers.".into()));
    }
    let wait = if how.wait { WAIT } else { Duration::ZERO };
    let lock = side.lock(wait).map_err(Failed::Other)?;
    let _lock = lock.ok_or_else(|| Failed::Busy(BUSY.into()))?;
    let request = format!("sync 1 {} {}", if how.only_clipboard { "clipboard" } else if how.carry_on { "now" } else { "quiet" }, side.kinds());
    let start = Instant::now();
    let mut line = loop {
        match link::open_own_line(device, &request) {
            Err(why) if why == BUSY && how.wait && start.elapsed() < WAIT => std::thread::sleep(Duration::from_millis(500)),
            Err(why) if why == BUSY => return Err(Failed::Busy(why)),
            line => break line.map_err(Failed::Away)?,
        }
    };
    let outcome = side.run(&device.id(), &device.card.name, how, &mut line.from, &mut line.to, progress);
    line.end();
    outcome.map_err(Failed::Other)
}

/// For the other computer, which wants to meet this one
pub fn receive(from: &link::Device, how: &str, kinds: &str) -> Result {
    let mut side = Side::own();
    side.with(kinds);
    if !side.is_on() {
        return Err(format!("Open Ashlar Link on {} and switch on there what should be the same.", side.name));
    }
    // It must not wait: if both waited for each other, neither would ever begin.
    let _lock = side.lock(Duration::ZERO)?.ok_or(BUSY)?;
    let (mut input, mut output) = (io::stdin().lock(), BufWriter::new(io::stdout().lock()));
    writeln!(output, "ready").and_then(|()| output.flush()).map_err(told)?;
    let name = from.card.name.clone();
    // From here on the other side listens for its own words only.
    let done = side.answer(&from.id(), how == "now", how != "clipboard", &mut input, &mut output, &|| {
        crate::spawn(&["notify-send", "-a", "Ashlar Link", "-t", "10000", "Carry on here", &format!("Everything from {name} is on this computer now.")]);
    });
    if let Err(why) = done {
        eprintln!("ashlar-link: {why}");
    }
    Ok(())
}

/// Right after something was copied. If it does not work, `in_background` does it later.
pub fn clipboard_only() {
    for device in link::devices() {
        let _ = meet(&device, &How { carry_on: false, wait: true, only_clipboard: true, deleted: Deleted::Ask }, &|_| ());
    }
}

/// Meets the computers it is time for. False if one of them is not there.
pub fn in_background() -> bool {
    let side = Side::own();
    if !side.is_on() {
        return true;
    }
    let found = {
        let Ok(Some(_lock)) = side.lock(Duration::ZERO) else { return true };
        side.look(&mut Index::load(&side.file("index")), false)
    };
    let mut all_there = true;
    for device in link::devices().into_iter().filter(|device| side.is_due(&device.id(), &found)) {
        let before = side.last(&device.id()).map(|last| last.problems).unwrap_or_default();
        match meet(&device, &How { carry_on: false, wait: false, only_clipboard: false, deleted: Deleted::Ask }, &|_| ()) {
            Ok(outcome) => {
                // Not again for the same
                if (!outcome.twice.is_empty() || !outcome.many.is_empty()) && outcome.problems() != before {
                    let text: String = outcome.problems().chars().take(400).collect();
                    crate::spawn(&["notify-send", "-a", "Ashlar Link", &format!("Look at this, on {} and here", device.card.name), &text]);
                }
            }
            Err(Failed::Busy(_)) => {}
            Err(_) => all_there = false,
        }
    }
    all_there
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAT: &str = ".claude/projects/-home-ashlar/0f0e0d0c-1111-4222-8333-444455556666.jsonl";

    fn to_test_trash(path: &Path) -> Result {
        let home = path.ancestors().find(|folder| folder.join(".trash").is_dir()).ok_or("no trash")?;
        fs::rename(path, home.join(".trash").join(path.file_name().unwrap())).map_err(told)
    }

    /// Two computers in a folder of their own
    struct Two(PathBuf);

    impl Two {
        fn new(name: &str) -> Two {
            let folder = std::env::temp_dir().join(format!("ashlar-sync-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            for side in ["a", "b"] {
                fs::create_dir_all(folder.join(side).join(".trash")).unwrap();
            }
            Two(folder)
        }

        fn side(&self, name: &str) -> Side {
            let home = self.0.join(name);
            Side { folder: home.join(".sync"), home, name: name.into(), files: true, chats: true, clipboard: true, trash: to_test_trash }
        }

        fn at(&self, path: &str) -> PathBuf {
            self.0.join(path)
        }

        /// Writes a file that was changed so many seconds ago.
        fn write(&self, path: &str, text: &str, age: u64) {
            let place = self.at(path);
            fs::create_dir_all(place.parent().unwrap()).unwrap();
            fs::write(&place, text).unwrap();
            fs::File::options().write(true).open(&place).unwrap().set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.at(path)).unwrap_or_else(|_| "-".into())
        }

        fn names(&self, folder: &str) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.at(folder)).into_iter().flatten().flatten().map(|entry| entry.file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }

        /// `from` starts. After `most` bytes from the other one the connection breaks.
        fn try_meet(&self, from: &str, how: How, most: u64) -> Result<Outcome> {
            let to = if from == "a" { "b" } else { "a" };
            let (mut one, other) = (self.side(from), self.side(to));
            // Programs that other tests start hold the lock, too, for a moment.
            let wait = Duration::from_secs(10);
            let _locks = (one.lock(wait).unwrap().unwrap(), other.lock(wait).unwrap().unwrap());
            let ((there_in, here_out), (here_in, mut there_out)) = (io::pipe().unwrap(), io::pipe().unwrap());
            let (id, at_once) = (from.to_string(), how.carry_on);
            let answers = std::thread::spawn(move || other.answer(&id, at_once, true, &mut BufReader::new(there_in), &mut there_out, &|| ()));
            let done = one.run(to, to, &how, here_in.take(most), here_out, &|_| ());
            let answered = answers.join().unwrap();
            if done.is_ok() {
                answered.unwrap();
            }
            done
        }

        fn meet_with(&self, from: &str, deleted: Deleted) -> Outcome {
            self.try_meet(from, How { carry_on: true, wait: false, only_clipboard: false, deleted }, u64::MAX).unwrap()
        }

        fn meet(&self, from: &str) -> Outcome {
            self.meet_with(from, Deleted::Ask)
        }
    }

    impl Drop for Two {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn counts(outcome: &Outcome) -> (usize, usize, usize) {
        assert!(outcome.held.is_empty() && outcome.many.is_empty(), "{outcome:?}");
        (outcome.sent, outcome.got, outcome.removed)
    }

    #[test]
    fn work_goes_on_at_the_other_one() {
        let two = Two::new("goes-on");
        two.write("a/Documents/Trip/plan.txt", "one", 100);
        two.write("a/Documents/own.sh", "run", 100);
        fs::set_permissions(two.at("a/Documents/own.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        two.write("b/Pictures/ä cat.jpg", "cat", 100);
        two.write("a/private.txt", "no", 100);
        assert_eq!(counts(&two.meet("a")), (2, 1, 0));
        assert_eq!((two.read("b/Documents/Trip/plan.txt"), two.read("a/Pictures/ä cat.jpg"), two.read("b/private.txt")), ("one".into(), "cat".into(), "-".into()));
        assert_eq!(two.at("b/Documents/own.sh").metadata().unwrap().mode() & 0o777, 0o755);
        assert_eq!(two.at("a/Pictures/ä cat.jpg").metadata().unwrap().modified().unwrap(), two.at("b/Pictures/ä cat.jpg").metadata().unwrap().modified().unwrap());
        assert_eq!(counts(&two.meet("b")), (0, 0, 0));

        // Changed there, whoever starts
        two.write("b/Documents/Trip/plan.txt", "two", 50);
        assert_eq!(counts(&two.meet("a")), (0, 1, 0));
        two.write("b/Documents/Trip/plan.txt", "three", 40);
        assert_eq!(counts(&two.meet("b")), (1, 0, 0));
        assert_eq!(two.read("a/Documents/Trip/plan.txt"), "three");
        // The first version of the day is still there.
        let day = clock::text("%Y-%m-%d");
        assert_eq!(two.read(&format!("a/.sync/replaced/{day}/Documents/Trip/plan.txt")), "one");

        // Deleted here: to the trash there, with the empty folder
        fs::remove_dir_all(two.at("a/Documents/Trip")).unwrap();
        assert_eq!(counts(&two.meet("a")), (0, 0, 1));
        assert!(!two.at("b/Documents/Trip").exists() && two.names("b/.trash") == ["plan.txt"]);
        // Deleted here, but changed there: it comes back.
        fs::remove_file(two.at("a/Documents/own.sh")).unwrap();
        two.write("b/Documents/own.sh", "better", 10);
        assert_eq!(counts(&two.meet("a")), (0, 1, 0));
        assert_eq!(two.read("a/Documents/own.sh"), "better");
    }

    #[test]
    fn nothing_is_lost_when_both_changed_it() {
        let two = Two::new("both");
        two.write("a/Documents/letter.txt", "old", 500);
        two.meet("a");
        for (from, newer) in [("a", "a"), ("a", "b"), ("b", "a"), ("b", "b")] {
            let texts = [format!("{from}{newer} by a"), format!("{from}{newer} by b")];
            two.write("a/Documents/letter.txt", &texts[0], if newer == "a" { 60 } else { 200 });
            two.write("b/Documents/letter.txt", &texts[1], if newer == "b" { 60 } else { 200 });
            assert_eq!(two.meet(from).twice, ["Documents/letter.txt"]);
            let names = two.names("a/Documents");
            assert_eq!(names, two.names("b/Documents"));
            for side in ["a", "b"] {
                let all: Vec<String> = names.iter().map(|name| two.read(&format!("{side}/Documents/{name}"))).collect();
                assert!(texts.iter().all(|text| all.contains(text)), "{all:?}");
                assert_eq!(two.read(&format!("{side}/Documents/letter.txt")), format!("{from}{newer} by {newer}"));
            }
            assert_eq!(counts(&two.meet("b")), (0, 0, 0));
        }
        assert!(two.names("a/Documents").iter().any(|name| name.starts_with("letter (b, 20") && name.ends_with(").txt")));
    }

    #[test]
    fn moved_files_are_not_sent_again() {
        let two = Two::new("moved");
        let film = "film".repeat(5000);
        two.write("a/Videos/one.mkv", &film, 100);
        two.meet("a");
        fs::create_dir(two.at("a/Videos/New")).unwrap();
        fs::rename(two.at("a/Videos/one.mkv"), two.at("a/Videos/New/two.mkv")).unwrap();
        assert_eq!(counts(&two.meet("a")), (1, 0, 1));
        assert!(two.read("b/Videos/New/two.mkv") == film && two.names("b/Videos") == ["New"] && two.names("b/.trash").is_empty());
        // The same when the other one starts: it copies its own.
        fs::rename(two.at("a/Videos/New/two.mkv"), two.at("a/Videos/three.mkv")).unwrap();
        assert_eq!(counts(&two.meet("b")), (0, 1, 1));
        assert!(two.read("b/Videos/three.mkv") == film && two.names("b/.trash").is_empty());
    }

    #[test]
    fn many_deleted_files_are_asked_about() {
        let two = Two::new("many");
        for number in 0..30 {
            two.write(&format!("a/Pictures/{number}.jpg"), &number.to_string(), 100);
        }
        two.write("a/Documents/x.txt", "x", 100);
        two.meet("a");
        fs::remove_dir_all(two.at("a/Pictures")).unwrap();
        for from in ["a", "b"] {
            let outcome = two.meet(from);
            assert_eq!((outcome.many.len(), outcome.removed, outcome.sent, outcome.got), (1, 0, 0, 0), "{outcome:?}");
            for (one, other) in [("a", "b"), ("b", "a")] {
                let last = two.side(one).last(other).unwrap();
                assert!(last.asks && last.problems.starts_with("30 files in Pictures were deleted on a"), "{}", last.problems);
            }
        }
        assert_eq!(two.meet_with("a", Deleted::Undo).got, 30);
        assert_eq!(two.names("a/Pictures").len(), 30);
        fs::remove_dir_all(two.at("a/Pictures")).unwrap();
        assert_eq!(two.meet_with("b", Deleted::Agree).removed, 30);
        assert_eq!((two.names("b/.trash").len(), two.read("b/Documents/x.txt")), (30, "x".into()));
    }

    #[test]
    fn chats_go_on_and_split() {
        let two = Two::new("chats");
        let line = |text: &str| format!("{{\"sessionId\":\"0f0e0d0c-1111-4222-8333-444455556666\",\"text\":\"{text}\"}}\n");
        let start = line("hello");
        two.write(&format!("a/{CHAT}"), &start, 0);
        two.write("a/.claude/.credentials.json", "secret", 100);
        two.write("a/.claude/history.jsonl", "1\n2\n", 100);
        two.write("b/.claude/history.jsonl", "1\n3\n", 50);
        two.meet("a");
        assert_eq!((two.read(&format!("b/{CHAT}")), two.read("b/.claude/.credentials.json")), (start.clone(), "-".into()));
        assert_eq!((two.read("a/.claude/history.jsonl"), two.read("b/.claude/history.jsonl")), ("1\n2\n3\n".into(), "1\n2\n3\n".into()));

        // It went on there, and nobody remembers what both had: the longer one is right, although it is older.
        two.write(&format!("b/{CHAT}"), &(start.clone() + &line("there")), 90);
        fs::remove_file(two.at("a/.sync/known-b")).unwrap();
        assert!(two.meet("a").twice.is_empty());
        assert_eq!(two.read(&format!("a/{CHAT}")), start.clone() + &line("there"));

        // It went on in both: two chats, each with its own number
        two.write(&format!("a/{CHAT}"), &(start.clone() + &line("mine")), 5);
        two.write(&format!("b/{CHAT}"), &(start.clone() + &line("yours")), 50);
        assert_eq!(two.meet("b").twice.len(), 1);
        for side in ["a", "b"] {
            assert!(two.read(&format!("{side}/{CHAT}")).contains("mine"));
            let names = two.names(&format!("{side}/.claude/projects/-home-ashlar"));
            let other = names.iter().find(|name| !CHAT.ends_with(name.as_str())).unwrap();
            let text = two.read(&format!("{side}/.claude/projects/-home-ashlar/{other}"));
            assert!(names.len() == 2 && other.len() == 42 && text.contains("yours") && text.matches(&other[..36]).count() == 2, "{names:?}");
        }
        assert_eq!(counts(&two.meet("a")), (0, 0, 0));
    }

    #[test]
    fn copied_things_are_the_same_on_both() {
        let two = Two::new("clipboard");
        let place = |side: &str, name: &str| format!("{side}/{}{name}", clipboard::FOLDER);
        for number in 0..40 {
            two.write(&place("a", &format!("recent/{number}.txt")), &number.to_string(), 0);
        }
        two.write(&place("b", "favorites/x.files/a.txt"), "kept", 0);
        two.try_meet("a", How { carry_on: false, wait: false, only_clipboard: true, deleted: Deleted::Ask }, u64::MAX).unwrap();
        assert_eq!((two.names(&place("b", "recent")).len(), two.read(&place("a", "favorites/x.files/a.txt"))), (40, "kept".into()));
        // Emptied: nobody is asked, and nothing is left anywhere.
        fs::remove_dir_all(two.at(&place("b", "recent"))).unwrap();
        assert_eq!(counts(&two.meet("a")), (0, 0, 40));
        assert!(two.names(&place("a", "recent")).is_empty() && two.names("a/.trash").is_empty() && two.names("a/.sync/replaced").is_empty());
    }

    #[test]
    fn what_is_in_use_waits() {
        let two = Two::new("in-use");
        for (name, text) in [("a.odt", "a"), (".~lock.a.odt#", "me"), ("b.db", "b"), ("b.db-wal", "w"), ("c.txt", "c"), ("film.mkv.part", "p")] {
            two.write(&format!("a/Documents/{name}"), text, 100);
        }
        two.write("a/Documents/target/CACHEDIR.TAG", "x", 100);
        two.write("a/Documents/target/big", "x", 100);
        two.write("a/Documents/node_modules/x/y.js", "x", 100);
        std::os::unix::fs::symlink("/etc/passwd", two.at("a/Documents/link")).unwrap();
        let outcome = two.meet("a");
        assert_eq!((outcome.held.len(), two.names("b/Documents")), (2, vec!["c.txt".to_string()]), "{outcome:?}");
        fs::remove_file(two.at("a/Documents/.~lock.a.odt#")).unwrap();
        two.meet("a");
        assert_eq!(two.names("b/Documents"), ["a.odt", "c.txt"]);
        // What cannot be seen here now was not deleted.
        two.write("a/Documents/.~lock.a.odt#", "me", 0);
        two.meet("b");
        assert_eq!(two.names("b/Documents"), ["a.odt", "c.txt"]);
        // A file that is written right now waits when nobody asked.
        two.write("a/Documents/new.txt", "half", 0);
        two.try_meet("a", How { carry_on: false, wait: false, only_clipboard: false, deleted: Deleted::Ask }, u64::MAX).unwrap();
        assert_eq!(two.read("b/Documents/new.txt"), "-");
        two.meet("a");
        assert_eq!(two.read("b/Documents/new.txt"), "half");
    }

    #[test]
    fn git_projects_stay_whole() {
        let two = Two::new("git");
        for (name, text) in [(".git/HEAD", "main"), (".git/index", "i"), (".git/refs/heads/main", "1"), ("src.rs", "one")] {
            two.write(&format!("a/Projects/app/{name}"), text, 100);
        }
        two.meet("a");
        // Work here, and only a look there
        two.write("a/Projects/app/.git/refs/heads/main", "2", 50);
        two.write("a/Projects/app/.git/index", "here", 50);
        two.write("b/Projects/app/.git/index", "there", 10);
        assert_eq!(counts(&two.meet("b")), (0, 2, 0));
        assert_eq!((two.read("b/Projects/app/.git/refs/heads/main"), two.read("b/Projects/app/.git/index")), ("2".into(), "here".into()));
        // Work in both places
        two.write("a/Projects/app/.git/refs/heads/main", "3", 20);
        two.write("b/Projects/app/.git/objects/12/34", "4", 20);
        two.write("b/Projects/app/src.rs", "two", 20);
        let outcome = two.meet("a");
        assert_eq!((outcome.held.len(), two.read("a/Projects/app/src.rs"), two.read("b/Projects/app/.git/refs/heads/main")), (1, "one".into(), "2".into()));
    }

    #[test]
    fn a_broken_connection_does_no_harm() {
        let two = Two::new("broken");
        let text = |number: usize| format!("{number} ").repeat(3000);
        for number in 0..6 {
            two.write(&format!("a/Documents/a{number}"), &text(number), 100);
            two.write(&format!("b/Documents/b{number}"), &text(number + 50), 100);
        }
        // Wherever it breaks
        let mut broke = 0;
        for most in (0..60_000).step_by(1777) {
            broke += usize::from(two.try_meet("a", How { carry_on: true, wait: false, only_clipboard: false, deleted: Deleted::Ask }, most).is_err());
            for side in ["a", "b"] {
                for name in two.names(&format!("{side}/Documents")) {
                    let number: usize = name[1..].parse().unwrap_or_else(|_| panic!("{name}"));
                    assert!(two.read(&format!("{side}/Documents/{name}")) == text(number + if name.starts_with('b') { 50 } else { 0 }), "{name}");
                }
            }
        }
        assert!(broke > 5, "{broke}");
        two.write("a/Documents/a1", "changed", 10);
        let outcome = two.meet("b");
        assert!(outcome.twice.is_empty() && two.read("b/Documents/a1") == "changed" && two.names("a/Documents").len() == 12, "{outcome:?}");
    }

    #[test]
    fn nothing_gets_out_of_the_shared_folders() {
        let two = Two::new("out");
        let side = two.side("a");
        fs::create_dir_all(two.at("a/Documents")).unwrap();
        std::os::unix::fs::symlink("/tmp", two.at("a/Documents/away")).unwrap();
        for wrong in ["", "/etc/passwd", "Documents", "Documents/", "Documents/../.bashrc", "Documents/./x", "Documents//x", ".bashrc", ".claude/.credentials.json", ".claude/projects", "Documents/away/x", "Documents/away", "Documents/a\nb", ".claude/history.jsonl/x"] {
            assert!(side.place(wrong).is_err(), "{wrong}");
        }
        assert!(side.place("Documents/x").is_ok() && side.place(".claude/history.jsonl").is_ok());
        assert!(Side { chats: false, ..two.side("a") }.place(".claude/history.jsonl").is_err());
        // What was changed after it was looked at is not replaced.
        two.write("a/Documents/x", "new", 100);
        let (old, item) = (State { hash: sha256(b"old"), runs: false }, Item { state: State { hash: sha256(b"abc"), runs: false }, size: 3, changed: 1, mode: 0o644 });
        let mut from = &b"abcrest"[..];
        for expected in [Some(&old), None] {
            assert!(side.put(&mut Index::default(), "Documents/x", expected, &item, &mut from).is_err());
            assert_eq!((two.read("a/Documents/x"), from), ("new".into(), &b"rest"[..]));
            from = b"abcrest";
        }
        assert!(side.remove(&mut Index::default(), "Documents/x", &old).is_err() && two.names("a/Documents") == ["away", "x"]);
    }

    #[test]
    fn it_meets_when_there_is_something_new() {
        let two = Two::new("due");
        two.write("a/Documents/x", "1", 100);
        two.meet("a");
        let due = |name: &str, other: &str| {
            let side = two.side(name);
            side.is_due(other, &side.look(&mut Index::default(), false))
        };
        assert!(!due("a", "b") && !due("b", "a") && due("a", "new"));
        two.write("b/Documents/x", "2", 20);
        assert!(due("b", "a") && !due("a", "b"));
    }
}
