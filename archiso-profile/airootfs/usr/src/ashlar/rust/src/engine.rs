//! What plays in `ashlar-player`, in place of mpv: songs without a gap between them, radio stations, and films with their
//! subtitles. ffmpeg reads and decodes (`ffmpeg.rs`), PipeWire gets the sound (`sound_out.rs`), libass draws the words
//! (`subtitles.rs`), and the window takes the pictures with `picture` when their time has come (ashlar-shell-host/film_view.rs).
//!
//! One thread reads and decodes the sound, and does what it is asked for. Films have one more for their pictures. The sound is
//! the clock for all of it: a film without any gets silence.

use crate::ffmpeg::{self, AGAIN, AUDIO, Decoder, END, Filter, Frame, Input, Packet, Stream, VIDEO, WORDS};
use crate::film::{Description, Plane};
use crate::sound_out::{Out, RATE, Ring};
use crate::subtitles::{Drawn, Subtitles};
use std::collections::VecDeque;
use std::ffi::{CString, c_int};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// So many seconds of a film are decoded before they are heard. The pictures are decoded in that time.
const FILM: (f64, f64) = (1.0, 1.5);
/// For songs more, so that the processor can rest in between
const SONG: (f64, f64) = (3.0, 6.0);
/// Pictures that wait for their time. Each is in the memory of the graphics chip, which has only a few places.
const PICTURES: usize = 4;
/// A film whose sound comes this much later in the file gets silence until then.
const MUCH: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// Now this one can be heard: the one that was asked for, or the next one.
    Loaded,
    Ended,
    Failed(String),
    /// What a station plays
    Says(String),
    /// The first picture after a start or a jump is there.
    Picture,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub name: String,
    pub chosen: bool,
}

/// What can be heard now
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub path: PathBuf,
    /// 0 when nobody knows, as for a station
    pub length: f64,
    /// Where they begin, and their names
    pub chapters: Vec<(f64, String)>,
    pub sounds: Vec<Track>,
    pub words: Vec<Track>,
    /// "flac", "s16" and 44100
    pub quality: (String, String, i32),
}

pub struct Picture {
    time: f64,
    pub size: (usize, usize),
    /// As wide and high as it has to look, before it is turned
    pub looks: (f64, f64),
    /// In degrees, clockwise
    pub turn: i32,
    /// Primaries, transfer, matrix and range (1 is full), as in ITU-T H.273
    pub colors: [u32; 4],
    pub points: Points,
}

pub enum Points {
    /// On the graphics chip: how bright, and the colors. Keep the frame for as long as it is shown.
    Chip { frame: Frame, planes: [Plane; 2], kind: [u8; 4] },
    /// In the memory, with GDK's number for the format, and where each plane begins and how long its rows are
    Memory { format: i32, planes: Vec<(usize, usize)>, bytes: Vec<u8> },
}

enum Ask {
    Load { address: PathBuf, start: f64, film: bool, album: bool, number: u64, quit: Arc<AtomicBool> },
    Next(Option<PathBuf>),
    Stop,
    Pause(bool),
    Seek(f64),
    Speed(f64),
    Watch(bool),
    Sound(usize),
    Words(Option<usize>),
    /// The graphics chip cannot read this film after all.
    WithoutChip(u64),
    End,
}

/// From this frame of the ring on, it is this time in the song.
#[derive(Clone, Copy, Debug)]
struct Mark {
    frame: u64,
    time: f64,
    speed: f64,
}

#[derive(Default)]
struct Pictures {
    /// Goes up with every jump. What was decoded for an older one is not wanted.
    turn: u64,
    list: VecDeque<Picture>,
    /// None of this turn was shown yet, so the first one is, whatever its time.
    fresh: bool,
    /// There will be no more.
    over: bool,
}

struct Shared {
    asks: Mutex<VecDeque<Ask>>,
    wake: Condvar,
    ring: Arc<Ring>,
    marks: Mutex<VecDeque<Mark>>,
    /// Where it jumps to, until it is there
    goal: Mutex<Option<f64>>,
    about: Mutex<About>,
    pictures: Mutex<Pictures>,
    room: Condvar,
    words: Mutex<Option<Subtitles>>,
    /// They were switched off or are others now, so those on the screen have to go.
    words_end: AtomicBool,
    /// It waits for the network.
    gathers: AtomicBool,
    plays: AtomicBool,
    /// Which `load` it is at, so that nobody hears from an older one
    number: AtomicU64,
    quit: Mutex<Arc<AtomicBool>>,
    tell: Box<dyn Fn(News, u64) + Send + Sync>,
}

/// A lock that a thread left behind when it ended badly can still be used.
fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|broken| broken.into_inner())
}

impl Shared {
    fn ask(&self, ask: Ask) {
        let mut asks = lock(&self.asks);
        // While a finger drags the slider, only the newest place counts.
        if matches!((asks.back(), &ask), (Some(Ask::Seek(_)), Ask::Seek(_))) {
            asks.pop_back();
        }
        asks.push_back(ask);
        self.wake.notify_all();
    }

    fn position(&self) -> f64 {
        if let Some(goal) = *lock(&self.goal) {
            return goal;
        }
        let now = self.ring.now();
        let marks = lock(&self.marks);
        let mark = marks.iter().rev().find(|mark| mark.frame <= now).or(marks.front());
        mark.map_or(0.0, |mark| mark.time + now.saturating_sub(mark.frame) as f64 / f64::from(RATE) * mark.speed)
    }
}

/// There is one, for as long as the program runs. It answers at once: everything else happens on other threads.
#[derive(Clone)]
pub struct Engine(Arc<Shared>);

impl Engine {
    /// `tell` is called on other threads, with the number that `load` gave. None when ffmpeg is missing or too new.
    ///
    /// Numbers must have a point here, whatever the language: call `setlocale(LC_NUMERIC, "C")` first.
    pub fn new(tell: impl Fn(News, u64) + Send + Sync + 'static) -> Option<Self> {
        ffmpeg::library()?;
        let out = Out::default();
        let shared = Arc::new(Shared {
            asks: Mutex::default(),
            wake: Condvar::new(),
            ring: out.ring.clone(),
            marks: Mutex::default(),
            goal: Mutex::default(),
            about: Mutex::default(),
            pictures: Mutex::default(),
            room: Condvar::new(),
            words: Mutex::default(),
            words_end: AtomicBool::new(false),
            gathers: AtomicBool::new(false),
            plays: AtomicBool::new(false),
            number: AtomicU64::new(0),
            quit: Mutex::default(),
            tell: Box::new(tell),
        });
        let worker = Worker::new(shared.clone(), out);
        std::thread::Builder::new().name("player".into()).spawn(move || worker.run()).ok()?;
        Some(Self(shared))
    }

    /// Nobody waits for what was asked for before.
    fn anew(&self) -> (u64, Arc<AtomicBool>) {
        let quit = Arc::new(AtomicBool::new(false));
        std::mem::replace(&mut *lock(&self.0.quit), quit.clone()).store(true, Relaxed);
        lock(&self.0.goal).take();
        (self.0.number.fetch_add(1, Relaxed) + 1, quit)
    }

    /// `album`: as loud as the album says, so that its songs keep their differences. Returns the number that the news will have.
    pub fn load(&self, address: &Path, start: f64, film: bool, album: bool) -> u64 {
        let (number, quit) = self.anew();
        *lock(&self.0.goal) = Some(start);
        self.0.plays.store(true, Relaxed);
        self.0.ask(Ask::Load { address: address.into(), start, film, album, number, quit });
        number
    }

    /// Whether news with this number are about what was asked for last
    pub fn is_at(&self, number: u64) -> bool {
        self.0.number.load(Relaxed) == number
    }

    /// What comes after this one, without a gap
    pub fn then(&self, next: Option<&Path>) {
        self.0.ask(Ask::Next(next.map(Path::to_path_buf)));
    }

    pub fn stop(&self) {
        self.anew();
        self.0.plays.store(false, Relaxed);
        self.0.ask(Ask::Stop);
    }

    pub fn pause(&self, pause: bool) {
        self.0.plays.store(!pause, Relaxed);
        self.0.ask(Ask::Pause(pause));
    }

    pub fn seek(&self, to: f64) {
        let length = self.length();
        if length > 0.0 {
            let to = to.clamp(0.0, length);
            *lock(&self.0.goal) = Some(to);
            self.0.ask(Ask::Seek(to));
        }
    }

