//! The keyboard cover. While it is off or folded back, the tablet reports SW_TABLET_MODE.
//!
//! The on-screen keyboard is not a cover. The built-in AT keyboard also stays listed when the
//! cover is gone, so the taskbar follows this switch and not either of those.

/// linux/input-event-codes.h. Bit 1 of the switch bitmap. The lid is bit 0.
pub const SW_TABLET_MODE: u16 = 1;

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
