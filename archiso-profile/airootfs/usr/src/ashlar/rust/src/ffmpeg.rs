//! ffmpeg's libraries, as far as `engine.rs` needs them: opening files and stations, decoding, and filters. They are looked
//! for when they are needed (dlopen), so AshlarOS can be built without them.

use crate::png::from_library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

pub type Any = *mut c_void;

/// Places that differ between main versions, from `offsetof` in AVCodecContext. With a version that is not here nothing plays:
/// guessing would read somewhere else in the memory.
struct Version {
    names: [&'static CStr; 4],
    /// hw_device_ctx, pkt_timebase, subtitle_header_size and subtitle_header
    chip: usize,
    unit: usize,
    header: (usize, usize),
    /// hw_frames_ctx in AVFrame and in AVBufferSrcParameters, and color_space there
    chip_of_frame: usize,
    chip_of_source: usize,
    colors_of_source: usize,
}

const VERSIONS: [Version; 1] = [Version {
    names: [c"libavutil.so.61", c"libavcodec.so.63", c"libavformat.so.63", c"libavfilter.so.12"],
    chip: 560,
    unit: 92,
    header: (748, 752),
    chip_of_frame: 328,
    chip_of_source: 40,
    colors_of_source: 80,
}];

pub const AGAIN: c_int = -11;
pub const END: c_int = -541_478_725;
const NO_TIME: i64 = i64::MIN;
const VAAPI: c_int = 3;

/// The kinds of streams
pub const VIDEO: c_int = 0;
pub const AUDIO: c_int = 1;
pub const WORDS: c_int = 3;
const ATTACHMENT: c_int = 4;

macro_rules! library {
    ($($name:ident: fn($($kind:ty),*) $(-> $answer:ty)?;)*) => {
        pub struct Library { $(pub $name: unsafe extern "C" fn($($kind),*) $(-> $answer)?,)* version: &'static Version }

        impl Library {
            fn open() -> Option<Self> {
                VERSIONS.iter().find_map(|version| Some(Self {
                    $($name: {
                        let name = CString::new(stringify!($name)).ok()?;
                        let found = version.names.iter().find_map(|library| from_library(library, &name))?;
                        // SAFETY: the types are those of ffmpeg's headers.
                        unsafe { std::mem::transmute::<Any, unsafe extern "C" fn($($kind),*) $(-> $answer)?>(found) }
                    },)*
                    version,
                }))
            }
        }
    };
}

library! {
    av_log_set_level: fn(c_int);
    av_strerror: fn(c_int, *mut c_char, usize) -> c_int;
    av_dict_set: fn(*mut Any, *const c_char, *const c_char, c_int) -> c_int;
    av_dict_get: fn(Any, *const c_char, Any, c_int) -> *const [*const c_char; 2];
    av_dict_free: fn(*mut Any);
    avformat_alloc_context: fn() -> Any;
    avformat_open_input: fn(*mut Any, *const c_char, *const c_void, *mut Any) -> c_int;
    avformat_close_input: fn(*mut Any);
    avformat_find_stream_info: fn(Any, *const c_void) -> c_int;
    av_find_best_stream: fn(Any, c_int, c_int, c_int, *mut Any, c_int) -> c_int;
    av_read_frame: fn(Any, Any) -> c_int;
    av_seek_frame: fn(Any, c_int, i64, c_int) -> c_int;
    avcodec_find_decoder: fn(c_int) -> Any;
    avcodec_get_name: fn(c_int) -> *const c_char;
    avcodec_alloc_context3: fn(Any) -> Any;
    avcodec_free_context: fn(*mut Any);
    avcodec_parameters_to_context: fn(Any, Any) -> c_int;
    avcodec_open2: fn(Any, Any, *mut Any) -> c_int;
    avcodec_send_packet: fn(Any, Any) -> c_int;
    avcodec_receive_frame: fn(Any, Any) -> c_int;
    avcodec_flush_buffers: fn(Any);
    avcodec_decode_subtitle2: fn(Any, *mut Words, *mut c_int, Any) -> c_int;
    avsubtitle_free: fn(*mut Words);
    av_packet_side_data_get: fn(Any, c_int, c_int) -> *const SideData;
    av_display_rotation_get: fn(*const i32) -> f64;
    av_hwdevice_ctx_create: fn(*mut Any, c_int, *const c_char, *const c_void, c_int) -> c_int;
    av_buffer_unref: fn(*mut Any);
    av_hwframe_map: fn(Any, Any, c_int) -> c_int;
    av_hwframe_transfer_data: fn(Any, Any, c_int) -> c_int;
    av_opt_set_int: fn(Any, *const c_char, i64, c_int) -> c_int;
    av_packet_alloc: fn() -> Any;
    av_packet_free: fn(*mut Any);
    av_packet_move_ref: fn(Any, Any);
    av_frame_alloc: fn() -> Any;
    av_frame_free: fn(*mut Any);
    av_get_pix_fmt: fn(*const c_char) -> c_int;
    av_get_pix_fmt_name: fn(c_int) -> *const c_char;
    av_get_sample_fmt_name: fn(c_int) -> *const c_char;
    av_channel_layout_describe: fn(Any, *mut c_char, usize) -> c_int;
    avfilter_get_by_name: fn(*const c_char) -> Any;
    avfilter_graph_alloc: fn() -> Any;
    avfilter_graph_free: fn(*mut Any);
    avfilter_graph_create_filter: fn(*mut Any, Any, *const c_char, *const c_char, Any, Any) -> c_int;
    avfilter_graph_alloc_filter: fn(Any, Any, *const c_char) -> Any;
    avfilter_init_str: fn(Any, *const c_char) -> c_int;
    av_buffersrc_parameters_alloc: fn() -> Any;
    av_buffersrc_parameters_set: fn(Any, Any) -> c_int;
    av_free: fn(Any);
    avfilter_link: fn(Any, c_int, Any, c_int) -> c_int;
    avfilter_graph_config: fn(Any, Any) -> c_int;
    av_buffersrc_add_frame_flags: fn(Any, Any, c_int) -> c_int;
    av_buffersink_get_frame: fn(Any, Any) -> c_int;
}

/// None when ffmpeg is not there, or is a version that nobody has looked at yet
pub fn library() -> Option<&'static Library> {
    static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| {
            let library = Library::open()?;
            unsafe { (library.av_log_set_level)(if std::env::var_os("ASHLAR_PLAYER_DEBUG").is_some() { 32 } else { 8 }) };
            Some(library)
        })
        .as_ref()
}