    /// In seconds
    pub fn position(&self) -> f64 {
        self.0.position()
    }

    pub fn length(&self) -> f64 {
        lock(&self.0.about).length
    }

    pub fn about(&self) -> About {
        lock(&self.0.about).clone()
    }

    pub fn speed(&self) -> f64 {
        lock(&self.0.marks).back().map_or(1.0, |mark| mark.speed)
    }

    pub fn set_speed(&self, speed: f64) {
        self.0.ask(Ask::Speed(speed.clamp(0.5, 4.0)));
    }

    /// Whether anybody sees the film. Without that only its sound is decoded.
    pub fn watch(&self, watch: bool) {
        self.0.ask(Ask::Watch(watch));
    }

    /// Takes another one of `About::sounds`.
    pub fn choose_sound(&self, number: usize) {
        self.0.ask(Ask::Sound(number));
    }

    pub fn choose_words(&self, number: Option<usize>) {
        self.0.ask(Ask::Words(number));
    }

    pub fn is_waiting(&self) -> bool {
        self.0.gathers.load(Relaxed)
    }

    /// Whether there will be another picture soon
    pub fn moves(&self) -> bool {
        let pictures = lock(&self.0.pictures);
        self.0.plays.load(Relaxed) && !(pictures.over && pictures.list.is_empty()) || pictures.fresh && !pictures.list.is_empty()
    }

    /// The picture that has to be seen now. None when that is the one from before.
    pub fn picture(&self) -> Option<Picture> {
        let now = self.position() + 0.008; // It takes a moment until it is on the screen.
        let mut pictures = lock(&self.0.pictures);
        let due = pictures.list.iter().take_while(|picture| picture.time <= now).count();
        let take = if pictures.fresh { due.max(1) } else { due };
        let take = take.min(pictures.list.len());
        let newest = pictures.list.drain(..take).next_back();
        if newest.is_some() {
            pictures.fresh = false;
            self.0.room.notify_all();
        }
        newest
    }

    /// Call it when a picture from the graphics chip cannot be shown.
    pub fn without_chip(&self) {
        self.0.ask(Ask::WithoutChip(self.0.number.load(Relaxed)));
    }

    /// The subtitles of this moment, for a film of this size on the screen. None when they are the same as before.
    pub fn words(&self, size: (i32, i32)) -> Option<Vec<Drawn>> {
        let now = self.position();
        // It may be busy with reading them. Then they are seen in the next moment.
        let mut words = self.0.words.try_lock().ok()?;
        let end = self.0.words_end.swap(false, Relaxed);
        words.as_mut().and_then(|words| words.draw(now, size)).or(end.then(Vec::new))
    }

    pub fn end(&self) {
        self.anew();
        self.0.ask(Ask::End);
    }
}

// ---- One song, film or station

struct Sound {
    stream: Stream,
    decoder: Decoder,
    filter: Option<(Filter, (c_int, c_int))>,
}

/// A way to the thread with the pictures. It ends with this.
struct Reel {
    way: Arc<Way>,
}

#[derive(Default)]
struct Way {
    /// And how many bytes that is
    parts: Mutex<(VecDeque<Part>, usize)>,
    wake: Condvar,
}

enum Part {
    Packet(Packet),
    /// A jump to this time, with its turn
    From(u64, f64),
    /// That was all.
    Over,
    Quit,
}

impl Way {
    fn send(&self, part: Part) {
        let mut parts = lock(&self.parts);
        if matches!(part, Part::From(..) | Part::Quit) {
            *parts = (VecDeque::new(), 0);
        }
        if let Part::Packet(packet) = &part {
            parts.1 += packet.size();
        }
        parts.0.push_back(part);
        self.wake.notify_all();
    }

    fn next(&self) -> Part {
        let mut parts = lock(&self.parts);
        loop {
            if let Some(part) = parts.0.pop_front() {
                if let Part::Packet(packet) = &part {
                    parts.1 -= packet.size();
                }
                return part;
            }
            parts = self.wake.wait(parts).unwrap_or_else(|broken| broken.into_inner());
        }
    }
}

impl Drop for Reel {
    fn drop(&mut self) {
        self.way.send(Part::Quit);
    }
}

/// Where the words come from
#[derive(Clone, Debug, PartialEq)]
enum From {
    Inside(c_int),
    Beside(PathBuf),
}

struct Item {
    about: About,
    input: Input,
    quit: Arc<AtomicBool>,
    sound: Option<Sound>,
    reel: Option<Reel>,
    film: Option<Stream>,
    words: Option<(Stream, Decoder)>,
    sounds: Vec<c_int>,
    all_words: Vec<From>,
    /// How much louder or quieter its maker says it has to be
    gain: f32,
    is_web: bool,
    /// A station: without an end, and nobody can jump in it
    is_live: bool,
    /// Nothing was read yet.
    is_new: bool,
    /// Until this time the sound is decoded
    at: f64,
    /// Until this time there are pictures.
    ends: f64,
    /// It was started or has jumped, and what comes before this is not wanted.
    from: Option<f64>,
    /// Samples for which there was no room
    rest: Vec<f32>,
    /// It was read until its end.
    done: bool,
    wrong: u32,
    says: String,
}

fn is_web(path: &Path) -> bool {
    path.to_str().is_some_and(|path| path.contains("://"))
}

fn address(path: &Path) -> CString {
    // With a colon in its name, a file would be something else for ffmpeg.
    let before: &[u8] = if is_web(path) { b"" } else { b"file:" };
    CString::new([before, path.as_os_str().as_bytes()].concat()).unwrap_or_default()
}

/// Files with subtitles that are next to a film and begin with its name
fn words_beside(film: &Path) -> Vec<PathBuf> {
    let (Some(folder), Some(name)) = (film.parent(), film.file_stem()) else { return Vec::new() };
    let fits = |path: &PathBuf| {
        let kind = path.extension().unwrap_or_default().to_ascii_lowercase();
        ["srt", "ass", "ssa", "vtt"].iter().any(|one| kind == *one) && path.file_name().is_some_and(|one| one.as_bytes().starts_with(name.as_bytes()))
    };
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).filter(fits).collect();
    found.sort();
    found
}

/// How much louder it has to be, from what it says about itself ("-7.5 dB"). `peak` is its loudest sample.
fn gain(says: impl Fn(&str) -> Option<String>, album: bool) -> f32 {
    let number = |name: &str| says(name)?.trim().trim_end_matches(['d', 'B', 'b', 'D', ' ']).parse::<f32>().ok().filter(|number| number.is_finite());
    let of = |kind: &str| {
        // Opus has steps of 1/256, and wants it 5 dB quieter than all others do.
        let gain = number(&format!("REPLAYGAIN_{kind}_GAIN")).or_else(|| number(&format!("R128_{kind}_GAIN")).map(|steps| steps / 256.0 + 5.0))?;
        Some((gain, number(&format!("REPLAYGAIN_{kind}_PEAK")).filter(|peak| *peak > 0.0)))
    };
    let (first, second) = if album { ("ALBUM", "TRACK") } else { ("TRACK", "ALBUM") };
    let Some((gain, peak)) = of(first).or_else(|| of(second)) else { return 1.0 };
    let gain = 10f32.powf(gain.clamp(-40.0, 20.0) / 20.0);
    peak.map_or(gain, |peak| gain.min(1.0 / peak).max(gain.min(1.0)))
}

