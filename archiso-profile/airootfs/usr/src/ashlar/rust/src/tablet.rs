//! The keyboard cover. While it is off or folded back, the tablet reports SW_TABLET_MODE.
//!
//! The on-screen keyboard is not a cover. The built-in AT keyboard also stays listed when the
//! cover is gone, so the taskbar follows this switch and not either of those.

use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// The cover is closed.
pub const SW_LID: u16 = 0;
/// linux/input-event-codes.h. Bit 1 of the switch bitmap. The lid is bit 0.
pub const SW_TABLET_MODE: u16 = 1;

const O_NONBLOCK: i32 = 0o4000;

/// Whether `text` is a sysfs capability bitmap (`capabilities/sw`) with this bit set.
/// The last word is the lowest one: "2" is this switch, "1" is only the lid.
pub fn bitmap_has(text: &str, bit: u16) -> bool {
    let words: Vec<u64> = text.split_whitespace().filter_map(|word| u64::from_str_radix(word, 16).ok()).collect();
    let Some(index) = words.len().checked_sub(1 + usize::from(bit / 64)) else { return false };
    words[index] & (1 << (bit % 64)) != 0
}

/// Whether this switch is on in the bytes from EVIOCGSW.
pub fn switch_on(bits: &[u8], code: u16) -> bool {
    bits.get(usize::from(code / 8)).is_some_and(|byte| byte & (1 << (code % 8)) != 0)
}

/// Glass Desktop keeps the taskbar while a keyboard is there to use it.
/// Tile Mode, a game, and a cover that is off or folded back leave it away.
pub fn show_taskbar(desktop: bool, game: bool, keyboard_away: bool) -> bool {
    desktop && !game && !keyboard_away
}

/// True when the cover is off or folded back. False when it is on, or when this machine has no
/// cover switch to ask.
pub fn keyboard_away() -> bool {
    cover_is_away().unwrap_or(false)
}

/// Every input device that reports the cover switch.
pub fn cover_switches() -> Vec<PathBuf> {
    devices_with(SW_TABLET_MODE)
}

/// What tells that the cover is closed
pub fn lid_switch() -> Option<PathBuf> {
    devices_with(SW_LID).into_iter().next()
}

pub fn is_closed(file: &File) -> bool {
    pressed(file, SW_LID).unwrap_or(false)
}

fn devices_with(switch: u16) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir("/sys/class/input") else { return Vec::new() };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("event") {
            continue;
        }
        let caps = fs::read_to_string(format!("/sys/class/input/{name}/device/capabilities/sw")).unwrap_or_default();
        if bitmap_has(&caps, switch) {
            found.push(PathBuf::from(format!("/dev/input/{name}")));
        }
    }
    found
}

pub fn open_event(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path)
}

/// None when this tablet has no cover switch, or it cannot be read.
pub fn cover_is_away() -> Option<bool> {
    let switches = cover_switches();
    if switches.is_empty() {
        return None;
    }
    let mut away = false;
    let mut saw = false;
    for path in switches {
        let Ok(file) = open_event(&path) else { continue };
        let Ok(on) = switch_pressed(&file) else { continue };
        saw = true;
        away |= on;
    }
    saw.then_some(away)
}

fn switch_pressed(file: &File) -> std::io::Result<bool> {
    pressed(file, SW_TABLET_MODE)
}

fn pressed(file: &File, switch: u16) -> std::io::Result<bool> {
    unsafe extern "C" {
        fn ioctl(fd: i32, request: u64, ...) -> i32;
    }
    let mut bits = [0u8; 16];
    // EVIOCGSW(16): _IOC(_IOC_READ, 'E', 0x1b, 16)
    let request = (2u64 << 30) | (16 << 16) | (u64::from(b'E') << 8) | 0x1b;
    // SAFETY: the kernel writes the switch bitmap into `bits` and nothing past it.
    let done = unsafe { ioctl(file.as_raw_fd(), request, bits.as_mut_ptr()) };
    if done < 0 { Err(std::io::Error::last_os_error()) } else { Ok(switch_on(&bits, switch)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cover_switch_is_its_own_bit() {
        assert!(bitmap_has("2", SW_TABLET_MODE));
        assert!(bitmap_has("100 2", SW_TABLET_MODE));
        assert!(!bitmap_has("1", SW_TABLET_MODE));
        assert!(!bitmap_has("4", SW_TABLET_MODE));
        assert!(!bitmap_has("10", SW_TABLET_MODE));
        assert!(!bitmap_has("140", SW_TABLET_MODE));
        assert!(!bitmap_has("", SW_TABLET_MODE));
        assert!(switch_on(&[0x02, 0], SW_TABLET_MODE));
        assert!(!switch_on(&[0x01], SW_TABLET_MODE));
        assert!(!switch_on(&[], SW_TABLET_MODE));
    }

    #[test]
    fn the_taskbar_needs_a_keyboard() {
        assert!(show_taskbar(true, false, false));
        assert!(!show_taskbar(true, false, true));
        assert!(!show_taskbar(false, false, false));
        assert!(!show_taskbar(true, true, false));
        assert!(!show_taskbar(true, true, true));
    }
}
