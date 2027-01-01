//! What the lock screen knows about the PIN: how it is stored, and how long to wait after wrong ones.
//!
//! Settings stores it as `pbkdf2-sha256$<rounds>$<salt>$<hash>` (RFC 8018). Checking one takes this tablet a
//! moment, so somebody with a copy of the file cannot go through all PINs in an instant. Older versions stored the
//! plain SHA-256. That still opens, and is replaced the first time it does.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

/// The digit on a key of the keyboard (its GDK number). Without Num Lock the number pad sends End, Down and so on, but
/// where a PIN is entered it can only mean digits.
pub fn digit(key: u32) -> Option<char> {
    /// 0 to 9 without Num Lock: Insert, End, Down, Page Down, Left, Begin, Right, Home, Up, Page Up of the number pad
    const WITHOUT: [u32; 10] = [0xff9e, 0xff9c, 0xff99, 0xff9b, 0xff96, 0xff9d, 0xff98, 0xff95, 0xff97, 0xff9a];
    let number = match key {
        0x30..=0x39 => key - 0x30,
        0xffb0..=0xffb9 => key - 0xffb0,
        _ => WITHOUT.iter().position(|other| *other == key)? as u32,
    };
    char::from_digit(number, 10)
}

/// Whether the tablet has a PIN. One that cannot be read counts: only a missing or empty file means that there is none.
pub fn has_pin(file: &Path) -> bool {
    match std::fs::read(file) {
        Ok(stored) => !stored.trim_ascii().is_empty(),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

pub fn is_right(file: &Path, entered: &str) -> bool {
    std::fs::read_to_string(file).is_ok_and(|stored| matches(stored.trim(), entered))
}

const KIND: &str = "pbkdf2-sha256";
/// About a third of a second on this tablet
const ROUNDS: u32 = if cfg!(test) { 1000 } else { 300_000 };

fn matches(stored: &str, entered: &str) -> bool {
    let Some(rest) = stored.strip_prefix(KIND) else {
        return !entered.is_empty() && same(stored, &sha256(entered.as_bytes()));
    };
    let parts: Vec<_> = rest.split('$').collect();
    let &["", rounds, salt, hash] = &parts[..] else { return false };
    // More rounds than anybody would store would only keep the lock screen busy.
    let rounds = rounds.parse().ok().filter(|rounds| (1..=ROUNDS * 20).contains(rounds));
    rounds.is_some_and(|rounds| same(hash, &hex(&pbkdf2(entered.as_bytes(), salt.as_bytes(), rounds))))
}

/// Takes equally long wherever the first difference is
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |wrong, (a, b)| wrong | (a ^ b)) == 0
}

/// Whether the PIN is still stored the old way
pub fn is_old(file: &Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|stored| !stored.trim().is_empty() && !stored.starts_with(KIND))
}

/// Stores the PIN. The file is there completely or not at all, and only the user can read it.
pub fn store(file: &Path, pin: &str) -> std::io::Result<()> {
    let mut salt = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut salt)?;
    let salt: String = salt.iter().map(|byte| format!("{byte:02x}")).collect();
    let line = format!("{KIND}${ROUNDS}${salt}${}\n", hex(&pbkdf2(pin.as_bytes(), salt.as_bytes(), ROUNDS)));
    // Nobody could unlock with a PIN that is stored wrong.
    if !matches(line.trim(), pin) {
        return Err(std::io::Error::other("the PIN does not match what would be stored"));
    }
    write_whole(file, &line)
}

pub fn write_whole(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut new = file.as_os_str().to_owned();
    new.push(format!(".new-{}", std::process::id()));
    let new = PathBuf::from(new);
    let _ = std::fs::remove_file(&new);
    let write = || {
        let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
        out.write_all(text.as_bytes())?;
        out.sync_all()?;
        std::fs::rename(&new, file)
    };
    write().inspect_err(|_| drop(std::fs::remove_file(&new)))
}

// ---- Wrong PINs

/// So many wrong PINs cost nothing: anybody can mistype.
const FREE: u32 = 5;

/// How long to wait after that many wrong PINs in a row
fn wait_after(wrong: u32) -> Duration {
    Duration::from_secs(match wrong {
        0..FREE => 0,
        FREE => 30,
        6 => 60,
        7 => 5 * 60,
        _ => 15 * 60,
    })
}

/// Counts the wrong PINs since the last unlock. The number is in a file, so that neither a crash nor a restart
/// gives anybody new guesses.
pub struct Tries {
    file: PathBuf,
    wrong: u32,
    last: SystemTime,
}