impl Item {
    fn open(path: &Path, film: bool, album: bool, quit: &Arc<AtomicBool>) -> Result<Self, String> {
        let is_web = is_web(path);
        // A station comes back by itself.
        const WEB: [(&str, &str); 5] =
            [("reconnect", "1"), ("reconnect_streamed", "1"), ("reconnect_on_network_error", "1"), ("reconnect_delay_max", "8"), ("rw_timeout", "15000000")];
        let input = Input::open(&address(path), quit, if is_web { &WEB } else { &[] })?;
        let of_kind = |kind| input.streams.iter().filter(move |stream| stream.kind == kind && !stream.is_cover);
        let open_sound = |stream: &Stream| Some(Sound { stream: stream.clone(), decoder: Decoder::open(stream, false, &[])?, filter: None });
        let best = input.best(AUDIO).map(|number| &input.streams[number as usize]);
        let sound = best.and_then(open_sound).or_else(|| of_kind(AUDIO).find_map(open_sound));
        let film = if film { input.best(VIDEO).map(|number| input.streams[number as usize].clone()) } else { None };
        if sound.is_none() && film.is_none() {
            return Err("there is nothing in it that can be played".into());
        }
        let name = |stream: &Stream, place: usize| {
            [&stream.title, &stream.language].into_iter().find(|name| !name.is_empty() && *name != "und").cloned().unwrap_or_else(|| (place + 1).to_string())
        };
        let heard = sound.as_ref().map(|sound| sound.stream.number);
        let sounds = of_kind(AUDIO).enumerate().map(|(place, stream)| Track { name: name(stream, place), chosen: Some(stream.number) == heard }).collect();
        let (mut words, mut all_words) = (Vec::new(), Vec::new());
        if film.is_some() {
            for (place, stream) in of_kind(WORDS).enumerate() {
                words.push(Track { name: name(stream, place), chosen: false });
                all_words.push(From::Inside(stream.number));
            }
            let before = path.file_stem().unwrap_or_default().len();
            for file in if is_web { Vec::new() } else { words_beside(path) } {
                let rest = file.file_stem().map(|name| String::from_utf8_lossy(&name.as_bytes()[before.min(name.len())..]).into_owned()).unwrap_or_default();
                let rest = rest.trim_matches(['.', ' ', '-', '_']);
                words.push(Track { name: if rest.is_empty() { "File next to it".into() } else { rest.into() }, chosen: false });
                all_words.push(From::Beside(file));
            }
        }
        let quality = sound.as_ref().map(|sound| (sound.stream.codec.clone(), sound.stream.samples.0.clone(), sound.stream.samples.1)).unwrap_or_default();
        let about = About { path: path.into(), length: input.length, chapters: input.chapters(), sounds, words, quality };
        let length = input.length;
        let gain = if film.is_some() || is_web { 1.0 } else { gain(|name| input.says(name, heard), album) };
        Ok(Self {
            about,
            sounds: of_kind(AUDIO).map(|stream| stream.number).collect(),
            input,
            quit: quit.clone(),
            sound,
            reel: None,
            film,
            words: None,
            all_words,
            gain,
            is_web,
            is_live: is_web && length <= 0.0,
            is_new: true,
            at: 0.0,
            ends: 0.0,
            from: None,
            rest: Vec::new(),
            done: false,
            wrong: 0,
            says: String::new(),
        })
    }

    /// Those next to the film, and else those that its maker wants to be seen
    fn first_words(&self) -> Option<usize> {
        let wanted = |from: &From| match from {
            From::Beside(_) => true,
            From::Inside(number) => self.input.streams[*number as usize].by_default,
        };
        let beside = self.all_words.iter().position(|from| matches!(from, From::Beside(_)));
        beside.or_else(|| self.all_words.iter().position(wanted))
    }

    /// Decodes this sound, or all that is left at the end.
    fn decode(&mut self, packet: Option<&Packet>, speed: f64, marks: &mut Vec<Mark>, written: u64) {
        let Some(sound) = &mut self.sound else { return };
        let mut sent = sound.decoder.send(packet);
        loop {
            let frame = match sound.decoder.receive() {
                Ok(frame) => frame,
                // It did not take the packet before, and has room now.
                Err(AGAIN) if sent == AGAIN => {
                    sent = sound.decoder.send(packet);
                    if sent == AGAIN { break } else { continue }
                }
                Err(_) => break,
            };
            let (rate, samples) = (frame.rate(), frame.samples());
            if rate <= 0 || samples == 0 {
                continue;
            }
            let lasts = samples as f64 / f64::from(rate);
            let time = frame.time().map_or(self.at, |time| time as f64 * sound.stream.unit - self.input.begins);
            if !self.is_live && self.from.is_some_and(|from| time + lasts <= from) {
                continue;
            }
            let here = written + self.rest.len() as u64 / 2;
            let first = self.from.take().is_some();
            let gap = time - self.at;
            if self.film.is_some() {
                if gap < -0.1 && !first {
                    continue; // There was silence already in its place.
                }
                if gap > 0.05 && gap < 30.0 {
                    self.rest.resize(self.rest.len() + (gap / speed * f64::from(RATE)) as usize * 2, 0.0);
                } else if first || gap.abs() >= 0.1 {
                    marks.push(Mark { frame: here, time, speed });
                }
            } else if first || gap.abs() > 0.1 && !self.is_live {
                marks.push(Mark { frame: here, time, speed });
            }
            self.at = time + lasts;
            let kind = (frame.format(), rate);
            if sound.filter.as_ref().is_none_or(|(_, before)| *before != kind) {
                sound.filter = Filter::for_sound(&frame, RATE, speed).map(|filter| (filter, kind));
            }
            let Some((filter, _)) = &mut sound.filter else { continue };
            filter.send(Some(&frame));
            self.rest.extend(std::iter::from_fn(|| filter.receive()).flat_map(|frame| frame.sound().to_vec()).map(|sample| louder(sample, self.gain)));
        }
        if packet.is_none()
            && let Some((mut filter, _)) = sound.filter.take()
        {
            filter.send(None);
            self.rest.extend(std::iter::from_fn(|| filter.receive()).flat_map(|frame| frame.sound().to_vec()).map(|sample| louder(sample, self.gain)));
        }
    }

    /// Keeps the words in this packet, if it has those that are wanted.
    fn read_words(&mut self, packet: &Packet, shared: &Shared) {
        if let Some((words, decoder)) = self.words.as_mut().filter(|(words, _)| words.number == packet.stream())
            && let Some(time) = packet.time()
            && let Some((lines, stays)) = decoder.words(packet)
        {
            let lasts = stays.or((packet.lasts() > 0).then(|| packet.lasts() as f64 * words.unit));
            if let Some(shown) = &mut *lock(&shared.words) {
                shown.add(time as f64 * words.unit - self.input.begins, lasts, lines);
            }
        }
    }

    /// What began shortly before this time may have to be seen still. Jump there afterwards.
    fn words_before(&mut self, to: f64, shared: &Shared) {
        const BEFORE: f64 = 10.0;
        let Some(unit) = self.words.as_ref().map(|(words, _)| words.unit) else { return };
        if self.is_web || to <= 0.0 || !self.input.seek((to - BEFORE).max(0.0)) {
            return;
        }
        let mut size = 0;
        while size < MUCH
            && let Ok(packet) = self.input.read()
        {
            size += packet.size();
            let number = packet.stream();
            let unit = self.input.streams.get(number as usize).map_or(unit, |stream| stream.unit);
            let time = packet.time().map_or(0.0, |time| time as f64 * unit - self.input.begins);
            // The pictures are stored a little before they are seen, and the slider may have moved on.
            if time > to + 1.0 || !lock(&shared.asks).is_empty() {
                break;
            }
            self.read_words(&packet, shared);
        }
    }

    /// Silence until this time, for a film
    fn quiet_until(&mut self, time: f64, speed: f64) {
        let lasts = (time - self.at).min(30.0);
        if lasts > 0.0 {
            self.rest.resize(self.rest.len() + (lasts / speed * f64::from(RATE)) as usize * 2, 0.0);
            self.at += lasts;
        }
    }
}

fn louder(sample: f32, gain: f32) -> f32 {
    if gain == 1.0 { sample } else { (sample * gain).clamp(-1.0, 1.0) }
}

// ---- The thread that reads

enum Event {
    Over,
    Begins(Box<About>),
    Failed(String),
    Says(String),
}

struct Worker {
    shared: Arc<Shared>,
    out: Out,
    item: Option<Item>,
    /// The one before, which can still be heard, while `item` is read already
    behind: Option<Item>,
    next: Option<PathBuf>,
    /// What happens when this frame is heard
    events: VecDeque<(u64, Event)>,
    number: u64,
    paused: bool,
    speed: f64,
    album: bool,
    watch: bool,
    chip: bool,
    /// It reads until there is enough, and then rests until there is little.
    fills: bool,
    /// The sound waits for the first picture, since then.
    holds: Option<Instant>,
}

impl Worker {
    fn new(shared: Arc<Shared>, out: Out) -> Self {
        Self {
            shared,
            out,
            item: None,
            behind: None,
            next: None,
            events: VecDeque::new(),
            number: 0,
            paused: true,
            speed: 1.0,
            album: true,
            watch: true,
            chip: true,
            fills: true,
            holds: None,
        }
    }