/// Reads a value at this many bytes behind the start.
pub unsafe fn at<T: Copy>(start: Any, place: usize) -> T {
    // SAFETY: the caller has checked that there is a T.
    unsafe { start.byte_add(place).cast::<T>().read() }
}

unsafe fn put<T>(start: Any, place: usize, value: T) {
    // SAFETY: as above
    unsafe { start.byte_add(place).cast::<T>().write(value) }
}

unsafe fn text(from: *const c_char) -> String {
    // SAFETY: ffmpeg's texts end with a zero.
    if from.is_null() {
        return String::new();
    }
    let text = unsafe { CStr::from_ptr(from) };
    // Old radio stations and songs have one byte for each letter.
    text.to_str().map_or_else(|_| text.to_bytes().iter().map(|byte| char::from(*byte)).collect(), str::to_string)
}

fn c(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// A fraction
fn part([above, below]: [c_int; 2]) -> f64 {
    if below == 0 { 0.0 } else { f64::from(above) / f64::from(below) }
}

/// AVPacketSideData
#[repr(C)]
pub struct SideData {
    data: *const i32,
    size: usize,
    kind: c_int,
}

/// AVSubtitle
#[repr(C)]
pub struct Words {
    format: u16,
    start: u32,
    end: u32,
    count: u32,
    parts: *const *const Part,
    time: i64,
}

/// AVSubtitleRect
#[repr(C)]
struct Part {
    place: [c_int; 4],
    colors: c_int,
    data: [*const u8; 4],
    line: [c_int; 4],
    flags: c_int,
    kind: c_int,
    text: *const c_char,
    ass: *const c_char,
}

/// Words on a film: a line for libass, or a picture as on a Blu-ray
pub enum Line {
    Text(String),
    /// Where it is on the film, its size, and premultiplied RGBA
    Picture([i32; 4], Vec<u8>),
}

pub struct Packet(pub Any);
// SAFETY: it belongs to one thread at a time.
unsafe impl Send for Packet {}

impl Packet {
    pub fn size(&self) -> usize {
        unsafe { at::<c_int>(self.0, 32).max(0) as usize }
    }
    pub fn stream(&self) -> c_int {
        unsafe { at(self.0, 36) }
    }
    pub fn is_key(&self) -> bool {
        unsafe { at::<c_int>(self.0, 40) & 1 != 0 }
    }
    /// In steps of the stream's clock
    pub fn time(&self) -> Option<i64> {
        let [shown, read] = unsafe { [at(self.0, 8), at(self.0, 16)] };
        [shown, read].into_iter().find(|time| *time != NO_TIME)
    }
    pub fn lasts(&self) -> i64 {
        unsafe { at(self.0, 64) }
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        if let Some(library) = library() {
            unsafe { (library.av_packet_free)(&mut self.0) };
        }
    }
}

/// A picture, or some sound
pub struct Frame(pub Any);
// SAFETY: it belongs to one thread at a time.
unsafe impl Send for Frame {}

impl Frame {
    pub fn new() -> Option<Self> {
        let frame = unsafe { (library()?.av_frame_alloc)() };
        (!frame.is_null()).then_some(Self(frame))
    }
    pub fn size(&self) -> (usize, usize) {
        let [width, height] = unsafe { at::<[c_int; 2]>(self.0, 104) };
        (width.max(0) as usize, height.max(0) as usize)
    }
    pub fn format(&self) -> c_int {
        unsafe { at(self.0, 116) }
    }
    /// How much wider than high one point is
    pub fn shape(&self) -> f64 {
        let shape = part(unsafe { at(self.0, 124) });
        if shape > 0.0 { shape } else { 1.0 }
    }
    pub fn time(&self) -> Option<i64> {
        let [best, other] = unsafe { [at(self.0, 304), at(self.0, 136)] };
        [best, other].into_iter().find(|time| *time != NO_TIME)
    }
    pub fn samples(&self) -> usize {
        unsafe { at::<c_int>(self.0, 112).max(0) as usize }
    }
    pub fn rate(&self) -> c_int {
        unsafe { at(self.0, 180) }
    }
    /// Range (1: TV, 2: full), primaries, transfer and matrix, as in ITU-T H.273
    pub fn colors(&self) -> [c_int; 4] {
        unsafe { at(self.0, 280) }
    }
    pub fn plane(&self, number: usize) -> (*const u8, isize) {
        unsafe { (at(self.0, number * 8), at::<c_int>(self.0, 64 + number * 4) as isize) }
    }
    /// The samples of `SoundFilter`: both channels, one after the other
    pub fn sound(&self) -> &[f32] {
        let data: *const f32 = unsafe { at(self.0, 0) };
        // SAFETY: the filter gives packed stereo of 32 bits.
        if data.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(data, self.samples() * 2) } }
    }
    fn channels(&self) -> String {
        unsafe {
            let layout = self.0.byte_add(384);
            let [order, count] = at::<[c_int; 2]>(layout, 0);
            let mut name = [0 as c_char; 128];
            // Order 0: nobody has said which channel is where.
            if order == 0 || library().is_none_or(|library| (library.av_channel_layout_describe)(layout, name.as_mut_ptr(), name.len()) < 0) {
                return match count { 1 => "mono".into(), 2 => "stereo".into(), 6 => "5.1".into(), 8 => "7.1".into(), count => format!("{count}c") };
            }
            text(name.as_ptr())
        }
    }
    /// Moves a picture of the graphics chip into the memory.
    pub fn to_memory(&self) -> Option<Frame> {
        let copy = Frame::new()?;
        (unsafe { (library()?.av_hwframe_transfer_data)(copy.0, self.0, 0) } >= 0).then_some(copy)
    }
    /// Describes a picture of the graphics chip as open files. `format` is that of "drm_prime".
    pub fn as_files(&self, format: c_int) -> Option<Frame> {
        let files = Frame::new()?;
        unsafe {
            put(files.0, 116, format);
            ((library()?.av_hwframe_map)(files.0, self.0, 1) >= 0).then_some(files)
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        if let Some(library) = library() {
            unsafe { (library.av_frame_free)(&mut self.0) };
        }
    }
}

