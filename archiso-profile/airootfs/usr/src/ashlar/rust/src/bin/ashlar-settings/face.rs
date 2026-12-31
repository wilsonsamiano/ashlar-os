//! Settings → Security & PIN → Face: the window that shows what the camera sees while a face is saved. The camera is
//! used by `faceunlock enroll` (../faceunlock.rs), which runs as root after the PIN and sends the pictures. They are
//! only shown, never kept.

use crate::app::{button, note};
use crate::gtk::{self, Align, Fit, Object};
use ashlar_native::approve;
use ashlar_native::approve::Answer;
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader};
use std::process::{ChildStdout, Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;

/// As many as `faceunlock` saves
const SAMPLES: usize = 8;

/// A picture as `faceunlock` sends it
#[derive(Debug, PartialEq)]
struct Picture {
    width: usize,
    height: usize,
    samples: usize,
    is_far: bool,
    /// Middle and width of the face in parts of the picture's width. The width is 0 when there is none.
    face: [f32; 3],
    points: Vec<u8>,
}

enum News {
    Picture(Picture),
    /// Whether the face was saved, and the last words of the program
    Ended(bool, String),
}

/// The next picture. Other lines go to `words`. None at the end
fn next(from: &mut impl BufRead, words: &mut String) -> Option<Picture> {
    loop {
        let mut line = String::new();
        if from.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let Some(about) = line.strip_prefix("picture ") else {
            if !line.trim().is_empty() {
                *words = line.trim().into();
            }
            continue;
        };
        let numbers: Vec<f32> = about.split_whitespace().map_while(|number| number.parse().ok()).collect();
        let [width, height, samples, far, x, y, face] = numbers[..] else { return None };
        let (width, height) = (width as usize, height as usize);
        if width == 0 || height == 0 || width > 2000 || height > 2000 {
            return None;
        }
        let mut points = vec![0; width * height];
        from.read_exact(&mut points).ok()?;
        return Some(Picture { width, height, samples: samples as usize, is_far: far > 0.0, face: [x, y, face], points });
    }
}

impl Picture {
    /// As in a mirror, with a frame around the face
    fn pixels(&self) -> Vec<u8> {
        let mut pixels = Vec::with_capacity(self.points.len() * 4);
        for row in self.points.chunks_exact(self.width) {
            pixels.extend(row.iter().rev().flat_map(|point| [*point, *point, *point, 255]));
        }
        let [x, y, face] = self.face.map(|part| part * self.width as f32);
        if face > 0.0 {
            let color = if self.is_far { [235, 190, 90, 255] } else { [110, 210, 140, 255] };
            let (x, half) = (self.width as f32 - x, face * 0.75);
            for at in 0..self.points.len() {
                let (across, down) = (((at % self.width) as f32 - x).abs(), ((at / self.width) as f32 - y).abs());
                if (half - 2.0..=half).contains(&across.max(down)) {
                    pixels[at * 4..][..4].copy_from_slice(&color);
                }
            }
        }
        pixels
    }

    fn advice(&self) -> &'static str {
        match self.face {
            [.., 0.0] => "Look at the camera, with your whole face in the picture",
            _ if self.is_far => "Come a little closer",
            _ => "Good. Keep looking at the camera",
        }
    }
}

/// Reads what `faceunlock` sends until it ends or nobody wants it anymore.
fn receive(from: ChildStdout, mut show: impl FnMut(Picture) -> bool) -> String {
    let (mut from, mut words) = (BufReader::new(from), String::new());
    while let Some(picture) = next(&mut from, &mut words) {
        if !show(picture) {
            break;
        }
    }
    words
}

struct Window {
    window: Object,
    picture: Object,
    advice: Object,
    meter: Object,
    close: Object,
    has_pictures: Cell<bool>,
    /// Gone together with the window: the thread that reads the pictures then stops, and `faceunlock` with it.
    wanted: Arc<()>,
}

