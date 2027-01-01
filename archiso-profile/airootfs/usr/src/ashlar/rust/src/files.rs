//! What Files does with files: listing, copying, moving, the trash, undoing and searching. Its window is in
//! bin/ashlar-files.
//!
//! Nothing here may lose a file:
//!   - A copy has another name until it is complete, and the original of a move stays until the copy is on the drive.
//!   - Nothing is overwritten. What is replaced goes to the trash first.
//!   - Only `delete_forever` deletes something that has no copy, and only what is in the trash.

use crate::json::Json;
use crate::{clock, home, output};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::{CString, OsStr, OsString, c_char, c_int};
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as Order};
use std::time::SystemTime;

type Result<T = ()> = std::result::Result<T, String>;

unsafe extern "C" {
    fn renameat2(from_folder: c_int, from: *const c_char, to_folder: c_int, to: *const c_char, how: u32) -> c_int;
    fn syncfs(file: c_int) -> c_int;
    fn statvfs(path: *const c_char, result: *mut Room) -> c_int;
    fn getuid() -> u32;
}

/// `struct statvfs` on x86-64
#[repr(C)]
#[derive(Default)]
struct Room {
    block: u64,
    fragment: u64,
    blocks: u64,
    free: u64,
    available: u64,
    rest: [u64; 11],
}

const OTHER_DRIVE: i32 = 18; // EXDEV

fn why(error: &io::Error) -> String {
    match error.raw_os_error() {
        Some(27) => "it is too big for this drive".into(),
        Some(22 | 36) => "this drive does not take that name".into(),
        Some(39) => "the folder is not empty".into(),
        _ => crate::notes::why(error),
    }
}

/// The name of a file or folder, to be read
pub fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.to_string_lossy(), OsStr::to_string_lossy).into_owned()
}

fn about<T>(path: &Path, result: io::Result<T>) -> Result<T> {
    result.map_err(|error| format!("{}: {}", name_of(path), why(&error)))
}

/// Also true for a link that leads nowhere
fn is_there(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

// ---- Listing

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
    pub link: bool,
    pub hidden: bool,
    pub size: u64,
    pub changed: Option<SystemTime>,
    /// For something in the trash: where it was
    pub from: Option<PathBuf>,
}

impl Entry {
    pub fn new(path: PathBuf) -> Option<Entry> {
        let own = path.symlink_metadata().ok()?;
        // Of what a link leads to, as far as that is there
        let file = if own.is_symlink() { path.metadata().unwrap_or_else(|_| own.clone()) } else { own.clone() };
        let name = name_of(&path);
        Some(Entry {
            folder: file.is_dir(),
            link: own.is_symlink(),
            hidden: name.starts_with('.'),
            size: if file.is_dir() { 0 } else { file.len() },
            changed: file.modified().ok(),
            from: None,
            name,
            path,
        })
    }

    pub fn changed_text(&self) -> String {
        self.changed.map(when).unwrap_or_default()
    }

    /// Whether a small picture of it can be shown
    pub fn is_picture(&self) -> bool {
        let ending = self.ending();
        !self.folder && self.size < 60_000_000 && ["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg", "avif", "heic", "heif", "jxl", "tif", "tiff"].contains(&ending.as_str())
    }

    pub fn ending(&self) -> String {
        self.path.extension().map(|end| end.to_string_lossy().to_lowercase()).unwrap_or_default()
    }

    pub fn is_archive(&self) -> bool {
        !self.folder && is_archive_name(&self.name)
    }

    pub fn is_installable(&self) -> bool {
        !self.folder
            && matches!(
                crate::downloads::Kind::of(&self.path),
                crate::downloads::Kind::AppImage | crate::downloads::Kind::Flatpak | crate::downloads::Kind::Package | crate::downloads::Kind::Windows
            )
    }