    fn run(mut self) {
        loop {
            loop {
                let ask = lock(&self.shared.asks).pop_front();
                match ask {
                    Some(Ask::End) => return self.out.end(),
                    Some(ask) => self.does(ask),
                    None => break,
                }
            }
            self.look();
            if let Some(wait) = self.feed() {
                let asks = lock(&self.shared.asks);
                if asks.is_empty() {
                    drop(self.shared.wake.wait_timeout(asks, wait));
                }
            }
        }
    }

    fn tell(&self, news: News) {
        (self.shared.tell)(news, self.number);
    }

    fn is_quit(&self) -> bool {
        self.shared.number.load(Relaxed) != self.number
    }

    fn does(&mut self, ask: Ask) {
        match ask {
            Ask::Load { address, start, film, album, number, quit } => {
                self.forget();
                (self.number, self.album, self.paused, self.speed, self.watch, self.chip) = (number, album, false, 1.0, true, true);
                self.mark_anew(start);
                if self.is_quit() {
                    return;
                }
                self.shared.gathers.store(is_web(&address), Relaxed);
                self.out.care();
                match Item::open(&address, film, album, &quit) {
                    Ok(item) => self.begin(item, start),
                    Err(_) if quit.load(Relaxed) => {}
                    Err(error) => {
                        self.shared.gathers.store(false, Relaxed);
                        self.tell(News::Failed(error));
                    }
                }
                // Only now, as it could be asked for another place in the meantime.
                self.arrived();
            }
            Ask::Stop => {
                self.forget();
                self.number = self.shared.number.load(Relaxed);
                self.paused = true;
                self.mark_anew(0.0);
            }
            Ask::Pause(pause) => self.paused = pause || self.item.is_none(),
            Ask::Next(next) => self.set_next(next),
            Ask::Seek(to) => {
                self.jump(to);
                self.arrived();
            }
            Ask::Speed(speed) => {
                let at = self.shared.position();
                self.speed = speed;
                self.jump(at);
            }
            Ask::Watch(watch) => {
                let at = self.shared.position();
                if watch != self.watch && self.item.as_ref().is_some_and(|item| item.film.is_some()) {
                    self.watch = watch;
                    if watch {
                        self.jump(at);
                    } else if let Some(item) = &mut self.item {
                        item.reel = None;
                        self.turn_page(true);
                    }
                }
            }
            Ask::Sound(number) => {
                let at = self.shared.position();
                let Some(item) = &mut self.item else { return };
                let Some(stream) = item.sounds.get(number).map(|stream| item.input.streams[*stream as usize].clone()) else { return };
                let Some(decoder) = Decoder::open(&stream, false, &[]) else { return };
                item.sound = Some(Sound { stream, decoder, filter: None });
                item.about.sounds.iter_mut().enumerate().for_each(|(place, track)| track.chosen = place == number);
                *lock(&self.shared.about) = item.about.clone();
                self.jump(at);
            }
            Ask::Words(number) => {
                let at = self.shared.position();
                self.show_words(number);
                // Its words of this moment may have been read long ago.
                if self.item.as_ref().is_some_and(|item| item.words.is_some()) {
                    self.jump(at);
                }
            }
            Ask::WithoutChip(number) => {
                if number == self.number && self.chip {
                    let at = self.shared.position();
                    self.chip = false;
                    if let Some(item) = &mut self.item {
                        item.reel = None;
                    }
                    self.jump(at);
                }
            }
            Ask::End => {}
        }
    }

    fn arrived(&self) {
        let asks = lock(&self.shared.asks);
        if !asks.iter().any(|ask| matches!(ask, Ask::Seek(_) | Ask::Load { .. })) {
            lock(&self.shared.goal).take();
        }
    }

    fn forget(&mut self) {
        (self.item, self.behind, self.next, self.holds) = (None, None, None, None);
        self.events.clear();
        self.shared.gathers.store(false, Relaxed);
        self.turn_page(true);
        lock(&self.shared.words).take();
        *lock(&self.shared.about) = About::default();
    }

    /// Nothing that waits is heard, and from now on it is this time.
    fn mark_anew(&mut self, time: f64) {
        self.out.ring.clear();
        *lock(&self.shared.marks) = [Mark { frame: self.out.ring.written(), time, speed: self.speed }].into();
    }

    /// Forgets the pictures. The next ones have the number that it returns.
    fn turn_page(&self, over: bool) -> u64 {
        let mut pictures = lock(&self.shared.pictures);
        *pictures = Pictures { turn: pictures.turn + 1, list: VecDeque::new(), fresh: true, over };
        self.shared.room.notify_all();
        pictures.turn
    }

    fn begin(&mut self, mut item: Item, start: f64) {
        item.from = Some(start);
        item.at = start;
        let film = item.film.is_some();
        let words = if film { item.first_words() } else { None };
        *lock(&self.shared.about) = item.about.clone();
        self.item = Some(item);
        if film {
            self.show_words(words);
        }
        self.tell(News::Loaded);
        if film || start > 0.0 { self.jump(start) } else { self.fills = true }
    }

    fn set_next(&mut self, next: Option<PathBuf>) {
        self.look();
        // The next one may be in the ring already.
        let over = self.events.iter().find(|(_, event)| matches!(event, Event::Over)).map(|(frame, _)| *frame);
        if let (Some(frame), Some(_)) = (over, &self.behind) {
            if self.item.as_ref().is_some_and(|item| Some(&item.about.path) == next.as_ref()) || !self.out.ring.take_back(frame) {
                return;
            }
            self.item = self.behind.take();
            lock(&self.shared.marks).retain(|mark| mark.frame < frame);
            self.events.truncate(0);
            self.events.push_back((frame, Event::Over));
        }
        self.next = next;
        if over.is_some() && self.item.as_ref().is_some_and(|item| item.done) {
            self.go_on();
        }
    }

    /// Reads the next one. It is heard right after this one.
    fn go_on(&mut self) {
        let Some(next) = self.next.take() else { return };
        let frame = self.out.ring.written();
        let quit = self.item.as_ref().map(|item| item.quit.clone()).unwrap_or_default();
        match Item::open(&next, false, self.album, &quit) {
            Ok(mut item) => {
                item.from = Some(0.0);
                lock(&self.shared.marks).push_back(Mark { frame, time: 0.0, speed: self.speed });
                self.events.push_back((frame, Event::Begins(Box::new(item.about.clone()))));
                self.behind = self.item.replace(item);
                self.fills = true;
            }
            Err(error) => self.events.push_back((frame, Event::Failed(error))),
        }
    }

    fn jump(&mut self, to: f64) {
        if let Some(behind) = self.behind.take() {
            // The one that can be heard is meant.
            self.next = self.item.replace(behind).map(|item| item.about.path);
        }
        let Some(item) = &mut self.item else { return };
        let (is_new, mut to) = (std::mem::take(&mut item.is_new), to);
        if item.is_live && !is_new {
            return;
        }
        if let Some((_, decoder)) = &mut item.words {
            decoder.forget();
            if let Some(words) = &mut *lock(&self.shared.words) {
                words.forget();
            }
            item.words_before(to, &self.shared);
            // They come again with the film, and would be there twice.
            if let Some((_, decoder)) = &mut item.words {
                decoder.forget();
            }
        }
        if !(is_new && to <= 0.0) && !item.input.seek(to) {
            if !is_new {
                return;
            }
            to = 0.0;
        }
        if let Some(sound) = &mut item.sound {
            sound.decoder.forget();
            sound.filter = None;
        }
        (item.at, item.ends, item.from, item.done, item.wrong) = (to, to, Some(to), false, 0);
        item.rest.clear();
        self.events.clear();
        self.fills = true;
        self.mark_anew(to);
        let turn = self.turn_page(!self.watch);
        let Some(item) = &mut self.item else { return };
        if let Some(stream) = item.film.as_ref().filter(|_| self.watch) {
            if item.reel.is_none() {
                item.reel = Reel::new(stream, self.chip, item.input.begins, &self.shared, self.number).or_else(|| {
                    self.chip = false;
                    Reel::new(stream, false, item.input.begins, &self.shared, self.number)
                });
            }
            self.holds = item.reel.as_ref().map(|reel| {
                reel.way.send(Part::From(turn, to));
                Instant::now()
            });
        }
    }