impl Window {
    fn receive(&self, news: News) {
        match news {
            News::Picture(picture) => {
                if let Some(texture) = gtk::texture_from_pixels(picture.width, picture.height, &picture.pixels()) {
                    self.picture.set_picture(&texture);
                }
                self.has_pictures.set(true);
                self.meter.set_meter(picture.samples as f64 / SAMPLES as f64);
                self.advice.set_text(picture.advice());
            }
            News::Ended(done, words) => {
                self.close.set_button_text("Close");
                if done {
                    self.meter.set_meter(1.0);
                    self.advice.set_text("Done ✓  Your face now unlocks the tablet.");
                } else if words.is_empty() && self.has_pictures.get() {
                    self.advice.set_text("Your face could not be seen clearly enough. Close this and try again, facing the camera.");
                } else {
                    let otherwise = "The infrared camera did not start. Close this and try again.";
                    self.advice.set_text(if words.is_empty() { otherwise } else { &words });
                }
            }
        }
    }
}

thread_local! {
    /// The open window. There is only one, as there is only one camera.
    static OPEN: RefCell<Option<Rc<Window>>> = const { RefCell::new(None) };
}

fn end() {
    if let Some(open) = OPEN.take() {
        open.window.destroy();
    }
}

/// Asks for the PIN, then shows the camera until the face is saved.
pub fn set_up() {
    if let Some(open) = OPEN.with_borrow(Clone::clone) {
        return open.window.present();
    }
    let window = gtk::app::window("Set Up Face Unlock", 420, 520).size(340, 420);
    let shown = Rc::new(Window {
        window: window.clone(),
        picture: gtk::picture_empty(Fit::Contain).class("face-picture").hexpand().vexpand(),
        advice: note("Enter your PIN first").halign(Align::Center),
        meter: gtk::meter(),
        close: button("Cancel", end),
        has_pictures: Cell::new(false),
        wanted: Arc::new(()),
    });
    let parts = gtk::column(12).class("settings-content").margins(6, 16, 16).vexpand();
    let parts = parts.with(&shown.picture).with(&shown.meter).with(&shown.advice).with(&shown.close.clone().halign(Align::Center));
    let header = gtk::app::header_bar(&gtk::label("Set Up Face Unlock").class("heading"));
    window.set_content(&gtk::column(0).with(&header).with(&parts));
    window.on("close-request", |_| {
        end();
        true
    });
    window.present();
    let (there, wanted) = (Rc::downgrade(&shown), Arc::downgrade(&shown.wanted));
    OPEN.set(Some(shown));
    let line = gtk::line(move |news| there.upgrade().is_some_and(|window| {
        window.receive(news);
        true
    }));
    let Ok(line) = line else { return end() };
    std::thread::spawn(move || {
        let started = Command::new("sudo").args(["-n", approve::PROGRAM, "face-enroll"]).stdin(Stdio::null()).stdout(Stdio::piped()).spawn();
        let Ok(mut program) = started else { return line.send(News::Ended(false, String::new())) };
        let words = program.stdout.take().map(|from| receive(from, |picture| {
            line.send(News::Picture(picture));
            wanted.strong_count() > 0
        }));
        let done = program.wait().is_ok_and(|status| status.success());
        line.send(News::Ended(done, words.unwrap_or_default()));
    });
}

/// Whether the camera recognizes the user now. Takes a few seconds
pub fn is_recognized() -> bool {
    approve::ask("face-check", "").is_some_and(|answer| Answer::read(&answer) == Some(Answer::Right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_told_from_words() {
        let mut sent = b"Hello\npicture 4 2 3 1 0.5 0.25 0.5\n".to_vec();
        sent.extend([1, 2, 3, 4, 10, 20, 30, 40]);
        sent.extend(b"Nothing was changed\n");
        let (mut from, mut words) = (&sent[..], String::new());
        let picture = next(&mut from, &mut words).unwrap();
        assert_eq!((picture.samples, picture.is_far, picture.advice()), (3, true, "Come a little closer"));
        assert_eq!(picture.points, [1, 2, 3, 4, 10, 20, 30, 40]);
        assert_eq!((next(&mut from, &mut words), words.as_str()), (None, "Nothing was changed"));
        assert_eq!(next(&mut &b"picture 9999999 9999999 0 0 0 0 0\n"[..], &mut words), None);
        let plain = Picture { face: [0.0; 3], ..picture };
        assert_eq!(plain.pixels()[..8], [4, 4, 4, 255, 3, 3, 3, 255]);
    }
}
