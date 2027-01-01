//! Reads a film with ffmpeg's libraries and the graphics chip. The pictures stay on the chip: what comes out is an open file
//! for each, which the desktop can show as it is.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::fd::RawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use crate::png::from_library;

type Any = *mut c_void;

/// The names of the libraries, and where a decoder keeps its graphics chip (`hw_device_ctx` in AVCodecContext). That place may
/// move with every new number, so a version that is not here shows the still picture. `offsetof` tells it for a new one.
const VERSIONS: [(&CStr, &CStr, &CStr, usize); 1] = [(c"libavutil.so.61", c"libavcodec.so.63", c"libavformat.so.63", 560)];

const VAAPI: c_int = 3;
const AGAIN: c_int = -11;
// Places that have been the same for many years
const FRAME_SURFACE: usize = 24; // data[3]
const FRAME_WIDTH: usize = 104;
const FRAME_FORMAT: usize = 116;
const FRAME_TIME: usize = 136;
const PACKET_STREAM: usize = 36;
const FILE_STREAMS: usize = 48;
const STREAM_ABOUT: usize = 16;
const STREAM_UNIT: usize = 32;

/// AVDRMFrameDescriptor, from libavutil/hwcontext_drm.h
#[repr(C)]
pub(crate) struct Description {
    pub(crate) object_count: c_int,
    pub(crate) objects: [Memory; 4],
    pub(crate) layer_count: c_int,
    pub(crate) layers: [Layer; 4],
}

#[repr(C)]
pub(crate) struct Memory {
    pub(crate) file: c_int,
    size: usize,
    pub(crate) modifier: u64,
}

#[repr(C)]
pub(crate) struct Layer {
    pub(crate) format: u32,
    pub(crate) plane_count: c_int,
    pub(crate) planes: [Place; 4],
}

#[repr(C)]
pub(crate) struct Place {
    pub(crate) object: c_int,
    pub(crate) offset: isize,
    pub(crate) pitch: isize,
}

/// A part of a picture: how bright it is, or its colors
#[derive(Clone, Copy, Debug)]
pub struct Plane {
    pub file: RawFd,
    pub offset: u32,
    pub pitch: u32,
    pub modifier: u64,
}

macro_rules! library {
    ($($name:ident: fn($($kind:ty),*) $(-> $answer:ty)?;)*) => {
        struct Library { $($name: unsafe extern "C" fn($($kind),*) $(-> $answer)?,)* place: usize }

        impl Library {
            fn open() -> Option<Self> {
                VERSIONS.iter().find_map(|(util, codec, format, place)| Some(Self {
                    $($name: {
                        let name = CString::new(stringify!($name)).ok()?;
                        let found = [util, codec, format].into_iter().find_map(|library| from_library(library, &name))?;
                        // SAFETY: the types are those of ffmpeg's headers.
                        unsafe { std::mem::transmute::<Any, unsafe extern "C" fn($($kind),*) $(-> $answer)?>(found) }
                    },)*
                    place: *place,
                }))
            }
        }
    };
}

library! {
    av_log_set_level: fn(c_int);
    avformat_open_input: fn(*mut Any, *const c_char, *const c_void, *const c_void) -> c_int;
    avformat_find_stream_info: fn(Any, *const c_void) -> c_int;
    av_find_best_stream: fn(Any, c_int, c_int, c_int, *mut Any, c_int) -> c_int;
    avcodec_alloc_context3: fn(Any) -> Any;
    avcodec_parameters_to_context: fn(Any, Any) -> c_int;
    av_hwdevice_ctx_create: fn(*mut Any, c_int, *const c_char, *const c_void, c_int) -> c_int;
    av_opt_set_int: fn(Any, *const c_char, i64, c_int) -> c_int;
    avcodec_open2: fn(Any, Any, *const c_void) -> c_int;
    av_packet_alloc: fn() -> Any;
    av_packet_unref: fn(Any);
    av_read_frame: fn(Any, Any) -> c_int;
    avcodec_send_packet: fn(Any, Any) -> c_int;
    avcodec_receive_frame: fn(Any, Any) -> c_int;
    avcodec_flush_buffers: fn(Any);
    av_seek_frame: fn(Any, c_int, i64, c_int) -> c_int;
    av_frame_alloc: fn() -> Any;
    av_frame_free: fn(*mut Any);
    av_hwframe_map: fn(Any, Any, c_int) -> c_int;
    av_get_pix_fmt: fn(*const c_char) -> c_int;
}

/// Reads a value at this many bytes behind the start.
unsafe fn at<T: Copy>(start: Any, place: usize) -> T {
    // SAFETY: the caller has checked that there is a T.
    unsafe { start.byte_add(place).cast::<T>().read() }
}

/// An open film. It is never closed: the program ends with it.
pub struct Film {
    library: Library,
    file: Any,
    decoder: Any,
    stream: c_int,
    packet: Any,
    /// How many seconds one step of its clock is
    unit: f64,
    on_chip: c_int,
    as_files: c_int,
}

/// One picture. The graphics chip may use its place again once this is dropped.
pub struct Frame {
    frame: Any,
    free: unsafe extern "C" fn(*mut Any),
    /// Which of the few places on the chip it is in
    pub surface: usize,
    pub size: (usize, usize),
    /// Seconds since the start of the film
    pub time: f64,
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: nobody else has this frame.
        unsafe { (self.free)(&mut self.frame) };
    }
}

