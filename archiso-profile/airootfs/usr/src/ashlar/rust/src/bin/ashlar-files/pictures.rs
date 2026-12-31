//! Small pictures of photos, read one after another on a thread of their own

use crate::gtk;
use ashlar_native::files::Entry;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::SystemTime;

/// Sharp on this screen across Compact, Medium and Large Grid views
const SIZE: i32 = 180;

pub struct Small {
    pub path: PathBuf,
    pub changed: Option<SystemTime>,
    pub width: usize,
    pub height: usize,
    /// RGBA
    pub pixels: Vec<u8>,
}

type Wanted = Arc<(Mutex<Vec<(PathBuf, Option<SystemTime>)>>, Condvar)>;

pub struct Reader(Wanted);

impl Reader {
    /// `done` gets every picture that could be read, on this thread.
    pub fn new(done: impl Fn(Small) + 'static) -> Reader {
        let wanted = Wanted::default();
        let line = gtk::line(move |small| {
            done(small);
            true
        });
        if let Ok(line) = line {
            let wanted = wanted.clone();
            std::thread::spawn(move || {
                loop {
                    let Some((path, changed)) = next(&wanted) else { return };
                    if let Some(picture) = gtk::app::read_picture(&path, SIZE) {
                        let pixels = picture.pixels.chunks_exact(3).flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255]).collect();
                        line.send(Small { path, changed, width: picture.width, height: picture.height, pixels });
                    }
                }
            });
        }
        Reader(wanted)
    }

    pub fn want(&self, entry: &Entry) {
        if let Ok(mut wanted) = self.0.0.lock() {
            wanted.push((entry.path.clone(), entry.changed));
            self.0.1.notify_one();
        }
    }

    /// It is out of sight again.
    pub fn forget(&self, path: &std::path::Path) {
        if let Ok(mut wanted) = self.0.0.lock() {
            wanted.retain(|(other, _)| other != path);
        }
    }
}

/// What was scrolled into sight last comes first.
fn next(wanted: &Wanted) -> Option<(PathBuf, Option<SystemTime>)> {
    let mut list = wanted.0.lock().ok()?;
    loop {
        if let Some(one) = list.pop() {
            return Some(one);
        }
        list = wanted.1.wait(list).ok()?;
    }
}
