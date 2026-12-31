//! Reads pictures on threads of their own, so that a finger never has to wait for one.

use crate::gtk;
use crate::gtk::app::{Pixels, play_picture, read_pixels};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Enough for the whole screen of our devices
pub const SCREEN: i32 = 1920;

pub struct Done {
    pub path: PathBuf,
    /// None when it cannot be read
    pub pixels: Option<Pixels>,
    /// A frame of one that moves
    pub moving: bool,
}

#[derive(Default)]
struct Work {
    wanted: Vec<(PathBuf, i32)>,
    now: Option<(PathBuf, i32)>,
}

pub struct Reader {
    work: Arc<(Mutex<Work>, Condvar)>,
    line: Option<gtk::Line<Done>>,
}

fn is(path: &Path, endings: &[&str]) -> bool {
    path.extension().is_some_and(|end| endings.contains(&end.to_string_lossy().to_lowercase().as_str()))
}

impl Reader {
    pub fn new(done: impl Fn(Done) + 'static) -> Reader {
        let work: Arc<(Mutex<Work>, Condvar)> = Arc::default();
        let line = gtk::line(move |read| {
            done(read);
            true
        });
        let line = line.inspect_err(|error| eprintln!("ashlar-pictures: {error}")).ok();
        if let Some(line) = line.clone() {
            let work = work.clone();
            std::thread::spawn(move || {
                while let Some((path, most)) = next(&work) {
                    let drawing = is(&path, &["svg"]);
                    let pixels = read_pixels(&path, if drawing { SCREEN } else { most }, drawing);
                    line.send(Done { path, pixels, moving: false });
                }
            });
        }
        Reader { work, line }
    }

    /// Reads these next, in this order, and nothing else that was asked for before.
    pub fn want(&self, wanted: Vec<(PathBuf, i32)>) {
        if let Ok(mut work) = self.work.0.lock() {
            work.wanted = wanted.into_iter().filter(|one| work.now.as_ref() != Some(one)).collect();
            self.work.1.notify_one();
        }
    }

    /// Begins to move a picture that does, such as a GIF.
    pub fn play(&self, path: &Path) -> Option<Film> {
        let line = self.line.clone().filter(|_| is(path, &["gif", "webp"]))?;
        let film = Film(Arc::default());
        let (path, state) = (path.to_path_buf(), film.0.clone());
        std::thread::spawn(move || {
            play_picture(&path, |pixels, stays| {
                state.waiting.store(true, Ordering::Relaxed);
                line.send(Done { path: path.clone(), pixels: Some(pixels), moving: true });
                std::thread::sleep(Duration::from_millis(stays));
                // Nobody sees it now: it goes on when the window is drawn again.
                while state.waiting.load(Ordering::Relaxed) && !state.over.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                !state.over.load(Ordering::Relaxed)
            });
        });
        Some(film)
    }
}

fn next(work: &(Mutex<Work>, Condvar)) -> Option<(PathBuf, i32)> {
    let mut state = work.0.lock().ok()?;
    state.now = None;
    while state.wanted.is_empty() {
        state = work.1.wait(state).ok()?;
    }
    let one = state.wanted.remove(0);
    state.now = Some(one.clone());
    Some(one)
}

#[derive(Default)]
struct Playing {
    waiting: AtomicBool,
    over: AtomicBool,
}

/// A picture that moves until this is dropped
pub struct Film(Arc<Playing>);

impl Film {
    /// The last frame is on the screen.
    pub fn seen(&self) -> impl Fn() + 'static {
        let state = self.0.clone();
        move || state.waiting.store(false, Ordering::Relaxed)
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        self.0.over.store(true, Ordering::Relaxed);
    }
}