pub fn picture_format(name: &CStr) -> c_int {
    library().map_or(-1, |library| unsafe { (library.av_get_pix_fmt)(name.as_ptr()) })
}

pub fn name_of_format(format: c_int) -> String {
    library().map_or_else(String::new, |library| unsafe { text((library.av_get_pix_fmt_name)(format)) })
}

#[derive(Clone, Debug)]
pub struct Stream {
    pub number: c_int,
    pub kind: c_int,
    pub codec: String,
    about: usize,
    clock: [c_int; 2],
    /// How many seconds one step of its clock is
    pub unit: f64,
    /// The cover of an album, which is no film
    pub is_cover: bool,
    pub by_default: bool,
    pub language: String,
    pub title: String,
    pub size: (i32, i32),
    /// How the samples of a sound are stored ("s16p"), and how many there are in a second
    pub samples: (String, i32),
    /// In degrees, clockwise. Phones film upright that way.
    pub turn: i32,
}

/// An open file or station
pub struct Input {
    file: Any,
    library: &'static Library,
    pub streams: Vec<Stream>,
    /// Where its clock begins
    pub begins: f64,
    /// 0 for a station
    pub length: f64,
    _quit: Arc<AtomicBool>,
}
// SAFETY: only the thread that reads it uses it.
unsafe impl Send for Input {}

