//! Covers of songs and small pictures of videos, read one after another on a thread of their own

use crate::gtk::{self, Object};
use ashlar_native::{player, png};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

/// Sharp in the lists, and for the one that plays
pub const SMALL: i32 = 240;
pub const LARGE: i32 = 900;
/// So many are kept in the memory. In this size they are 20 MB.
const MOST: usize = 90;

type Key = (PathBuf, i32);
type Wanted = Arc<(Mutex<Vec<Key>>, Condvar)>;

pub struct Covers {
    wanted: Wanted,
    /// None when there is none
    read: RefCell<HashMap<Key, Option<Object>>>,
}

pub type Read = (Key, Option<png::Picture>);

impl Covers {
    /// `done` gets each one, and gives it to `keep`.
    pub fn new(done: impl Fn(Read) + 'static) -> Covers {
        let wanted = Wanted::default();
        let line = gtk::line(move |read| {
            done(read);
            true
        });
        if let Ok(line) = line {
            let wanted = wanted.clone();
            std::thread::spawn(move || {
                while let Some(key) = next(&wanted) {
                    let picture = player::cover(&key.0).and_then(|file| gtk::app::read_picture(&file, key.1));
                    line.send((key, picture));
                }
            });
        }
        Covers { wanted, read: RefCell::default() }
    }

    /// The outer None: it is not known yet, and will be read.
    pub fn of(&self, path: &Path, size: i32) -> Option<Option<Object>> {
        let key = (path.to_path_buf(), size);
        let known = self.read.borrow().get(&key).cloned();
        if known.is_none()
            && let Ok(mut wanted) = self.wanted.0.lock()
        {
            wanted.retain(|other| *other != key);
            wanted.push(key);
            self.wanted.1.notify_one();
        }
        known
    }

    pub fn keep(&self, (key, picture): Read) -> Option<Object> {
        let texture = picture.and_then(|picture| {
            let pixels: Vec<u8> = picture.pixels.chunks_exact(3).flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255]).collect();
            gtk::texture_from_pixels(picture.width, picture.height, &pixels)
        });
        let mut read = self.read.borrow_mut();
        if read.len() >= MOST {
            read.clear();
        }
        read.insert(key, texture.clone());
        texture
    }

    /// It is out of sight again.
    pub fn forget(&self, path: &Path) {
        if let Ok(mut wanted) = self.wanted.0.lock() {
            wanted.retain(|(other, size)| other != path || *size != SMALL);
        }
    }
}

/// What came into sight last comes first.
fn next(wanted: &Wanted) -> Option<Key> {
    let mut list = wanted.0.lock().ok()?;
    loop {
        if let Some(one) = list.pop() {
            return Some(one);
        }
        list = wanted.1.wait(list).ok()?;
    }
}
