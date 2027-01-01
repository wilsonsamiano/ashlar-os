//! Settings → Security & PIN → Finger: saving fingers in the fingerprint reader and deleting them (../finger.rs).

use crate::app::{button, note};
use crate::gtk::{self, Object};
use ashlar_native::{approve, finger, output};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// About as many touches as the reader needs
const TOUCHES: usize = 12;

enum News {
    Text(String),
    Ended(bool),
}

/// What the user is told for a word of `ashlar-finger enroll`
fn advice(word: &str, rest: &str) -> Option<String> {
    match word {
        "calibrating" => Some("Keep your finger off the sensor for a moment…".into()),
        "touch" if rest == "0" => Some("Touch the sensor for a second and lift your finger again. Move it a little each time".into()),
        "touch" => Some(format!("Good. Again ({rest} of about {TOUCHES})")),
        "again" => Some("Not read. Touch it again, for a second".into()),
        "Nothing" => Some(format!("Nothing {rest}")), // It needs the PIN.
        _ => None,
    }
}

fn says() -> &'static str {
    if finger::is_saved() { "Set up ✓  Touch the sensor to unlock the screen." } else { "Unlocks the screen when you touch the sensor" }
}

/// The text of the line, and its buttons
pub fn parts() -> (Object, Object) {
    let text = note(says());
    let busy = Rc::new(Cell::new(false));
    let remove = button("Remove All", || {}).class("ends");
    remove.show(finger::is_saved());
    // Once the page is gone nobody wants to save a finger anymore.
    let wanted = Rc::new(Arc::new(()));
    let (shown, is_busy, other) = (text.clone(), busy.clone(), remove.clone());
    let add = button("Add Finger", move || {
        if is_busy.replace(true) {
            return;
        }
        shown.set_text("Enter your PIN first");
        let (label, is_busy, other) = (shown.clone(), is_busy.clone(), other.clone());
        let last = Cell::new(false);
        let line = gtk::line(move |news| {
            match news {
                News::Text(text) => {
                    last.set(text.starts_with("Nothing"));
                    label.set_text(&text);
                }
                News::Ended(done) => {
                    is_busy.set(false);
                    other.show(finger::is_saved());
                    if done {
                        label.set_text("Saved ✓  This finger now unlocks the screen.");
                    } else if !last.get() {
                        label.set_text("The finger was not saved. Try again.");
                    }
                }
            }
            true
        });
        let Ok(line) = line else { return };
        let wanted = Arc::downgrade(&wanted);
        std::thread::spawn(move || {
            let done = finger::follow("finger-enroll", |word, rest| {
                if let Some(text) = advice(word, rest) {
                    line.send(News::Text(text));
                }
                wanted.strong_count() > 0
            });
            line.send(News::Ended(done));
        });
    });
    let (shown, this) = (text.clone(), remove.clone());
    remove.on("clicked", move |_| {
        if !busy.replace(true) {
            let (shown, this, busy) = (shown.clone(), this.clone(), busy.clone());
            gtk::in_background(|| output(120, &["sudo", "-n", approve::PROGRAM, "finger-remove"]), move |_| {
                busy.set(false);
                this.show(finger::is_saved());
                shown.set_text(if finger::is_saved() { "Your fingers were not removed." } else { "Removed" });
            });
        }
        true
    });
    (text, gtk::row(8).with(&remove).with(&add))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_has_words() {
        assert_eq!(advice("touch", "3").unwrap(), "Good. Again (3 of about 12)");
        assert_eq!(advice("Nothing", "was changed: this needs your PIN.").unwrap(), "Nothing was changed: this needs your PIN.");
        assert_eq!(advice("wait", ""), None);
    }
}
