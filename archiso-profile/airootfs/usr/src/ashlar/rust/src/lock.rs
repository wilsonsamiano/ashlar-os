//! What the lock screen knows about the PIN. Settings stores its SHA-256.

use std::io::ErrorKind;
use std::path::Path;

/// As many digits as Settings allows
const LONGEST: usize = 12;

/// The digits that have been entered
#[derive(Default)]
pub struct Entry(String);

impl Entry {
    pub fn add(&mut self, digit: char) {
        if digit.is_ascii_digit() && self.0.len() < LONGEST {
            self.0.push(digit);
        }
    }

    pub fn remove_last(&mut self) {
        self.0.pop();
    }

    /// What was entered, which is empty from now on
    pub fn take(&mut self) -> String {
        std::mem::take(&mut self.0)
    }

    pub fn dots(&self) -> String {
        "•".repeat(self.0.len())
    }
}

/// Whether the tablet has a PIN. One that cannot be read counts: only a missing or empty file means that there is none.
pub fn has_pin(file: &Path) -> bool {
    match std::fs::read(file) {
        Ok(stored) => !stored.trim_ascii().is_empty(),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

pub fn is_right(file: &Path, entered: &str) -> bool {
    std::fs::read(file).is_ok_and(|stored| stored.trim_ascii() == sha256(entered.as_bytes()).as_bytes())
}

/// The SHA-256 of the data, written as sha256sum does it (FIPS 180-4)
pub fn sha256(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] =
        [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend((data.len() as u64 * 8).to_be_bytes());
    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.chunks_exact(4)) {
            *word = bytes.iter().fold(0, |word, byte| word << 8 | u32::from(*byte));
        }
        for i in 16..64 {
            let (a, b) = (w[i - 15], w[i - 2]);
            let s0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
            let s1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let first = h.wrapping_add(s1).wrapping_add(choice).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let second = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(first), c, b, a, first.wrapping_add(second));
        }
        for (sum, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *sum = sum.wrapping_add(value);
        }
    }
    state.iter().map(|word| format!("{word:08x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn sha256_is_that_of_the_system() {
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let file = std::env::temp_dir().join(format!("ashlar-sha-{}", std::process::id()));
        // Every PIN length, and those around the ends of a block
        for size in (0..=13).chain(54..=66).chain([119, 120, 128, 1000]) {
            let data: Vec<u8> = (0..size).map(|i| b'0' + (i * 7 % 10) as u8).collect();
            std::fs::write(&file, &data).unwrap();
            let done = Command::new("sha256sum").arg(&file).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&done.stdout).split(' ').next().unwrap(), sha256(&data), "{size}");
        }
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn only_the_right_pin_opens() {
        let file = std::env::temp_dir().join(format!("ashlar-pin-{}", std::process::id()));
        assert!(!has_pin(&file));
        assert!(!is_right(&file, ""));
        std::fs::write(&file, "\n").unwrap();
        assert!(!has_pin(&file));
        assert!(!is_right(&file, ""));
        std::fs::write(&file, sha256(b"2580") + "\n").unwrap(); // as Settings writes it
        assert!(has_pin(&file));
        assert!(is_right(&file, "2580"));
        for wrong in ["", "258", "25800", "0852", "2580\n"] {
            assert!(!is_right(&file, wrong), "{wrong}");
        }
        std::fs::remove_file(&file).unwrap();
        // Something that is there but cannot be read keeps the tablet locked.
        assert!(has_pin(&std::env::temp_dir()));
        assert!(!is_right(&std::env::temp_dir(), ""));
    }

    #[test]
    fn enters_digits() {
        let mut entry = Entry::default();
        "12a3".chars().for_each(|c| entry.add(c));
        entry.remove_last();
        assert_eq!(entry.dots(), "••");
        assert_eq!(entry.take(), "12");
        entry.remove_last();
        assert_eq!(entry.take(), "");
        "12345678901234".chars().for_each(|c| entry.add(c));
        assert_eq!(entry.take(), "123456789012");
    }
}