    fn show_words(&mut self, number: Option<usize>) {
        let Some(item) = &mut self.item else { return };
        item.words = None;
        lock(&self.shared.words).take();
        let chosen = number.and_then(|number| item.all_words.get(number).cloned());
        let film = item.film.as_ref().map_or((0, 0), |film| film.size);
        let shown = match &chosen {
            Some(From::Inside(number)) => {
                let stream = item.input.streams[*number as usize].clone();
                Decoder::open(&stream, false, &[]).map(|decoder| {
                    let size = if stream.size.0 > 0 && stream.size.1 > 0 { stream.size } else { film };
                    let words = Subtitles::new(&decoder.style(), &item.input.fonts(), size);
                    item.words = Some((stream, decoder));
                    words
                })
            }
            Some(From::Beside(file)) => read_words(file, film, &item.quit),
            None => None,
        };
        let works = shown.is_some();
        self.shared.words_end.store(true, Relaxed);
        *lock(&self.shared.words) = shown;
        item.about.words.iter_mut().enumerate().for_each(|(place, track)| track.chosen = works && Some(place) == number);
        *lock(&self.shared.about) = item.about.clone();
    }

    /// What has happened in the meantime
    fn look(&mut self) {
        self.out.care();
        let now = self.out.ring.now();
        while self.events.front().is_some_and(|(frame, _)| *frame <= now) {
            match self.events.pop_front() {
                Some((_, Event::Over)) => {
                    if self.behind.take().is_none() && self.events.is_empty() {
                        self.item = None;
                    }
                    self.tell(News::Ended);
                }
                Some((_, Event::Begins(about))) => {
                    *lock(&self.shared.about) = *about;
                    self.tell(News::Loaded);
                }
                Some((_, Event::Failed(error))) => {
                    self.item = None;
                    self.tell(News::Failed(error));
                }
                Some((_, Event::Says(title))) => self.tell(News::Says(title)),
                None => {}
            }
        }
        {
            let mut marks = lock(&self.shared.marks);
            while marks.get(1).is_some_and(|mark| mark.frame <= now) {
                marks.pop_front();
            }
        }
        if let Some(since) = self.holds {
            let pictures = lock(&self.shared.pictures);
            if !pictures.fresh || !pictures.list.is_empty() || pictures.over || since.elapsed() > Duration::from_secs(4) {
                drop(pictures);
                self.holds = None;
            }
        }
        // When the network was too slow, it waits until there is enough for a while.
        let waits = self.out.ring.waits() as f64 / f64::from(RATE);
        let gathers = match &self.item {
            Some(item) if item.is_web && !item.done => waits < 0.01 || self.shared.gathers.load(Relaxed) && waits < 1.5,
            _ => false,
        };
        self.shared.gathers.store(gathers, Relaxed);
        let plays = !self.paused && !gathers && self.holds.is_none() && (self.item.is_some() || waits > 0.0);
        self.out.play(plays);
    }

    /// Reads a little. Returns how long there is nothing to do, if so.
    fn feed(&mut self) -> Option<Duration> {
        const LONG: Duration = Duration::from_secs(3600);
        let asleep = if self.out.is_asleep() { LONG } else { Duration::from_millis(1100) };
        let Some(item) = &mut self.item else { return Some(asleep) };
        let ring = &self.out.ring;
        if !item.rest.is_empty() {
            let went = ring.put(&item.rest);
            item.rest.drain(..went);
        }
        let ended = self.events.iter().any(|(_, event)| matches!(event, Event::Over));
        if item.done && ended && item.rest.is_empty() && self.behind.is_none() && self.next.is_some() {
            self.go_on();
            return None;
        }
        let waits = ring.waits() as f64 / f64::from(RATE);
        let (little, enough) = if item.film.is_some() { FILM } else { SONG };
        if waits < little {
            self.fills = true;
        } else if waits >= enough {
            self.fills = false;
        }
        if !self.fills || item.done || !item.rest.is_empty() {
            if self.holds.is_some() {
                return Some(Duration::from_millis(5));
            }
            if self.paused {
                return Some(asleep);
            }
            let now = ring.now();
            let event = self.events.front().map(|(frame, _)| frame.saturating_sub(now) as f64 / f64::from(RATE));
            let low = if item.done && item.rest.is_empty() { 1.0 } else { waits - little };
            return Some(Duration::from_secs_f64(event.unwrap_or(1.0).min(low).clamp(0.005, 1.0)));
        }
        item.is_new = false;
        let packet = match item.input.read() {
            Ok(packet) => packet,
            Err(AGAIN) => return Some(Duration::from_millis(10)),
            Err(_) if item.quit.load(Relaxed) => return Some(Duration::from_millis(50)),
            // A part of it is broken.
            Err(wrong) if wrong != END && !item.is_web && item.wrong < 50 => {
                item.wrong += 1;
                return None;
            }
            Err(wrong) => return self.read_all(wrong),
        };
        let (stream, film) = (packet.stream(), item.film.as_ref().map(|film| film.number));
        if item.sound.as_ref().is_some_and(|sound| sound.stream.number == stream) {
            let mut marks = Vec::new();
            item.decode(Some(&packet), self.speed, &mut marks, ring.written());
            lock(&self.shared.marks).extend(marks);
            if item.is_web {
                let title = title_of(item);
                if title != item.says {
                    item.says = title.clone();
                    self.events.push_back((ring.written(), Event::Says(title)));
                }
            }
        } else if Some(stream) == film
            && let Some(about) = &item.film
        {
            let ends = packet.time().map(|time| (time + packet.lasts()) as f64 * about.unit - item.input.begins);
            let much = item.reel.as_ref().is_some_and(|reel| lock(&reel.way.parts).1 > MUCH);
            if let Some(reel) = &item.reel {
                reel.way.send(Part::Packet(packet));
            }
            if let Some(ends) = ends {
                item.ends = item.ends.max(ends);
                // A sound that begins later or ends sooner than the film gets silence.
                let behind = if item.sound.is_none() || much { 0.0 } else { 5.0 };
                item.from.take_if(|_| item.sound.is_none());
                item.quiet_until(ends - behind, self.speed);
            }
        } else {
            item.read_words(&packet, &self.shared);
        }
        None
    }

    /// It was read until its end.
    fn read_all(&mut self, wrong: c_int) -> Option<Duration> {
        let item = self.item.as_mut()?;
        let mut marks = Vec::new();
        item.decode(None, self.speed, &mut marks, self.out.ring.written());
        lock(&self.shared.marks).extend(marks);
        item.done = true;
        if item.reel.is_some() {
            item.quiet_until(item.ends, self.speed); // The film goes on without sound.
        }
        if item.is_live {
            // A station never ends by itself.
            self.events.push_back((self.out.ring.written(), Event::Failed(ffmpeg::error(wrong))));
            return None;
        }
        if let Some(reel) = &item.reel {
            reel.way.send(Part::Over);
        }
        let went = self.out.ring.put(&item.rest);
        item.rest.drain(..went);
        // What had no room yet comes before the end.
        let frame = self.out.ring.written() + item.rest.len() as u64 / 2;
        self.events.push_back((frame, Event::Over));
        None
    }
}

fn title_of(item: &Item) -> String {
    let stream = item.sound.as_ref().map(|sound| sound.stream.number);
    item.input.says("StreamTitle", stream).or_else(|| {
        let title = item.input.says("title", stream)?;
        Some(item.input.says("artist", stream).map_or(title.clone(), |artist| format!("{artist} - {title}")))
    }).unwrap_or_default()
}

/// Reads a whole file with subtitles.
fn read_words(file: &Path, film: (i32, i32), quit: &Arc<AtomicBool>) -> Option<Subtitles> {
    let mut input = Input::open(&address(file), quit, &[]).ok()?;
    let stream = input.best(WORDS).map(|number| input.streams[number as usize].clone())?;
    // Old ones are not in UTF-8, which would be refused.
    let old = std::fs::read(file).is_ok_and(|text| !text.starts_with(&[0xff, 0xfe]) && !text.starts_with(&[0xfe, 0xff]) && std::str::from_utf8(&text).is_err());
    let mut decoder = Decoder::open(&stream, false, if old { &[("sub_charenc", "CP1252")] } else { &[] })?;
    let mut words = Subtitles::new(&decoder.style(), &[], film);
    while let Ok(packet) = input.read() {
        if let (Some(time), Some((lines, stays))) = (packet.time(), decoder.words(&packet)) {
            words.add(time as f64 * stream.unit, stays.or(Some(packet.lasts() as f64 * stream.unit)), lines);
        }
    }
    Some(words)
}

// ---- The thread with the pictures