    pub fn matches_filter(&self, filter: Filter) -> bool {
        if filter == Filter::All {
            return true;
        }
        if filter == Filter::Folders {
            return self.folder;
        }
        if self.folder {
            return false;
        }
        let end = self.ending();
        match filter {
            Filter::All | Filter::Folders => true,
            Filter::Pictures => ["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg", "avif", "tif", "tiff", "heic", "ico"].contains(&end.as_str()),
            Filter::Documents => [
                "pdf", "txt", "md", "rtf", "doc", "docx", "odt", "xls", "xlsx", "ods", "csv", "ppt", "pptx", "odp", "epub",
            ]
            .contains(&end.as_str()),
            Filter::Audio => ["mp3", "flac", "wav", "ogg", "opus", "m4a", "aac", "wma"].contains(&end.as_str()),
            Filter::Videos => ["mp4", "mkv", "webm", "mov", "avi", "m4v", "ts", "ogv"].contains(&end.as_str()),
            Filter::Archives => is_archive_name(&self.name) || ["iso", "img", "dmg"].contains(&end.as_str()),
            Filter::Code => [
                "rs", "py", "js", "ts", "tsx", "jsx", "c", "cc", "cpp", "h", "hpp", "go", "sh", "bash", "zsh", "html", "css", "json",
                "toml", "yaml", "yml", "xml", "sql", "lua", "rb", "java", "kt", "swift",
            ]
            .contains(&end.as_str()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Filter {
    All,
    Folders,
    Documents,
    Pictures,
    Audio,
    Videos,
    Archives,
    Code,
}

impl Filter {
    pub const ALL: [(Filter, &'static str); 8] = [
        (Filter::All, "All"),
        (Filter::Folders, "Folders"),
        (Filter::Documents, "Documents"),
        (Filter::Pictures, "Pictures"),
        (Filter::Audio, "Audio"),
        (Filter::Videos, "Videos"),
        (Filter::Archives, "Archives"),
        (Filter::Code, "Code"),
    ];
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort {
    Name,
    Newest,
    Largest,
    Kind,
}

/// As people sort: 2 comes before 10, and capital letters do not matter.
pub fn compare_names(one: &str, other: &str) -> Ordering {
    let (mut a, mut b) = (one.chars().peekable(), other.chars().peekable());
    let number = |text: &mut std::iter::Peekable<std::str::Chars>| {
        let mut digits = String::new();
        while let Some(digit) = text.next_if(char::is_ascii_digit) {
            digits.push(digit);
        }
        digits.trim_start_matches('0').to_string()
    };
    loop {
        let (Some(x), Some(y)) = (a.peek().copied(), b.peek().copied()) else {
            return a.peek().is_some().cmp(&b.peek().is_some()).then_with(|| one.cmp(other));
        };
        let order = if x.is_ascii_digit() && y.is_ascii_digit() {
            let (x, y) = (number(&mut a), number(&mut b));
            x.len().cmp(&y.len()).then(x.cmp(&y))
        } else {
            (a.next(), b.next());
            x.to_lowercase().cmp(y.to_lowercase())
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// Folders come first.
pub fn sort(entries: &mut [Entry], by: Sort) {
    sort_ordered(entries, by, false);
}

/// Folders come first; within folders and within files, `reversed` flips the order.
pub fn sort_ordered(entries: &mut [Entry], by: Sort, reversed: bool) {
    entries.sort_by(|a, b| {
        let order = match by {
            Sort::Name => Ordering::Equal,
            Sort::Newest => b.changed.cmp(&a.changed),
            Sort::Largest => b.size.cmp(&a.size),
            Sort::Kind => a.ending().cmp(&b.ending()),
        };
        let within = order.then_with(|| compare_names(&a.name, &b.name));
        b.folder.cmp(&a.folder).then(if reversed { within.reverse() } else { within })
    });
}

pub fn list(folder: &Path, hidden: bool, by: Sort) -> Result<Vec<Entry>> {
    list_ordered(folder, hidden, by, false)
}

pub fn list_ordered(folder: &Path, hidden: bool, by: Sort, reversed: bool) -> Result<Vec<Entry>> {
    let files = fs::read_dir(folder).map_err(|error| why(&error))?;
    let mut entries: Vec<Entry> = files.flatten().filter_map(|file| Entry::new(file.path())).filter(|entry| hidden || !entry.hidden).collect();
    sort_ordered(&mut entries, by, reversed);
    Ok(entries)
}

/// Everything below the folder with these words in its name, up to `most`. Links are not followed.
pub fn search(folder: &Path, words: &str, hidden: bool, most: usize, stop: &AtomicBool) -> Vec<Entry> {
    search_filtered(folder, words, Filter::All, hidden, most, stop)
}

/// Everything below the folder matching `words` and `filter`, up to `most`. Links are not followed.
pub fn search_filtered(folder: &Path, words: &str, filter: Filter, hidden: bool, most: usize, stop: &AtomicBool) -> Vec<Entry> {
    let words: Vec<String> = words.to_lowercase().split_whitespace().map(String::from).collect();
    let mut found = Vec::new();
    // The ones near the top come first.
    let mut folders = std::collections::VecDeque::from([folder.to_path_buf()]);
    while let Some(folder) = folders.pop_front() {
        for file in fs::read_dir(&folder).into_iter().flatten().flatten() {
            if stop.load(Order::Relaxed) || found.len() >= most {
                return found;
            }
            let name = file.file_name().to_string_lossy().to_lowercase();
            if !hidden && name.starts_with('.') {
                continue;
            }
            let path = file.path();
            // The kernel's own folders hold no files of anybody.
            let no_files = ["/proc", "/sys", "/dev", "/run"].iter().any(|system| path == Path::new(system));
            if file.file_type().is_ok_and(|kind| kind.is_dir()) && !no_files {
                folders.push_back(path.clone());
            }
            if words.iter().all(|word| name.contains(word))
                && let Some(entry) = Entry::new(path).filter(|entry| entry.matches_filter(filter))
            {
                found.push(entry);
            }
        }
    }
    found
}

/// Recently changed files under `root` (skipping caches and build trees), newest first.
pub fn recent_files(root: &Path, hidden: bool, most: usize, stop: &AtomicBool) -> Vec<Entry> {
    const SKIP: [&str; 11] = [".cache", ".local", ".cargo", ".rustup", ".git", ".npm", ".mozilla", "node_modules", "target", "__pycache__", "Trash"];
    let mut found = Vec::new();
    let mut scanned = 0usize;
    let mut folders = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(folder) = folders.pop_front() {
        for file in fs::read_dir(&folder).into_iter().flatten().flatten() {
            if stop.load(Order::Relaxed) || scanned >= 25_000 {
                break;
            }
            scanned += 1;
            let raw_name = file.file_name();
            let name = raw_name.to_string_lossy();
            if (!hidden && name.starts_with('.')) || SKIP.contains(&name.as_ref()) {
                continue;
            }
            let Ok(kind) = file.file_type() else { continue };
            if kind.is_dir() {
                folders.push_back(file.path());
            } else if kind.is_file()
                && let Some(entry) = Entry::new(file.path())
            {
                found.push(entry);
            }
        }
        if stop.load(Order::Relaxed) || scanned >= 25_000 {
            break;
        }
    }
    found.sort_by(|a, b| b.changed.cmp(&a.changed).then_with(|| compare_names(&a.name, &b.name)));
    found.truncate(most);
    found
}

/// The files and folders below this one, up to `most`, without hidden ones and what programs build. The ones near the top
/// come first.
pub fn everything_below(folder: &Path, most: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = std::collections::VecDeque::from([folder.to_path_buf()]);
    while let Some(folder) = folders.pop_front() {
        let mut inside: Vec<PathBuf> = Vec::new();
        for file in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = file.file_name();
            if name.as_bytes().starts_with(b".") {
                continue;
            }
            if file.file_type().is_ok_and(|kind| kind.is_dir()) && name != "node_modules" && name != "target" {
                folders.push_back(file.path());
            }
            inside.push(file.path());
        }
        inside.sort();
        found.append(&mut inside);
        if found.len() >= most {
            found.truncate(most);
            break;
        }
    }
    found
}

pub fn size_text(bytes: u64) -> String {
    let mut size = bytes as f64;
    for unit in ["bytes", "KB", "MB", "GB"] {
        if size < 999.5 {
            return if unit == "bytes" || size >= 99.95 { format!("{size:.0} {unit}") } else { format!("{size:.1} {unit}") };
        }
        size /= 1000.0;
    }
    format!("{size:.1} TB")
}

fn when(time: SystemTime) -> String {
    let seconds = time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64);
    let today = clock::text("%Y-%m-%d");
    let format = match clock::text_at(seconds, "%Y-%m-%d") {
        day if day == today => "Today, %-I:%M %p",
        day if day[..4] == today[..4] => "%b %-d, %-I:%M %p",
        _ => "%b %-d, %Y",
    };
    clock::text_at(seconds, format)
}

/// How many bytes still fit on the drive with this folder, and how large the drive is in total
pub fn room_of(folder: &Path) -> Option<(u64, u64)> {
    let path = c_path(folder).ok()?;
    let mut room = Room::default();
    // SAFETY: the path ends with a zero, and the struct is as large as that of the system, or larger.
    (unsafe { statvfs(path.as_ptr(), &mut room) } == 0)
        .then(|| (room.available.saturating_mul(room.fragment), room.blocks.saturating_mul(room.fragment)))
}

/// How many bytes still fit on the drive with this folder
pub fn free_room(folder: &Path) -> Option<u64> {
    room_of(folder).map(|(free, _)| free)
}

// ---- Names

pub fn valid_name(name: &str) -> Result {
    match name {
        "" => Err("Type a name first.".into()),
        "." | ".." => Err("This name is not possible.".into()),
        name if name.contains(['/', '\0']) => Err("A name cannot have a / in it.".into()),
        name if name.len() > 255 => Err("This name is too long.".into()),
        _ => Ok(()),
    }
}

/// Where the ending begins: after "photo" in photo.jpg, after "backup" in backup.tar.gz, at the end of .bashrc
pub fn stem_length(name: &str) -> usize {
    let Some(dot) = name.rfind('.').filter(|dot| *dot > 0) else { return name.len() };
    match name[..dot].strip_suffix(".tar") {
        Some(stem) if !stem.is_empty() => stem.len(),
        _ => dot,
    }
}

/// This path, or one with a number when something is there already: "photo (2).jpg"
pub fn free_name(path: &Path) -> PathBuf {
    if !is_there(path) {
        return path.to_path_buf();
    }
    let name = path.file_name().unwrap_or_default().as_bytes();
    let is_folder = path.is_dir();
    let stem = match std::str::from_utf8(name) {
        Ok(name) if !is_folder => stem_length(name),
        _ => name.len(),
    };
    (2..)
        .map(|number| path.with_file_name(OsString::from_vec([&name[..stem], format!(" ({number})").as_bytes(), &name[stem..]].concat())))
        .find(|path| !is_there(path))
        .unwrap_or_else(|| path.to_path_buf())
}

// ---- Copying and moving

/// How far a job is, for the thread that draws, and its wish to stop
#[derive(Default)]
pub struct Work {
    pub all: AtomicU64,
    pub done: AtomicU64,
    pub stop: AtomicBool,
    now: Mutex<String>,
}

pub const STOPPED: &str = "Stopped";

impl Work {
    pub fn now(&self) -> String {
        self.now.lock().map(|now| now.clone()).unwrap_or_default()
    }

    fn is_at(&self, path: &Path) {
        if let Ok(mut now) = self.now.lock() {
            *now = name_of(path);
        }
    }

    fn go_on(&self) -> io::Result<()> {
        if self.stop.load(Order::Relaxed) { Err(io::Error::other(STOPPED)) } else { Ok(()) }
    }
}

fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)
}

/// Renames, unless there is something with the new name.
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    const HERE: c_int = -100; // AT_FDCWD
    let (old, new) = (c_path(from)?, c_path(to)?);
    // SAFETY: both texts end with a zero.
    if unsafe { renameat2(HERE, old.as_ptr(), HERE, new.as_ptr(), 1) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    // Not every kind of drive can do both in one step.
    if !matches!(error.raw_os_error(), Some(22 | 38 | 95)) {
        return Err(error);
    }
    if is_there(to) { Err(io::ErrorKind::AlreadyExists.into()) } else { fs::rename(from, to) }
}

fn keep_dates(file: &File, like: &Metadata) {
    // Some drives keep neither, which is no reason to stop.
    let _ = file.set_permissions(fs::Permissions::from_mode(like.mode() & 0o777));
    if let Ok(changed) = like.modified() {
        let _ = file.set_modified(changed);
    }
}

/// `to` must not be there yet.
fn copy_all(from: &Path, to: &Path, work: &Work) -> Result {
    about(from, work.go_on())?;
    let like = about(from, from.symlink_metadata())?;
    let kind = like.file_type();
    if kind.is_symlink() {
        return about(from, fs::read_link(from).and_then(|goal| symlink(goal, to)));
    }
    if kind.is_dir() {
        about(from, fs::DirBuilder::new().mode(0o700).create(to))?;
        for file in about(from, fs::read_dir(from))? {
            let file = about(from, file)?;
            copy_all(&file.path(), &to.join(file.file_name()), work)?;
        }
        if let Ok(folder) = File::open(to) {
            keep_dates(&folder, &like);
        }
        return Ok(());
    }
    if !kind.is_file() {
        return Err(format!("{}: this is no usual file", name_of(from)));
    }
    work.is_at(from);
    let copy = || -> io::Result<()> {
        let mut input = File::open(from)?;
        let mut output = fs::OpenOptions::new().write(true).create_new(true).open(to)?;
        let mut part = vec![0; 1 << 20];
        loop {
            work.go_on()?;
            let size = match input.read(&mut part) {
                Ok(0) => break,
                Ok(size) => size,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            output.write_all(&part[..size])?;
            work.done.fetch_add(size as u64, Order::Relaxed);
        }
        keep_dates(&output, &like);
        Ok(())
    };
    about(from, copy())
}

/// Waits until everything is on the drive with this folder, so that a stick can be pulled out.
fn on_the_drive(folder: &Path) -> Result {
    let written = File::open(folder).and_then(|folder| {
        // SAFETY: the folder is open.
        if unsafe { syncfs(folder.as_raw_fd()) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    });
    about(folder, written)
}

/// Deletes, also from folders that are only to be read.
fn delete(path: &Path) -> io::Result<()> {
    let once = || if path.symlink_metadata()?.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
    match once() {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            fn open_up(folder: &Path) {
                if folder.symlink_metadata().is_ok_and(|folder| folder.is_dir()) {
                    let _ = fs::set_permissions(folder, fs::Permissions::from_mode(0o700));
                    fs::read_dir(folder).into_iter().flatten().flatten().for_each(|file| open_up(&file.path()));
                }
            }
            open_up(path);
            once()
        }
        other => other,
    }
}

/// Renames to `to`, or to a name with a number when that is taken by now.
fn put(from: &Path, to: &Path) -> io::Result<PathBuf> {
    let mut to = to.to_path_buf();
    loop {
        match rename_new(from, &to) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => to = free_name(&to),
            Err(error) => return Err(error),
            Ok(()) => return Ok(to),
        }
    }
}

/// A complete copy with this name, or one with a number
fn copy_to(from: &Path, to: &Path, work: &Work) -> Result<PathBuf> {
    let folder = to.parent().unwrap_or(Path::new("/"));
    // Hidden, and with a name that nothing else has
    let part = free_name(&folder.join(format!(".ashlar-copy-{}", std::process::id())));
    let copied = copy_all(from, &part, work).and_then(|()| about(from, put(&part, to)));
    if copied.is_err() {
        let _ = delete(&part);
    }
    copied
}

/// Moves to this name, or one with a number, also to another drive.
fn move_to(from: &Path, to: &Path, work: &Work) -> Result<PathBuf> {
    match put(from, to) {
        Ok(to) => Ok(to),
        Err(error) if error.raw_os_error() == Some(OTHER_DRIVE) => {
            let copy = copy_to(from, to, work)?;
            on_the_drive(copy.parent().unwrap_or(Path::new("/")))?;
            delete(from).map_err(|error| format!("{} was copied, but the original could not be removed: {}", name_of(from), why(&error)))?;
            Ok(copy)
        }
        Err(error) => about(from, Err(error)),
    }
}

/// What to do about something with the same name
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Clash {
    KeepBoth,
    /// The one that was there goes to the trash.
    Replace,
    Skip,
}

/// How to take something back
#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    /// Where it is now, and where it was
    Moved(PathBuf, PathBuf),
    /// A copy or a new folder
    Made(PathBuf),
    /// Where it is in the trash
    Trashed(PathBuf),
}

/// What became of a job
#[derive(Default, Debug)]
pub struct Outcome {
    pub done: usize,
    pub undo: Vec<Undo>,
    pub errors: Vec<String>,
}

/// Which of these have the name of something in the folder
pub fn clashes(sources: &[PathBuf], folder: &Path) -> Vec<String> {
    let clash = |path: &&PathBuf| path.parent() != Some(folder) && path.file_name().is_some_and(|name| is_there(&folder.join(name)));
    sources.iter().filter(clash).map(|path| name_of(path)).collect()
}

/// How many bytes these are, with everything in them
pub fn measure(paths: &[PathBuf], stop: &AtomicBool) -> (u64, usize) {
    let mut left = paths.to_vec();
    let (mut bytes, mut files) = (0, 0);
    while let Some(path) = left.pop().filter(|_| !stop.load(Order::Relaxed)) {
        let Ok(about) = path.symlink_metadata() else { continue };
        if about.is_dir() {
            left.extend(fs::read_dir(&path).into_iter().flatten().flatten().map(|file| file.path()));
        } else {
            files += 1;
            bytes += about.len();
        }
    }
    (bytes, files)
}

/// Copies or moves one thing into the folder. None when nothing had to be done.
fn bring(source: &Path, folder: &Path, moving: bool, clash: Clash, work: &Work) -> Result<Vec<Undo>> {
    let name = source.file_name().ok_or("This cannot be moved or copied.")?;
    let target = folder.join(name);
    let at_home = source.parent() == Some(folder);
    if moving && at_home {
        return Ok(Vec::new());
    }
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !source.is_symlink() && source.is_dir() && real(folder).starts_with(real(source)) {
        return Err(format!("{}: a folder cannot go into itself", name_of(source)));
    }
    let mut undo = Vec::new();
    let mut replaced = None;
    if !at_home && is_there(&target) {
        match clash {
            Clash::Skip => return Ok(undo),
            Clash::KeepBoth => {}
            Clash::Replace if real(source).starts_with(real(&target)) => {
                return Err(format!("{}: what would be replaced has this in it", name_of(source)));
            }
            Clash::Replace => replaced = Some(to_trash(&target)?),
        }
    }
    let brought = if moving { move_to(source, &target, work) } else { copy_to(source, &target, work) };
    match brought {
        Ok(place) => {
            // Taken back from the end: the new one has to be away before the old one can have its name again.
            undo.extend(replaced.map(Undo::Trashed));
            undo.push(if moving { Undo::Moved(place, source.to_path_buf()) } else { Undo::Made(place) });
            Ok(undo)
        }
        Err(error) => {
            if let Some(old) = replaced {
                let _ = restore(&old);
            }
            Err(error)
        }
    }
}

/// Copies or moves all of these into the folder. One that does not work does not stop the others.
pub fn bring_all(sources: &[PathBuf], folder: &Path, moving: bool, clash: Clash, work: &Work) -> Outcome {
    let mut outcome = Outcome::default();
    let drive = |path: &Path| path.symlink_metadata().map(|file| file.dev()).ok();
    let here = drive(folder);
    let copied: Vec<PathBuf> = sources.iter().filter(|path| !moving || drive(path) != here).cloned().collect();
    let (bytes, _) = measure(&copied, &work.stop);
    work.all.store(bytes, Order::Relaxed);
    if let Some(room) = free_room(folder).filter(|room| *room < bytes) {
        outcome.errors.push(format!("There is not enough room: this needs {}, and {} are free.", size_text(bytes), size_text(room)));
        return outcome;
    }
    for source in sources {
        if work.stop.load(Order::Relaxed) {
            break;
        }
        match bring(source, folder, moving, clash, work) {
            Ok(undo) => {
                outcome.done += usize::from(!undo.is_empty());
                outcome.undo.extend(undo);
            }
            Err(error) if error.ends_with(STOPPED) => break,
            Err(error) => outcome.errors.push(error),
        }
    }
    if !copied.is_empty() && outcome.done > 0 && let Err(error) = on_the_drive(folder) {
        outcome.errors.push(error);
    }
    outcome
}

pub fn make_folder(folder: &Path, name: &str) -> Result<PathBuf> {
    valid_name(name)?;
    let path = folder.join(name);
    match fs::create_dir(&path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(format!("There is already something with the name {name}.")),
        Err(error) => Err(format!("The folder could not be made: {}.", why(&error))),
        Ok(()) => Ok(path),
    }
}

pub fn rename(path: &Path, name: &str) -> Result<PathBuf> {
    valid_name(name)?;
    let to = path.with_file_name(name);
    if to == path {
        return Ok(to);
    }
    // Memory cards see no difference between A and a.
    let same = |a: &Metadata, b: &Metadata| (a.dev(), a.ino()) == (b.dev(), b.ino()) && a.nlink() == 1;
    let only_letters = name.to_lowercase() == name_of(path).to_lowercase()
        && matches!((path.symlink_metadata(), to.symlink_metadata()), (Ok(a), Ok(b)) if same(&a, &b));
    match if only_letters { fs::rename(path, &to) } else { rename_new(path, &to) } {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(format!("There is already something with the name {name}.")),
        Err(error) => Err(format!("It could not be renamed: {}.", why(&error))),
        Ok(()) => Ok(to),
    }
}

// ---- The trash, as freedesktop.org describes it, so that other file managers show the same

fn home_trash() -> PathBuf {
    home(".local/share/Trash")
}

/// The top folder of the drive that this is on
fn top_of(path: &Path) -> Option<PathBuf> {
    let drive = path.symlink_metadata().ok()?.dev();
    let folder = path.parent()?.canonicalize().ok()?;
    let is_on_it = |folder: &&Path| folder.metadata().is_ok_and(|folder| folder.dev() == drive);
    folder.ancestors().take_while(is_on_it).last().map(Path::to_path_buf)
}

fn trash_on(top: &Path) -> PathBuf {
    // SAFETY: it only answers with a number.
    top.join(format!(".Trash-{}", unsafe { getuid() }))
}

/// The trash for this file, and what the paths in it are relative to
fn trash_for(path: &Path) -> Result<(PathBuf, Option<PathBuf>)> {
    let drive = about(path, path.symlink_metadata())?.dev();
    let own = home_trash();
    let near = own.ancestors().find(|folder| folder.exists()).unwrap_or(Path::new("/"));
    if near.metadata().is_ok_and(|folder| folder.dev() == drive) {
        return Ok((own, None));
    }
    let top = top_of(path).ok_or_else(|| format!("{}: its drive was not found", name_of(path)))?;
    Ok((trash_on(&top), Some(top)))
}

fn encode(path: &Path) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"/_.-~".contains(&byte);
    path.as_os_str().as_bytes().iter().map(|byte| if plain(*byte) { char::from(*byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

fn decode(text: &str) -> PathBuf {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, more @ ..] = rest {
        let number = more.get(..2).filter(|_| *first == b'%').and_then(|two| std::str::from_utf8(two).ok()).and_then(|two| u8::from_str_radix(two, 16).ok());
        bytes.push(number.unwrap_or(*first));
        rest = if number.is_some() { &more[2..] } else { more };
    }
    OsString::from_vec(bytes).into()
}

/// The note about a file in the trash
fn note_of(file: &Path) -> Option<PathBuf> {
    let mut name = file.file_name()?.to_os_string();
    name.push(".trashinfo");
    let folder = file.parent().filter(|folder| folder.ends_with("files"))?;
    Some(folder.with_file_name("info").join(name))
}

/// Moves this to the trash of its drive, and tells where it is there.
pub fn to_trash(path: &Path) -> Result<PathBuf> {
    let (trash, top) = trash_for(path)?;
    trash_in_there(path, &trash, top.as_deref())
}

fn trash_in_there(path: &Path, trash: &Path, top: Option<&Path>) -> Result<PathBuf> {
    let whole = about(path, std::path::absolute(path))?;
    let real = whole.parent().and_then(|folder| folder.canonicalize().ok()).map_or(whole.clone(), |folder| folder.join(whole.file_name().unwrap_or_default()));
    if trash.starts_with(&real) || real.starts_with(trash) {
        return Err(format!("{}: this cannot go to the trash", name_of(path)));
    }
    for folder in ["files", "info"] {
        let made = fs::DirBuilder::new().recursive(true).mode(0o700).create(trash.join(folder));
        made.map_err(|error| format!("{}: this drive has no trash ({})", name_of(path), why(&error)))?;
    }
    let place = top.and_then(|top| real.strip_prefix(top).ok()).unwrap_or(&real);
    let note = format!("[Trash Info]\nPath={}\nDeletionDate={}\n", encode(place), clock::text("%Y-%m-%dT%H:%M:%S"));
    let first = trash.join("files").join(path.file_name().ok_or("This cannot go to the trash.")?);
    let mut file = first.clone();
    for number in 2.. {
        let info = note_of(&file).ok_or("The trash is damaged.")?;
        // Whoever makes the note has the name.
        match fs::OpenOptions::new().write(true).create_new(true).open(&info) {
            Ok(mut open) => {
                let moved = open.write_all(note.as_bytes()).and_then(|()| rename_new(&whole, &file));
                match moved {
                    Ok(()) => return Ok(file),
                    Err(error) => {
                        let _ = fs::remove_file(&info);
                        if error.kind() != io::ErrorKind::AlreadyExists {
                            return about(path, Err(error));
                        }
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return about(path, Err(error)),
        }
        let mut name = first.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".{number}"));
        file = first.with_file_name(name);
    }
    Err("The trash is full.".into())
}

pub fn trash_all(paths: &[PathBuf]) -> Outcome {
    let mut outcome = Outcome::default();
    for path in paths {
        match to_trash(path) {
            Ok(place) => {
                outcome.done += 1;
                outcome.undo.push(Undo::Trashed(place));
            }
            Err(error) => outcome.errors.push(error),
        }
    }
    outcome
}

/// Where something in the trash was
fn origin(file: &Path) -> Option<PathBuf> {
    let note = fs::read_to_string(note_of(file)?).ok()?;
    let place = decode(note.lines().find_map(|line| line.strip_prefix("Path="))?);
    if place.is_absolute() {
        return Some(place);
    }
    // files, .Trash-1000, and then the top of the drive
    let up = place.components().any(|part| part == std::path::Component::ParentDir);
    file.ancestors().nth(3).filter(|_| !up).map(|top| top.join(place))
}

/// Puts something from the trash back where it was.
pub fn restore(file: &Path) -> Result<PathBuf> {
    let place = origin(file).ok_or_else(|| format!("{}: nobody knows where this was", name_of(file)))?;
    if let Some(folder) = place.parent() {
        about(&place, fs::create_dir_all(folder))?;
    }
    let back = move_to(file, &place, &Work::default())?;
    if let Some(note) = note_of(file) {
        let _ = fs::remove_file(note);
    }
    Ok(back)
}

pub fn restore_all(files: &[PathBuf]) -> Outcome {
    let mut outcome = Outcome::default();
    for file in files {
        match restore(file) {
            Ok(_) => outcome.done += 1,
            Err(error) => outcome.errors.push(error),
        }
    }
    outcome
}

/// Everything in the trash of this drive and of those that are plugged in, the newest first
pub fn trash() -> Vec<Entry> {
    let mounts = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let drives = mounts.lines().filter_map(|line| line.split(' ').nth(1)).map(|place| PathBuf::from(place.replace("\\040", " ")));
    let drives = drives.filter(|place| ["/run/media", "/media", "/mnt"].iter().any(|folder| place.starts_with(folder)));
    let mut all: Vec<Entry> = std::iter::once(home_trash()).chain(drives.map(|top| trash_on(&top))).flat_map(|trash| trash_in(&trash)).collect();
    all.sort_by_key(|entry| std::cmp::Reverse(entry.changed));
    all
}

fn trash_in(trash: &Path) -> Vec<Entry> {
    let files = fs::read_dir(trash.join("files")).into_iter().flatten().flatten();
    let entry = |path: PathBuf| {
        let mut entry = Entry::new(path)?;
        entry.from = origin(&entry.path);
        if let Some(from) = &entry.from {
            entry.name = name_of(from);
        }
        // The note is from when it was deleted.
        let deleted = note_of(&entry.path).and_then(|note| note.metadata().ok()?.modified().ok());
        entry.changed = deleted.or(entry.changed);
        Some(entry)
    };
    files.filter_map(|file| entry(file.path())).collect()
}

/// Whether this is something that lies in a trash, and not what is in it or around it
fn is_in_trash(path: &Path) -> bool {
    let files = path.parent().filter(|files| path.file_name().is_some() && files.ends_with("files"));
    let trash = files.and_then(Path::parent).and_then(Path::file_name).map(OsStr::to_string_lossy);
    trash.is_some_and(|name| name == "Trash" || name.starts_with(".Trash-"))
}

/// Deletes files from the trash. Nobody can get them back.
pub fn delete_forever(paths: &[PathBuf]) -> Outcome {
    let mut outcome = Outcome::default();
    for path in paths {
        if !is_in_trash(path) {
            outcome.errors.push(format!("{}: this is not in the trash", name_of(path)));
            continue;
        }
        match delete(path) {
            Ok(()) => {
                outcome.done += 1;
                let note = note_of(path).filter(|note| note.extension().is_some_and(|end| end == "trashinfo"));
                if let Some(note) = note {
                    let _ = fs::remove_file(note);
                }
            }
            Err(error) => outcome.errors.push(format!("{}: {}", name_of(path), why(&error))),
        }
    }
    outcome
}

/// Takes a job back, the last step first.
pub fn undo(steps: Vec<Undo>) -> Outcome {
    let mut outcome = Outcome::default();
    for step in steps.into_iter().rev().collect::<Vec<_>>() {
        let done = match &step {
            Undo::Moved(now, before) => move_to(now, before, &Work::default()).map(drop),
            Undo::Made(path) => to_trash(path).map(drop),
            Undo::Trashed(file) => restore(file).map(drop),
        };
        match done {
            Ok(()) => outcome.done += 1,
            Err(error) => outcome.errors.push(error),
        }
    }
    outcome
}

// ---- Places and drives

/// The folder for the user's pictures
pub fn pictures() -> PathBuf {
    places().into_iter().find(|(_, icon, _)| *icon == "folder-pictures").map_or_else(|| home("Pictures"), |(.., path)| path)
}

/// The user's folders that are there: name, icon and path
pub fn places() -> Vec<(String, &'static str, PathBuf)> {
    let own = fs::read_to_string(home(".config/user-dirs.dirs")).unwrap_or_default();
    let mut places = vec![("Home".to_string(), "user-home", home(""))];
    for (key, usual, icon) in [
        ("DESKTOP", "Desktop", "user-desktop"),
        ("DOCUMENTS", "Documents", "folder-documents"),
        ("DOWNLOAD", "Downloads", "folder-download"),
        ("PICTURES", "Pictures", "folder-pictures"),
        ("MUSIC", "Music", "folder-music"),
        ("VIDEOS", "Videos", "folder-videos"),
    ] {
        let start = format!("XDG_{key}_DIR=");
        let named = own.lines().find_map(|line| line.trim().strip_prefix(&start)).map(|place| place.trim_matches('"'));
        let path = named.map_or_else(|| home(usual), |place| place.strip_prefix("$HOME/").map_or_else(|| place.into(), home));
        if path.is_dir() && path != home("") {
            places.push((name_of(&path), icon, path));
        }
    }
    places
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// For example /dev/sda1
    pub device: String,
    pub name: String,
    pub size: u64,
    /// The folder where it is, once it was opened
    pub place: Option<PathBuf>,
}

/// The USB drives and memory cards in the answer of `lsblk`
fn drives_in(blocks: &Json) -> Vec<Drive> {
    fn parts<'a>(block: &'a Json, all: &mut Vec<&'a Json>) {
        all.push(block);
        block.get("children").map_or(&[][..], |parts| parts.list()).iter().for_each(|part| parts_of(part, all));
    }
    fn parts_of<'a>(block: &'a Json, all: &mut Vec<&'a Json>) {
        parts(block, all);
    }
    let mounts = |part: &Json| -> Vec<String> {
        let places = part.get("mountpoints").map_or(&[][..], |places| places.list());
        places.iter().filter_map(|place| if let Json::Text(place) = place { Some(place.clone()) } else { None }).collect()
    };
    let system = |place: &String| ["/", "/boot", "/home", "[SWAP]", "/run/archiso/bootmnt"].contains(&place.as_str());
    let mut drives = Vec::new();
    for block in blocks.get("blockdevices").map_or(&[][..], |blocks| blocks.list()) {
        let mut all = Vec::new();
        parts(block, &mut all);
        let path = block.text("path");
        let can_go = path.starts_with("/dev/sd") || path.starts_with("/dev/mmcblk") || path.starts_with("/dev/sr");
        if !can_go || path.contains("boot") || path.contains("rpmb") || all.iter().any(|part| mounts(part).iter().any(system)) {
            continue;
        }
        for part in all {
            let kind = part.text("fstype");
            // An encrypted one would need a password, and the others are no file systems.
            if kind.is_empty() || ["crypto_LUKS", "swap", "LVM2_member", "linux_raid_member"].contains(&kind) {
                continue;
            }
            let size = part.number("size").unwrap_or(0.0) as u64;
            let label = [part.text("label").trim(), block.text("model").trim()].into_iter().find(|name| !name.is_empty()).map(String::from);
            drives.push(Drive {
                device: part.text("path").into(),
                name: label.unwrap_or_else(|| format!("{} drive", size_text(size))),
                size,
                place: mounts(part).into_iter().next().map(PathBuf::from),
            });
        }
    }
    drives
}

pub fn drives() -> Vec<Drive> {
    let (_, printed) = output(10, &["lsblk", "-J", "-b", "-o", "PATH,LABEL,SIZE,TYPE,FSTYPE,MOUNTPOINTS,MODEL"]);
    Json::parse(&printed).map_or_else(Vec::new, |blocks| drives_in(&blocks))
}

/// Changes whenever a drive is plugged in, opened or taken away. It costs next to nothing.
pub fn drives_mark() -> String {
    ["/proc/partitions", "/proc/self/mounts"].map(|file| fs::read_to_string(file).unwrap_or_default()).concat()
}

/// Opens a drive, and tells its folder.
pub fn mount(device: &str) -> Result<PathBuf> {
    let (worked, printed) = output(30, &["udisksctl", "mount", "--no-user-interaction", "-b", device]);
    let place = printed.trim().split_once(" at ").map(|(_, place)| PathBuf::from(place.trim_end_matches('.')));
    place.filter(|_| worked).ok_or_else(|| "This drive could not be opened.".into())
}

/// Writes everything to the drive and lets go of it, so that it can be pulled out.
pub fn eject(device: &str) -> Result {
    let (worked, _) = output(120, &["udisksctl", "unmount", "--no-user-interaction", "-b", device]);
    if worked { Ok(()) } else { Err("The drive is still in use. Close what is open from it, and try again.".into()) }
}

// ---- Addresses and the clipboard

pub fn address(path: &Path) -> String {
    format!("file://{}", encode(path))
}

/// The path that a program was given: a path, or an address
pub fn from_address(text: &str) -> PathBuf {
    match text.strip_prefix("file://") {
        // There may be the name of the computer.
        Some(rest) => decode(rest.find('/').map_or("/", |start| &rest[start..])),
        None => std::path::absolute(text).unwrap_or_else(|_| text.into()),
    }
}

/// The kind of clipboard content that all file managers understand
pub const CLIPBOARD: &str = "x-special/gnome-copied-files";

pub fn clipboard_text(paths: &[PathBuf], cut: bool) -> String {
    let addresses: Vec<String> = paths.iter().map(|path| address(path)).collect();
    format!("{}\n{}", if cut { "cut" } else { "copy" }, addresses.join("\n"))
}

/// The files in the clipboard, and whether they are to be moved
pub fn from_clipboard(text: &str) -> Option<(Vec<PathBuf>, bool)> {
    let mut lines = text.lines();
    let cut = match lines.next()?.trim() {
        "cut" => true,
        "copy" => false,
        _ => return None,
    };
    let paths: Vec<PathBuf> = lines.map(str::trim).filter(|line| line.starts_with("file://")).map(from_address).collect();
    (!paths.is_empty()).then_some((paths, cut))
}

/// Files from a standard `text/uri-list` payload (drag-and-drop or other apps' clipboards)
pub fn from_uri_list(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && line.starts_with("file://"))
        .map(from_address)
        .collect()
}

/// Resolves a typed path (`~`, `~/Documents`, `/etc`, `file:///...`, or relative to `current`)
pub fn resolve_typed_path(typed: &str, current: &Path) -> PathBuf {
    let trimmed = typed.trim();
    if trimmed == "~" {
        home("")
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home(rest)
    } else if trimmed.starts_with("file://") {
        from_address(trimmed)
    } else {
        let path = Path::new(trimmed);
        if path.is_absolute() { path.to_path_buf() } else { current.join(path) }
    }
}

// ---- New files, duplicates, links and batch rename

pub fn make_file(folder: &Path, name: &str, contents: &str, executable: bool) -> Result<PathBuf> {
    valid_name(name)?;
    let path = folder.join(name);
    let mut file = match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return Err(format!("There is already something with the name {name}."));
        }
        Err(error) => return Err(format!("The file could not be made: {}.", why(&error))),
        Ok(file) => file,
    };
    if let Err(error) = file.write_all(contents.as_bytes()) {
        let _ = fs::remove_file(&path);
        return Err(format!("The file could not be written: {}.", why(&error)));
    }
    if executable {
        let _ = file.set_permissions(fs::Permissions::from_mode(0o755));
    }
    Ok(path)
}

/// Duplicates each file or folder in its own folder without overwriting anything.
pub fn duplicate_all(sources: &[PathBuf], work: &Work) -> Outcome {
    let mut outcome = Outcome::default();
    let (bytes, _) = measure(sources, &work.stop);
    work.all.store(bytes, Order::Relaxed);
    if let Some(first_folder) = sources.first().and_then(|path| path.parent())
        && let Some(room) = free_room(first_folder).filter(|room| *room < bytes)
    {
        outcome.errors.push(format!("There is not enough room: this needs {}, and {} are free.", size_text(bytes), size_text(room)));
        return outcome;
    }
    let mut touched_folder = None;
    for source in sources {
        if work.stop.load(Order::Relaxed) {
            break;
        }
        let target = free_name(source);
        match copy_to(source, &target, work) {
            Ok(place) => {
                outcome.done += 1;
                touched_folder = place.parent().map(Path::to_path_buf);
                outcome.undo.push(Undo::Made(place));
            }
            Err(error) if error.ends_with(STOPPED) => break,
            Err(error) => outcome.errors.push(error),
        }
    }
    if let Some(folder) = touched_folder
        && outcome.done > 0
        && let Err(error) = on_the_drive(&folder)
    {
        outcome.errors.push(error);
    }
    outcome
}

/// Creates symbolic links (shortcuts) in `folder` pointing to each target.
pub fn link_all(targets: &[PathBuf], folder: &Path) -> Outcome {
    let mut outcome = Outcome::default();
    for target in targets {
        let Some(raw_name) = target.file_name() else {
            outcome.errors.push("This cannot be linked.".into());
            continue;
        };
        let desired = if target.parent() == Some(folder) {
            let text = raw_name.to_string_lossy();
            let stem = if target.is_dir() { text.len() } else { stem_length(&text) };
            folder.join(format!("{} link{}", &text[..stem], &text[stem..]))
        } else {
            folder.join(raw_name)
        };
        let link_path = free_name(&desired);
        match symlink(target, &link_path) {
            Ok(()) => {
                outcome.done += 1;
                outcome.undo.push(Undo::Made(link_path));
            }
            Err(error) => outcome.errors.push(format!("{}: {}", name_of(target), why(&error))),
        }
    }
    outcome
}

#[derive(Clone, Debug)]
pub enum BatchMode {
    /// "Photo" starting at 1 -> "Photo 1.jpg", "Photo 2.jpg"
    Numbered { base: String, start: usize },
    /// Replaces `find` with `with` in each item's name
    Replace { find: String, with: String },
}

/// Renames several items safely as one undoable step, handling cyclic renames without collisions.
pub fn batch_rename(paths: &[PathBuf], mode: &BatchMode) -> Result<Outcome> {
    if paths.is_empty() {
        return Ok(Outcome::default());
    }
    match mode {
        BatchMode::Numbered { base, .. } if base.trim().is_empty() => return Err("Type a base name first.".into()),
        BatchMode::Replace { find, .. } if find.is_empty() => return Err("Type the text to replace first.".into()),
        _ => {}
    }
    let source_set: std::collections::HashSet<PathBuf> = paths.iter().cloned().collect();
    let mut planned: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut target_set: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for (index, old) in paths.iter().enumerate() {
        let current = name_of(old);
        let is_folder = old.symlink_metadata().is_ok_and(|meta| meta.is_dir());
        let new_name = match mode {
            BatchMode::Numbered { base, start } => {
                let stem = if is_folder { current.len() } else { stem_length(&current) };
                format!("{} {}{}", base.trim(), start.saturating_add(index), &current[stem..])
            }
            BatchMode::Replace { find, with } => current.replace(find, with),
        };
        valid_name(&new_name)?;
        let next = old.with_file_name(&new_name);
        if !target_set.insert(next.clone()) {
            return Err(format!("Two items would end up named {new_name}."));
        }
        if next != *old && !source_set.contains(&next) && is_there(&next) {
            return Err(format!("There is already something with the name {new_name}."));
        }
        if next != *old {
            planned.push((old.clone(), next));
        }
    }
    // When one gets the name that another one still has, all go to a name in between first.
    let chained = planned.iter().any(|(_, next)| source_set.contains(next));
    let mut steps: Vec<(PathBuf, PathBuf)> = Vec::new();
    let count = planned.len();
    if chained {
        let between = |index: usize, old: &Path| free_name(&old.with_file_name(format!(".ashlar-rename-{}-{index}", std::process::id())));
        let names: Vec<PathBuf> = planned.iter().enumerate().map(|(index, (old, _))| between(index, old)).collect();
        steps.extend(planned.iter().zip(&names).map(|((old, _), name)| (old.clone(), name.clone())));
        steps.extend(planned.into_iter().zip(names).map(|((_, next), name)| (name, next)));
    } else {
        steps = planned;
    }
    for (at, (from, to)) in steps.iter().enumerate() {
        if let Err(error) = rename_new(from, to) {
            // Exactly the way back, or something would keep a name in between, where nobody sees it.
            for (from, to) in steps[..at].iter().rev() {
                let _ = rename_new(to, from);
            }
            let old = &steps[if chained { at % count } else { at }].0;
            return about(old, Err(error));
        }
    }
    let undo = steps.into_iter().map(|(from, to)| Undo::Moved(to, from)).collect();
    Ok(Outcome { done: count, undo, ..Outcome::default() })
}

// ---- Archives (ZIP, TAR.GZ, TAR.ZST, 7Z, RAR via bsdtar)

const ARCHIVE_ENDINGS: [&str; 13] = [
    ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.zst", ".tzst", ".tar.bz2", ".tbz2", ".tar", ".zip", ".7z", ".rar", ".cbz",
];

pub fn is_archive_name(name: &str) -> bool {
    let small = name.to_ascii_lowercase();
    ARCHIVE_ENDINGS.iter().any(|ending| small.len() > ending.len() && small.ends_with(ending))
}

pub fn archive_stem(name: &str) -> &str {
    let small = name.to_ascii_lowercase();
    for ending in ARCHIVE_ENDINGS {
        if small.len() > ending.len() && small.ends_with(ending) {
            return &name[..name.len() - ending.len()];
        }
    }
    &name[..stem_length(name)]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ArchiveKind {
    Zip,
    TarGz,
    TarZst,
}

impl ArchiveKind {
    pub const ALL: [(ArchiveKind, &'static str); 3] = [
        (ArchiveKind::Zip, ".zip"),
        (ArchiveKind::TarGz, ".tar.gz"),
        (ArchiveKind::TarZst, ".tar.zst"),
    ];

    pub fn extension(self) -> &'static str {
        match self {
            ArchiveKind::Zip => ".zip",
            ArchiveKind::TarGz => ".tar.gz",
            ArchiveKind::TarZst => ".tar.zst",
        }
    }
}

fn run_cancellable(command: &mut std::process::Command, work: &Work) -> Result {
    use std::process::Stdio;
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|error| why(&error))?;
    // Read all the time: with many warnings nobody reads, the tool would wait forever.
    let said = child.stderr.take().map(|mut said| {
        std::thread::spawn(move || {
            let (mut first, mut rest) = (Vec::new(), [0; 4096]);
            while let Ok(size @ 1..) = said.read(&mut rest) {
                if first.len() < 4096 {
                    first.extend(&rest[..size]);
                }
            }
            String::from_utf8_lossy(&first).into_owned()
        })
    });
    loop {
        if work.stop.load(Order::Relaxed) {
            crate::terminate(&child);
            let _ = child.wait();
            return Err(STOPPED.into());
        }
        match child.try_wait().map_err(|error| why(&error))? {
            Some(status) if status.success() => return Ok(()),
            Some(_) => {
                let stderr = said.and_then(|said| said.join().ok()).unwrap_or_default();
                let line = stderr.lines().next().unwrap_or("the archive tool failed").trim();
                return Err(if line.is_empty() { "The archive could not be processed.".into() } else { line.to_string() });
            }
            None => std::thread::sleep(std::time::Duration::from_millis(40)),
        }
    }
}

/// Packs `sources` into a new archive inside `folder`, atomically and without overwriting anything.
pub fn compress_archive(sources: &[PathBuf], folder: &Path, name: &str, kind: ArchiveKind, work: &Work) -> Outcome {
    let mut outcome = Outcome::default();
    if sources.is_empty() {
        return outcome;
    }
    let trimmed = name.trim();
    let final_name = if trimmed.to_ascii_lowercase().ends_with(kind.extension()) {
        trimmed.to_string()
    } else {
        format!("{trimmed}{}", kind.extension())
    };
    if let Err(error) = valid_name(&final_name) {
        outcome.errors.push(error);
        return outcome;
    }
    let mut names = std::collections::HashSet::new();
    if let Some(twice) = sources.iter().find(|source| !names.insert(source.file_name())) {
        // In an archive the second would take the place of the first.
        outcome.errors.push(format!("Two of these have the name {}. Rename one first.", name_of(twice)));
        return outcome;
    }
    let temp = free_name(&folder.join(format!(".ashlar-pack-{}{}", std::process::id(), kind.extension())));
    let mut cmd = std::process::Command::new("bsdtar");
    match kind {
        ArchiveKind::Zip => {
            cmd.args(["--format", "zip", "-cf"]).arg(&temp);
        }
        ArchiveKind::TarGz => {
            cmd.arg("-czf").arg(&temp);
        }
        ArchiveKind::TarZst => {
            cmd.args(["--zstd", "-cf"]).arg(&temp);
        }
    }
    for source in sources {
        let Some(parent) = source.parent() else { continue };
        let Some(file_name) = source.file_name() else { continue };
        work.is_at(source);
        cmd.arg("-C").arg(parent);
        if file_name.as_bytes().starts_with(b"-") || file_name.as_bytes().starts_with(b"@") {
            // It would take these for an option, or for an archive to add.
            let mut safe = OsString::from("./");
            safe.push(file_name);
            cmd.arg(safe);
        } else {
            cmd.arg(file_name);
        }
    }
    match run_cancellable(&mut cmd, work).and_then(|()| about(&temp, put(&temp, &folder.join(&final_name)))) {
        Ok(placed) => {
            let _ = on_the_drive(folder);
            outcome.done = 1;
            outcome.undo.push(Undo::Made(placed));
        }
        Err(error) => {
            let _ = delete(&temp);
            if !error.ends_with(STOPPED) {
                outcome.errors.push(error);
            }
        }
    }
    outcome
}

/// Lists up to `most` item paths inside an archive, plus the total entry count.
pub fn list_archive(archive: &Path, most: usize) -> Result<(Vec<String>, usize)> {
    let text = archive.to_string_lossy();
    let (worked, printed) = output(15, &["bsdtar", "-tf", &text]);
    if !worked {
        return Err("This archive could not be read.".into());
    }
    let total = printed.lines().filter(|line| !line.trim().is_empty()).count();
    let sample = printed.lines().filter(|line| !line.trim().is_empty()).take(most).map(String::from).collect();
    Ok((sample, total))
}

/// Unpacks an archive safely into `folder` without overwriting existing files or spilling loose files.
pub fn extract_archive(archive: &Path, folder: &Path, work: &Work) -> Outcome {
    let mut outcome = Outcome::default();
    work.is_at(archive);
    let staging = free_name(&folder.join(format!(".ashlar-unpack-{}", std::process::id())));
    if let Err(error) = fs::DirBuilder::new().mode(0o700).create(&staging) {
        outcome.errors.push(format!("{}: {}", name_of(archive), why(&error)));
        return outcome;
    }
    let mut cmd = std::process::Command::new("bsdtar");
    cmd.arg("-xf").arg(archive).arg("-C").arg(&staging).arg("--no-same-owner");
    if let Err(error) = run_cancellable(&mut cmd, work) {
        let _ = delete(&staging);
        if !error.ends_with(STOPPED) {
            outcome.errors.push(format!("{}: {error}", name_of(archive)));
        }
        return outcome;
    }
    let items: Vec<PathBuf> = fs::read_dir(&staging).into_iter().flatten().flatten().map(|item| item.path()).collect();
    if items.is_empty() {
        let _ = delete(&staging);
        outcome.errors.push(format!("{}: this archive is empty", name_of(archive)));
        return outcome;
    }
    let placed = if let [only] = &items[..]
        && let Some(only_name) = only.file_name()
    {
        let moved = put(only, &folder.join(only_name));
        let _ = delete(&staging);
        moved
    } else {
        let _ = fs::set_permissions(&staging, fs::Permissions::from_mode(0o755));
        let archive_name = name_of(archive);
        let stem = archive_stem(&archive_name);
        let folder_name = if stem.is_empty() { "Extracted" } else { stem };
        put(&staging, &folder.join(folder_name)).inspect_err(|_| {
            let _ = delete(&staging);
        })
    };
    match placed {
        Ok(path) => {
            let _ = on_the_drive(folder);
            outcome.done = 1;
            outcome.undo.push(Undo::Made(path));
        }
        Err(error) => outcome.errors.push(format!("{}: {}", name_of(archive), why(&error))),
    }
    outcome
}

// ---- Color tags and favorites

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TagColor {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Gray,
}

impl TagColor {
    pub const ALL: [TagColor; 7] = [
        TagColor::Red,
        TagColor::Orange,
        TagColor::Yellow,
        TagColor::Green,
        TagColor::Blue,
        TagColor::Purple,
        TagColor::Gray,
    ];

    pub fn id(self) -> &'static str {
        match self {
            TagColor::Red => "red",
            TagColor::Orange => "orange",
            TagColor::Yellow => "yellow",
            TagColor::Green => "green",
            TagColor::Blue => "blue",
            TagColor::Purple => "purple",
            TagColor::Gray => "gray",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            TagColor::Red => "Red",
            TagColor::Orange => "Orange",
            TagColor::Yellow => "Yellow",
            TagColor::Green => "Green",
            TagColor::Blue => "Blue",
            TagColor::Purple => "Purple",
            TagColor::Gray => "Gray",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            TagColor::Red => "🔴",
            TagColor::Orange => "🟠",
            TagColor::Yellow => "🟡",
            TagColor::Green => "🟢",
            TagColor::Blue => "🔵",
            TagColor::Purple => "🟣",
            TagColor::Gray => "⚪",
        }
    }

    pub fn from_id(id: &str) -> Option<TagColor> {
        Self::ALL.into_iter().find(|color| color.id() == id)
    }
}

pub fn parse_tags(saved: &Json) -> HashMap<PathBuf, TagColor> {
    let mut map = HashMap::new();
    if let Json::Object(pairs) = saved {
        for (path, value) in pairs {
            if let Json::Text(color) = value
                && let Some(tag) = TagColor::from_id(color)
            {
                map.insert(PathBuf::from(path), tag);
            }
        }
    }
    map
}

pub fn tags_to_json(tags: &HashMap<PathBuf, TagColor>) -> Json {
    let mut pairs: Vec<(String, TagColor)> = tags.iter().map(|(path, tag)| (path.to_string_lossy().into_owned(), *tag)).collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    Json::Object(pairs.into_iter().map(|(path, tag)| (path, Json::Text(tag.id().into()))).collect())
}

pub fn entries_with_tag(tags: &HashMap<PathBuf, TagColor>, color: TagColor, hidden: bool, by: Sort, reversed: bool) -> Vec<Entry> {
    let mut found: Vec<Entry> = tags
        .iter()
        .filter(|(_, tag)| **tag == color)
        .filter_map(|(path, _)| Entry::new(path.clone()))
        .filter(|entry| hidden || !entry.hidden)
        .collect();
    sort_ordered(&mut found, by, reversed);
    found
}

pub fn favorites_from(saved: &Json) -> Vec<PathBuf> {
    saved
        .get("favorites")
        .map_or(&[][..], Json::list)
        .iter()
        .filter_map(|item| if let Json::Text(path) = item { Some(PathBuf::from(path)) } else { None })
        .collect()
}

pub fn favorites_to_json(favorites: &[PathBuf]) -> Json {
    Json::List(favorites.iter().map(|path| Json::Text(path.to_string_lossy().into_owned())).collect())
}

// ---- Details, permissions, text preview and SHA-256

#[derive(Clone, Debug)]
pub struct FileDetails {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
    pub link_target: Option<PathBuf>,
    pub size: u64,
    pub mode: u32,
    pub writable: bool,
    pub executable: bool,
    pub modified: String,
    pub accessed: String,
}

impl FileDetails {
    pub fn of(path: &Path) -> Option<FileDetails> {
        let own = path.symlink_metadata().ok()?;
        let link_target = own.is_symlink().then(|| fs::read_link(path).ok()).flatten();
        let file = if own.is_symlink() { path.metadata().unwrap_or_else(|_| own.clone()) } else { own };
        let mode = file.mode() & 0o777;
        Some(FileDetails {
            path: path.to_path_buf(),
            name: name_of(path),
            folder: file.is_dir(),
            link_target,
            size: if file.is_dir() { 0 } else { file.len() },
            mode,
            writable: mode & 0o200 != 0,
            executable: !file.is_dir() && mode & 0o111 != 0,
            modified: file.modified().ok().map(when).unwrap_or_else(|| "Unknown".into()),
            accessed: file.accessed().ok().map(when).unwrap_or_else(|| "Unknown".into()),
        })
    }

