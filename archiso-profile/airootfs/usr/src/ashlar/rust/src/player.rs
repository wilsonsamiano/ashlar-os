//! What `ashlar-player` knows: the music, videos and radio stations in the user's folders, what the songs say about themselves,
//! playlists, ratings, and what comes next. Its window is in bin/ashlar-player.
//!
//! It is made after the Music and Videos of Ember OS (launcher/src/media.h there), and reads the same files: stations
//! (`<name>.radio`), playlists (.m3u), and the chapters of a video (`<video>.chapters.txt`).

use crate::files::{self, compare_names};
use crate::json::Json;
use crate::{home, output};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

const SONGS: [&str; 13] = ["mp3", "ogg", "oga", "flac", "m4a", "m4b", "opus", "wav", "aac", "wma", "aiff", "ape", "wv"];
const VIDEOS: [&str; 15] = ["mp4", "mkv", "avi", "webm", "mov", "m4v", "mpg", "mpeg", "wmv", "flv", "3gp", "ts", "m2ts", "ogv", "vob"];
const PLAYLISTS: [&str; 2] = ["m3u", "m3u8"];
/// The stations that come with AshlarOS. They are those of Ember OS.
const STATIONS: &str = "/usr/share/ashlar/radio";
/// How many folders deep it looks, and how many files it takes
const DEEP: usize = 6;
const MOST: usize = 30_000;
/// As many songs are in the lists that make themselves
const LIST: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Song,
    Video,
    Station,
    Playlist,
}

