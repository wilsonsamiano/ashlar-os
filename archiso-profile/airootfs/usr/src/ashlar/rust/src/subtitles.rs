//! The words on a film. libass draws them (looked for with dlopen; without it there are only those that are pictures).

use crate::ffmpeg::Line;
use crate::png::from_library;
use std::collections::HashSet;
use std::ffi::{CString, c_char, c_int, c_longlong, c_void};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

type Any = *mut c_void;

macro_rules! library {
    ($($name:ident: fn($($kind:ty),*) $(-> $answer:ty)?;)*) => {
        struct Library { $($name: unsafe extern "C" fn($($kind),*) $(-> $answer)?,)* }

        impl Library {
            fn open() -> Option<Self> {
                Some(Self {
                    $($name: {
                        let found = from_library(c"libass.so.9", &CString::new(stringify!($name)).ok()?)?;
                        // SAFETY: the types are those of ass.h.
                        unsafe { std::mem::transmute::<Any, unsafe extern "C" fn($($kind),*) $(-> $answer)?>(found) }
                    },)*
                })
            }
        }
    };
}

library! {
    ass_library_init: fn() -> Any;
    ass_library_done: fn(Any);
    ass_set_message_cb: fn(Any, Quiet, Any);
    ass_add_font: fn(Any, *const c_char, *const c_char, c_int);
    ass_renderer_init: fn(Any) -> Any;
    ass_renderer_done: fn(Any);
    ass_set_fonts: fn(Any, *const c_char, *const c_char, c_int, *const c_char, c_int);
    ass_set_frame_size: fn(Any, c_int, c_int);
    ass_set_storage_size: fn(Any, c_int, c_int);
    ass_new_track: fn(Any) -> Any;
    ass_free_track: fn(Any);
    ass_process_codec_private: fn(Any, *const c_char, c_int);
    ass_process_chunk: fn(Any, *const c_char, c_int, c_longlong, c_longlong);
    ass_set_check_readorder: fn(Any, c_int);
    ass_flush_events: fn(Any);
    ass_render_frame: fn(Any, Any, c_longlong, *mut c_int) -> *const Part;
}

type Quiet = unsafe extern "C" fn(c_int, *const c_char, Any, Any);

unsafe extern "C" fn quiet(_: c_int, _: *const c_char, _: Any, _: Any) {}

/// ASS_Image: how much there is of one color at each point
#[repr(C)]
struct Part {
    width: c_int,
    height: c_int,
    stride: c_int,
    points: *const u8,
    color: u32,
    x: c_int,
    y: c_int,
    next: *const Part,
}

/// What has to be drawn over the film
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    /// Left, top, width and height, as parts of the film
    pub place: [f64; 4],
    pub size: (usize, usize),
    /// Premultiplied RGBA
    pub pixels: Vec<u8>,
}

struct Shown {
    from: f64,
    until: f64,
    drawn: Drawn,
}

struct Ass {
    library: &'static Library,
    all: Any,
    renderer: Any,
    track: Any,
}

pub struct Subtitles {
    ass: Option<Ass>,
    pictures: Vec<Shown>,
    /// The texts it has, and when they begin: after a jump some are read twice.
    texts: HashSet<(i64, String)>,
    /// How large the film is for those that are pictures
    film: (i32, i32),
    size: (i32, i32),
    /// Which pictures are shown now
    shows: Vec<usize>,
}
// SAFETY: it is behind a lock.
unsafe impl Send for Subtitles {}

impl Subtitles {
    /// `style` and the fonts are from the film. The first time it looks for all fonts there are, which takes a moment.
    pub fn new(style: &[u8], fonts: &[(String, &[u8])], film: (i32, i32)) -> Self {
        Self { ass: Ass::new(style, fonts, film), pictures: Vec::new(), texts: HashSet::new(), film, size: (0, 0), shows: Vec::new() }
    }

    /// `lasts` is None when they stay until the next ones.
    pub fn add(&mut self, from: f64, lasts: Option<f64>, lines: Vec<Line>) {
        if let Some(last) = self.pictures.last_mut().filter(|last| last.from < from) {
            last.until = last.until.min(from);
        }
        for line in lines {
            match line {
                Line::Text(text) => {
                    // It begins with a number that counts from the jump on.
                    let words = text.split_once(',').map_or("", |(_, words)| words).to_string();
                    if !self.texts.insert(((from * 1000.0).round() as i64, words)) {
                        continue;
                    }
                    if let (Some(ass), Ok(length)) = (&self.ass, c_int::try_from(text.len())) {
                        let ms = |time: f64| (time * 1000.0).round() as c_longlong;
                        // SAFETY: it copies the text.
                        unsafe { (ass.library.ass_process_chunk)(ass.track, text.as_ptr().cast(), length, ms(from), ms(lasts.unwrap_or(5.0))) };
                    }
                }
                Line::Picture([x, y, width, height], pixels) => {
                    let film = [self.film.0.max(1), self.film.1.max(1)].map(f64::from);
                    let place = [f64::from(x) / film[0], f64::from(y) / film[1], f64::from(width) / film[0], f64::from(height) / film[1]];
                    let drawn = Drawn { place, size: (width as usize, height as usize), pixels };
                    if self.pictures.iter().any(|shown| (shown.from - from).abs() < 0.001 && shown.drawn == drawn) {
                        continue;
                    }
                    self.pictures.push(Shown { from, until: lasts.map_or(f64::INFINITY, |lasts| from + lasts), drawn });
                }
            }
        }
        // They take much room, and after a jump they come again.
        let old = self.pictures.len().saturating_sub(40);
        if old > 0 {
            self.pictures.drain(..old);
            self.shows.clear();
        }
    }