impl Tries {
    pub fn load(file: PathBuf) -> Self {
        let saved = std::fs::read_to_string(&file).unwrap_or_default();
        let mut words = saved.split_whitespace();
        let wrong = words.next().and_then(|word| word.parse().ok()).unwrap_or(0);
        let last = words.next().and_then(|word| word.parse().ok()).unwrap_or(0);
        Self { file, wrong, last: UNIX_EPOCH.checked_add(Duration::from_secs(last)).unwrap_or(UNIX_EPOCH) }
    }

    /// What is left to wait before the next PIN
    pub fn wait(&self, now: SystemTime) -> Duration {
        let wait = wait_after(self.wrong);
        // After a restart the clock may be behind until it is set. That must not make anybody wait for longer.
        wait.saturating_sub(now.duration_since(self.last).unwrap_or_default())
    }

    /// To be called before a PIN is checked, so that switching the tablet off during the check does not help
    pub fn count(&mut self, now: SystemTime) {
        (self.wrong, self.last) = (self.wrong.saturating_add(1), now);
        let seconds = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        if let Err(error) = write_whole(&self.file, &format!("{} {seconds}\n", self.wrong)) {
            eprintln!("Could not save the number of wrong PINs: {error}");
        }
    }

    pub fn forget(&mut self) {
        self.wrong = 0;
        let _ = std::fs::remove_file(&self.file);
    }
}

/// "Try again in 4:05"
pub fn wait_text(wait: Duration) -> String {
    let seconds = wait.as_millis().div_ceil(1000);
    format!("Try again in {}:{:02}", seconds / 60, seconds % 60)
}

// ---- SHA-256

/// The state of a SHA-256 before the first block
const START: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];

fn hex(state: &[u32; 8]) -> String {
    state.iter().map(|word| format!("{word:08x}")).collect()
}

/// PBKDF2 with HMAC-SHA-256, for one hash of 32 bytes. The password is a PIN, so it always fits into one block.
fn pbkdf2(password: &[u8], salt: &[u8], rounds: u32) -> [u32; 8] {
    // Both halves of an HMAC start with a block that depends only on the password.
    let start = |with: u8| {
        let mut block = [with; 64];
        block.iter_mut().zip(password).for_each(|(byte, letter)| *byte ^= letter);
        let mut state = START;
        add_block(&mut state, &block);
        state
    };
    assert!(password.len() <= 64);
    let (inner, outer) = (start(0x36), start(0x5c));
    let bytes = |state: [u32; 8]| state.map(u32::to_be_bytes).concat();
    let hmac = |message: &[u8]| {
        let first = finish(inner, 64, message);
        finish(outer, 64, &bytes(first))
    };
    let mut last = hmac(&[salt, &1u32.to_be_bytes()].concat());
    let mut result = last;
    // From here on every message is a hash, which fits into one block with its padding.
    let mut block = [0u8; 64];
    block[32] = 0x80;
    block[56..].copy_from_slice(&((64 + 32) * 8u64).to_be_bytes());
    for _ in 1..rounds {
        for start in [inner, outer] {
            block.chunks_exact_mut(4).zip(last).for_each(|(bytes, word)| bytes.copy_from_slice(&word.to_be_bytes()));
            last = start;
            add_block(&mut last, &block);
        }
        result.iter_mut().zip(last).for_each(|(all, word)| *all ^= word);
    }
    result
}

/// The SHA-256 of the data, written as sha256sum does it (FIPS 180-4)
pub fn sha256(data: &[u8]) -> String {
    hex(&finish(START, 0, data))
}

/// The same for data that comes in pieces
pub struct Sha256 {
    state: [u32; 8],
    before: usize,
    waiting: Vec<u8>,
}

impl Sha256 {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Sha256 { state: START, before: 0, waiting: Vec::new() }
    }

    pub fn add(&mut self, mut data: &[u8]) {
        if !self.waiting.is_empty() {
            let more = data.len().min(64 - self.waiting.len());
            self.waiting.extend(&data[..more]);
            data = &data[more..];
            if self.waiting.len() < 64 {
                return;
            }
            add_block(&mut self.state, &self.waiting);
            self.waiting.clear();
            self.before += 64;
        }
        let blocks = data.chunks_exact(64);
        self.waiting.extend(blocks.remainder());
        for block in blocks {
            add_block(&mut self.state, block);
            self.before += 64;
        }
    }

    pub fn text(self) -> String {
        hex(&finish(self.state, self.before, &self.waiting))
    }
}