fn ending(path: &Path) -> String {
    path.extension().map(|end| end.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn kind_of(path: &Path) -> Option<Kind> {
    let end = ending(path);
    let end = end.as_str();
    match end {
        "radio" => Some(Kind::Station),
        _ if SONGS.contains(&end) => Some(Kind::Song),
        _ if VIDEOS.contains(&end) => Some(Kind::Video),
        _ if PLAYLISTS.contains(&end) => Some(Kind::Playlist),
        _ => None,
    }
}

/// The name of a file without its folder and ending
pub fn stem(path: &Path) -> String {
    path.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// 4:07, or 1:05:09
pub fn time_text(seconds: f64) -> String {
    let all = if seconds.is_finite() { seconds.max(0.0) as u64 } else { 0 };
    let (hours, minutes, seconds) = (all / 3600, all / 60 % 60, all % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

// ---- Songs, and what they say about themselves

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub genre: String,
    pub composer: String,
    pub disc: u32,
    pub track: u32,
    pub year: u32,
    pub seconds: u32,
    /// When the file was changed, and its size: with others it is read again.
    pub changed: u64,
    pub size: u64,
}

impl Song {
    /// Who made the album: with many artists on it, it still is one album
    pub fn maker(&self) -> &str {
        if self.album_artist.is_empty() { &self.artist } else { &self.album_artist }
    }

    /// "Artist — Album", or what there is of it
    pub fn about(&self) -> String {
        [self.artist.as_str(), self.album.as_str()].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" — ")
    }

    pub fn has(&self, words: &str) -> bool {
        let all = [&self.title, &self.artist, &self.album_artist, &self.album, &self.genre, &self.composer].map(|text| text.to_lowercase()).join("\n");
        words.to_lowercase().split_whitespace().all(|word| all.contains(word))
    }
}

/// When a file was changed, and its size
fn mark(path: &Path) -> Option<(u64, u64)> {
    let about = fs::metadata(path).ok()?;
    let changed = about.modified().ok()?.duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
    Some((changed, about.len()))
}

/// What the folders and the name of the file say: Artist/Album/01 Song.mp3. `root` is the music folder.
pub fn guess(root: &Path, path: &Path) -> Song {
    let (changed, size) = mark(path).unwrap_or_default();
    let mut song = Song { path: path.into(), title: stem(path), changed, size, ..Song::default() };
    let digits = song.title.bytes().take_while(u8::is_ascii_digit).count();
    let rest = song.title[digits..].trim_start_matches([' ', '.', '-', '_']);
    if (2..=3).contains(&digits) && !rest.is_empty() && rest.len() < song.title.len() - digits {
        song.track = song.title[..digits].parse().unwrap_or(0);
        song.title = rest.to_string();
    }
    if let Ok(place) = path.strip_prefix(root) {
        let folders: Vec<String> = place.parent().into_iter().flat_map(Path::components).map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
        if let [.., artist, album] = &folders[..] {
            (song.artist, song.album) = (artist.clone(), album.clone());
        } else if let [album] = &folders[..] {
            song.album = album.clone();
        }
    }
    song
}

/// Puts what ffprobe found into the song. What is missing there stays as it was guessed.
fn take_tags(song: &mut Song, found: &Json) {
    let mut tags = HashMap::new();
    let mut read = |place: Option<&Json>| {
        if let Some(Json::Object(all)) = place {
            for (name, value) in all {
                if let Json::Text(value) = value
                    && !value.trim().is_empty()
                {
                    tags.insert(name.to_lowercase(), value.trim().to_string());
                }
            }
        }
    };
    // OGG and Opus keep them with the sound, the others with the file.
    found.get("streams").map_or(&[][..], Json::list).iter().for_each(|stream| read(stream.get("tags")));
    let format = found.get("format");
    read(format.and_then(|format| format.get("tags")));
    let one = |names: &[&str]| names.iter().find_map(|name| tags.get(*name)).cloned();
    let number = |names: &[&str]| one(names).and_then(|text| text.split('/').next()?.trim().parse::<u32>().ok());
    if let Some(title) = one(&["title"]) {
        // A song without an artist of its own must not get that of a folder that only happens to be there.
        (song.title, song.artist, song.album) = (title, String::new(), song.album.clone());
    }
    for (place, names) in [
        (&mut song.artist, &["artist"][..]),
        (&mut song.album_artist, &["album_artist", "albumartist", "album artist"]),
        (&mut song.album, &["album"]),
        (&mut song.genre, &["genre"]),
        (&mut song.composer, &["composer"]),
    ] {
        if let Some(text) = one(names) {
            *place = text;
        }
    }
    song.track = number(&["track", "tracknumber"]).unwrap_or(song.track);
    song.disc = number(&["disc", "discnumber"]).unwrap_or(0);
    let year = one(&["date", "year", "originaldate"]).unwrap_or_default();
    song.year = year.get(..4).and_then(|year| year.parse().ok()).unwrap_or(0);
    song.seconds = format.and_then(|format| format.text("duration").parse::<f64>().ok()).map_or(0, |seconds| seconds as u32);
}

/// Reads a song or video. It takes some hundredths of a second, so it is done once for each file.
pub fn probe(root: &Path, path: &Path) -> Song {
    let mut song = guess(root, path);
    let words = ["-v", "quiet", "-of", "json", "-select_streams", "a:0", "-show_entries", "format=duration:format_tags:stream_tags"];
    let found = Command::new("ffprobe").args(words).arg(address(path)).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let found = found.ok().and_then(|found| Json::parse(&String::from_utf8_lossy(&found.stdout)));
    if let Some(found) = found {
        take_tags(&mut song, &found);
    }
    song
}

/// For ffmpeg: a name with a colon in it must not become something else.
fn address(path: &Path) -> std::ffi::OsString {
    let mut address = std::ffi::OsString::from("file:");
    address.push(path);
    address
}

// ---- What is kept between two times

pub fn data() -> PathBuf {
    home(".local/share/ashlar-player")
}

/// Writes a file so that it is either the old one or the new one, whatever happens.
fn write_whole(path: &Path, text: &str) -> bool {
    let new = path.with_extension("new");
    let _ = path.parent().map(fs::create_dir_all);
    fs::write(&new, text).and_then(|()| fs::rename(&new, path)).is_ok()
}

/// A text between two tabs, in one line
fn packed(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "")
}

fn unpacked(text: &str) -> String {
    let (mut out, mut letters) = (String::new(), text.chars());
    while let Some(letter) = letters.next() {
        out.push(match letter {
            '\\' => match letters.next() {
                Some('t') => '\t',
                Some('n') => '\n',
                Some(other) => other,
                None => '\\',
            },
            other => other,
        });
    }
    out
}

fn song_line(song: &Song) -> Option<String> {
    // A name that is no text cannot be kept here. Such a song is read again each time.
    let texts = [song.path.to_str()?, &song.title, &song.artist, &song.album_artist, &song.album, &song.genre, &song.composer].map(packed);
    let numbers = [song.disc, song.track, song.year, song.seconds].map(u64::from);
    let numbers = numbers.into_iter().chain([song.changed, song.size]).map(|number| number.to_string());
    Some(texts.into_iter().chain(numbers).collect::<Vec<_>>().join("\t") + "\n")
}

fn song_from(line: &str) -> Option<Song> {
    let parts: Vec<String> = line.split('\t').map(unpacked).collect();
    let [path, title, artist, album_artist, album, genre, composer, disc, track, year, seconds, changed, size] = <[String; 13]>::try_from(parts).ok()?;
    Some(Song {
        path: path.into(), title, artist, album_artist, album, genre, composer,
        disc: disc.parse().ok()?, track: track.parse().ok()?, year: year.parse().ok()?, seconds: seconds.parse().ok()?,
        changed: changed.parse().ok()?, size: size.parse().ok()?,
    })
}

pub fn read_tags(file: &Path) -> HashMap<PathBuf, Song> {
    let text = fs::read_to_string(file).unwrap_or_default();
    text.lines().filter_map(song_from).map(|song| (song.path.clone(), song)).collect()
}

pub fn write_tags<'a>(file: &Path, songs: impl Iterator<Item = &'a Song>) -> bool {
    write_whole(file, &songs.filter_map(song_line).collect::<String>())
}

/// How much a song is liked and played
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Liked {
    /// 0 to 5
    pub stars: u8,
    pub plays: u32,
    /// Seconds since 1970
    pub last: u64,
}

pub fn read_liked(file: &Path) -> HashMap<PathBuf, Liked> {
    let text = fs::read_to_string(file).unwrap_or_default();
    let one = |line: &str| {
        let mut parts = line.split('\t');
        let path = PathBuf::from(unpacked(parts.next()?));
        let liked = Liked { stars: parts.next()?.parse::<u8>().ok()?.min(5), plays: parts.next()?.parse().ok()?, last: parts.next()?.parse().ok()? };
        Some((path, liked))
    };
    text.lines().filter_map(one).collect()
}

/// Also the songs that are not here now: they may be on a memory card.
pub fn write_liked(file: &Path, all: &HashMap<PathBuf, Liked>) -> bool {
    let mut lines: Vec<String> = all.iter().filter(|(_, liked)| **liked != Liked::default())
        .filter_map(|(path, liked)| Some(format!("{}\t{}\t{}\t{}\n", packed(path.to_str()?), liked.stars, liked.plays, liked.last))).collect();
    lines.sort();
    write_whole(file, &lines.concat())
}

/// Where each video was stopped. The newest one is the last line.
pub struct Places {
    file: PathBuf,
    all: Vec<(PathBuf, f64)>,
}

impl Places {
    /// So many videos are remembered.
    const ROOM: usize = 300;

    pub fn read(file: PathBuf) -> Places {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let all = text.lines().filter_map(|line| line.split_once('\t')).filter_map(|(at, path)| Some((PathBuf::from(unpacked(path)), at.parse().ok()?)));
        Places { all: all.collect(), file }
    }

    pub fn of(&self, video: &Path) -> Option<f64> {
        self.all.iter().find(|(path, _)| path == video).map(|(_, at)| *at)
    }

    /// Near the start or the end there is nothing to go on with.
    pub fn keep(&mut self, video: &Path, at: f64, length: f64) -> bool {
        let old = self.all.len();
        self.all.retain(|(path, _)| path != video);
        let counts = at > 20.0 && at < length - (length * 0.03).clamp(20.0, 120.0);
        if counts {
            self.all.push((video.into(), at));
            self.all.drain(..self.all.len().saturating_sub(Self::ROOM));
        } else if self.all.len() == old {
            return true; // Nothing is different.
        }
        let lines = self.all.iter().filter_map(|(path, at)| Some(format!("{at:.1}\t{}\n", packed(path.to_str()?))));
        write_whole(&self.file, &lines.collect::<String>())
    }
}

// ---- What there is

#[derive(Clone, Debug, PartialEq)]
pub struct Station {
    pub path: PathBuf,
    pub name: String,
    pub genre: String,
    /// The next one is tried when one does not answer.
    pub addresses: Vec<String>,
}

pub fn station(path: &Path) -> Option<Station> {
    let text = String::from_utf8_lossy(&fs::read(path).ok()?).into_owned();
    let mut station = Station { path: path.into(), name: stem(path), genre: String::new(), addresses: Vec::new() };
    for line in text.lines().map(str::trim) {
        if line.starts_with("http://") || line.starts_with("https://") {
            station.addresses.push(line.into());
        } else if let Some(genre) = line.get(..6).filter(|start| start.eq_ignore_ascii_case("genre:")) {
            station.genre = line[genre.len()..].trim().into();
        }
    }
    (!station.addresses.is_empty()).then_some(station)
}

/// Everything in the user's folders, in order
#[derive(Clone, Debug, Default)]
pub struct Library {
    pub songs: Vec<Song>,
    pub videos: Vec<Song>,
    pub stations: Vec<Station>,
    pub playlists: Vec<PathBuf>,
    /// The folders it is from
    pub roots: Vec<PathBuf>,
}

/// The user's own folder for songs or for videos, also when it is not there yet
pub fn own_folder(video: bool) -> PathBuf {
    let (icon, usual) = if video { ("folder-videos", "Videos") } else { ("folder-music", "Music") };
    files::places().into_iter().find(|(_, this, _)| *this == icon).map_or_else(|| home(usual), |(.., path)| path)
}

/// The folder with this name in each of these, however it is written
fn named_in(folders: impl Iterator<Item = PathBuf>, name: &str) -> Vec<PathBuf> {
    let inside = folders.filter_map(|folder| fs::read_dir(folder).ok()).flatten().flatten().map(|entry| entry.path());
    inside.filter(|path| path.is_dir() && path.file_name().is_some_and(|own| own.to_string_lossy().eq_ignore_ascii_case(name))).collect()
}

/// The user's folder, and those of the same name on memory cards and USB drives
pub fn roots(video: bool) -> Vec<PathBuf> {
    let drives = || {
        let people = fs::read_dir("/run/media").into_iter().flatten().flatten().map(|entry| entry.path());
        people.filter_map(|folder| fs::read_dir(folder).ok()).flatten().flatten().map(|entry| entry.path())
    };
    let own = own_folder(video);
    let others = named_in(drives(), if video { "Videos" } else { "Music" });
    std::iter::once(own).filter(|own| own.is_dir()).chain(others).collect()
}

/// Every file below this folder that is for the player
fn walk(folder: &Path, deep: usize, found: &mut Vec<(PathBuf, Kind)>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if found.len() >= MOST || entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if deep > 0 {
                walk(&path, deep - 1, found);
            }
        } else if let Some(kind) = kind_of(&path) {
            found.push((path, kind));
        }
    }
}