extern "C" fn is_over(quit: Any) -> c_int {
    // SAFETY: `Input` keeps it for as long as the file is open.
    c_int::from(unsafe { &*quit.cast::<AtomicBool>() }.load(Ordering::Relaxed))
}

pub fn error(number: c_int) -> String {
    let mut words = [0 as c_char; 200];
    unsafe {
        library().map(|library| (library.av_strerror)(number, words.as_mut_ptr(), words.len()));
        text(words.as_ptr())
    }
}

impl Input {
    /// It gives up as soon as `quit` is set.
    pub fn open(address: &CStr, quit: &Arc<AtomicBool>, options: &[(&str, &str)]) -> Result<Self, String> {
        let library = library().ok_or("ffmpeg is missing, or is a version that the player does not know yet")?;
        // SAFETY: every pointer is checked before it is used.
        unsafe {
            let (mut file, mut wanted) = ((library.avformat_alloc_context)(), null_mut());
            if file.is_null() {
                return Err("there is not enough memory".into());
            }
            put(file, 216, is_over as extern "C" fn(Any) -> c_int);
            put(file, 224, Arc::as_ptr(quit).cast_mut().cast::<c_void>());
            for (name, value) in options {
                (library.av_dict_set)(&mut wanted, c(name).as_ptr(), c(value).as_ptr(), 0);
            }
            let wrong = (library.avformat_open_input)(&mut file, address.as_ptr(), null(), &mut wanted);
            (library.av_dict_free)(&mut wanted);
            if wrong < 0 {
                return Err(error(wrong)); // ffmpeg has freed it.
            }
            let mut input = Self { file, library, streams: Vec::new(), begins: 0.0, length: 0.0, _quit: quit.clone() };
            let wrong = (library.avformat_find_stream_info)(file, null());
            if wrong < 0 {
                return Err(error(wrong));
            }
            input.look();
            Ok(input)
        }
    }