/// Adds the last part of the data, after so many bytes that are in the state already
fn finish(mut state: [u32; 8], before: usize, data: &[u8]) -> [u32; 8] {
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend(((before + data.len()) as u64 * 8).to_be_bytes());
    for block in padded.chunks_exact(64) {
        add_block(&mut state, block);
    }
    state
}

fn add_block(state: &mut [u32; 8], block: &[u8]) {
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
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_number_pad_means_digits_without_num_lock_too() {
        let typed = |keys: &[u32]| keys.iter().filter_map(|key| digit(*key)).collect::<String>();
        assert_eq!(typed(&(0x30..=0x39).collect::<Vec<_>>()), "0123456789");
        assert_eq!(typed(&(0xffb0..=0xffb9).collect::<Vec<_>>()), "0123456789");
        assert_eq!(typed(&[0xff9e, 0xff9c, 0xff99, 0xff9b, 0xff96, 0xff9d, 0xff98, 0xff95, 0xff97, 0xff9a]), "0123456789");
        // Enter, Backspace, and the arrows and Home that are not on the number pad
        assert_eq!(typed(&[0xff0d, 0xff8d, 0xff08, 0xff50, 0xff51, 0xff52, 0xff53, 0xff54, 0x61]), "");
    }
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
            for piece in [1, 7, 63, 64, 65, 500] {
                let mut hash = Sha256::new();
                data.chunks(piece).for_each(|piece| hash.add(piece));
                assert_eq!(hash.text(), sha256(&data), "{size} in pieces of {piece}");
            }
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
    fn stores_pins_that_are_slow_to_guess() {
        // RFC 7914, section 11, and hashlib.pbkdf2_hmac("sha256", b"2580", b"salt", 4096)
        assert_eq!(hex(&pbkdf2(b"passwd", b"salt", 1)), "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc");
        assert_eq!(hex(&pbkdf2(b"2580", b"salt", 4096)), "de62740e261fc0b2b4f680ad29062d6f1993d4c98ab40b6fd2c24f3be1aa7256");
        let file = std::env::temp_dir().join(format!("ashlar-pin-new-{}", std::process::id()));
        std::fs::write(&file, sha256(b"2580")).unwrap();
        assert!(is_old(&file));
        store(&file, "2580").unwrap();
        assert!(!is_old(&file) && has_pin(&file) && is_right(&file, "2580"));
        assert!(!is_right(&file, "2581") && !is_right(&file, ""));
        let first = std::fs::read_to_string(&file).unwrap();
        store(&file, "2580").unwrap();
        assert_ne!(first, std::fs::read_to_string(&file).unwrap(), "another salt each time");
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
        // A damaged file opens for nobody, and does not keep the lock screen busy.
        for broken in ["pbkdf2-sha256", "pbkdf2-sha256$$$", "pbkdf2-sha256$0$salt$", "pbkdf2-sha256$4000000000$salt$00", "pbkdf2-sha256$1$salt"] {
            std::fs::write(&file, broken).unwrap();
            assert!(has_pin(&file) && !is_right(&file, "") && !is_right(&file, "2580"), "{broken}");
        }
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn wrong_pins_take_longer_and_longer() {
        let file = std::env::temp_dir().join(format!("ashlar-tries-{}", std::process::id()));
        let start = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut tries = Tries::load(file.clone());
        let mut waits = vec![];
        for _ in 0..10 {
            tries.count(start);
            waits.push(tries.wait(start).as_secs());
        }
        assert_eq!(waits, [0, 0, 0, 0, 30, 60, 300, 900, 900, 900]);
        // It is still so after a restart, and gets less with time, but not more with a clock that is behind.
        let tries = Tries::load(file.clone());
        let left = [0, 100, 899, 900, 5000].map(|seconds| tries.wait(after(seconds)).as_secs());
        assert_eq!(left, [900, 800, 1, 0, 0]);
        assert_eq!(tries.wait(UNIX_EPOCH).as_secs(), 900);
        let mut tries = Tries::load(file.clone());
        tries.forget();
        assert!(!file.exists() && tries.wait(start).is_zero() && Tries::load(file.clone()).wait(start).is_zero());
        std::fs::write(&file, "nonsense 99999999999999999999").unwrap();
        assert!(Tries::load(file.clone()).wait(start).is_zero());
        std::fs::remove_file(file).unwrap();
        assert_eq!([0, 1, 59_001, 60_000, 900_000].map(|ms| wait_text(Duration::from_millis(ms))),
            ["0:00", "0:01", "1:00", "1:00", "15:00"].map(|time| format!("Try again in {time}")));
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