fn compare_paths(one: &Path, other: &Path) -> Ordering {
    let (mut a, mut b) = (one.components(), other.components());
    loop {
        return match (a.next(), b.next()) {
            (Some(x), Some(y)) => match compare_names(&x.as_os_str().to_string_lossy(), &y.as_os_str().to_string_lossy()) {
                Ordering::Equal => continue,
                order => order,
            },
            (x, y) => x.is_some().cmp(&y.is_some()),
        };
    }
}

impl Library {
    /// Looks at what is there now. What is known from before (`tags`) is taken; the others still have to be read, and are
    /// guessed until then. The second answer are those: the folder they belong to, and the file.
    pub fn look(tags: &HashMap<PathBuf, Song>) -> (Library, Vec<(PathBuf, PathBuf)>) {
        Self::look_in(&roots(false), &roots(true), Path::new(STATIONS), tags)
    }

    fn look_in(music: &[PathBuf], films: &[PathBuf], stations: &Path, tags: &HashMap<PathBuf, Song>) -> (Library, Vec<(PathBuf, PathBuf)>) {
        let (mut library, mut unread, mut seen) = (Library::default(), Vec::new(), HashSet::new());
        for root in music.iter().chain(films) {
            let mut found = Vec::new();
            walk(root, DEEP, &mut found);
            for (path, kind) in found.into_iter().filter(|(path, _)| seen.insert(path.clone())) {
                match kind {
                    Kind::Song | Kind::Video => {
                        let known = tags.get(&path).filter(|song| mark(&path) == Some((song.changed, song.size))).cloned();
                        let song = known.unwrap_or_else(|| {
                            unread.push((root.clone(), path.clone()));
                            guess(root, &path)
                        });
                        if kind == Kind::Song { library.songs.push(song) } else { library.videos.push(song) }
                    }
                    Kind::Station => library.stations.extend(station(&path)),
                    Kind::Playlist => library.playlists.push(path),
                }
            }
        }
        let own = fs::read_dir(stations).into_iter().flatten().flatten().map(|entry| entry.path());
        library.stations.extend(own.filter(|path| kind_of(path) == Some(Kind::Station)).filter_map(|path| station(&path)));
        library.roots = music.iter().chain(films).cloned().collect();
        library.songs.sort_by(|a, b| compare_paths(&a.path, &b.path));
        library.videos.sort_by(|a, b| compare_paths(&a.path, &b.path));
        library.stations.sort_by(|a, b| compare_names(&a.name, &b.name));
        library.playlists.sort_by(|a, b| compare_names(&stem(a), &stem(b)));
        (library, unread)
    }

