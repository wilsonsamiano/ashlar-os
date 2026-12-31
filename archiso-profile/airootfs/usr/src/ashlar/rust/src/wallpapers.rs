//! The backgrounds that come with AshlarOS: `<id>.jpg` in this folder, and `<id>-night.jpg` for the night where there is one.
//! Without one, the picture of the day is shown in moonlight. Previews for Settings are in `small`.

use crate::png::{Picture, from_library};
use std::ffi::{c_int, c_ulong, c_void};
use std::fs;
use std::path::{Path, PathBuf};

pub const FOLDER: &str = "/usr/share/ashlar/wallpapers";

/// Their files and names. The first one is what a new installation shows.
pub const ALL: [(&str, &str); 9] = [
    ("garden", "Garden Paradise"),
    ("fuji", "Fuji"),
    ("hills", "Chocolate Hills"),
    ("lake", "Vista"),
    ("meadow", "Experience"),
    ("waves", "Hawaii Waves"),
    ("san-diego", "San Diego at Night"),
    ("cosmos", "Cosmos"),
    ("planets", "Solar System"),
];

/// How bright a picture may be on average at night, of 255
const NIGHT: usize = 52;

pub fn is_known(id: &str) -> bool {
    ALL.iter().any(|(known, _)| *known == id)
}

pub fn preview(id: &str) -> PathBuf {
    Path::new(FOLDER).join("small").join(format!("{id}.jpg"))
}

/// The picture as it is in the file, and whether it was made for this time of the day
pub fn original(id: &str, day: bool) -> Option<(Picture, bool)> {
    if !is_known(id) {
        return None;
    }
    let file = |end: &str| read_jpeg(&Path::new(FOLDER).join(format!("{id}{end}.jpg")));
    let night = if day { None } else { file("-night") };
    night.map(|picture| (picture, true)).or_else(|| Some((file("")?, day)))
}

/// The picture as it is shown
pub fn read(id: &str, day: bool) -> Option<Picture> {
    let (picture, fits) = original(id, day)?;
    Some(if fits { picture } else { moonlight(picture) })
}

/// Darker and a little bluer. A picture that is dark already stays as it is.
fn moonlight(mut picture: Picture) -> Picture {
    let average = picture.pixels.iter().map(|part| usize::from(*part)).sum::<usize>() / picture.pixels.len().max(1);
    if average > NIGHT {
        for pixel in picture.pixels.chunks_exact_mut(3) {
            for (part, tint) in pixel.iter_mut().zip([84, 98, 118]) {
                *part = (usize::from(*part) * NIGHT * tint / (average * 100)).min(255) as u8;
            }
        }
    }
    picture
}

type Init = unsafe extern "C" fn() -> *mut c_void;
type Header = unsafe extern "C" fn(*mut c_void, *const u8, c_ulong, *mut c_int, *mut c_int, *mut c_int, *mut c_int) -> c_int;
type Decompress = unsafe extern "C" fn(*mut c_void, *const u8, c_ulong, *mut u8, c_int, c_int, c_int, c_int, c_int) -> c_int;
type Destroy = unsafe extern "C" fn(*mut c_void) -> c_int;

/// Red, green and blue of a JPEG, with libturbojpeg, which GTK brings along
pub fn read_jpeg(file: &Path) -> Option<Picture> {
    let content = fs::read(file).ok()?;
    let find = |name| from_library(c"libturbojpeg.so.0", name);
    // SAFETY: the types are those of turbojpeg.h.
    let (init, header, decompress, destroy) = unsafe {
        (
            std::mem::transmute::<*mut c_void, Init>(find(c"tjInitDecompress")?),
            std::mem::transmute::<*mut c_void, Header>(find(c"tjDecompressHeader3")?),
            std::mem::transmute::<*mut c_void, Decompress>(find(c"tjDecompress2")?),
            std::mem::transmute::<*mut c_void, Destroy>(find(c"tjDestroy")?),
        )
    };
    // SAFETY: `pixels` has room for all rows without a gap, and the reader is given back in every case.
    unsafe {
        let reader = init();
        if reader.is_null() {
            return None;
        }
        let size = content.len() as c_ulong;
        let (mut width, mut height, mut parts, mut colors) = (0, 0, 0, 0);
        let mut picture = None;
        if header(reader, content.as_ptr(), size, &mut width, &mut height, &mut parts, &mut colors) == 0
            && (1..=16384).contains(&width) && (1..=16384).contains(&height)
        {
            let mut pixels = vec![0; width as usize * height as usize * 3];
            // Format 0 is red, green, blue.
            if decompress(reader, content.as_ptr(), size, pixels.as_mut_ptr(), width, 0, height, 0, 0) == 0 {
                picture = Some(Picture { width: width as usize, height: height as usize, pixels });
            }
        }
        destroy(reader);
        picture
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_night_a_bright_picture_gets_dark_and_a_dark_one_stays() {
        let of = |light: u8| Picture { width: 8, height: 8, pixels: vec![light; 192] };
        let night = moonlight(of(200)).pixels;
        assert!(night[0] < night[1] && night[1] < night[2] && night[2] < 70, "{:?}", &night[..3]);
        assert_eq!(moonlight(of(40)).pixels, of(40).pixels);
    }

    #[test]
    fn only_our_own_pictures_have_a_name() {
        assert!(is_known("garden") && !is_known("own") && !is_known("theme") && !is_known("../garden"));
        assert!(original("../garden", true).is_none() && read_jpeg(Path::new("/dev/null")).is_none());
    }
}