impl Reel {
    fn new(stream: &Stream, chip: bool, begins: f64, shared: &Arc<Shared>, number: u64) -> Option<Self> {
        let decoder = Decoder::open(stream, chip, &[])?;
        let way = Arc::new(Way::default());
        let pictures = Projector { way: way.clone(), decoder, unit: stream.unit, begins, turned: stream.turn, shared: shared.clone(), number, filter: None, fewer_bits: None, turn: 0, from: 0.0, last: None, hurries: false, made: Instant::now() };
        std::thread::Builder::new().name("player-film".into()).spawn(move || pictures.run()).ok()?;
        Some(Self { way })
    }
}

struct Projector {
    way: Arc<Way>,
    decoder: Decoder,
    unit: f64,
    begins: f64,
    turned: i32,
    shared: Arc<Shared>,
    number: u64,
    /// For formats that GTK does not know, and the one it is for
    filter: Option<(Filter, c_int)>,
    /// From 10 bits to 8 on the graphics chip, and the size it is for. None in it when the chip cannot do that.
    fewer_bits: Option<(Option<Filter>, (usize, usize))>,
    turn: u64,
    from: f64,
    /// The newest one before `from`. It is shown when there is none after it.
    last: Option<(Frame, f64)>,
    hurries: bool,
    made: Instant,
}

