//! Reading and writing PNG pictures with libpng. It is loaded only when it is needed.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

unsafe extern "C" {
    fn dlopen(name: *const c_char, how: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// png_image, from png.h
#[repr(C)]
struct Image {
    opaque: *mut c_void,
    version: u32,
    width: u32,
    height: u32,
    format: u32,
    flags: u32,
    colormap_entries: u32,
    warning_or_error: u32,
    message: [c_char; 64],
}

type Begin = unsafe extern "C" fn(*mut Image, *const c_char) -> c_int;
type Finish = unsafe extern "C" fn(*mut Image, *const c_void, *mut c_void, i32, *mut c_void) -> c_int;
type Write = unsafe extern "C" fn(*mut Image, *const c_char, c_int, *const c_void, i32, *const c_void) -> c_int;
type Free = unsafe extern "C" fn(*mut Image);

/// The order of the bytes of a pixel
#[derive(Clone, Copy)]
pub enum Pixels {
    Rgb = 0x02,
    Bgra = 0x13,
}

impl Pixels {
    fn size(self) -> usize {
        if matches!(self, Pixels::Rgb) { 3 } else { 4 }
    }
}

pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

fn function(name: &CStr) -> Option<*mut c_void> {
    // SAFETY: both get text that ends with a zero. dlopen gives the same library when it is loaded already.
    let found = unsafe {
        let library = dlopen(c"libpng16.so.16".as_ptr(), 2);
        if library.is_null() { null_mut() } else { dlsym(library, name.as_ptr()) }
    };
    (!found.is_null()).then_some(found)
}

fn image(width: u32, height: u32, format: u32) -> Image {
    Image { opaque: null_mut(), version: 1, width, height, format, flags: 0, colormap_entries: 0, warning_or_error: 0, message: [0; 64] }
}

pub fn read(file: &Path, order: Pixels) -> Option<Picture> {
    let path = CString::new(file.as_os_str().as_bytes()).ok()?;
    let (begin, finish) = (function(c"png_image_begin_read_from_file")?, function(c"png_image_finish_read")?);
    let free = function(c"png_image_free")?;
    // SAFETY: the types are those of png.h.
    let (begin, finish, free) = unsafe {
        (std::mem::transmute::<*mut c_void, Begin>(begin), std::mem::transmute::<*mut c_void, Finish>(finish), std::mem::transmute::<*mut c_void, Free>(free))
    };
    let mut image = image(0, 0, 0);
    // SAFETY: `pixels` has room for all rows, which have no gap between them. libpng frees its part when it fails.
    unsafe {
        if begin(&mut image, path.as_ptr()) == 0 {
            return None;
        }
        let (width, height) = (image.width as usize, image.height as usize);
        if width.max(height) > 16384 {
            free(&mut image);
            return None;
        }
        image.format = order as u32;
        let mut pixels = vec![0; width * height * order.size()];
        (finish(&mut image, null(), pixels.as_mut_ptr().cast(), 0, null_mut()) != 0).then_some(Picture { width, height, pixels })
    }
}

/// `picture` has its pixels in the order red, green, blue.
pub fn write(file: &Path, picture: &Picture) -> Option<()> {
    let path = CString::new(file.as_os_str().as_bytes()).ok()?;
    if picture.pixels.len() != picture.width * picture.height * 3 {
        return None;
    }
    // SAFETY: the type is that of png.h, and there are as many pixels as the size says.
    let written = unsafe {
        let write = std::mem::transmute::<*mut c_void, Write>(function(c"png_image_write_to_file")?);
        let mut image = image(picture.width as u32, picture.height as u32, Pixels::Rgb as u32);
        write(&mut image, path.as_ptr(), 0, picture.pixels.as_ptr().cast(), 0, null())
    };
    (written != 0).then_some(())
}

/// The part of the picture that fills a screen of this size without changing its shape: x, y, width, height
pub fn fitting(picture: (usize, usize), screen: (u32, u32)) -> [f64; 4] {
    let (width, height) = (picture.0 as f64, picture.1 as f64);
    let (across, down) = (f64::from(screen.0), f64::from(screen.1));
    let scale = (across / width).max(down / height);
    let (part_width, part_height) = ((across / scale).min(width), (down / scale).min(height));
    [(width - part_width) / 2.0, (height - part_height) / 2.0, part_width, part_height]
}

#[cfg(test)]
mod tests {
    use super::fitting;

    #[test]
    fn the_picture_fills_the_screen_and_keeps_its_shape() {
        assert_eq!(fitting((1920, 1280), (1280, 853)).map(f64::round), [0.0, 0.0, 1920.0, 1280.0]);
        let [x, y, width, height] = fitting((1920, 1280), (853, 1280));
        assert_eq!((x.round(), y, width.round(), height), (534.0, 0.0, 853.0, 1280.0));
    }
}