    unsafe fn look(&mut self) {
        // SAFETY: the places are those of the versions above.
        unsafe {
            let (count, list) = (at::<u32>(self.file, 44) as usize, at::<*const Any>(self.file, 48));
            let clock = |place| Some(at::<i64>(self.file, place)).filter(|time| *time != NO_TIME).map_or(0.0, |time| time as f64 / 1e6);
            (self.begins, self.length) = (clock(96), clock(104).max(0.0));
            self.streams = (0..count)
                .map(|number| {
                    let stream = list.add(number).read();
                    let (about, clock, more): (Any, [c_int; 2], Any) = (at(stream, 16), at(stream, 32), at(stream, 80));
                    let (side, sides) = (at::<Any>(about, 32), at::<c_int>(about, 40));
                    let matrix = if side.is_null() { null() } else { (self.library.av_packet_side_data_get)(side, sides, 5) };
                    let turn = matrix.as_ref().filter(|matrix| matrix.size >= 36).map_or(0.0, |matrix| -(self.library.av_display_rotation_get)(matrix.data));
                    let like: c_int = at(stream, 64);
                    Stream {
                        number: number as c_int,
                        kind: at(about, 0),
                        codec: text((self.library.avcodec_get_name)(at(about, 4))),
                        about: about as usize,
                        clock,
                        unit: part(clock),
                        is_cover: like & 0x400 != 0,
                        by_default: like & (1 | 0x40) != 0,
                        language: self.tag(more, "language"),
                        title: self.tag(more, "title"),
                        size: (at(about, 72), at(about, 76)),
                        samples: if at::<c_int>(about, 0) == AUDIO { (text((self.library.av_get_sample_fmt_name)(at(about, 44))), at(about, 152)) } else { Default::default() },
                        turn: if turn.is_finite() { ((turn / 90.0).round() as i32 * 90).rem_euclid(360) } else { 0 },
                    }
                })
                .collect();
        }
    }

    unsafe fn tag(&self, tags: Any, name: &str) -> String {
        // SAFETY: an entry is its name and its value.
        unsafe { (self.library.av_dict_get)(tags, c(name).as_ptr(), null_mut(), 0).as_ref().map_or_else(String::new, |[_, value]| text(*value)) }
    }

    /// What the file says about itself, or else this stream
    pub fn says(&self, name: &str, stream: Option<c_int>) -> Option<String> {
        unsafe {
            let whole = self.tag(at(self.file, 192), name);
            let of_stream = || stream.map(|number| self.tag(at(at::<*const Any>(self.file, 48).add(number as usize).read(), 80), name));
            Some(whole).filter(|text| !text.is_empty()).or_else(of_stream).filter(|text| !text.is_empty())
        }
    }

    pub fn best(&self, kind: c_int) -> Option<c_int> {
        let found = unsafe { (self.library.av_find_best_stream)(self.file, kind, -1, -1, null_mut(), 0) };
        (found >= 0 && !self.streams[found as usize].is_cover).then_some(found)
    }

    /// Where they begin, and their names
    pub fn chapters(&self) -> Vec<(f64, String)> {
        unsafe {
            let (count, list) = (at::<u32>(self.file, 72) as usize, at::<*const Any>(self.file, 80));
            let one = |number| {
                let chapter: Any = list.add(number).read();
                (at::<i64>(chapter, 16) as f64 * part(at(chapter, 8)) - self.begins, self.tag(at(chapter, 32), "title"))
            };
            (0..count.min(200)).map(one).collect()
        }
    }