impl Film {
    pub fn open(path: &Path) -> Option<Self> {
        let library = Library::open()?;
        let path = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: every pointer is checked before it is used, and the places are those of the versions above.
        unsafe {
            (library.av_log_set_level)(8); // only what ends it
            let (mut file, mut codec, mut chip) = (null_mut(), null_mut(), null_mut());
            if (library.avformat_open_input)(&mut file, path.as_ptr(), null(), null()) < 0 || (library.avformat_find_stream_info)(file, null()) < 0 {
                return None;
            }
            let stream = (library.av_find_best_stream)(file, 0, -1, -1, &mut codec, 0);
            if stream < 0 || (library.av_hwdevice_ctx_create)(&mut chip, VAAPI, null(), null(), 0) < 0 {
                return None;
            }
            let about: Any = at::<*mut Any>(file, FILE_STREAMS).add(stream as usize).read();
            let [above, below] = at::<[c_int; 2]>(about, STREAM_UNIT);
            let decoder = (library.avcodec_alloc_context3)(codec);
            if decoder.is_null() || below == 0 || (library.avcodec_parameters_to_context)(decoder, at(about, STREAM_ABOUT)) < 0 {
                return None;
            }
            decoder.byte_add(library.place).cast::<Any>().write(chip);
            // The desktop keeps some of the pictures for a moment.
            (library.av_opt_set_int)(decoder, c"extra_hw_frames".as_ptr(), 4, 0);
            (library.av_opt_set_int)(decoder, c"threads".as_ptr(), 1, 0);
            if (library.avcodec_open2)(decoder, codec, null()) < 0 {
                return None;
            }
            let (packet, unit) = ((library.av_packet_alloc)(), f64::from(above) / f64::from(below));
            let format = |name: &CStr| (library.av_get_pix_fmt)(name.as_ptr());
            let (on_chip, as_files) = (format(c"vaapi"), format(c"drm_prime"));
            Some(Self { library, file, decoder, stream, packet, unit, on_chip, as_files })
        }
    }

    /// The next picture. None at the end, and when something went wrong.
    pub fn next(&mut self) -> Option<Frame> {
        let library = &self.library;
        // SAFETY: the pointers are from `open`. A frame belongs to `Frame` from the start, which frees it.
        unsafe {
            let mut frame = Frame { frame: (library.av_frame_alloc)(), free: library.av_frame_free, surface: 0, size: (0, 0), time: 0.0 };
            if frame.frame.is_null() {
                return None;
            }
            loop {
                match (library.avcodec_receive_frame)(self.decoder, frame.frame) {
                    0 => break,
                    AGAIN => {}
                    _ => return None,
                }
                if (library.av_read_frame)(self.file, self.packet) < 0 {
                    (library.avcodec_send_packet)(self.decoder, null_mut()); // Now it gives the last ones.
                    continue;
                }
                let sent = if at::<c_int>(self.packet, PACKET_STREAM) == self.stream { (library.avcodec_send_packet)(self.decoder, self.packet) } else { 0 };
                (library.av_packet_unref)(self.packet);
                if sent < 0 {
                    return None;
                }
            }
            if at::<c_int>(frame.frame, FRAME_FORMAT) != self.on_chip {
                return None; // This chip cannot read it, and the processor should not.
            }
            let [width, height] = at::<[c_int; 2]>(frame.frame, FRAME_WIDTH);
            frame.size = (width as usize, height as usize);
            frame.surface = at(frame.frame, FRAME_SURFACE);
            frame.time = at::<i64>(frame.frame, FRAME_TIME).max(0) as f64 * self.unit;
            Some(frame)
        }
    }

    pub fn rewind(&mut self) -> bool {
        // SAFETY: the pointers are from `open`.
        unsafe {
            (self.library.avcodec_flush_buffers)(self.decoder);
            (self.library.av_seek_frame)(self.file, self.stream, 0, 1) >= 0
        }
    }

    /// Gives the two planes of a picture in the format NV12 to `take`. Their files are closed afterwards.
    pub fn planes<T>(&self, frame: &Frame, take: impl FnOnce([Plane; 2]) -> T) -> Option<T> {
        let library = &self.library;
        // SAFETY: a mapped frame begins with a pointer to its description, which is there until it is freed.
        unsafe {
            let mut mapped = (library.av_frame_alloc)();
            if mapped.is_null() {
                return None;
            }
            mapped.byte_add(FRAME_FORMAT).cast::<c_int>().write(self.as_files);
            let mut answer = None;
            if (library.av_hwframe_map)(mapped, frame.frame, 1) >= 0
                && let Some(about) = at::<*const Description>(mapped, 0).as_ref()
                && about.layer_count == 2
                && about.layers[..2].iter().all(|layer| layer.plane_count == 1 && (0..4).contains(&layer.planes[0].object))
                && (about.layers[0].format, about.layers[1].format) == (u32::from_le_bytes(*b"R8  "), u32::from_le_bytes(*b"GR88"))
            {
                let plane = |at: usize| {
                    let place = &about.layers[at].planes[0];
                    let memory = &about.objects[place.object as usize];
                    Plane { file: memory.file, offset: place.offset as u32, pitch: place.pitch as u32, modifier: memory.modifier }
                };
                answer = Some(take([plane(0), plane(1)]));
            }
            (library.av_frame_free)(&mut mapped);
            answer
        }
    }
}