    pub fn permissions_text(&self) -> String {
        let mut letters = String::with_capacity(9);
        for shift in [6, 3, 0] {
            let group = (self.mode >> shift) & 7;
            letters.push(if group & 4 != 0 { 'r' } else { '-' });
            letters.push(if group & 2 != 0 { 'w' } else { '-' });
            letters.push(if group & 1 != 0 { 'x' } else { '-' });
        }
        format!("{letters} ({:03o})", self.mode)
    }
}

pub fn set_executable(path: &Path, executable: bool) -> Result {
    let meta = about(path, fs::metadata(path))?;
    let current = meta.mode() & 0o777;
    let bits = ((current & 0o444) >> 2).max(0o100);
    let next = if executable { current | bits } else { current & !0o111 };
    about(path, fs::set_permissions(path, fs::Permissions::from_mode(next)))
}

/// Reads up to `max_bytes` of a plain text file for Quick Look / Preview; `None` if binary or unreadable.
pub fn preview_text(path: &Path, max_bytes: usize) -> Option<(String, bool)> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut buf = vec![0u8; max_bytes + 4];
    let mut total = 0usize;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(read) => total += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    buf.truncate(total);
    if buf.contains(&0) {
        return None;
    }
    let truncated = buf.len() > max_bytes;
    let slice = &buf[..buf.len().min(max_bytes)];
    let valid_text = match std::str::from_utf8(slice) {
        Ok(text) => Some(text.to_string()),
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&slice[..error.valid_up_to()]).ok().map(String::from)
        }
        Err(_) => None,
    }?;
    Some((valid_text, truncated))
}