    pub fn forget(&mut self) {
        self.pictures.clear();
        self.texts.clear();
        if let Some(ass) = &self.ass {
            unsafe { (ass.library.ass_flush_events)(ass.track) };
        }
    }

    /// What is seen at this time on a film of this size on the screen. None when that is the same as before.
    pub fn draw(&mut self, at: f64, size: (i32, i32)) -> Option<Vec<Drawn>> {
        if size.0 < 16 || size.1 < 16 {
            return None;
        }
        let shows: Vec<usize> = (0..self.pictures.len()).filter(|number| (self.pictures[*number].from..self.pictures[*number].until).contains(&at)).collect();
        let mut new = shows != self.shows;
        let mut text = null();
        if let Some(ass) = &self.ass {
            // SAFETY: the parts stay until it draws again.
            unsafe {
                if size != self.size {
                    (ass.library.ass_set_frame_size)(ass.renderer, size.0, size.1);
                }
                let mut changed = 0;
                text = (ass.library.ass_render_frame)(ass.renderer, ass.track, (at * 1000.0) as c_longlong, &mut changed);
                new |= changed != 0;
            }
        }
        self.size = size;
        new.then(|| {
            let drawn = shows.iter().map(|number| self.pictures[*number].drawn.clone()).chain(unsafe { together(text, size) }).collect();
            self.shows = shows;
            drawn
        })
    }
}

/// Lays all parts over each other, in a picture that is just large enough.
unsafe fn together(first: *const Part, size: (i32, i32)) -> Option<Drawn> {
    // SAFETY: libass says how large its parts are. The last row may end without the rest of its stride.
    unsafe {
        let mut parts = Vec::new();
        let mut next = first;
        while let Some(part) = next.as_ref() {
            if part.width > 0 && part.height > 0 && part.x >= 0 && part.y >= 0 {
                parts.push(part);
            }
            next = part.next;
        }
        let (left, top) = (parts.iter().map(|part| part.x).min()?, parts.iter().map(|part| part.y).min()?);
        let (right, bottom) = (parts.iter().map(|part| part.x + part.width).max()?, parts.iter().map(|part| part.y + part.height).max()?);
        let (width, height) = ((right - left) as usize, (bottom - top) as usize);
        let mut pixels = vec![0u8; width * height * 4];
        for part in parts {
            let [red, green, blue, clear] = part.color.to_be_bytes();
            let seen = 255 - u32::from(clear);
            for y in 0..part.height as usize {
                let row = std::slice::from_raw_parts(part.points.add(y * part.stride as usize), part.width as usize);
                let start = (((part.y - top) as usize + y) * width + (part.x - left) as usize) * 4;
                for (point, much) in pixels[start..start + row.len() * 4].chunks_exact_mut(4).zip(row) {
                    let much = u32::from(*much) * seen / 255;
                    if much > 0 {
                        for (old, new) in point.iter_mut().zip([red, green, blue, 255]) {
                            *old = ((u32::from(new) * much + u32::from(*old) * (255 - much)) / 255) as u8;
                        }
                    }
                }
            }
        }
        let film = [f64::from(size.0), f64::from(size.1)];
        let place = [f64::from(left) / film[0], f64::from(top) / film[1], width as f64 / film[0], height as f64 / film[1]];
        Some(Drawn { place, size: (width, height), pixels })
    }
}

impl Ass {
    fn new(style: &[u8], fonts: &[(String, &[u8])], film: (i32, i32)) -> Option<Self> {
        static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
        let library = LIBRARY.get_or_init(Library::open).as_ref()?;
        // SAFETY: every pointer is checked, and it copies what it gets.
        unsafe {
            let all = (library.ass_library_init)();
            if all.is_null() {
                return None;
            }
            (library.ass_set_message_cb)(all, quiet, null_mut());
            for (name, font) in fonts {
                if let (Ok(name), Ok(size)) = (CString::new(name.as_str()), c_int::try_from(font.len())) {
                    (library.ass_add_font)(all, name.as_ptr(), font.as_ptr().cast(), size);
                }
            }
            let this = Self { library, all, renderer: (library.ass_renderer_init)(all), track: (library.ass_new_track)(all) };
            if this.renderer.is_null() || this.track.is_null() {
                return None;
            }
            const FIND_FONTS: c_int = 1;
            (library.ass_set_fonts)(this.renderer, null(), c"sans-serif".as_ptr(), FIND_FONTS, null(), 1);
            if film.0 > 0 && film.1 > 0 {
                (library.ass_set_storage_size)(this.renderer, film.0, film.1);
            }
            if let Ok(size) = c_int::try_from(style.len()) {
                (library.ass_process_codec_private)(this.track, style.as_ptr().cast(), size);
            }
            // After a jump the numbers of the lines begin again, and it must not take new ones for old ones.
            (library.ass_set_check_readorder)(this.track, 0);
            Some(this)
        }
    }
}

impl Drop for Ass {
    fn drop(&mut self) {
        unsafe {
            if !self.track.is_null() {
                (self.library.ass_free_track)(self.track);
            }
            if !self.renderer.is_null() {
                (self.library.ass_renderer_done)(self.renderer);
            }
            (self.library.ass_library_done)(self.all);
        }
    }
}