    /// The fonts that a film brings along for its subtitles
    pub fn fonts(&self) -> Vec<(String, &[u8])> {
        let one = |stream: &Stream| unsafe {
            let about = stream.about as Any;
            let (data, size): (*const u8, c_int) = (at(about, 16), at(about, 24));
            let name = self.tag(at(at::<*const Any>(self.file, 48).add(stream.number as usize).read(), 80), "filename");
            (!data.is_null() && size > 0).then(|| (name, std::slice::from_raw_parts(data, size as usize)))
        };
        self.streams.iter().filter(|stream| stream.kind == ATTACHMENT).filter_map(one).collect()
    }

    pub fn read(&mut self) -> Result<Packet, c_int> {
        unsafe {
            let packet = Packet((self.library.av_packet_alloc)());
            if packet.0.is_null() {
                return Err(-12);
            }
            match (self.library.av_read_frame)(self.file, packet.0) {
                0 => Ok(packet),
                wrong => Err(wrong),
            }
        }
    }

    /// To the last place before this one from which everything can be read
    pub fn seek(&mut self, to: f64) -> bool {
        unsafe { (self.library.av_seek_frame)(self.file, -1, ((to + self.begins) * 1e6) as i64, 1) >= 0 }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        unsafe { (self.library.avformat_close_input)(&mut self.file) };
    }
}

pub struct Decoder {
    decoder: Any,
    library: &'static Library,
    pub on_chip: bool,
}
// SAFETY: it belongs to one thread at a time.
unsafe impl Send for Decoder {}

impl Decoder {
    /// `input` has to stay open until this is done. The graphics chip is only for films.
    pub fn open(stream: &Stream, chip: bool, options: &[(&str, &str)]) -> Option<Self> {
        let library = library()?;
        // SAFETY: the description of a stream stays for as long as its file is open.
        unsafe {
            let about = stream.about as Any;
            let codec = (library.avcodec_find_decoder)(at(about, 4));
            if codec.is_null() {
                return None;
            }
            let mut this = Self { decoder: (library.avcodec_alloc_context3)(codec), library, on_chip: false };
            if this.decoder.is_null() || (library.avcodec_parameters_to_context)(this.decoder, about) < 0 {
                return None;
            }
            put(this.decoder, library.version.unit, stream.clock);
            // As many as are useful. The graphics chip does it alone.
            (library.av_opt_set_int)(this.decoder, c"threads".as_ptr(), i64::from(chip), 0);
            if chip {
                let mut device = null_mut();
                if (library.av_hwdevice_ctx_create)(&mut device, VAAPI, null(), null(), 0) < 0 {
                    return None;
                }
                put(this.decoder, library.version.chip, device); // It frees it.
                (library.av_opt_set_int)(this.decoder, c"extra_hw_frames".as_ptr(), 8, 0);
                this.on_chip = true;
            }
            let mut wanted = null_mut();
            for (name, value) in options {
                (library.av_dict_set)(&mut wanted, c(name).as_ptr(), c(value).as_ptr(), 0);
            }
            let wrong = (library.avcodec_open2)(this.decoder, codec, &mut wanted);
            (library.av_dict_free)(&mut wanted);
            (wrong >= 0).then_some(this)
        }
    }

    /// None at the end, so that it gives the last ones
    pub fn send(&mut self, packet: Option<&Packet>) -> c_int {
        unsafe { (self.library.avcodec_send_packet)(self.decoder, packet.map_or(null_mut(), |packet| packet.0)) }
    }

    /// The next one, or AGAIN, END or what is wrong
    pub fn receive(&mut self) -> Result<Frame, c_int> {
        let frame = Frame::new().ok_or(-12)?;
        match unsafe { (self.library.avcodec_receive_frame)(self.decoder, frame.0) } {
            0 => Ok(frame),
            wrong => Err(wrong),
        }
    }