/// Computes the streaming FIPS 180-4 SHA-256 digest of a file, cancellable via `stop`.
pub fn sha256_file(path: &Path, stop: &AtomicBool) -> Result<String> {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    fn add_block(state: &mut [u32; 8], block: &[u8]) {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.chunks_exact(4)) {
            *word = bytes.iter().fold(0, |word, byte| word << 8 | u32::from(*byte));
        }
        for i in 16..64 {
            let (a, b) = (w[i - 15], w[i - 2]);
            let s0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
            let s1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let first = h.wrapping_add(s1).wrapping_add(choice).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let second = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(first), c, b, a, first.wrapping_add(second));
        }
        for (sum, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *sum = sum.wrapping_add(value);
        }
    }
    let mut file = about(path, File::open(path))?;
    let mut state: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut total = 0u64;
    let mut hold = Vec::with_capacity(65536 + 64);
    let mut chunk = vec![0u8; 65536];
    loop {
        if stop.load(Order::Relaxed) {
            return Err(STOPPED.into());
        }
        let read = match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return about(path, Err(error)),
        };
        total += read as u64;
        hold.extend_from_slice(&chunk[..read]);
        let full = hold.len() / 64 * 64;
        for block in hold[..full].chunks_exact(64) {
            add_block(&mut state, block);
        }
        hold.drain(..full);
    }
    hold.push(0x80);
    while hold.len() % 64 != 56 {
        hold.push(0);
    }
    hold.extend((total * 8).to_be_bytes());
    for block in hold.chunks_exact(64) {
        add_block(&mut state, block);
    }
    Ok(state.into_iter().map(|word| format!("{word:08x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Place(PathBuf);

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = delete(&self.0);
        }
    }

    impl Place {
        fn new(name: &str) -> Place {
            let place = std::env::temp_dir().join(format!("ashlar-files-{name}-{}", std::process::id()));
            let _ = delete(&place);
            fs::create_dir_all(&place).unwrap();
            Place(place.canonicalize().unwrap())
        }

        fn file(&self, path: &str, text: &str) -> PathBuf {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.0.join(path)).unwrap_or_else(|_| "nothing".into())
        }

        fn names(&self, path: &str) -> Vec<String> {
            list(&self.0.join(path), true, Sort::Name).unwrap().into_iter().map(|entry| entry.name).collect()
        }
    }

    #[test]
    fn sorts_as_people_do() {
        let mut names = ["b10", "B2", "a", "b2x", "b02", "B1", "Ä"];
        names.sort_by(|a, b| compare_names(a, b));
        assert_eq!(names, ["a", "B1", "B2", "b02", "b2x", "b10", "Ä"]);
        let place = Place::new("sort");
        place.file("z/inside", "");
        place.file("big.txt", "12345");
        place.file("small.jpg", "1");
        place.file(".hidden", "");
        let names = |by| list(&place.0, false, by).unwrap().into_iter().map(|entry| entry.name).collect::<Vec<_>>();
        assert_eq!(names(Sort::Name), ["z", "big.txt", "small.jpg"]);
        assert_eq!(names(Sort::Kind), ["z", "small.jpg", "big.txt"]);
        assert_eq!(names(Sort::Largest), ["z", "big.txt", "small.jpg"]);
        assert!(list(&place.0.join("no"), true, Sort::Name).is_err());
    }

    #[test]
    fn finds_a_free_name() {
        let place = Place::new("names");
        assert_eq!(free_name(&place.0.join("a.txt")), place.0.join("a.txt"));
        for name in ["a.txt", "a (2).txt", "b.tar.gz", ".rc", "c.d/x"] {
            place.file(name, "");
        }
        let free = |name: &str| name_of(&free_name(&place.0.join(name)));
        assert_eq!([free("a.txt"), free("b.tar.gz"), free(".rc"), free("c.d")], ["a (3).txt", "b (2).tar.gz", ".rc (2)", "c.d (2)"]);
        assert!(valid_name("a b.txt").is_ok());
        assert!(["", ".", "..", "a/b"].iter().all(|name| valid_name(name).is_err()) && valid_name(&"ä".repeat(128)).is_err());
    }

    #[test]
    fn copies_everything_as_it_is() {
        let place = Place::new("copy");
        let script = place.file("from/deep/er/run.sh", "echo");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o750)).unwrap();
        let before = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        File::open(&script).unwrap().set_modified(before).unwrap();
        symlink("deep/er", place.0.join("from/link")).unwrap();
        symlink("nowhere", place.0.join("from/broken")).unwrap();
        fs::create_dir(place.0.join("to")).unwrap();
        let work = Work::default();
        let done = bring_all(&[place.0.join("from")], &place.0.join("to"), false, Clash::KeepBoth, &work);
        assert_eq!((done.done, done.errors.len()), (1, 0));
        let copy = place.0.join("to/from/deep/er/run.sh").metadata().unwrap();
        assert_eq!((copy.mode() & 0o777, copy.modified().unwrap(), place.read("to/from/deep/er/run.sh")), (0o750, before, "echo".into()));
        assert_eq!(fs::read_link(place.0.join("to/from/link")).unwrap(), Path::new("deep/er"));
        assert!(place.0.join("to/from/broken").is_symlink());
        assert_eq!(place.names("to"), ["from"]); // nothing unfinished is left
        assert_eq!((work.all.into_inner() > 4, work.done.into_inner()), (true, 4));
        // In the same folder it gets a number.
        bring_all(&[place.0.join("from")], &place.0, false, Clash::Replace, &Work::default());
        assert_eq!(place.names(""), ["from", "from (2)", "to"]);
    }

    #[test]
    fn keeps_what_has_the_same_name() {
        let place = Place::new("clash");
        let new = place.file("a.txt", "new");
        place.file("to/a.txt", "old");
        let to = place.0.join("to");
        assert_eq!(clashes(&[new.clone(), place.0.join("b")], &to), ["a.txt"]);
        assert!(clashes(&[to.join("a.txt")], &to).is_empty());
        assert_eq!(bring_all(&[new.clone()], &to, true, Clash::Skip, &Work::default()).done, 0);
        assert_eq!((place.read("a.txt"), place.read("to/a.txt")), ("new".into(), "old".into()));
        let done = bring_all(&[new.clone()], &to, true, Clash::KeepBoth, &Work::default());
        assert_eq!((place.read("a.txt"), place.read("to/a.txt"), place.read("to/a (2).txt")), ("nothing".into(), "old".into(), "new".into()));
        assert_eq!(undo(done.undo).done, 1);
        assert_eq!((place.read("a.txt"), place.names("to")), ("new".into(), vec!["a.txt".to_string()]));
    }

    #[test]
    fn a_folder_does_not_go_into_itself() {
        let place = Place::new("itself");
        place.file("a/b/a/x", "x");
        let into = |from: &str, to: &str, clash| bring_all(&[place.0.join(from)], &place.0.join(to), true, clash, &Work::default());
        assert_eq!(into("a", "a/b", Clash::KeepBoth).errors.len(), 1);
        assert_eq!(into("a", "a", Clash::KeepBoth).errors.len(), 1);
        // The folder that would be replaced holds the one that comes.
        assert_eq!(into("a/b/a", "", Clash::Replace).errors.len(), 1);
        symlink("a/b", place.0.join("way")).unwrap();
        assert_eq!(into("a", "way", Clash::KeepBoth).errors.len(), 1);
        assert_eq!(place.read("a/b/a/x"), "x");
    }

    #[test]
    fn a_stopped_copy_leaves_nothing() {
        let place = Place::new("stop");
        place.file("a", "a");
        fs::create_dir(place.0.join("to")).unwrap();
        let work = Work::default();
        work.stop.store(true, Order::Relaxed);
        assert!(copy_to(&place.0.join("a"), &place.0.join("to/a"), &work).unwrap_err().ends_with(STOPPED));
        assert!(place.names("to").is_empty() && place.read("a") == "a");
    }

    #[test]
    fn a_move_to_another_drive_leaves_no_second_one() {
        // /dev/shm is in memory, and /var/tmp is not.
        let (here, there) = (Path::new("/dev/shm"), Path::new("/var/tmp"));
        let drive = |path: &Path| path.metadata().map(|file| file.dev()).ok();
        if drive(here).is_none() || drive(there).is_none() || drive(here) == drive(there) {
            return;
        }
        let new = |folder: &Path| {
            let place = Place(folder.join(format!("ashlar-files-drive-{}", std::process::id())));
            fs::create_dir_all(&place.0).unwrap();
            place
        };
        let (one, two) = (new(here), new(there));
        one.file("folder/a", "a");
        fs::set_permissions(one.0.join("folder"), fs::Permissions::from_mode(0o500)).unwrap();
        let done = bring_all(&[one.0.join("folder")], &two.0, true, Clash::KeepBoth, &Work::default());
        assert!(done.errors.is_empty(), "{:?}", done.errors);
        assert_eq!((two.read("folder/a"), one.names("").len()), ("a".into(), 0));
        assert_eq!(undo(done.undo).done, 1);
        assert_eq!((one.read("folder/a"), two.names("").len()), ("a".into(), 0));
    }

    #[test]
    fn the_trash_gives_everything_back() {
        let place = Place::new("trash");
        let trash = place.0.join(".Trash-7");
        let (one, other) = (place.file("a b/x%.txt", "one"), place.file("c/x%.txt", "two"));
        let first = trash_in_there(&one, &trash, Some(&place.0)).unwrap();
        let second = trash_in_there(&other, &trash, Some(&place.0)).unwrap();
        assert_eq!((name_of(&first), name_of(&second)), ("x%.txt".into(), "x%.txt.2".into()));
        assert!(place.read(".Trash-7/info/x%.txt.trashinfo").contains("Path=a%20b/x%25.txt\nDeletionDate=2"));
        let there = trash_in(&trash);
        assert!(there.len() == 2 && there.iter().all(|entry| entry.name == "x%.txt"));
        assert!(there.iter().any(|entry| entry.from.as_ref() == Some(&one)));
        // Its folder is gone, and somebody else has its name.
        fs::remove_dir(place.0.join("a b")).unwrap();
        assert_eq!(restore(&first).unwrap(), one);
        place.file("c/x%.txt", "new");
        assert_eq!(restore(&second).unwrap(), place.0.join("c/x% (2).txt"));
        assert_eq!((place.read("a b/x%.txt"), place.read("c/x%.txt"), place.read("c/x% (2).txt")), ("one".into(), "new".into(), "two".into()));
        assert!(place.names(".Trash-7/info").is_empty());
        // Nothing outside of the drive, and not the trash itself
        let bad = place.file(".Trash-7/files/bad", "");
        place.file(".Trash-7/info/bad.trashinfo", "[Trash Info]\nPath=../../bad\n");
        assert!(restore(&bad).is_err() && trash_in_there(&trash, &trash, None).is_err());
        assert_eq!(delete_forever(&[bad]).done, 1);
        assert!(place.names(".Trash-7/files").is_empty() && place.names(".Trash-7/info").is_empty());
    }

    #[test]
    fn only_the_trash_can_be_deleted_from() {
        let is = |path: &str| is_in_trash(Path::new(path));
        assert!(is("/home/x/.local/share/Trash/files/a") && is("/run/media/x/USB/.Trash-1000/files/a b"));
        let not = ["/", "", "/home/x", "/home/x/files/a", "/home/x/.local/share/Trash", "/home/x/.local/share/Trash/files", "/x/Trash/files/a/b", "/x/Trash/files/.."];
        assert!(!not.into_iter().any(is));
    }

    #[test]
    fn what_was_replaced_comes_back_with_its_name() {
        let place = Place::new("replace");
        let trash = place.0.join(".Trash-7");
        let new = place.file("a", "new");
        let old = trash_in_there(&place.file("to/a", "old"), &trash, Some(&place.0)).unwrap();
        let now = move_to(&new, &place.0.join("to/a"), &Work::default()).unwrap();
        let done = undo(vec![Undo::Trashed(old), Undo::Moved(now, new)]);
        assert_eq!((done.done, place.read("a"), place.read("to/a")), (2, "new".into(), "old".into()));
    }

    #[test]
    fn renames_only_to_free_names() {
        let place = Place::new("rename");
        let a = place.file("a", "a");
        place.file("b", "b");
        assert!(rename(&a, "b").is_err() && rename(&a, "x/y").is_err() && rename(&a, "a").is_ok());
        assert_eq!((place.read("a"), place.read("b")), ("a".into(), "b".into()));
        assert_eq!(rename(&a, "A").unwrap(), place.0.join("A"));
        assert!(make_folder(&place.0, "b").is_err() && make_folder(&place.0, "c").is_ok());
    }

    #[test]
    fn paths_survive_an_address() {
        let odd = Path::new(OsStr::from_bytes(b"/a b/\xff%41#?\xc3\xa4.txt"));
        assert_eq!(from_address(&address(odd)), odd);
        assert_eq!(from_address("file://tablet/a%20b"), Path::new("/a b"));
        assert_eq!(from_address("/x"), Path::new("/x"));
        assert_eq!(decode("100%"), Path::new("100%"));
        let paths = vec![odd.to_path_buf(), "/b".into()];
        assert_eq!(from_clipboard(&clipboard_text(&paths, true)), Some((paths.clone(), true)));
        assert_eq!(from_clipboard(&clipboard_text(&paths, false)), Some((paths, false)));
        assert!(from_clipboard("just words").is_none() && from_clipboard("copy\n").is_none() && from_clipboard("").is_none());
    }

    #[test]
    fn finds_files_below_a_folder() {
        let place = Place::new("search");
        for name in ["Holiday Plan.txt", "deep/holiday.jpg", ".secret/holiday", "other"] {
            place.file(name, "");
        }
        symlink(".", place.0.join("round")).unwrap(); // must not go round and round
        let find = |words, hidden, most| search(&place.0, words, hidden, most, &AtomicBool::new(false)).len();
        assert_eq!([find("holiday", false, 9), find("holiday", true, 9), find("plan HOLIDAY", false, 9), find("holiday", true, 1)], [2, 3, 1, 1]);
        let all: Vec<String> = everything_below(&place.0, 9).iter().map(|path| name_of(path)).collect();
        assert_eq!(all, ["Holiday Plan.txt", "deep", "other", "round", "holiday.jpg"]);
        assert_eq!(everything_below(&place.0, 2).len(), 2);
        assert_eq!(measure(&[place.file("x/five", "12345"), place.0.join("deep")], &AtomicBool::new(false)), (5, 2));
    }

    #[test]
    fn writes_sizes() {
        assert_eq!([0, 999, 1000, 1_250_000, 250_000_000, 3_400_000_000_000].map(size_text), ["0 bytes", "999 bytes", "1.0 KB", "1.2 MB", "250 MB", "3.4 TB"]);
        assert!(free_room(Path::new("/")).is_some_and(|room| room > 0));
    }

    #[test]
    fn finds_drives_that_can_be_pulled_out() {
        let blocks = Json::parse(
            r#"{"blockdevices":[
            {"path":"/dev/nvme0n1","fstype":null,"mountpoints":[null],"children":[{"path":"/dev/nvme0n1p2","fstype":"ext4","mountpoints":["/"]}]},
            {"path":"/dev/sda","model":"Ultra Fit","fstype":null,"mountpoints":[null],"children":[
                {"path":"/dev/sda1","label":"PHOTOS","size":1000,"fstype":"vfat","mountpoints":["/run/media/x/PHOTOS"]},
                {"path":"/dev/sda2","size":2000,"fstype":"ext4","mountpoints":[null]},{"path":"/dev/sda3","fstype":"crypto_LUKS","mountpoints":[null]}]},
            {"path":"/dev/sdb","fstype":"iso9660","mountpoints":["/run/archiso/bootmnt"]},
            {"path":"/dev/mmcblk0","size":64000000000,"fstype":"exfat","mountpoints":[null]},
            {"path":"/dev/mmcblk1","fstype":null,"mountpoints":[null],"children":[{"path":"/dev/mmcblk1p1","fstype":"btrfs","mountpoints":["/home","/"]}]},
            {"path":"/dev/zram0","fstype":"swap","mountpoints":["[SWAP]"]}]}"#,
        );
        let drives = drives_in(&blocks.unwrap());
        assert_eq!(drives.iter().map(|drive| drive.name.as_str()).collect::<Vec<_>>(), ["PHOTOS", "Ultra Fit", "64.0 GB drive"]);
        assert_eq!((drives[0].place.as_deref(), drives[1].device.as_str()), (Some(Path::new("/run/media/x/PHOTOS")), "/dev/sda2"));
    }

    #[test]
    fn sorts_backwards_and_filters_by_kind() {
        let place = Place::new("reverse-filter");
        place.file("dir_a/x", "");
        place.file("dir_b/x", "");
        place.file("note.md", "hi");
        place.file("photo.png", "12345");
        place.file("code.rs", "fn main() {}");
        let rev: Vec<String> = list_ordered(&place.0, false, Sort::Name, true).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(rev, ["dir_b", "dir_a", "photo.png", "note.md", "code.rs"]);
        let pics = search_filtered(&place.0, "", Filter::Pictures, false, 10, &AtomicBool::new(false));
        assert_eq!(pics.len(), 1);
        assert_eq!(pics[0].name, "photo.png");
        let code = search_filtered(&place.0, "", Filter::Code, false, 10, &AtomicBool::new(false));
        assert_eq!(code.len(), 1);
        assert_eq!(code[0].name, "code.rs");
    }

    #[test]
    fn duplicates_links_and_makes_new_files_safely() {
        let place = Place::new("dup-link");
        let script = make_file(&place.0, "hello.sh", "#!/bin/sh\necho ok\n", true).unwrap();
        assert!(make_file(&place.0, "hello.sh", "overwrite?", false).is_err());
        let details = FileDetails::of(&script).unwrap();
        assert!(details.executable && details.permissions_text().contains("rwx"));
        set_executable(&script, false).unwrap();
        assert!(!FileDetails::of(&script).unwrap().executable);

        let dup = duplicate_all(&[script.clone()], &Work::default());
        assert_eq!((dup.done, dup.errors.len()), (1, 0));
        assert_eq!(place.read("hello (2).sh"), "#!/bin/sh\necho ok\n");

        let linked = link_all(&[script.clone()], &place.0);
        assert_eq!((linked.done, linked.errors.len()), (1, 0));
        assert!(place.0.join("hello link.sh").is_symlink());
    }

    #[test]
    fn batch_renames_cyclic_and_replaces_with_undo() {
        let place = Place::new("batch");
        let p1 = place.file("Photo 1.jpg", "first");
        let p2 = place.file("Photo 2.jpg", "second");
        // Cyclic shift: Photo 1 -> Photo 2, Photo 2 -> Photo 3
        let done = batch_rename(&[p1, p2], &BatchMode::Numbered { base: "Photo".into(), start: 2 }).unwrap();
        assert_eq!(done.done, 2);
        assert_eq!((place.read("Photo 2.jpg"), place.read("Photo 3.jpg")), ("first".into(), "second".into()));
        assert!(!place.0.join("Photo 1.jpg").exists());

        let rep = batch_rename(
            &[place.0.join("Photo 2.jpg"), place.0.join("Photo 3.jpg")],
            &BatchMode::Replace { find: "Photo".into(), with: "Trip".into() },
        )
        .unwrap();
        assert_eq!((place.read("Trip 2.jpg"), place.read("Trip 3.jpg")), ("first".into(), "second".into()));
        assert_eq!(undo(rep.undo).done, 2);
        assert_eq!((place.read("Photo 2.jpg"), place.read("Photo 3.jpg")), ("first".into(), "second".into()));
        // The other way round, and taken back: every file has to be itself again.
        assert_eq!(undo(done.undo).errors.len(), 0);
        assert_eq!((place.read("Photo 1.jpg"), place.read("Photo 2.jpg")), ("first".into(), "second".into()));
        assert_eq!(fs::read_dir(&place.0).unwrap().count(), 2);
    }

    #[test]
    fn a_batch_that_fails_leaves_everything_as_it_was() {
        let place = Place::new("batch-fails");
        let all = [place.file("Photo 1.jpg", "first"), place.file("Photo 2.jpg", "second"), place.0.join("Photo 3.jpg")];
        assert!(batch_rename(&all, &BatchMode::Numbered { base: "Photo".into(), start: 2 }).is_err());
        assert_eq!((place.read("Photo 1.jpg"), place.read("Photo 2.jpg")), ("first".into(), "second".into()));
        assert_eq!(fs::read_dir(&place.0).unwrap().count(), 2);
    }

    #[test]
    fn archives_with_strange_names_and_many_warnings() {
        let place = Place::new("archives-strange");
        let (at, one, two) = (place.file("@home.txt", "at"), place.file("a/same.txt", "1"), place.file("b/same.txt", "2"));
        let work = Work::default();
        assert_eq!(compress_archive(&[at], &place.0, "at", ArchiveKind::TarGz, &work).errors.len(), 0);
        assert_eq!(list_archive(&place.0.join("at.tar.gz"), 9).unwrap().1, 1);
        let twice = compress_archive(&[one, two], &place.0, "twice", ArchiveKind::Zip, &work);
        assert_eq!((twice.done, twice.errors.len()), (0, 1));
        let loud = run_cancellable(std::process::Command::new("sh").args(["-c", "yes warning | head -c 1000000 >&2; exit 1"]), &work);
        assert_eq!(loud.unwrap_err(), "warning");
        // One that is broken leaves nothing behind.
        let broken = place.file("broken.zip", "this is no archive");
        let before = fs::read_dir(&place.0).unwrap().count();
        assert_eq!(extract_archive(&broken, &place.0, &work).errors.len(), 1);
        assert_eq!(fs::read_dir(&place.0).unwrap().count(), before);
    }

    #[test]
    fn packs_lists_and_unpacks_archives_safely() {
        let place = Place::new("archives");
        let f1 = place.file("src/alpha.txt", "alpha");
        let f2 = place.file("src/-beta.txt", "beta");
        fs::create_dir(place.0.join("out")).unwrap();

        let packed = compress_archive(&[f1, f2], &place.0.join("out"), "bundle", ArchiveKind::Zip, &Work::default());
        assert_eq!((packed.done, packed.errors.len()), (1, 0));
        let zip_path = place.0.join("out/bundle.zip");
        assert!(zip_path.is_file());
        let (items, total) = list_archive(&zip_path, 10).unwrap();
        assert_eq!(total, 2);
        assert!(items.iter().any(|item| item.contains("alpha.txt")));

        // Loose multi-file archive unpacks cleanly into a subfolder named "bundle" without cluttering "out"
        let unpacked = extract_archive(&zip_path, &place.0.join("out"), &Work::default());
        assert_eq!((unpacked.done, unpacked.errors.len()), (1, 0));
        assert_eq!((place.read("out/bundle/alpha.txt"), place.read("out/bundle/-beta.txt")), ("alpha".into(), "beta".into()));
    }

    #[test]
    fn tags_favorites_preview_and_sha256_work() {
        let place = Place::new("tags-preview");
        let note = place.file("readme.txt", "Hello Ashlar Files!\nLine 2");
        let bin = place.file("raw.bin", "a\0b");
        assert_eq!(preview_text(&note, 1024), Some(("Hello Ashlar Files!\nLine 2".into(), false)));
        assert_eq!(preview_text(&note, 5), Some(("Hello".into(), true)));
        assert_eq!(preview_text(&bin, 1024), None);

        let digest = sha256_file(&note, &AtomicBool::new(false)).unwrap();
        assert_eq!(digest, crate::lock::sha256(b"Hello Ashlar Files!\nLine 2"));

        let mut tags = HashMap::new();
        tags.insert(note.clone(), TagColor::Blue);
        let roundtrip = parse_tags(&Json::parse(&tags_to_json(&tags).to_string()).unwrap());
        assert_eq!(roundtrip.get(&note), Some(&TagColor::Blue));
        let matched = entries_with_tag(&roundtrip, TagColor::Blue, false, Sort::Name, false);
        assert_eq!(matched.len(), 1);

        let uris = from_uri_list("# comment\nfile:///tmp/a%20b\r\nfile:///etc/hosts\r\n");
        assert_eq!(uris, vec![PathBuf::from("/tmp/a b"), PathBuf::from("/etc/hosts")]);
    }
}
