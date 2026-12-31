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

/// Of three bytes for each pixel
impl Picture {
    /// Each square of this many pixels becomes one.
    pub fn smaller(&self, by: usize) -> Picture {
        let (width, height) = ((self.width / by).max(1), (self.height / by).max(1));
        let mut pixels = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for x in 0..width {
                for part in 0..3 {
                    let (rows, columns) = (y * by..((y + 1) * by).min(self.height), x * by..((x + 1) * by).min(self.width));
                    let count = rows.len() * columns.len();
                    let sum: usize = rows.flat_map(|row| columns.clone().map(move |column| (row, column)))
                        .map(|(row, column)| usize::from(self.pixels[(row * self.width + column) * 3 + part])).sum();
                    pixels.push((sum / count.max(1)) as u8);
                }
            }
        }
        Picture { width, height, pixels }
    }

    /// Darker when it is so bright on average that white words on it could not be read.
    pub fn dimmed(mut self, most: usize) -> Picture {
        let average = self.pixels.iter().map(|part| usize::from(*part)).sum::<usize>() / self.pixels.len().max(1);
        if average > most {
            self.pixels.iter_mut().for_each(|part| *part = (usize::from(*part) * most / average) as u8);
        }
        self
    }

    /// Each pixel becomes the average of those this far around it, twice, which looks like frosted glass.
    pub fn blurred(self, radius: usize) -> Picture {
        let Picture { width, height, mut pixels } = self;
        for _ in 0..2 {
            for (length, step, lines, next) in [(width, 1, height, width), (height, width, width, 1)] {
                for line in 0..lines {
                    let at = |i: usize| (line * next + i * step) * 3;
                    let before: Vec<[usize; 3]> = (0..length).map(|i| [0, 1, 2].map(|part| usize::from(pixels[at(i) + part]))).collect();
                    for i in 0..length {
                        let around = &before[i.saturating_sub(radius)..(i + radius + 1).min(length)];
                        for part in 0..3 {
                            pixels[at(i) + part] = (around.iter().map(|pixel| pixel[part]).sum::<usize>() / around.len()) as u8;
                        }
                    }
                }
            }
        }
        Picture { width, height, pixels }
    }
}

fn function(name: &CStr) -> Option<*mut c_void> {
    from_library(c"libpng16.so.16", name)
}

/// A function of a library that is loaded only now
pub(crate) fn from_library(library: &CStr, name: &CStr) -> Option<*mut c_void> {
    // SAFETY: both get text that ends with a zero. dlopen gives the same library when it is loaded already.
    let found = unsafe {
        let library = dlopen(library.as_ptr(), 2);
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
    write_with(file, picture, 0)
}

/// The same in a fraction of the time, for a larger file
pub fn write_fast(file: &Path, picture: &Picture) -> Option<()> {
    write_with(file, picture, 2) // PNG_IMAGE_FLAG_FAST
}

fn write_with(file: &Path, picture: &Picture, flags: u32) -> Option<()> {
    let path = CString::new(file.as_os_str().as_bytes()).ok()?;
    if picture.pixels.len() != picture.width * picture.height * 3 {
        return None;
    }
    // SAFETY: the type is that of png.h, and there are as many pixels as the size says.
    let written = unsafe {
        let write = std::mem::transmute::<*mut c_void, Write>(function(c"png_image_write_to_file")?);
        let mut image = image(picture.width as u32, picture.height as u32, Pixels::Rgb as u32);
        image.flags = flags;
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

    #[test]
    fn a_blurred_picture_keeps_its_size_and_light() {
        let pixels = (0..64 * 32).flat_map(|i| if i % 64 < 32 { [200, 100, 0] } else { [0, 100, 200] }).collect();
        let small = super::Picture { width: 64, height: 32, pixels }.smaller(4);
        assert_eq!((small.width, small.height, small.pixels.len()), (16, 8, 16 * 8 * 3));
        assert_eq!((&small.pixels[..3], &small.pixels[45..48]), (&[200, 100, 0][..], &[0, 100, 200][..]));
        let soft = small.blurred(2);
        assert_eq!((soft.width, soft.height, soft.pixels[1]), (16, 8, 100));
        assert!((60..140).contains(&soft.pixels[7 * 3]) && soft.pixels[0] > 180, "{:?}", &soft.pixels[..48]);
    }
}