    /// Leaves out pictures that no other one needs, to catch up.
    pub fn hurry(&mut self, hurry: bool) {
        unsafe { (self.library.av_opt_set_int)(self.decoder, c"skip_frame".as_ptr(), if hurry { 8 } else { 0 }, 0) };
    }

    pub fn forget(&mut self) {
        unsafe { (self.library.avcodec_flush_buffers)(self.decoder) };
    }

    /// How the words look, for libass
    pub fn style(&self) -> Vec<u8> {
        unsafe {
            let (size, style) = self.library.version.header;
            let (size, style): (c_int, *const u8) = (at(self.decoder, size), at(self.decoder, style));
            if style.is_null() || size <= 0 { Vec::new() } else { std::slice::from_raw_parts(style, size as usize).to_vec() }
        }
    }

    /// Words, and how many seconds they stay when that is known. Empty ones take away those from before.
    pub fn words(&mut self, packet: &Packet) -> Option<(Vec<Line>, Option<f64>)> {
        unsafe {
            let mut words = Words { format: 0, start: 0, end: 0, count: 0, parts: null(), time: 0 };
            let mut got = 0;
            if (self.library.avcodec_decode_subtitle2)(self.decoder, &mut words, &mut got, packet.0) < 0 || got == 0 {
                return None;
            }
            let lines = (0..words.count as usize).filter_map(|number| line(&*words.parts.add(number).read())).collect();
            let stays = (words.end > words.start && words.end != u32::MAX).then(|| f64::from(words.end - words.start) / 1000.0);
            (self.library.avsubtitle_free)(&mut words);
            Some((lines, stays))
        }
    }
}

unsafe fn line(part: &Part) -> Option<Line> {
    // SAFETY: a picture has a number for each point, and a list of up to 256 colors.
    unsafe {
        if part.kind != 1 {
            return Some(text(part.ass)).filter(|text| !text.is_empty()).map(Line::Text);
        }
        let [_, _, width, height] = part.place;
        if width < 1 || height < 1 || width > 8192 || height > 8192 || part.data[0].is_null() || part.data[1].is_null() {
            return None;
        }
        let colors = std::slice::from_raw_parts(part.data[1].cast::<u32>(), part.colors.clamp(0, 256) as usize);
        let mut out = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height as isize {
            let row = std::slice::from_raw_parts(part.data[0].offset(y * part.line[0] as isize), width as usize);
            for point in row {
                let color = colors.get(usize::from(*point)).copied().unwrap_or(0);
                let see = color >> 24;
                out.extend([16, 8, 0].map(|by| ((color >> by & 255) * see / 255) as u8));
                out.push(see as u8);
            }
        }
        Some(Line::Picture(part.place, out))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { (self.library.avcodec_free_context)(&mut self.decoder) };
    }
}

/// Filters, one behind the other
pub struct Filter {
    graph: Any,
    library: &'static Library,
    first: Any,
    last: Any,
}
// SAFETY: it belongs to one thread at a time.
unsafe impl Send for Filter {}

impl Filter {
    fn new(filters: &[(&str, String)]) -> Option<Self> {
        let library = library()?;
        unsafe {
            let mut this = Self { graph: (library.avfilter_graph_alloc)(), library, first: null_mut(), last: null_mut() };
            if this.graph.is_null() {
                return None;
            }
            for (number, (name, options)) in filters.iter().enumerate() {
                let (mut one, kind) = (null_mut(), (library.avfilter_get_by_name)(c(name).as_ptr()));
                let called = c(&format!("f{number}"));
                if kind.is_null() || (library.avfilter_graph_create_filter)(&mut one, kind, called.as_ptr(), c(options).as_ptr(), null_mut(), this.graph) < 0 {
                    return None;
                }
                if this.first.is_null() {
                    this.first = one;
                } else if (library.avfilter_link)(this.last, 0, one, 0) != 0 {
                    return None;
                }
                this.last = one;
            }
            ((library.avfilter_graph_config)(this.graph, null_mut()) >= 0).then_some(this)
        }
    }