    pub fn song(&self, path: &Path) -> Option<&Song> {
        self.songs.iter().chain(&self.videos).find(|song| song.path == path)
    }

    /// Puts in what was read in the meantime.
    pub fn learn(&mut self, read: Vec<Song>) {
        let mut read: HashMap<PathBuf, Song> = read.into_iter().map(|song| (song.path.clone(), song)).collect();
        for song in self.songs.iter_mut().chain(&mut self.videos) {
            if let Some(new) = read.remove(&song.path) {
                *song = new;
            }
        }
    }

    /// The songs of an album, artist and so on, each with its name and a few words
    pub fn groups(&self, by: By) -> Vec<Group> {
        let mut groups: BTreeMap<String, Group> = BTreeMap::new();
        for (at, song) in self.songs.iter().enumerate() {
            let (name, about) = match by {
                By::Album => (song.album.as_str(), song.maker()),
                By::Artist => (song.maker(), ""),
                By::Genre => (song.genre.as_str(), ""),
                By::Composer => (song.composer.as_str(), ""),
                By::Folder => ("", ""),
            };
            let folder = song.path.parent().unwrap_or(Path::new("/"));
            let folder_name = self.short_folder(folder);
            let (name, key) = match by {
                By::Folder => (folder_name.as_str(), folder.to_string_lossy().into_owned()),
                // Two artists can have an album with the same name.
                By::Album if !name.is_empty() => (name, format!("{}\n{}", name.to_lowercase(), about.to_lowercase())),
                _ if name.is_empty() => (by.unknown(), String::new()),
                _ => (name, name.to_lowercase()),
            };
            let group = groups.entry(key.clone()).or_insert_with(|| Group { key, name: name.into(), about: about.into(), songs: Vec::new() });
            group.songs.push(at);
        }
        let mut groups: Vec<Group> = groups.into_values().collect();
        for group in &mut groups {
            self.in_order(&mut group.songs, by);
            if by == By::Album && group.key.is_empty() {
                group.about.clear();
            }
        }
        // Those without a name come last.
        groups.sort_by(|a, b| a.key.is_empty().cmp(&b.key.is_empty()).then_with(|| compare_names(&a.name, &b.name)));
        groups
    }

    /// Below the music folder: "Artist/Album"
    fn short_folder(&self, folder: &Path) -> String {
        let inside = self.roots.iter().find_map(|root| Some((root, folder.strip_prefix(root).ok()?)));
        match inside {
            Some((root, place)) if place.as_os_str().is_empty() => files::name_of(root),
            Some((_, place)) => place.to_string_lossy().into_owned(),
            None => folder.to_string_lossy().into_owned(),
        }
    }

    /// Albums one after the other, each by disc and track. A folder stays as its files are.
    fn in_order(&self, songs: &mut [usize], by: By) {
        if by == By::Folder {
            return;
        }
        songs.sort_by(|a, b| {
            let (a, b) = (&self.songs[*a], &self.songs[*b]);
            let albums = if by == By::Album { Ordering::Equal } else { compare_names(a.maker(), b.maker()).then_with(|| compare_names(&a.album, &b.album)) };
            albums.then(a.disc.cmp(&b.disc)).then(a.track.cmp(&b.track)).then_with(|| compare_paths(&a.path, &b.path))
        });
    }

    /// Every song by its title
    pub fn by_title(&self) -> Vec<usize> {
        let mut all: Vec<usize> = (0..self.songs.len()).collect();
        all.sort_by(|a, b| compare_names(&self.songs[*a].title, &self.songs[*b].title));
        all
    }

    /// The lists that make themselves
    pub fn smart(&self, list: Smart, liked: &HashMap<PathBuf, Liked>) -> Vec<usize> {
        let of = |at: usize| liked.get(&self.songs[at].path).copied().unwrap_or_default();
        let mut all: Vec<usize> = (0..self.songs.len()).filter(|at| match list {
            Smart::MostPlayed => of(*at).plays > 0,
            Smart::TopRated => of(*at).stars >= 4,
            Smart::New => true,
        }).collect();
        all.sort_by_key(|at| std::cmp::Reverse(match list {
            Smart::MostPlayed => (u64::from(of(*at).plays), of(*at).last),
            Smart::TopRated => (u64::from(of(*at).stars), u64::from(of(*at).plays)),
            Smart::New => (self.songs[*at].changed, 0),
        }));
        all.truncate(LIST);
        all
    }

    /// The songs of a playlist that are here
    pub fn in_playlist(&self, file: &Path) -> Vec<PathBuf> {
        let text = String::from_utf8_lossy(&fs::read(file).unwrap_or_default()).into_owned();
        let small = |path: &Path| path.to_string_lossy().to_lowercase();
        let known: HashMap<String, &Path> = self.songs.iter().map(|song| (small(&song.path), song.path.as_path())).collect();
        let lines = text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'));
        lines.filter_map(|line| {
            let path = tidy(&file.parent().unwrap_or(Path::new("/")).join(line.replace('\\', "/")));
            let name = small(&path);
            // One from another device has another folder: what comes after "music/" counts.
            let moved = || {
                let (_, place) = name.split_once("/music/")?;
                self.roots.iter().find_map(|root| known.get(&small(&root.join(place))))
            };
            known.get(&name).or_else(moved).map(|path| path.to_path_buf()).or_else(|| path.is_file().then_some(path))
        }).collect()
    }
}

