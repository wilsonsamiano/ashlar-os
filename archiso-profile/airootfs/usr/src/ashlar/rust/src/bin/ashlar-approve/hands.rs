//! Whether somebody has really pressed something. Programs can tap on the screen, too, also an AI that helps the
//! user: such taps come from a device that exists only in software.

use std::ffi::{c_int, c_ulong};
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[repr(C)]
struct Waiting {
    fd: c_int,
    events: i16,
    happened: i16,
}

unsafe extern "C" {
    fn poll(files: *mut Waiting, count: c_ulong, ms: c_int) -> c_int;
}

/// The time, the kind, the code and the value
const EVENT: usize = 24;

/// Whether one of these events is a key, a button or a finger that goes down
fn is_press(events: &[u8]) -> bool {
    events.chunks_exact(EVENT).any(|event| event[16..18] == [1, 0] && event[20..24] == [1, 0, 0, 0])
}

pub struct Hands(Arc<Mutex<Option<Instant>>>);

fn devices() -> Vec<File> {
    let entries = fs::read_dir("/sys/class/input").into_iter().flatten().flatten();
    let real = entries.filter(|entry| {
        entry.file_name().to_string_lossy().starts_with("event")
            && fs::canonicalize(entry.path()).is_ok_and(|path| !path.to_string_lossy().contains("/virtual/input/"))
    });
    // No device may keep the window from opening.
    const NONBLOCK: i32 = 0o4000;
    real.filter_map(|entry| File::options().read(true).custom_flags(NONBLOCK).open(Path::new("/dev/input").join(entry.file_name())).ok()).collect()
}

impl Hands {
    pub fn watch() -> Self {
        let last = Arc::new(Mutex::new(None));
        let (seen, mut files) = (last.clone(), devices());
        std::thread::spawn(move || {
            let mut events = [0; EVENT * 64];
            while !files.is_empty() {
                let mut waiting: Vec<_> = files.iter().map(|file| Waiting { fd: file.as_raw_fd(), events: 1, happened: 0 }).collect();
                // SAFETY: the list is as long as it says, and its files stay open meanwhile.
                unsafe { poll(waiting.as_mut_ptr(), waiting.len() as c_ulong, -1) };
                let mut at = 0;
                files.retain_mut(|file| {
                    let happened = waiting[at].happened;
                    at += 1;
                    if happened == 0 {
                        return true;
                    }
                    let Ok(size @ 1..) = file.read(&mut events) else { return false }; // unplugged
                    if is_press(&events[..size]) {
                        *seen.lock().unwrap() = Some(Instant::now());
                    }
                    true
                });
            }
        });
        Self(last)
    }

    /// A tap counts when the finger lifts, so the press may be a moment ago.
    pub fn pressed_just_now(&self) -> bool {
        self.0.lock().unwrap().is_some_and(|last| last.elapsed() < Duration::from_millis(1200))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_a_press() {
        let event = |kind: u16, code: u16, value: i32| {
            [&[7; 16][..], &kind.to_le_bytes(), &code.to_le_bytes(), &value.to_le_bytes()].concat()
        };
        assert!(is_press(&[event(3, 53, 1), event(1, 330, 1), event(0, 0, 0)].concat()));
        // Let go, held down, moved, and nothing
        for events in [event(1, 330, 0), event(1, 30, 2), event(3, 0, 1), vec![]] {
            assert!(!is_press(&events));
        }
    }
}