impl Projector {
    fn run(mut self) {
        let (mut seen, mut wrong) = (false, 0);
        loop {
            let packet = match self.way.next() {
                Part::Quit => return,
                Part::From(turn, from) => {
                    (self.turn, self.from, self.last) = (turn, from, None);
                    self.decoder.forget();
                    self.hurry(false);
                    continue;
                }
                Part::Packet(packet) => Some(packet),
                Part::Over => None,
            };
            if lock(&self.shared.pictures).turn != self.turn {
                continue; // It has jumped since.
            }
            let mut sent = self.decoder.send(packet.as_ref());
            loop {
                match self.decoder.receive() {
                    Ok(frame) => {
                        if self.decoder.on_chip && !seen && frame.format() != ffmpeg::picture_format(c"vaapi") {
                            return self.shared.ask(Ask::WithoutChip(self.number));
                        }
                        (seen, wrong) = (true, 0);
                        self.take(frame);
                    }
                    Err(AGAIN) if sent == AGAIN => {
                        sent = self.decoder.send(packet.as_ref());
                        if sent == AGAIN {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            if sent < 0 && sent != AGAIN && packet.is_some() {
                wrong += 1;
                if self.decoder.on_chip && !seen && wrong > 3 {
                    return self.shared.ask(Ask::WithoutChip(self.number));
                }
            }
            if packet.is_none() {
                if let Some((frame, time)) = self.last.take() {
                    self.show(frame, time);
                }
                let mut pictures = lock(&self.shared.pictures);
                if pictures.turn == self.turn {
                    pictures.over = true;
                }
            }
        }
    }

    fn hurry(&mut self, hurry: bool) {
        if hurry != self.hurries {
            self.hurries = hurry;
            self.decoder.hurry(hurry);
        }
    }

    fn take(&mut self, frame: Frame) {
        let time = frame.time().map_or(self.from, |time| time as f64 * self.unit - self.begins);
        if time < self.from - 0.001 {
            self.last = Some((frame, time));
            return;
        }
        self.last = None;
        // The sound does not wait. Whoever is behind leaves pictures out, but never all of them.
        let late = self.shared.position() - time;
        let begins = lock(&self.shared.pictures).fresh;
        self.hurry(!begins && late > if self.hurries { 0.0 } else { 0.3 });
        if begins || late < 0.1 || self.made.elapsed() > Duration::from_millis(200) {
            self.show(frame, time);
        }
    }

    fn show(&mut self, frame: Frame, time: f64) {
        let Some(picture) = self.picture(frame, time) else { return };
        self.made = Instant::now();
        let mut pictures = lock(&self.shared.pictures);
        while pictures.turn == self.turn && pictures.list.len() >= PICTURES {
            pictures = self.shared.room.wait(pictures).unwrap_or_else(|broken| broken.into_inner());
        }
        if pictures.turn == self.turn {
            pictures.list.push_back(picture);
            let first = pictures.fresh && pictures.list.len() == 1;
            drop(pictures);
            if first {
                (self.shared.tell)(News::Picture, self.number);
                self.shared.wake.notify_all();
            }
        }
    }

    fn picture(&mut self, frame: Frame, time: f64) -> Option<Picture> {
        let size = frame.size();
        let (shape, colors) = (frame.shape(), colors(frame.colors(), size.1));
        let points = if frame.format() == ffmpeg::picture_format(c"vaapi") {
            self.from_chip(&frame).or_else(|| self.in_memory(&frame.to_memory()?))
        } else {
            self.in_memory(&frame)
        }?;
        Some(Picture { time, size, looks: (size.0 as f64 * shape, size.1 as f64), turn: self.turned, colors, points })
    }

    fn from_chip(&mut self, frame: &Frame) -> Option<Points> {
        let points = on_chip(frame)?;
        if !matches!(points, Points::Chip { kind, .. } if kind == *b"P010") {
            return Some(points);
        }
        // The Vulkan drivers of Intel's older chips cannot read 10 bits, and GTK would copy every picture.
        if self.fewer_bits.as_ref().is_none_or(|(_, size)| *size != frame.size()) {
            self.fewer_bits = Some((Filter::for_chip(frame), frame.size()));
        }
        let fewer = self.fewer_bits.as_mut().and_then(|(filter, _)| {
            let filter = filter.as_mut()?;
            filter.send(Some(frame));
            on_chip(&filter.receive()?)
        });
        Some(fewer.unwrap_or(points))
    }

    fn in_memory(&mut self, frame: &Frame) -> Option<Points> {
        if let Some(points) = as_it_is(frame) {
            return Some(points);
        }
        // GTK has no name for it.
        if self.filter.as_ref().is_none_or(|(_, before)| *before != frame.format()) {
            let name = ffmpeg::name_of_format(frame.format());
            let like = if name.contains("rgb") || name.contains("bgr") || name.contains("pal") || name.starts_with("gray") { "yuv444p" } else { "yuv420p" };
            self.filter = Filter::for_pictures(frame, like).map(|filter| (filter, frame.format()));
        }
        let (filter, _) = self.filter.as_mut()?;
        filter.send(Some(frame));
        as_it_is(&filter.receive()?)
    }
}

/// Primaries, transfer, matrix and range. When a film does not say it, its size tells: small ones are from the time of DVDs.
fn colors([range, primaries, transfer, matrix]: [c_int; 4], height: usize) -> [u32; 4] {
    let usual = if height >= 720 { 1 } else if height == 576 { 5 } else { 6 };
    let or_usual = |number: c_int| if number > 0 && number != 2 { number as u32 } else { usual };
    // GTK takes the curves of cameras for what they are, which makes films too bright. They are meant for a screen like this one.
    const SCREEN: u32 = 13;
    let transfer = match or_usual(transfer) {
        1 | 5 | 6 | 14 | 15 => SCREEN,
        other => other,
    };
    [or_usual(primaries), transfer, if matrix == 0 { 0 } else { or_usual(matrix) }, u32::from(range == 2)]
}

fn on_chip(frame: &Frame) -> Option<Points> {
    let files = frame.as_files(ffmpeg::picture_format(c"drm_prime"))?;
    // SAFETY: a mapped frame begins with a pointer to its description, which is there until it is freed.
    let about = unsafe { ffmpeg::at::<*const Description>(files.0, 0).as_ref() }?;
    let layers = about.layers.get(..about.layer_count.max(0) as usize)?;
    let kind = match layers {
        [bright, color] => match [bright.format, color.format].map(u32::to_le_bytes) {
            [[b'R', b'8', ..], [b'G', b'R', b'8', b'8']] => *b"NV12",
            [[b'R', b'1', b'6', _], [b'G', b'R', b'3', b'2']] => *b"P010",
            _ => return None,
        },
        _ => return None,
    };
    if layers.iter().any(|layer| layer.plane_count != 1 || !(0..4).contains(&layer.planes[0].object)) {
        return None;
    }
    let planes = [0, 1].map(|at| {
        let place = &about.layers[at].planes[0];
        let memory = &about.objects[place.object as usize];
        Plane { file: memory.file, offset: place.offset as u32, pitch: place.pitch as u32, modifier: memory.modifier }
    });
    Some(Points::Chip { frame: files, planes, kind })
}

/// Copies the planes one after the other, in the formats that GDK knows as well.
fn as_it_is(frame: &Frame) -> Option<Points> {
    let (width, height) = frame.size();
    let half = |size: usize| size.div_ceil(2);
    let (w2, h2) = (half(width), half(height));
    // GDK's number, and the bytes of a row and the rows of each plane
    let (format, planes) = match ffmpeg::name_of_format(frame.format()).as_str() {
        "yuv420p" | "yuvj420p" => (46, vec![(width, height), (w2, h2), (w2, h2)]),
        "yuv422p" | "yuvj422p" => (48, vec![(width, height), (w2, height), (w2, height)]),
        "yuv444p" | "yuvj444p" => (50, vec![(width, height); 3]),
        "yuv420p10le" => (56, vec![(width * 2, height), (w2 * 2, h2), (w2 * 2, h2)]),
        "yuv422p10le" => (57, vec![(width * 2, height), (w2 * 2, height), (w2 * 2, height)]),
        "yuv444p10le" => (58, vec![(width * 2, height); 3]),
        "nv12" => (33, vec![(width, height), (w2 * 2, h2)]),
        "p010le" => (39, vec![(width * 2, height), (w2 * 4, h2)]),
        _ => return None,
    };
    let (mut places, mut bytes) = (Vec::new(), Vec::with_capacity(planes.iter().map(|(row, rows)| (row + 15) * rows).sum()));
    for (number, (row, rows)) in planes.into_iter().enumerate() {
        let (data, line) = frame.plane(number);
        if data.is_null() {
            return None;
        }
        let stride = row.next_multiple_of(16);
        places.push((bytes.len(), stride));
        for y in 0..rows as isize {
            // SAFETY: every plane has this many rows, which are `line` bytes apart.
            bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(data.offset(y * line), row) });
            bytes.resize(bytes.len() + stride - row, 0);
        }
    }
    Some(Points::Memory { format, planes: places, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::mpsc::{Receiver, channel};

    /// A player without sound, and a folder for files that ffmpeg makes. None where there is no ffmpeg, as on GitHub.
    struct Try {
        engine: Engine,
        news: Mutex<Receiver<(News, u64)>>,
        folder: PathBuf,
    }

    impl Try {
        fn new(name: &str) -> Option<Self> {
            // SAFETY: every test sets the same.
            unsafe { std::env::set_var("ASHLAR_PLAYER_SOUND", "null") };
            let folder = std::env::temp_dir().join(format!("ashlar-engine-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let (send, news) = channel();
            let send = Mutex::new(send);
            let engine = Engine::new(move |news, number| drop(lock(&send).send((news, number))))?;
            Command::new("ffmpeg").arg("-version").output().ok()?;
            Some(Self { engine, news: Mutex::new(news), folder })
        }

        fn make(&self, name: &str, words: &str) -> PathBuf {
            let file = self.folder.join(name);
            let made = Command::new("ffmpeg").args(["-v", "error", "-y"]).args(words.split(' ')).arg(&file).output().unwrap();
            assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
            file
        }

        fn hears(&self) -> News {
            loop {
                match lock(&self.news).recv_timeout(Duration::from_secs(20)).expect("it says nothing").0 {
                    News::Picture => {}
                    news => return news,
                }
            }
        }

        fn wait(&self, what: &str, is: impl Fn(&Engine) -> bool) {
            let begin = Instant::now();
            while !is(&self.engine) {
                assert!(begin.elapsed() < Duration::from_secs(20), "it never happened: {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn heard(&self) -> Vec<f32> {
            std::mem::take(&mut *self.engine.0.ring.tap.lock().unwrap())
        }
    }

    impl Drop for Try {
        fn drop(&mut self) {
            self.engine.end();
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    const TONE: &str = "-f lavfi -i sine=frequency=441:sample_rate=44100";

    #[test]
    fn two_halves_of_a_song_have_no_gap_between_them() {
        let Some(one) = Try::new("gap") else { return };
        // The tone goes on in the second file where it stopped in the first one.
        let first = one.make("1.flac", &format!("{TONE} -af atrim=0:1,asetpts=PTS-STARTPTS"));
        let second = one.make("2.flac", &format!("{TONE} -af atrim=1:2,asetpts=PTS-STARTPTS"));
        one.engine.load(&first, 0.0, false, true);
        one.engine.then(Some(&second));
        assert_eq!(one.hears(), News::Loaded);
        assert_eq!(one.engine.about().quality, ("flac".into(), "s16".into(), 44100));
        assert!((one.engine.length() - 1.0).abs() < 0.01);
        assert_eq!((one.hears(), one.hears()), (News::Ended, News::Loaded));
        assert_eq!(one.engine.about().path, second);
        assert!(one.engine.position() < 0.2, "{}", one.engine.position());
        assert_eq!(one.hears(), News::Ended);
        let heard = one.heard();
        assert!((heard.len() as i64 - 48_000 * 4).abs() < 400, "{}", heard.len());
        // Without the start and the end, which fade: a tone of 441 Hz never goes further than this from one sample to the next.
        let left: Vec<f32> = heard.iter().step_by(2).copied().collect();
        let most = left[2000..left.len() - 2000].windows(2).map(|two| (two[1] - two[0]).abs()).fold(0.0, f32::max);
        let usual = left[2000..20_000].windows(2).map(|two| (two[1] - two[0]).abs()).fold(0.0, f32::max);
        assert!(most < usual * 1.6, "{most} instead of {usual}");
    }

    #[test]
    fn the_next_song_can_change_when_it_waits_already() {
        let Some(one) = Try::new("next") else { return };
        let [first, second, third] = ["1.ogg", "2.ogg", "3.ogg"].map(|name| one.make(name, &format!("{TONE} -t 1.5")));
        one.engine.load(&first, 0.0, false, true);
        one.engine.then(Some(&second));
        assert_eq!(one.hears(), News::Loaded);
        one.wait("plays", |engine| engine.position() > 0.3);
        one.engine.then(Some(&third));
        assert_eq!((one.hears(), one.hears()), (News::Ended, News::Loaded));
        assert_eq!(one.engine.about().path, third);
        // Back in the one that can be heard, although the next one is read
        one.engine.then(Some(&second));
        std::thread::sleep(Duration::from_millis(200));
        one.engine.seek(1.0);
        one.wait("jumps", |engine| (1.0..1.4).contains(&engine.position()) && lock(&engine.0.goal).is_none());
        assert_eq!(one.engine.about().path, third);
        assert_eq!((one.hears(), one.hears()), (News::Ended, News::Loaded));
        assert_eq!(one.engine.about().path, second);
        one.engine.then(None);
        assert_eq!(one.hears(), News::Ended);
    }

    #[test]
    fn it_jumps_stops_and_goes_faster() {
        let Some(one) = Try::new("jump") else { return };
        let song = one.make("song.mp3", &format!("{TONE} -t 30"));
        one.engine.load(&song, 12.0, false, true);
        assert_eq!(one.hears(), News::Loaded);
        one.wait("plays", |engine| engine.position() > 12.2);
        one.engine.pause(true);
        std::thread::sleep(Duration::from_millis(100));
        let at = one.engine.position();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(one.engine.position(), at);
        one.engine.seek(20.0);
        assert_eq!(one.engine.position(), 20.0, "the slider does not jump back");
        one.wait("jumps", |engine| lock(&engine.0.goal).is_none());
        assert!((one.engine.position() - 20.0).abs() < 0.1, "{}", one.engine.position());
        one.engine.set_speed(2.0);
        one.engine.pause(false);
        one.wait("is fast", |engine| engine.position() > 20.1);
        let (at, since) = (one.engine.position(), Instant::now());
        std::thread::sleep(Duration::from_millis(1000));
        let speed = (one.engine.position() - at) / since.elapsed().as_secs_f64();
        assert!((1.85..2.15).contains(&speed), "{speed}");
        one.engine.seek(29.8);
        assert_eq!(one.hears(), News::Ended);
        let missing = one.engine.load(&one.folder.join("none.mp3"), 0.0, false, true);
        assert!(matches!(one.hears(), News::Failed(_)));
        assert_eq!(missing, 2);
    }

    #[test]
    fn a_film_has_its_pictures_in_time_and_its_words() {
        let Some(one) = Try::new("film") else { return };
        // Every second is twice as bright as the one before, and the sound begins later and ends sooner.
        std::fs::write(one.folder.join("film.en.srt"), "1\n00:00:01,000 --> 00:00:02,000\nHello\n\n2\n00:00:03,000 --> 00:00:04,000\nAgain\n").unwrap();
        let film = one.make("film.mkv", "-f lavfi -i nullsrc=size=320x240:rate=25:duration=5,format=yuv420p,geq=lum='16+40*floor(T)':cb=128:cr=128 -itsoffset 1 -f lavfi -i sine=duration=2 -c:v mpeg4 -q:v 2 -g 50 -c:a flac");
        one.engine.load(&film, 0.0, true, true);
        assert_eq!(one.hears(), News::Loaded);
        let about = one.engine.about();
        assert!((about.length - 5.0).abs() < 0.1);
        assert_eq!(about.words, [Track { name: "en".into(), chosen: true }]);
        let (mut pictures, mut off, mut seen) = (0, 0.0f64, Vec::new());
        let begin = Instant::now();
        while lock(&one.news).try_recv().is_ok_and(|(news, _)| news == News::Picture) || one.engine.0.events_left() {
            if let Some(picture) = one.engine.picture() {
                let now = one.engine.position();
                let Points::Memory { bytes, format: 46, .. } = &picture.points else { panic!("another format") };
                assert!((f64::from(bytes[bytes.len() / 3]) - (16.0 + 40.0 * (picture.time + 0.001).floor())).abs() < 4.0, "{} at {}", bytes[0], picture.time);
                if pictures > 0 {
                    off = off.max((picture.time - now).abs());
                }
                pictures += 1;
            }
            if let Some(words) = one.engine.words((640, 480)) {
                seen.push((one.engine.position(), words.len()));
            }
            assert!(begin.elapsed() < Duration::from_secs(15));
            std::thread::sleep(Duration::from_millis(4));
        }
        assert!(pictures > 110 && off < 0.08, "{pictures} pictures, {off} s off");
        let shown: Vec<(i32, usize)> = seen.iter().map(|(at, count)| ((at * 10.0).round() as i32, *count)).filter(|(at, _)| *at > 0).collect();
        assert_eq!(shown, [(10, 1), (20, 0), (30, 1), (40, 0)], "{seen:?}");
    }

    impl Shared {
        fn events_left(&self) -> bool {
            let marks = lock(&self.marks);
            marks.front().is_none_or(|mark| mark.time + (self.ring.now().saturating_sub(mark.frame)) as f64 / f64::from(RATE) < 4.9)
        }
    }

    #[test]
    fn a_jump_in_a_film_shows_the_right_picture_also_in_a_pause() {
        let Some(one) = Try::new("seek") else { return };
        let film = one.make("film.mp4", "-f lavfi -i nullsrc=size=320x240:rate=25:duration=6,format=yuv420p,geq=lum='16+35*floor(T)':cb=128:cr=128 -f lavfi -i sine=duration=6 -c:v mpeg4 -q:v 2 -g 300 -c:a aac");
        one.engine.load(&film, 0.0, true, true);
        one.wait("first picture", |engine| engine.picture().is_some());
        one.engine.pause(true);
        for to in [4.5, 1.5, 3.5] {
            one.engine.seek(to);
            let found = Mutex::new(None);
            one.wait("picture", |engine| {
                *lock(&found) = if lock(&engine.0.goal).is_none() { engine.picture() } else { None };
                lock(&found).is_some()
            });
            let picture = lock(&found).take().unwrap();
            assert!((picture.time - to).abs() < 0.05, "{} instead of {to}", picture.time);
            let Points::Memory { bytes, .. } = &picture.points else { panic!() };
            assert!((f64::from(bytes[5000]) - (16.0 + 35.0 * to.floor())).abs() < 4.0);
        }
        // Nobody looks, and then somebody does again.
        one.engine.pause(false);
        one.engine.watch(false);
        one.wait("goes on", |engine| engine.position() > 4.2);
        one.engine.watch(true);
        one.wait("is back", |engine| engine.picture().is_some_and(|picture| picture.time > 4.1));
    }

    #[test]
    fn the_sound_and_the_words_inside_of_a_film_can_be_chosen() {
        let Some(one) = Try::new("tracks") else { return };
        let words = one.folder.join("words.srt");
        std::fs::write(&words, "1\n00:00:00,100 --> 00:00:05,000\nHello\n").unwrap();
        let sounds = "-f lavfi -i sine=300:duration=6 -f lavfi -i sine=900:duration=6";
        let film = one.make(
            "film.mkv",
            &format!("-f lavfi -i testsrc=size=320x240:duration=6 {sounds} -i {} -map 0 -map 1 -map 2 -map 3 -c:v mpeg4 -c:a flac -c:s ass -metadata:s:a:0 language=eng -metadata:s:a:1 language=deu", words.display()),
        );
        one.engine.load(&film, 0.0, true, true);
        assert_eq!(one.hears(), News::Loaded);
        let chosen = |tracks: &[Track]| tracks.iter().map(|track| (track.name.clone(), track.chosen)).collect::<Vec<_>>();
        assert_eq!(chosen(&one.engine.about().sounds), [("eng".into(), true), ("deu".into(), false)]);
        // How often the newest samples go up through zero in a second
        let tone = || {
            one.heard();
            std::thread::sleep(Duration::from_millis(600));
            let heard = one.heard();
            let left: Vec<f32> = heard.iter().step_by(2).copied().skip(heard.len() / 4).collect();
            left.windows(2).filter(|two| two[0] < 0.0 && two[1] >= 0.0).count() * 48_000 / left.len().max(1)
        };
        one.wait("plays", |engine| engine.picture().is_some() && engine.position() > 0.2);
        assert!((280..320).contains(&tone()));
        one.engine.choose_sound(1);
        one.wait("takes it", |engine| engine.about().sounds[1].chosen);
        assert!((860..940).contains(&tone()));
        one.engine.choose_words(None);
        one.wait("without words", |engine| !engine.about().words[0].chosen);
        assert_eq!(one.engine.words((640, 480)), Some(Vec::new()), "the old ones go away");
        one.engine.choose_words(Some(0));
        one.wait("with words", |engine| {
            engine.picture();
            engine.words((640, 480)).is_some_and(|words| words.len() == 1)
        });
        let height = |words: Option<Vec<Drawn>>| words.and_then(|words| words.first().map(|one| one.size.1)).unwrap_or(0);
        one.engine.pause(true);
        one.engine.seek(1.0);
        one.wait("jumps", |engine| lock(&engine.0.goal).is_none());
        // Still there, and as one line, not the same one twice
        let Some(words) = &mut *lock(&one.engine.0.words) else { panic!() };
        words.draw(1.0, (320, 240));
        assert!((10..60).contains(&height(words.draw(1.0, (640, 480)))));
    }

    #[test]
    fn songs_are_as_loud_as_they_say() {
        let says = |tags: &'static [(&str, &str)]| move |name: &str| tags.iter().find(|(tag, _)| *tag == name).map(|(_, value)| value.to_string());
        let about = |tags, album| (gain(says(tags), album) * 1000.0).round();
        assert_eq!(about(&[], true), 1000.0);
        assert_eq!(about(&[("REPLAYGAIN_TRACK_GAIN", "-6.02 dB"), ("REPLAYGAIN_ALBUM_GAIN", "-20.0 dB")], true), 100.0);
        assert_eq!(about(&[("REPLAYGAIN_TRACK_GAIN", "-6.02 dB"), ("REPLAYGAIN_ALBUM_GAIN", "-20.0 dB")], false), 500.0);
        assert_eq!(about(&[("REPLAYGAIN_TRACK_GAIN", "+12 dB"), ("REPLAYGAIN_TRACK_PEAK", "0.5")], true), 2000.0, "no louder than it can be");
        assert_eq!(about(&[("R128_TRACK_GAIN", "-1280")], true), 1000.0);
        assert_eq!(about(&[("REPLAYGAIN_TRACK_GAIN", "nan")], true), 1000.0);
    }

    #[test]
    fn colors_that_a_film_does_not_tell_come_from_its_size() {
        assert_eq!(colors([0, 2, 2, 2], 1080), [1, 13, 1, 0]);
        assert_eq!(colors([2, 2, 2, 2], 480), [6, 13, 6, 1]);
        assert_eq!(colors([1, 9, 16, 9], 2160), [9, 16, 9, 0]);
    }
}