    /// Stereo at this rate, `speed` times as fast and as high as it was
    pub fn for_sound(like: &Frame, rate: u32, speed: f64) -> Option<Self> {
        let format = unsafe { text((library()?.av_get_sample_fmt_name)(like.format())) };
        let from = like.rate();
        let mut filters = vec![
            ("abuffer", format!("time_base=1/{from}:sample_rate={from}:sample_fmt={format}:channel_layout={}", like.channels())),
            ("aformat", format!("sample_fmts=flt:sample_rates={rate}:channel_layouts=stereo")),
        ];
        if (speed - 1.0).abs() > 0.001 {
            filters.push(("atempo", format!("{speed}")));
            filters.push(("aformat", format!("sample_fmts=flt:sample_rates={rate}:channel_layouts=stereo")));
        }
        filters.push(("abuffersink", String::new()));
        Self::new(&filters)
    }

    /// Pictures as `format`, which is a name of ffmpeg's
    pub fn for_pictures(like: &Frame, format: &str) -> Option<Self> {
        let (width, height) = like.size();
        let from = format!("video_size={width}x{height}:pix_fmt={}:time_base=1/1000:pixel_aspect=1/1", like.format());
        Self::new(&[("buffer", from), ("format", format!("pix_fmts={format}")), ("buffersink", String::new())])
    }

    /// Pictures of 10 bits as those of 8, which every graphics driver can show. The graphics chip does it.
    pub fn for_chip(like: &Frame) -> Option<Self> {
        let library = library()?;
        // SAFETY: every pointer is checked. The graph frees its filters, and the places are from `offsetof`.
        unsafe {
            let mut this = Self { graph: (library.avfilter_graph_alloc)(), library, first: null_mut(), last: null_mut() };
            let about = (library.av_buffersrc_parameters_alloc)();
            if this.graph.is_null() || about.is_null() {
                return None;
            }
            put(about, 0, like.format());
            put(about, 4, [1 as c_int, 1000]);
            put(about, 12, at::<[c_int; 2]>(like.0, 104));
            put(about, library.version.chip_of_source, at::<Any>(like.0, library.version.chip_of_frame));
            put(about, library.version.colors_of_source, at::<[c_int; 4]>(like.0, 280)[3]);
            put(about, library.version.colors_of_source + 4, at::<c_int>(like.0, 280));
            let mut works = true;
            for (name, options) in [(c"buffer", None), (c"scale_vaapi", Some(c"format=nv12")), (c"buffersink", None)] {
                let one = (library.avfilter_graph_alloc_filter)(this.graph, (library.avfilter_get_by_name)(name.as_ptr()), name.as_ptr());
                works = works && !one.is_null();
                if works && this.first.is_null() {
                    this.first = one;
                    works = (library.av_buffersrc_parameters_set)(one, about) >= 0;
                }
                works = works && (library.avfilter_init_str)(one, options.map_or(null(), CStr::as_ptr)) >= 0;
                works = works && (this.last.is_null() || (library.avfilter_link)(this.last, 0, one, 0) == 0);
                this.last = one;
            }
            (library.av_free)(about);
            (works && (library.avfilter_graph_config)(this.graph, null_mut()) >= 0).then_some(this)
        }
    }

    /// None at the end
    pub fn send(&mut self, frame: Option<&Frame>) -> bool {
        const KEEP: c_int = 8;
        unsafe { (self.library.av_buffersrc_add_frame_flags)(self.first, frame.map_or(null_mut(), |frame| frame.0), KEEP) >= 0 }
    }

    pub fn receive(&mut self) -> Option<Frame> {
        let frame = Frame::new()?;
        (unsafe { (self.library.av_buffersink_get_frame)(self.last, frame.0) } >= 0).then_some(frame)
    }
}

impl Drop for Filter {
    fn drop(&mut self) {
        unsafe { (self.library.avfilter_graph_free)(&mut self.graph) };
    }
}