/// a/b/../c becomes a/c, without looking at the drive.
fn tidy(path: &Path) -> PathBuf {
    path.components().fold(PathBuf::new(), |mut all, part| {
        match part {
            Component::ParentDir => drop(all.pop()),
            Component::CurDir => {}
            part => all.push(part),
        }
        all
    })
}

/// Writes a playlist that other players can read, too: songs next to it or below it without their folder
pub fn write_playlist(file: &Path, songs: &[PathBuf]) -> bool {
    let folder = file.parent().unwrap_or(Path::new("/"));
    let lines = songs.iter().filter_map(|song| song.strip_prefix(folder).unwrap_or(song).to_str()).filter(|line| !line.contains('\n'));
    write_whole(file, &std::iter::once("#EXTM3U").chain(lines).map(|line| format!("{line}\n")).collect::<String>())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum By {
    Album,
    Artist,
    Genre,
    Composer,
    Folder,
}

impl By {
    fn unknown(self) -> &'static str {
        match self {
            By::Album => "Unknown album",
            By::Artist => "Unknown artist",
            By::Genre => "No genre",
            By::Composer => "Unknown composer",
            By::Folder => "Music",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Smart {
    MostPlayed,
    TopRated,
    New,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// Stays the same when something is added
    pub key: String,
    pub name: String,
    pub about: String,
    /// Places in `Library::songs`
    pub songs: Vec<usize>,
}

// ---- What is played next

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Shuffle {
    #[default]
    Off,
    Songs,
    /// One album after the other, in any order, each as it is
    Albums,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

/// What is played, and in which order
#[derive(Clone, Debug, Default)]
pub struct Queue {
    items: Vec<PathBuf>,
    /// Places in `items`
    order: Vec<usize>,
    /// The place in `order` of what is played now
    at: usize,
    shuffle: Shuffle,
    pub repeat: Repeat,
    /// For the next random number
    seed: u64,
}

impl Queue {
    /// Begins with this one.
    pub fn new(items: Vec<PathBuf>, first: usize, shuffle: Shuffle, repeat: Repeat, seed: u64) -> Queue {
        let mut queue = Queue { order: (0..items.len()).collect(), at: first.min(items.len().saturating_sub(1)), items, shuffle: Shuffle::Off, repeat, seed: seed | 1 };
        queue.set_shuffle(shuffle);
        queue
    }

    pub fn now(&self) -> Option<&Path> {
        Some(&self.items[*self.order.get(self.at)?])
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn shuffle(&self) -> Shuffle {
        self.shuffle
    }

    /// Which one it is, and of how many
    pub fn place(&self) -> (usize, usize) {
        (self.at + 1, self.items.len())
    }

    /// In the order in which they are played
    pub fn all(&self) -> impl Iterator<Item = &Path> {
        self.order.iter().map(|at| self.items[*at].as_path())
    }

    fn random(&mut self, below: usize) -> usize {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed % below.max(1) as u64) as usize
    }

    fn mix<T>(&mut self, list: &mut [T]) {
        for last in (1..list.len()).rev() {
            list.swap(last, self.random(last + 1));
        }
    }

    /// What is played now goes on, and the others are in another order around it.
    pub fn set_shuffle(&mut self, shuffle: Shuffle) {
        self.shuffle = shuffle;
        let Some(now) = self.order.get(self.at).copied() else { return };
        match shuffle {
            Shuffle::Off => {
                self.order = (0..self.items.len()).collect();
                self.at = now;
            }
            Shuffle::Songs => {
                let mut others: Vec<usize> = (0..self.items.len()).filter(|at| *at != now).collect();
                self.mix(&mut others);
                self.order = std::iter::once(now).chain(others).collect();
                self.at = 0;
            }
            Shuffle::Albums => {
                // An album is what follows each other in the same folder.
                let mut albums: Vec<Vec<usize>> = Vec::new();
                for at in 0..self.items.len() {
                    match albums.last_mut() {
                        Some(album) if self.items[album[0]].parent() == self.items[at].parent() => album.push(at),
                        _ => albums.push(vec![at]),
                    }
                }
                let own = albums.iter().position(|album| album.contains(&now)).unwrap_or(0);
                let own = albums.remove(own);
                self.mix(&mut albums);
                self.at = own.iter().position(|at| *at == now).unwrap_or(0);
                self.order = own.into_iter().chain(albums.into_iter().flatten()).collect();
            }
        }
    }

    fn after(&self, by_itself: bool) -> Option<usize> {
        match self.repeat {
            Repeat::One if by_itself => Some(self.at),
            _ if self.at + 1 < self.order.len() => Some(self.at + 1),
            Repeat::Off => None,
            _ => (!self.order.is_empty()).then_some(0),
        }
    }

    /// What comes next. `by_itself`: because this one is over, and not because somebody wants the next one.
    pub fn next(&self, by_itself: bool) -> Option<&Path> {
        Some(&self.items[self.order[self.after(by_itself)?]])
    }

    /// Goes there. False at the end.
    pub fn go_on(&mut self, by_itself: bool) -> bool {
        self.after(by_itself).inspect(|at| self.at = *at).is_some()
    }

    pub fn go_back(&mut self) -> bool {
        if self.at == 0 && self.repeat != Repeat::Off && !self.order.is_empty() {
            self.at = self.order.len() - 1;
            return true;
        }
        self.at.checked_sub(1).inspect(|at| self.at = *at).is_some()
    }

    /// Puts these right after what is played now.
    pub fn play_next(&mut self, new: Vec<PathBuf>) {
        let after = if self.order.is_empty() { 0 } else { self.at + 1 };
        let places = self.items.len()..self.items.len() + new.len();
        self.items.extend(new);
        self.order.splice(after..after, places);
    }
}

// ---- Chapters

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub at: f64,
    pub name: String,
}

/// "1:45 Part 1" or "1:02:30 Part 5", one in each line. Lines without a time are for people.
fn chapters_in(text: &str) -> Vec<Chapter> {
    let one = |line: &str| {
        let line = line.trim();
        let (time, name) = line.split_once([' ', '\t']).unwrap_or((line, ""));
        let parts: Option<Vec<f64>> = time.split(':').map(|part| part.parse::<u32>().ok().map(f64::from)).collect();
        let parts = parts.filter(|parts| (2..=3).contains(&parts.len()))?;
        Some(Chapter { at: parts.iter().fold(0.0, |all, part| all * 60.0 + part), name: name.trim().into() })
    };
    let mut chapters: Vec<Chapter> = text.trim_start_matches('\u{feff}').lines().filter_map(one).collect();
    chapters.sort_by(|a, b| a.at.total_cmp(&b.at));
    chapters
}

/// Which one it is at this moment
pub fn chapter_at(chapters: &[Chapter], at: f64) -> Option<usize> {
    chapters.iter().rposition(|chapter| chapter.at <= at + 0.5)
}

/// Those in the file next to the video. Without one, `engine.rs` knows those inside of the video.
pub fn chapters_beside(video: &Path) -> Vec<Chapter> {
    fs::read_to_string(video.with_extension("chapters.txt")).map(|text| chapters_in(&text)).unwrap_or_default()
}

// ---- Covers

const PICTURES: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

/// The picture for a song, station or video. Not for the thread that draws: it may have to be taken out of the file, which is
/// done once.
pub fn cover(path: &Path) -> Option<PathBuf> {
    beside(path).or_else(|| {
        let made = home(".cache/ashlar-player").join(format!("{:016x}.jpg", number_of(path)?));
        if !made.exists() {
            fs::create_dir_all(made.parent()?).ok()?;
            let new = made.with_extension(format!("{}.new.jpg", std::process::id()));
            let _ = take_picture(path, &new);
            // An empty file means that there is none.
            if !new.exists() {
                fs::write(&new, "").ok()?;
            }
            fs::rename(&new, &made).ok()?;
        }
        (fs::metadata(&made).ok()?.len() > 0).then_some(made)
    })
}

fn beside(path: &Path) -> Option<PathBuf> {
    let own = PICTURES.iter().map(|end| path.with_extension(end)).find(|file| file.is_file());
    let kind = kind_of(path);
    if own.is_some() || !matches!(kind, Some(Kind::Song | Kind::Video)) {
        return own;
    }
    let inside: Vec<PathBuf> = fs::read_dir(path.parent()?).ok()?.flatten().map(|entry| entry.path()).collect();
    // A poster is for one film, and not for a folder full of them.
    if kind == Some(Kind::Video) && inside.iter().filter(|file| kind_of(file) == kind).count() > 1 {
        return None;
    }
    let mut covers: Vec<PathBuf> = inside.into_iter().filter(|file| {
        let name = stem(file).to_lowercase();
        PICTURES.contains(&ending(file).as_str()) && ["cover", "folder", "poster", "front", "album", "albumart"].contains(&name.as_str())
    }).collect();
    covers.sort();
    covers.into_iter().next()
}

/// Another one when the file is changed
fn number_of(path: &Path) -> Option<u64> {
    let mut number = DefaultHasher::new();
    (path, mark(path)?).hash(&mut number);
    Some(number.finish())
}

/// The picture inside of a song, or one out of a video
fn take_picture(path: &Path, to: &Path) -> bool {
    const SMALL: &str = "scale='min(900,iw)':-2";
    let ffmpeg = |before: &[&str], after: &[&str]| {
        let mut command = Command::new("nice");
        command.args(["-n", "10", "timeout", "20", "ffmpeg", "-v", "quiet", "-nostdin", "-y"]).args(before).arg("-i").arg(address(path)).args(after).arg(to);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success()) && to.exists()
    };
    if kind_of(path) != Some(Kind::Video) {
        return ffmpeg(&[], &["-an", "-frames:v", "1", "-vf", SMALL]);
    }
    // At the start there is often only black.
    let found = Command::new("ffprobe").args(["-v", "quiet", "-of", "csv=p=0", "-show_entries", "format=duration"]).arg(address(path)).stdin(Stdio::null()).output();
    let length = found.ok().and_then(|found| String::from_utf8_lossy(&found.stdout).trim().parse::<f64>().ok()).unwrap_or(0.0);
    let at = format!("{:.1}", (length * 0.15).min(300.0));
    ffmpeg(&["-ss", &at], &["-an", "-sn", "-frames:v", "1", "-vf", SMALL]) || ffmpeg(&[], &["-an", "-sn", "-frames:v", "1", "-vf", SMALL])
}

// ---- What plays, in words

/// "FLAC, 24 bit, 96 kHz" from what `engine.rs` tells
pub fn quality(codec: &str, format: &str, rate: f64) -> String {
    let name = codec.to_uppercase();
    let lossless = ["FLAC", "ALAC", "WAVPACK", "APE"].contains(&name.as_str()) || name.starts_with("PCM");
    let bits = match format.trim_end_matches('p') {
        "s16" => 16,
        "s32" => 24, // FLAC and ALAC have 24 bits in it.
        _ => 0,
    };
    let bits = (lossless && bits > 0).then(|| format!("{bits} bit"));
    let rate = (rate > 0.0).then(|| format!("{} kHz", rate / 1000.0));
    [Some(if name.starts_with("PCM") { "WAV".into() } else { name }).filter(|name| !name.is_empty()), bits, rate].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// Opens the folder for songs or videos, which is made if there is none.
pub fn open_own_folder(video: bool) -> bool {
    let folder = own_folder(video);
    fs::create_dir_all(&folder).is_ok() && folder.to_str().is_some_and(|folder| output(10, &["gio", "open", folder]).0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for a test, which goes away with it
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let folder = std::env::temp_dir().join(format!("ashlar-player-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Folder(folder)
        }
        fn file(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn played(queue: &Queue) -> Vec<String> {
        queue.all().map(|path| path.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn files_and_times() {
        assert_eq!(kind_of(Path::new("/a/b.MP3")), Some(Kind::Song));
        assert_eq!(kind_of(Path::new("film.mkv")), Some(Kind::Video));
        assert_eq!((kind_of(Path::new("x.radio")), kind_of(Path::new("x.txt")), kind_of(Path::new("mp3"))), (Some(Kind::Station), None, None));
        assert_eq!([0.0, 247.9, 3909.0, f64::NAN, -3.0].map(time_text), ["0:00", "4:07", "1:05:09", "0:00", "0:00"]);
    }

    #[test]
    fn folders_and_names_tell_what_a_song_is() {
        let root = Path::new("/home/me/Music");
        let song = guess(root, Path::new("/home/me/Music/Rock/Queen/A Night/01 - Death on Two Legs.mp3"));
        assert_eq!((song.artist.as_str(), song.album.as_str(), song.title.as_str(), song.track), ("Queen", "A Night", "Death on Two Legs", 1));
        // Numbers that belong to the title
        for (name, title) in [("1999.mp3", "1999"), ("99 Luftballons.mp3", "Luftballons"), ("7 Years.mp3", "7 Years"), ("50s.mp3", "50s")] {
            assert_eq!(guess(root, &root.join(name)).title, title);
        }
        assert_eq!(guess(root, &root.join("Mix/a.mp3")).album, "Mix");
    }

    #[test]
    fn tags_replace_what_was_guessed() {
        let found = r#"{"streams":[{"tags":{"ARTIST":"From the sound"}}],"format":{"duration":"61.9","tags":{"Title":"Real","track":"3/12","disc":"2","date":"1975-11-21","album_artist":"Various","genre":" "}}}"#;
        let mut song = Song { title: "x".into(), artist: "Folder".into(), album: "Kept".into(), ..Song::default() };
        take_tags(&mut song, &Json::parse(found).unwrap());
        assert_eq!((song.title.as_str(), song.artist.as_str(), song.album.as_str(), song.maker()), ("Real", "From the sound", "Kept", "Various"));
        assert_eq!((song.track, song.disc, song.year, song.seconds, song.genre.as_str()), (3, 2, 1975, 61, ""));
        assert_eq!(song.about(), "From the sound — Kept");
        assert!(song.has("real sound") && !song.has("real folder"));
    }

    #[test]
    fn what_is_kept_comes_back() {
        let folder = Folder::new("kept");
        let song = Song { path: "/m/a\tb\\n.mp3".into(), title: "Line\nbreak".into(), track: 4, seconds: 200, changed: 5, size: 6, ..Song::default() };
        let file = folder.0.join("tags.tsv");
        assert!(write_tags(&file, [&song].into_iter()));
        assert_eq!(read_tags(&file)[&song.path], song);
        let liked = HashMap::from([(song.path.clone(), Liked { stars: 5, plays: 2, last: 9 }), ("/m/none".into(), Liked::default())]);
        let file = folder.0.join("liked.tsv");
        assert!(write_liked(&file, &liked));
        assert_eq!(read_liked(&file), HashMap::from([(song.path.clone(), liked[&song.path])]));
        assert!(read_tags(&folder.file("broken", "a\tb\n\n\t\t")).is_empty());
    }

    #[test]
    fn a_video_goes_on_where_it_was() {
        let folder = Folder::new("places");
        let file = folder.0.join("places.tsv");
        let (film, other) = (Path::new("/v/film.mkv"), Path::new("/v/other.mkv"));
        let mut places = Places::read(file.clone());
        places.keep(film, 600.0, 5400.0);
        places.keep(other, 5.0, 5400.0);
        assert_eq!((Places::read(file.clone()).of(film), places.of(other)), (Some(600.0), None));
        // In the credits it is over.
        places.keep(film, 5350.0, 5400.0);
        assert_eq!(Places::read(file).of(film), None);
    }

    #[test]
    fn finds_everything_in_the_folders() {
        let folder = Folder::new("library");
        for name in ["Music/B/Two/02 b.mp3", "Music/B/Two/01 a.mp3", "Music/A/One/song.flac", "Music/.hidden/x.mp3", "Music/notes.txt", "Videos/film.mp4"] {
            folder.file(name, "x");
        }
        folder.file("Music/Mine.radio", "# mine\nGenre: Jazz\nhttp://a/1\nhttps://b/2\n");
        folder.file("Music/Empty.radio", "nothing");
        let list = folder.file("Music/Playlists/List.m3u8", "\u{feff}#EXTM3U\n../B/Two/01 A.MP3\n/mnt/SDCARD/Music/A/One/song.flac\n..\\gone.mp3\n");
        let (music, films) = ([folder.0.join("Music")], [folder.0.join("Videos")]);
        let (library, unread) = Library::look_in(&music, &films, Path::new("/nowhere"), &HashMap::new());
        let titles: Vec<&str> = library.songs.iter().map(|song| song.title.as_str()).collect();
        assert_eq!((titles, library.videos.len(), unread.len()), (vec!["song", "a", "b"], 1, 4));
        assert_eq!((library.stations.len(), library.stations[0].genre.as_str(), library.stations[0].addresses.len()), (1, "Jazz", 2));
        let albums: Vec<(String, String, usize)> = library.groups(By::Album).into_iter().map(|group| (group.name, group.about, group.songs.len())).collect();
        assert_eq!(albums, [("One".into(), "A".into(), 1), ("Two".into(), "B".into(), 2)]);
        assert_eq!(library.groups(By::Genre)[0].name, "No genre");
        assert_eq!(library.groups(By::Folder)[1].name, "B/Two");
        assert_eq!(library.in_playlist(&list), [folder.0.join("Music/B/Two/01 a.mp3"), folder.0.join("Music/A/One/song.flac")]);
        // What is known is not read again, until the file is another one.
        let tags: HashMap<PathBuf, Song> = library.songs.iter().map(|song| (song.path.clone(), Song { title: "Known".into(), ..song.clone() })).collect();
        folder.file("Music/A/One/song.flac", "longer");
        let (library, unread) = Library::look_in(&music, &films, Path::new("/nowhere"), &tags);
        assert_eq!((library.songs[1].title.as_str(), unread.len()), ("Known", 2));
    }

    #[test]
    fn playlists_can_be_moved_with_their_songs() {
        let folder = Folder::new("playlist");
        let file = folder.0.join("List.m3u8");
        assert!(write_playlist(&file, &[folder.0.join("a/1.mp3"), "/other/2.mp3".into()]));
        assert_eq!(fs::read_to_string(&file).unwrap(), "#EXTM3U\na/1.mp3\n/other/2.mp3\n");
    }

    #[test]
    fn lists_that_make_themselves() {
        let song = |name: &str, changed| Song { path: name.into(), changed, ..Song::default() };
        let library = Library { songs: vec![song("a", 1), song("b", 3), song("c", 2)], ..Library::default() };
        let liked = HashMap::from([("a".into(), Liked { stars: 4, plays: 1, last: 1 }), ("c".into(), Liked { stars: 5, plays: 1, last: 2 })]);
        assert_eq!(library.smart(Smart::New, &liked), [1, 2, 0]);
        assert_eq!(library.smart(Smart::MostPlayed, &liked), [2, 0]);
        assert_eq!(library.smart(Smart::TopRated, &liked), [2, 0]);
    }

    #[test]
    fn one_after_the_other() {
        let mut queue = Queue::new(paths(&["a", "b", "c"]), 1, Shuffle::Off, Repeat::Off, 7);
        assert_eq!((queue.now(), queue.next(true), queue.place()), (Some(Path::new("b")), Some(Path::new("c")), (2, 3)));
        assert!(queue.go_on(true) && !queue.go_on(true) && queue.next(false).is_none());
        queue.repeat = Repeat::All;
        assert!(queue.go_on(true));
        assert_eq!(queue.now(), Some(Path::new("a")));
        assert!(queue.go_back());
        assert_eq!(queue.now(), Some(Path::new("c")));
        // The button still goes on when one song is repeated.
        queue.repeat = Repeat::One;
        assert_eq!((queue.next(true), queue.next(false)), (Some(Path::new("c")), Some(Path::new("a"))));
        queue.play_next(paths(&["x", "y"]));
        assert_eq!(played(&queue), ["a", "b", "c", "x", "y"]);
        let mut empty = Queue::default();
        assert!(empty.now().is_none() && !empty.go_on(false) && !empty.go_back());
        empty.repeat = Repeat::All;
        assert!(!empty.go_on(true) && !empty.go_back());
        empty.play_next(paths(&["x"]));
        assert_eq!(empty.now(), Some(Path::new("x")));
    }

    #[test]
    fn shuffled_songs_are_all_played_once() {
        let names: Vec<PathBuf> = (0..40).map(|at| format!("/{}/{at:02}", at / 10).into()).collect();
        let mut queue = Queue::new(names.clone(), 12, Shuffle::Songs, Repeat::Off, 99);
        assert_eq!(queue.now(), Some(Path::new("/1/12")));
        let mixed = played(&queue);
        assert_eq!((mixed.iter().collect::<HashSet<_>>().len(), mixed[0].as_str()), (40, "/1/12"));
        assert_ne!(mixed[1..11], played(&Queue::new(names.clone(), 0, Shuffle::Off, Repeat::Off, 1))[1..11]);
        // Albums stay whole.
        queue.set_shuffle(Shuffle::Albums);
        assert_eq!((queue.now(), queue.place().0), (Some(Path::new("/1/12")), 3));
        let mixed = played(&queue);
        assert!(mixed.chunks(10).all(|album| album.windows(2).all(|two| two[0] < two[1] && two[0][..3] == two[1][..3])));
        queue.set_shuffle(Shuffle::Off);
        assert_eq!((queue.now(), queue.place().0), (Some(Path::new("/1/12")), 13));
    }

    #[test]
    fn chapters_from_a_text() {
        let chapters = chapters_in("\u{feff}My film\n1:02:30 Five\n0:00 Start\n 1:45\tPart 1 \n12 monkeys\n3:4:5:6 no\n");
        let found: Vec<(f64, &str)> = chapters.iter().map(|chapter| (chapter.at, chapter.name.as_str())).collect();
        assert_eq!(found, [(0.0, "Start"), (105.0, "Part 1"), (3750.0, "Five")]);
        assert_eq!((chapter_at(&chapters, 104.0), chapter_at(&chapters, 104.6), chapter_at(&[], 9.0)), (Some(0), Some(1), None));
    }

    #[test]
    fn covers_next_to_the_files() {
        let folder = Folder::new("covers");
        let (song, film) = (folder.file("a/1.mp3", ""), folder.file("f/film.mkv", ""));
        let (cover, poster) = (folder.file("a/Cover.JPG", ""), folder.file("f/poster.png", ""));
        assert_eq!((beside(&song), beside(&film)), (Some(cover), Some(poster)));
        folder.file("f/second.mkv", "");
        assert_eq!(beside(&film), None);
        let own = folder.file("f/film.jpg", "");
        assert_eq!(beside(&film), Some(own));
    }

    #[test]
    fn says_what_is_heard() {
        assert_eq!(quality("flac", "s32", 96000.0), "FLAC, 24 bit, 96 kHz");
        assert_eq!(quality("mp3", "floatp", 44100.0), "MP3, 44.1 kHz");
        assert_eq!(quality("pcm_s16le", "s16", 48000.0), "WAV, 16 bit, 48 kHz");
        assert_eq!(quality("", "", 0.0), "");
    }
}
