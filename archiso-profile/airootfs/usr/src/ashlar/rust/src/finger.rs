//! The fingerprint reader of the HP EliteBook x360 1030 G2 (Validity VFS7552, USB 138a:0092, sensor 0x0581).
//!
//! The reader keeps the fingerprints and compares them by itself: no picture of a finger ever reaches this program.
//! It talks over an encrypted line (nearly TLS 1.2), with a key that only fits this computer and that it was given when
//! it was set up. A reader that was never set up, or for another computer, is refused here: nothing in this file formats
//! it or changes its firmware. How it is talked to is from python-validity, see finger_tables.rs.
//!
//! Only prints that were saved here count. Others, such as those of an earlier Windows, are never accepted.

use crate::finger_tables::{INIT, LINE, PROGRAM, WRITE_ENABLE};
use crate::approve;
use crate::lock::sha256;
use crate::png::from_library;
use std::ffi::{CStr, c_int, c_long, c_ulong, c_void};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

const USB: (&str, &str) = ("138a", "0092");
const SENSOR: (u16, u16) = (0x0190, 0x55);
/// Who may have saved a print. Another number here makes all saved prints worthless.
const IDENTITY: &str = "ashlar-finger ";
/// Is there when a finger is saved. The lock screen and Settings look at it.
pub const SAVED: &str = "/var/lib/ashlar/finger-saved";

#[derive(Debug)]
pub enum Trouble {
    /// Nobody waits for the finger anymore.
    Stopped,
    /// The connection is broken.
    Line(String),
    /// The reader answered with this error.
    Refused(u16),
    /// The finger could not be read well: try again.
    Finger(String),
    Other(String),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Stopped => write!(to, "stopped"),
            Trouble::Line(text) => write!(to, "the fingerprint reader does not answer ({text})"),
            Trouble::Refused(code) => write!(to, "the fingerprint reader refused ({code:04x})"),
            Trouble::Finger(text) | Trouble::Other(text) => write!(to, "{text}"),
        }
    }
}

type Result<T> = std::result::Result<T, Trouble>;

fn other<T>(text: &str) -> Result<T> {
    Err(Trouble::Other(text.into()))
}

/// Answers can be shorter than expected. That must not end the program.
fn part(bytes: &[u8], from: usize, length: usize) -> Result<&[u8]> {
    from.checked_add(length).and_then(|end| bytes.get(from..end)).ok_or_else(|| Trouble::Other("the fingerprint reader sent too little".into()))
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    part(bytes, at, 2).map(|two| u16::from_le_bytes([two[0], two[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    part(bytes, at, 4).map(|four| u32::from_le_bytes([four[0], four[1], four[2], four[3]]))
}

fn unhex(text: &str) -> Vec<u8> {
    text.as_bytes().chunks_exact(2).filter_map(|two| u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok()).collect()
}

/// A command: its parts one after the other, numbers with the small end first
macro_rules! bytes {
    ($($part:expr),* $(,)?) => {{
        let mut all: Vec<u8> = Vec::new();
        $(all.extend_from_slice(&$part.to_le_bytes());)*
        all
    }};
}

/// The answer without its first two bytes, which say whether it worked
fn good(answer: &[u8]) -> Result<&[u8]> {
    match u16_at(answer, 0)? {
        0 => Ok(&answer[2..]),
        code => Err(Trouble::Refused(code)),
    }
}

// ---- Hashes and keys

fn hash(data: &[u8]) -> Vec<u8> {
    unhex(&sha256(data))
}

fn hmac(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut block = if key.len() > 64 { hash(key) } else { key.to_vec() };
    block.resize(64, 0);
    let with = |mask: u8| block.iter().map(|byte| byte ^ mask).collect::<Vec<_>>();
    hash(&[with(0x5c), hash(&[&with(0x36), message].concat())].concat())
}

/// The P_SHA256 of TLS 1.2
fn stretch(secret: &[u8], label: &[u8], seed: &[u8], length: usize) -> Vec<u8> {
    let seed = [label, seed].concat();
    let (mut all, mut last) = (Vec::new(), hmac(secret, &seed));
    while all.len() < length {
        all.extend(hmac(secret, &[&last, &seed[..]].concat()));
        last = hmac(secret, &last);
    }
    all.truncate(length);
    all
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes)).map_err(|error| Trouble::Other(error.to_string()))?;
    Ok(bytes)
}

/// OpenSSL, which is on every AshlarOS. It is loaded only when a finger is looked for.
mod crypto {
    use super::*;

    macro_rules! call {
        ($name:literal, fn($($kind:ty),*) -> $back:ty, $($value:expr),*) => {{
            let found = [c"libcrypto.so.3", c"libcrypto.so"].iter().find_map(|library: &&CStr| from_library(library, $name));
            let found = found.ok_or_else(|| Trouble::Other("OpenSSL is missing".into()))?;
            // SAFETY: the types are those of OpenSSL's headers, and every caller gives pointers to enough room.
            unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($kind),*) -> $back>(found)($($value),*) }
        }};
    }

    type Any = *mut c_void;

    pub struct Key(Any);

    impl Drop for Key {
        fn drop(&mut self) {
            let _ = free_key(self.0);
        }
    }

    fn free_key(key: Any) -> Result<()> {
        call!(c"EVP_PKEY_free", fn(Any) -> (), key);
        Ok(())
    }

    /// What is done with a key
    struct Job(Any);

    impl Drop for Job {
        fn drop(&mut self) {
            let _ = free_job(self.0);
        }
    }

    fn free_job(job: Any) -> Result<()> {
        call!(c"EVP_PKEY_CTX_free", fn(Any) -> (), job);
        Ok(())
    }

    fn worked(done: c_int) -> Result<()> {
        if done == 1 { Ok(()) } else { other("a key of the fingerprint reader is wrong") }
    }

    impl Key {
        fn new(key: Any) -> Result<Self> {
            if key.is_null() { other("a key of the fingerprint reader cannot be read") } else { Ok(Self(key)) }
        }

        /// A private key on the curve P-256, the big end first
        pub fn private(number: &[u8; 32]) -> Result<Self> {
            let der = [&unhex("30310201010420"), &number[..], &unhex("a00a06082a8648ce3d030107")].concat();
            let mut at = der.as_ptr();
            const EC: c_int = 408;
            Self::new(call!(c"d2i_PrivateKey", fn(c_int, *mut Any, *mut *const u8, c_long) -> Any, EC, null_mut(), &mut at, der.len() as c_long))
        }

        pub fn public(x: &[u8], y: &[u8]) -> Result<Self> {
            let der = [&unhex("3059301306072a8648ce3d020106082a8648ce3d03010703420004"), x, y].concat();
            let mut at = der.as_ptr();
            Self::new(call!(c"d2i_PUBKEY", fn(*mut Any, *mut *const u8, c_long) -> Any, null_mut(), &mut at, der.len() as c_long))
        }

        /// 4, x and y of the public half
        pub fn point(&self) -> Result<Vec<u8>> {
            let mut der = [0u8; 200];
            let mut at = der.as_mut_ptr();
            let length = call!(c"i2d_PUBKEY", fn(Any, *mut *mut u8) -> c_int, self.0, &mut at);
            if length == 91 { Ok(der[26..91].to_vec()) } else { other("a key has the wrong size") }
        }

        fn job(&self) -> Result<Job> {
            let job = call!(c"EVP_PKEY_CTX_new", fn(Any, Any) -> Any, self.0, null_mut());
            if job.is_null() { other("no memory") } else { Ok(Job(job)) }
        }

        pub fn shared_with(&self, their: &Key) -> Result<Vec<u8>> {
            let job = self.job()?;
            let (mut secret, mut length) = (vec![0u8; 32], 32usize);
            worked(call!(c"EVP_PKEY_derive_init", fn(Any) -> c_int, job.0))?;
            worked(call!(c"EVP_PKEY_derive_set_peer", fn(Any, Any) -> c_int, job.0, their.0))?;
            worked(call!(c"EVP_PKEY_derive", fn(Any, *mut u8, *mut usize) -> c_int, job.0, secret.as_mut_ptr(), &mut length))?;
            if length == 32 { Ok(secret) } else { other("a key has the wrong size") }
        }

        pub fn sign(&self, hash: &[u8]) -> Result<Vec<u8>> {
            let job = self.job()?;
            let (mut signature, mut length) = (vec![0u8; 100], 100usize);
            worked(call!(c"EVP_PKEY_sign_init", fn(Any) -> c_int, job.0))?;
            worked(call!(c"EVP_PKEY_sign", fn(Any, *mut u8, *mut usize, *const u8, usize) -> c_int, job.0, signature.as_mut_ptr(), &mut length, hash.as_ptr(), hash.len()))?;
            signature.truncate(length);
            Ok(signature)
        }

        pub fn verify(&self, hash: &[u8], signature: &[u8]) -> Result<()> {
            let job = self.job()?;
            worked(call!(c"EVP_PKEY_verify_init", fn(Any) -> c_int, job.0))?;
            worked(call!(c"EVP_PKEY_verify", fn(Any, *const u8, usize, *const u8, usize) -> c_int, job.0, signature.as_ptr(), signature.len(), hash.as_ptr(), hash.len()))
        }
    }

    /// AES-256-CBC of whole blocks
    pub fn aes(encrypt: bool, key: &[u8], start: &[u8], data: &[u8]) -> Result<Vec<u8>> {
        if key.len() != 32 || start.len() != 16 || !data.len().is_multiple_of(16) || data.is_empty() {
            return other("the fingerprint reader sent something of the wrong size");
        }
        let cipher = call!(c"EVP_aes_256_cbc", fn() -> *const c_void,);
        let job = call!(c"EVP_CIPHER_CTX_new", fn() -> Any,);
        if job.is_null() {
            return other("no memory");
        }
        let (mut out, mut length) = (vec![0u8; data.len() + 32], 0 as c_int);
        let mut done = call!(c"EVP_CipherInit_ex", fn(Any, *const c_void, Any, *const u8, *const u8, c_int) -> c_int, job, cipher, null_mut(), key.as_ptr(), start.as_ptr(), c_int::from(encrypt));
        if done == 1 {
            call!(c"EVP_CIPHER_CTX_set_padding", fn(Any, c_int) -> c_int, job, 0);
            done = call!(c"EVP_CipherUpdate", fn(Any, *mut u8, *mut c_int, *const u8, c_int) -> c_int, job, out.as_mut_ptr(), &mut length, data.as_ptr(), data.len() as c_int);
        }
        call!(c"EVP_CIPHER_CTX_free", fn(Any) -> (), job);
        worked(done)?;
        out.truncate(data.len());
        if length as usize == data.len() { Ok(out) } else { other("the fingerprint reader sent something that cannot be read") }
    }
}

// ---- USB

unsafe extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

/// usbdevfs_bulktransfer, from linux/usbdevice_fs.h
#[repr(C)]
struct Transfer {
    endpoint: u32,
    length: u32,
    milliseconds: u32,
    data: *mut c_void,
}

const TIMED_OUT: i32 = 110;

struct Line(File);

/// Where the reader is in /sys. Only one that is wired to the board: anything plugged in could say that it knows the finger.
fn find() -> Option<PathBuf> {
    fs::read_dir("/sys/bus/usb/devices").ok()?.flatten().map(|entry| entry.path()).find(|usb| {
        (read(&usb.join("idVendor")).as_str(), read(&usb.join("idProduct")).as_str()) == USB && read(&usb.join("port/connect_type")) == "hardwired"
    })
}

fn read(file: &Path) -> String {
    fs::read_to_string(file).unwrap_or_default().trim().to_string()
}

/// The prints in the reader belong to the first account. Root asks for it, too.
fn is_for_me() -> bool {
    [0, crate::accounts::FIRST].contains(&crate::accounts::my_uid())
}

/// Whether this device has a fingerprint reader that is known here, and that is for this account
pub fn has_reader() -> bool {
    is_for_me() && find().is_some()
}

pub fn is_saved() -> bool {
    is_for_me() && Path::new(SAVED).exists()
}

/// Has `ashlar-approve` do this with fingers, and gives every word it says to `tell`, with what follows the word. That ends
/// it with false, and is asked about four times a second. True when it worked, or when it was the right finger
pub fn follow(command: &str, mut tell: impl FnMut(&str, &str) -> bool) -> bool {
    let started = Command::new("sudo").args(["-n", approve::PROGRAM, command]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let Ok(mut program) = started else { return false };
    let mut is_done = false;
    if let Some(from) = program.stdout.take() {
        for line in BufReader::new(from).lines().map_while(io::Result::ok) {
            let (word, rest) = line.split_once(' ').unwrap_or((&line, ""));
            is_done = word == "done";
            if !tell(word, rest) {
                break; // It notices that nobody reads anymore.
            }
        }
    }
    program.wait().is_ok_and(|status| status.success()) && is_done
}

impl Line {
    fn open() -> Result<Self> {
        // After its restart the reader is away for a moment.
        let end = Instant::now() + Duration::from_secs(4);
        loop {
            let error = match find() {
                None => "there is no fingerprint reader".to_string(),
                Some(usb) => {
                    let number = |name: &str| read(&usb.join(name)).parse::<u32>().unwrap_or_default();
                    let file = format!("/dev/bus/usb/{:03}/{:03}", number("busnum"), number("devnum"));
                    match File::options().read(true).write(true).open(file) {
                        Ok(file) => {
                            let line = Self(file);
                            match line.claim() {
                                Ok(()) => return Ok(line),
                                Err(error) => error.to_string(),
                            }
                        }
                        Err(error) => error.to_string(),
                    }
                }
            };
            if Instant::now() > end {
                return Err(Trouble::Line(error));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn claim(&self) -> io::Result<()> {
        let interface: u32 = 0;
        // SAFETY: USBDEVFS_CLAIMINTERFACE reads one number.
        let done = unsafe { ioctl(self.0.as_raw_fd(), 0x8004_550f, &interface) };
        if done < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    /// Starts the connection again, when somebody ended in the middle of it
    fn reset(&self) {
        // SAFETY: USBDEVFS_RESET takes nothing.
        unsafe { ioctl(self.0.as_raw_fd(), 0x5514, null::<c_void>()) };
    }

    fn transfer(&self, endpoint: u32, data: &mut [u8], milliseconds: u32) -> io::Result<usize> {
        let mut transfer = Transfer { endpoint, length: data.len() as u32, milliseconds, data: data.as_mut_ptr().cast() };
        // SAFETY: USBDEVFS_BULK moves at most `length` bytes, which `data` has room for.
        let done = unsafe { ioctl(self.0.as_raw_fd(), 0xc018_5502, &mut transfer) };
        usize::try_from(done).map_err(|_| io::Error::last_os_error())
    }

    fn receive(&self, endpoint: u32, room: usize, milliseconds: u32) -> Result<Vec<u8>> {
        let mut answer = vec![0; room];
        let length = self.transfer(endpoint, &mut answer, milliseconds).map_err(|error| Trouble::Line(error.to_string()))?;
        answer.truncate(length);
        Ok(answer)
    }

    fn ask(&self, command: &[u8]) -> Result<Vec<u8>> {
        self.transfer(1, &mut command.to_vec(), 15_000).map_err(|error| Trouble::Line(error.to_string()))?;
        self.receive(0x81, 100 * 1024, 15_000)
    }

    /// The next thing that happens at the reader
    fn event(&self, stop: &dyn Fn() -> bool) -> Result<Vec<u8>> {
        let mut event = [0; 64];
        loop {
            match self.transfer(0x83, &mut event, 250) {
                Ok(length) => return Ok(event[..length].to_vec()),
                Err(error) if error.raw_os_error() == Some(TIMED_OUT) || error.kind() == ErrorKind::Interrupted => {
                    if stop() {
                        return Err(Trouble::Stopped);
                    }
                }
                Err(error) => return Err(Trouble::Line(error.to_string())),
            }
        }
    }

    /// For what the reader does by itself and without a finger
    fn soon(&self) -> Result<Vec<u8>> {
        let end = Instant::now() + Duration::from_secs(10);
        self.event(&|| Instant::now() > end).map_err(|error| match error {
            Trouble::Stopped => Trouble::Line("it takes too long".into()),
            error => error,
        })
    }
}

// ---- The encrypted line

/// The same in every computer: it only makes reading along harder.
const SECRET: &str = "717cd72d0962bc4a2846138dbb2c24192512a76407065f383846139d4bec2033";
const SIGN_SECRET: &str = "3a4c76b76a97981d1274247e166610e77f4d9c9d07d3c728e532916bdd28b454";
/// The public key of the maker. A reader without its private half is not genuine.
const MAKER: [&str; 2] = ["f727653b4e16ce0665a6894d7f3a30d7d0a0be310d1292a743671fdf69f6a8d3", "a85538f8b6bec50d6eef8bd5f4d07a886243c58b2393948df761a84721a6ca94"];

/// What the reader was given when it was set up for this computer
struct Pairing {
    own: crypto::Key,
    certificate: Vec<u8>,
    reader: crypto::Key,
}

fn backwards(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().rev().copied().collect()
}

/// The keys for the pairing, from the model and the serial number
fn computer_keys(model: &str, serial: &str) -> [Vec<u8>; 2] {
    let about = [model.as_bytes(), &[0], serial.as_bytes(), &[0]].concat();
    let key = stretch(&unhex(SECRET), b"GWK", &about, 32);
    let sign = stretch(&key, b"GWK_SIGN", &unhex(SIGN_SECRET), 32);
    [key, sign]
}

impl Pairing {
    fn read(mut flash: &[u8], [key, sign]: &[Vec<u8>; 2]) -> Result<Self> {
        let (mut own, mut certificate, mut reader) = (None, None, None);
        while flash.len() >= 36 {
            let (id, size) = (u16_at(flash, 0)?, usize::from(u16_at(flash, 2)?));
            if id == 0xffff {
                break;
            }
            let body = part(flash, 36, size)?;
            if hash(body) != flash[4..36] {
                return other("the pairing in the fingerprint reader is damaged");
            }
            match id {
                3 => certificate = Some(body.to_vec()),
                4 => own = Some(Self::own(body, key, sign)?),
                6 => reader = Some(Self::reader(body)?),
                _ => {}
            }
            flash = &flash[36 + size..];
        }
        match (own, certificate, reader) {
            (Some(own), Some(certificate), Some(reader)) => Ok(Self { own, certificate, reader }),
            _ => other("the fingerprint reader was never set up. Windows does that once"),
        }
    }

    fn own(body: &[u8], key: &[u8], sign: &[u8]) -> Result<crypto::Key> {
        if body.len() < 1 + 16 + 96 + 32 || body[0] != 2 {
            return other("the pairing in the fingerprint reader is of an unknown kind");
        }
        let (text, signature) = body[1..].split_at(body.len() - 33);
        if hmac(sign, text) != signature {
            return other("the fingerprint reader was set up for another computer");
        }
        let plain = crypto::aes(false, key, &text[..16], &text[16..])?;
        let number: [u8; 32] = backwards(part(&plain, 64, 32)?).try_into().unwrap_or_default();
        crypto::Key::private(&number)
    }

    fn reader(body: &[u8]) -> Result<crypto::Key> {
        let about = part(body, 0, 0x90)?;
        let signature = part(body, 0x94, u32_at(body, 0x90)? as usize)?;
        crypto::Key::public(&unhex(MAKER[0]), &unhex(MAKER[1]))?.verify(&hash(about), signature)?;
        crypto::Key::public(&backwards(&about[8..0x28]), &backwards(&about[0x4c..0x6c]))
    }
}

struct Keys {
    sign: Vec<u8>,
    check: Vec<u8>,
    encrypt: Vec<u8>,
    decrypt: Vec<u8>,
}

impl Keys {
    fn signature(key: &[u8], kind: u8, text: &[u8]) -> Vec<u8> {
        hmac(key, &[&[kind, 3, 3], &(text.len() as u16).to_be_bytes()[..], text].concat())
    }

    fn close(&self, kind: u8, text: &[u8]) -> Result<Vec<u8>> {
        let mut all = [text, &Self::signature(&self.sign, kind, text)].concat();
        let more = 16 - all.len() % 16;
        all.extend(vec![more as u8 - 1; more]);
        let start: [u8; 16] = random()?;
        Ok([&start[..], &crypto::aes(true, &self.encrypt, &start, &all)?].concat())
    }

    fn open(&self, kind: u8, closed: &[u8]) -> Result<Vec<u8>> {
        let mut all = crypto::aes(false, &self.decrypt, part(closed, 0, 16)?, &closed[16..])?;
        let more = usize::from(all.last().copied().unwrap_or_default()) + 1;
        let text = all.len().checked_sub(more + 32);
        let Some(text) = text else { return other("the fingerprint reader sent something that cannot be read") };
        let is_genuine = Self::signature(&self.check, kind, &all[..text]) == all[text..text + 32];
        all.truncate(text);
        if is_genuine { Ok(all) } else { other("the line to the fingerprint reader is not safe") }
    }
}

fn record(kind: u8, body: &[u8]) -> Vec<u8> {
    [&[kind, 3, 3], &(body.len() as u16).to_be_bytes()[..], body].concat()
}

fn records(mut answer: &[u8]) -> Result<Vec<(u8, &[u8])>> {
    let mut all = Vec::new();
    while answer.len() >= 5 {
        if answer[1..3] != [3, 3] {
            return match u16_at(answer, 0)? {
                0 => other("the fingerprint reader does not speak as expected"),
                code => Err(Trouble::Refused(code)),
            };
        }
        let length = usize::from(u16::from_be_bytes([answer[3], answer[4]]));
        all.push((answer[0], part(answer, 5, length)?));
        answer = &answer[5 + length..];
    }
    match answer.len() {
        0 => Ok(all),
        // A short answer is an error that is not encrypted.
        _ if all.is_empty() => Err(good(answer).err().unwrap_or(Trouble::Other("the fingerprint reader sent too little".into()))),
        _ => Ok(all),
    }
}

/// One message of the handshake. All of them are hashed together in the end.
fn message(all: &mut Vec<u8>, kind: u8, body: &[u8]) -> Vec<u8> {
    let message = [&[kind], &(body.len() as u32).to_be_bytes()[1..], body].concat();
    all.extend(&message);
    message
}

const HANDSHAKE: u8 = 0x16;
const NOW_ENCRYPTED: u8 = 0x14;
const DATA: u8 = 0x17;

fn shake_hands(line: &Line, pairing: &Pairing) -> Result<Keys> {
    const START: [u8; 4] = [0x44, 0, 0, 0];
    let mut all = Vec::new();
    let ours: [u8; 32] = random()?;
    // The sizes of the last part are wrong in the maker's own driver, and the reader expects them so.
    let hello = [&[3, 3], &ours[..], &unhex("0700000000000000" /* session */), &unhex("0006c005003d008d" /* ciphers */), &[0], &unhex("000a00040002" /* short HMAC */), &unhex("0017000b00020100")].concat();
    let hello = message(&mut all, 1, &hello);
    let answer = line.ask(&[&START[..], &record(HANDSHAKE, &hello)].concat())?;
    let mut theirs = None;
    for (kind, mut body) in records(&answer)? {
        if kind != HANDSHAKE {
            return other("the fingerprint reader does not want to talk");
        }
        while body.len() >= 4 {
            let length = usize::from(u16::from_be_bytes([body[2], body[3]]));
            let text = part(body, 4, length)?;
            if body[0] == 2 {
                let after = 35 + usize::from(part(text, 34, 1)?[0]);
                // TLS_ECDH_ECDSA_WITH_AES_256_CBC_SHA, with SHA-256 in fact
                if part(text, after, 2)? != [0xc0, 0x05] {
                    return other("the fingerprint reader wants another kind of encryption");
                }
                theirs = Some(text[2..34].to_vec());
            }
            all.extend(&body[..4 + length]);
            body = &body[4 + length..];
        }
    }
    let Some(theirs) = theirs else { return other("the fingerprint reader does not want to talk") };

    let once = crypto::Key::private(&random()?)?;
    let secret = once.shared_with(&pairing.reader)?;
    let master = stretch(&secret, b"master secret", &[&ours[..], &theirs].concat(), 48);
    let block = stretch(&master, b"key expansion", &[&ours[..], &theirs].concat(), 128);
    let key = |number: usize| block[number * 32..][..32].to_vec();
    let keys = Keys { sign: key(0), check: key(1), encrypt: key(2), decrypt: key(3) };

    let size = [&[0], &(pairing.certificate.len() as u16).to_be_bytes()[..]].concat();
    let mut reply = message(&mut all, 0x0b, &[&size[..], &size, &[0xac, 0x16], &pairing.certificate].concat());
    reply.extend(message(&mut all, 0x10, &once.point()?));
    let proof = pairing.own.sign(&hash(&all))?;
    reply.extend(message(&mut all, 0x0f, &proof));
    let end = [&[0x14, 0, 0, 12], &stretch(&master, b"client finished", &hash(&all), 12)[..]].concat();
    let command = [&START[..], &record(HANDSHAKE, &reply), &record(NOW_ENCRYPTED, &[1]), &record(HANDSHAKE, &keys.close(HANDSHAKE, &end)?)].concat();
    let answer = line.ask(&command)?;
    all.extend(&end);
    // The maker's reader hashes its own end together with everything up to ours, or without ours.
    let without = all.len() - end.len();
    for (kind, body) in records(&answer)? {
        if kind == HANDSHAKE {
            let end = keys.open(HANDSHAKE, body)?;
            let is_right = [&all[..], &all[..without]].iter().any(|all| part(&end, 4, 12).is_ok_and(|end| end == stretch(&master, b"server finished", &hash(all), 12)));
            return if is_right { Ok(keys) } else { other("the fingerprint reader could not prove who it is") };
        }
    }
    other("the fingerprint reader does not want to talk")
}

// ---- What the sensor is told for a picture

const LINE_BYTES: usize = 120;
/// Of them, at the start, that are no points
const LINE_HEAD: usize = 8;
const WIDTH: usize = 112;
const LINES: usize = 112;
/// Each line is read twice.
const REPEAT: usize = 2;
const FRAMES: usize = 3;
const ROUNDS: usize = 3;
const KEY_LINE: usize = 0x38;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Calibrate,
    Identify,
    Enroll,
}

/// The sensor's own small programs: what an instruction does, as far as it matters here, and its length
#[derive(PartialEq)]
enum Step {
    End,
    Listen,
    Call(usize),
    Write(u32),
    Other,
}

fn step(code: &[u8]) -> Result<(Step, usize)> {
    let (step, length) = match code[0] {
        1 | 2 | 4 => (Step::End, 1),
        0 | 3 | 0x0c..=0x0f | 0x20..=0x3f | 0x80..=0xbf => (Step::Other, 1),
        6 => (Step::Listen, 2),
        5 | 7..=0x0b | 0xc0..=0xff => (Step::Other, 2),
        0x10..=0x17 => (Step::Call(usize::from(part(code, 1, 1)?[0]) << 2), 3),
        0x40..=0x7f => (Step::Write(u32::from(code[0] & 0x3f) * 4 + 0x8000_2000), 3),
        0x18..=0x1f => return other("the program for the fingerprint reader is damaged"),
    };
    part(code, 0, length)?;
    Ok((step, length))
}

/// Where the program has this step for the nth time
fn nth(code: &[u8], wanted: Step, mut count: usize) -> Result<u32> {
    let mut at = 0;
    while at < code.len() {
        let (step, length) = step(&code[at..])?;
        if step == wanted {
            count -= 1;
            if count == 0 {
                return Ok(at as u32);
            }
        }
        at += length;
    }
    other("the program for the fingerprint reader is damaged")
}

/// The last step of the part that starts here for which `pick` has an answer
fn last<T>(code: &[u8], mut at: usize, pick: impl Fn(&Step, usize) -> Option<T>) -> Result<Option<T>> {
    let mut found = None;
    while at < code.len() {
        let (step, length) = step(&code[at..])?;
        if step == Step::End {
            break;
        }
        found = pick(&step, at).or(found);
        at += length;
    }
    Ok(found)
}

/// How bright the sensor's lines are without a finger
#[derive(Default, Clone, PartialEq, Debug)]
pub struct Calibration {
    lines: Vec<u8>,
}

/// One frame from the raw picture of several: the second one, with the two readings of each line put together
fn average(raw: &[u8]) -> Result<Vec<u8>> {
    let frame = LINES * REPEAT * LINE_BYTES;
    let frame = part(raw, frame, frame)?;
    Ok(frame.chunks_exact(REPEAT * LINE_BYTES).flat_map(|two| {
        let (one, other) = two.split_at(LINE_BYTES);
        one.iter().zip(other).map(|(one, other)| ((u16::from(*one) + u16::from(*other)) / 2) as u8)
    }).collect())
}

/// How much the points of a frame differ from each other, on average. With a good calibration the empty sensor has about 2.
fn unevenness(frame: &[u8]) -> f32 {
    let points: Vec<f32> = frame.chunks_exact(LINE_BYTES).flat_map(|line| &line[LINE_HEAD..]).map(|point| f32::from(*point)).collect();
    let middle = points.iter().sum::<f32>() / points.len() as f32;
    points.iter().map(|point| (point - middle).abs()).sum::<f32>() / points.len() as f32
}

impl Calibration {
    /// What is left of the differences in this frame is added to what was known before. (The branch device/0092 forgets the
    /// first round in the third one. Then the sensor sees a finger all the time.)
    fn add(&mut self, frame: &[u8]) {
        let scale = |point: u8| (i32::from(point) - 0x80) * 10 / 27;
        let is_first = self.lines.is_empty();
        self.lines.resize(frame.len(), 0);
        for (at, (line, point)) in self.lines.iter_mut().zip(frame).enumerate() {
            if at % LINE_BYTES >= LINE_HEAD {
                *line = (i32::from(*line as i8) + scale(*point)).clamp(-128, 127) as i8 as u8;
            } else if is_first {
                *line = *point;
            }
        }
    }

    fn key_line(&self) -> Vec<u8> {
        match self.lines.get(LINE_HEAD + LINE_BYTES * KEY_LINE..) {
            Some(line) => line[..WIDTH].iter().map(|point| if *point == 5 { 4 } else { *point }).collect(),
            None => vec![0; WIDTH],
        }
    }
}

/// Numbers with as few bits each as the largest needs: how many, the smallest one, and the bits
fn packed(numbers: &[u8]) -> (u8, u8, Vec<u8>) {
    let least = numbers.iter().min().copied().unwrap_or_default();
    let most = numbers.iter().max().copied().unwrap_or_default() - least;
    let bits = 8 - most.leading_zeros() as usize;
    let mut all = vec![0u8; (bits * numbers.len()).div_ceil(8)];
    for (index, number) in numbers.iter().enumerate() {
        for bit in (0..bits).filter(|bit| (number - least) >> bit & 1 == 1) {
            all[(index * bits + bit) / 8] |= 1 << ((index * bits + bit) % 8);
        }
    }
    (bits as u8, least, all)
}

/// The command for a picture. `factory` are the values that the maker measured for this very sensor.
fn picture_command(mode: Mode, calibration: &Calibration, factory: &[u8]) -> Result<Vec<u8>> {
    let program = unhex(PROGRAM);
    let (mut parts, mut rest, mut code) = (Vec::new(), &program[..], Vec::new());
    while !rest.is_empty() {
        let (kind, size) = (u16_at(rest, 0)?, usize::from(u16_at(rest, 2)?));
        let mut body = part(rest, 4, size)?.to_vec();
        rest = &rest[4 + size..];
        if kind == 0x34 {
            // Each line is read twice, and from the next address on.
            let mut at = 0;
            while at + 3 < body.len() {
                match body[at] {
                    0x10..=0x17 => {
                        if body[at + 2] > 1 {
                            body[at + 2] = body[at + 2].wrapping_mul(REPEAT as u8);
                            body[at + 1] = body[at + 1].wrapping_add(1);
                        }
                        at += 3;
                    }
                    0 => at += 1,
                    7 => at += 2,
                    _ => break,
                }
            }
            let call = last(&body, 0, |step, _| if let Step::Call(to) = step { Some(*to) } else { None })?;
            if let Some(call) = call.filter(|_| mode != Mode::Calibrate) {
                let write = last(&body, call, |step, at| (*step == Step::Write(0x8000_203c)).then_some(at))?;
                if let Some(write) = write {
                    body[write + 1] = part(factory, KEY_LINE, 1)?[0];
                }
            }
            code.clone_from(&body);
            body = [&calibration.key_line(), part(&body, WIDTH, body.len().saturating_sub(WIDTH))?].concat();
        }
        parts.push((kind, body));
    }
    parts.push((0x17, Vec::new()));
    // When a finger counts as there, and how its picture is put together
    const FINGER: &str = "fbb20f0000000f00300000008700020067000a00018000000a0200000b190000";
    let (finger, picture) = match mode {
        Mode::Calibrate => (None, ""),
        // python-validity has 0x4e here for this sensor, with which it never noticed a finger.
        Mode::Identify => (Some((0x26, "50c360ea01091000")), "02"),
        Mode::Enroll => (Some((0x26, "50c360ea01091000")), "23"),
    };
    if let Some((kind, end)) = finger {
        parts.push((kind, unhex(&[FINGER, end].concat())));
        parts.push((0x2e, unhex(&format!("02001800{picture}000000700070004d010000a0008c003c32321e3c0a0202"))));
    }
    parts.push((0x44, bytes!(1u32)));

    let whole = |mut data: Vec<u8>| {
        data.resize(data.len().next_multiple_of(4), 0);
        data
    };
    let (bits, least, values) = packed(factory);
    let mut lines = vec![
        (0xffu32, (nth(&code, Step::Listen, 2)? + 1) | 2 << 20 | 0x0700_0000),
        (0xff, (nth(&code, Step::Write(0x8000_203c), 1)? + 1) | 3 << 20 | 0x0700_0000),
    ];
    let mut points: Vec<u8> = Vec::new();
    if !calibration.lines.is_empty() {
        for column in (0..WIDTH).step_by(4) {
            lines.push((u32::MAX, column as u32 | 0x85 << 24));
            for line in calibration.lines.chunks_exact(LINE_BYTES) {
                points.extend(&line[LINE_HEAD + column..][..4]);
            }
        }
    }
    let mut update = bytes!(lines.len() as u32);
    lines.iter().for_each(|(mask, place)| update.extend(bytes!(*mask, *place)));
    update.extend(points);
    parts.push((0x30, update));
    parts.push((0x43, [vec![0x0f, 0, 0, 0], whole(unhex(LINE)), vec![(bits - 1) | 8, least, 0, 0], whole(values)].concat()));

    let count = if mode == Mode::Calibrate { FRAMES * LINES * REPEAT + 1 } else { 0 };
    let mut command = bytes!(2u8, LINE_BYTES as u16, count as u16);
    for (kind, body) in parts {
        command.extend(bytes!(kind, body.len() as u16));
        command.extend(body);
    }
    Ok(command)
}

// ---- The reader

pub struct Reader {
    line: Line,
    keys: Keys,
    factory: Vec<u8>,
    calibration: Calibration,
    /// Whose prints count
    identity: Vec<u8>,
}

/// A saved print in the reader
pub struct Print {
    pub record: u16,
    pub finger: u16,
}

/// Who saved prints in the reader
pub struct Owner {
    pub record: u16,
    pub is_us: bool,
    pub prints: Vec<Print>,
}

/// Windows names users like this. Made from the number of this installation, so that no other system has the same.
fn identity(machine: &str) -> Vec<u8> {
    let own = hash([IDENTITY, machine].concat().as_bytes());
    let name = [&[1, 5, 0, 0, 0, 0, 0, 5], &21u32.to_le_bytes()[..], &own[..12], &1000u32.to_le_bytes()].concat();
    let mut all = [bytes!(3u32, name.len() as u32), name].concat();
    all.resize(0x4c, 0); // The reader takes the same name in another size for somebody else.
    all
}

impl Reader {
    /// Connects to it. `calibrate` has to follow before a finger is looked for.
    pub fn open() -> Result<Self> {
        let machine = read(Path::new("/etc/machine-id"));
        if machine.len() < 32 {
            return other("this computer has no number of its own (/etc/machine-id)");
        }
        let (line, keys) = match Self::connect() {
            // Somebody was cut off in the middle.
            Err(Trouble::Line(_) | Trouble::Refused(_)) => {
                Line::open()?.reset();
                std::thread::sleep(Duration::from_millis(500));
                Self::connect()?
            }
            done => done?,
        };
        let mut reader = Self { line, keys, factory: Vec::new(), calibration: Calibration::default(), identity: identity(&machine) };
        let about = reader.good(&[0x75])?;
        if (u16_at(&about, 6)?, u16_at(&about, 4)?) != SENSOR {
            return other("this kind of fingerprint sensor is not known yet");
        }
        reader.factory = reader.factory_values()?;
        Ok(reader)
    }

    fn connect() -> Result<(Line, Keys)> {
        let line = Line::open()?;
        good(&line.ask(&[1])?)?;
        good(&line.ask(&[0x19])?)?;
        if good(&line.ask(&[0x43, 2])?).is_err() {
            return other("the fingerprint reader has no firmware. Windows installs it once");
        }
        good(&line.ask(&unhex(INIT))?)?;
        let flash = line.ask(&bytes!(0x40u8, 1u8, 1u8, 0u16, 0u32, 0x1000u32))?;
        let flash = part(good(&flash)?, 6, u32_at(&flash, 2)? as usize)?;
        let dmi = Path::new("/sys/class/dmi/id");
        let pairing = Pairing::read(flash, &computer_keys(&read(&dmi.join("product_name")), &read(&dmi.join("product_serial"))))?;
        let keys = shake_hands(&line, &pairing)?;
        Ok((line, keys))
    }

    fn ask(&self, command: &[u8]) -> Result<Vec<u8>> {
        let answer = self.line.ask(&record(DATA, &self.keys.close(DATA, command)?))?;
        let mut all = Vec::new();
        for (kind, body) in records(&answer)? {
            if kind != DATA {
                return other("the fingerprint reader ended the connection");
            }
            all.extend(self.keys.open(DATA, body)?);
        }
        Ok(all)
    }

    fn good(&self, command: &[u8]) -> Result<Vec<u8>> {
        good(&self.ask(command)?).map(<[u8]>::to_vec)
    }

    /// A command that changes what the reader keeps
    fn write(&self, command: &[u8]) -> Result<Vec<u8>> {
        self.good(&unhex(WRITE_ENABLE))?;
        let done = self.good(command);
        match good(&self.ask(&[0x1a])?) {
            Ok(_) | Err(Trouble::Refused(0x0491)) => done, // Nothing had to be written.
            Err(error) => done.and(Err(error)),
        }
    }

    fn factory_values(&self) -> Result<Vec<u8>> {
        let answer = self.good(&bytes!(0x6fu8, 0x0e00u16, 0u16, 0u32))?;
        let mut rest = part(&answer, 8, answer.len().saturating_sub(8))?;
        while !rest.is_empty() {
            let size = usize::from(u16_at(rest, 4)?);
            let value = part(rest, 12, size)?;
            if u16_at(rest, 8)? == 3 {
                return part(value, 4, WIDTH).map(<[u8]>::to_vec);
            }
            rest = &rest[12 + size..];
        }
        other("the fingerprint reader has no values of its maker")
    }

    // ---- Calibration

    /// The part of the reader's memory with the picture of the empty sensor
    const EMPTY: u8 = 6;

    fn memory(&self, from: usize, size: usize) -> Result<Vec<u8>> {
        let mut all = Vec::new();
        while all.len() < size {
            let length = (size - all.len()).min(0x1000);
            let answer = self.good(&bytes!(0x40u8, Self::EMPTY, 1u8, 0u16, (from + all.len()) as u32, length as u32))?;
            let more = part(&answer, 6, u32_at(&answer, 0)? as usize)?;
            if more.is_empty() {
                return other("the fingerprint reader sent too little");
            }
            all.extend(more);
        }
        Ok(all)
    }

    fn has_empty_picture(&self) -> Result<bool> {
        let head = self.memory(0, 0x44)?;
        if u16_at(&head, 0)? != 0x5002 || head[0x24..0x44] != [0; 32] {
            return Ok(false);
        }
        Ok(hash(&self.memory(0x44, usize::from(u16_at(&head, 2)?))?) == head[4..0x24])
    }

    fn empty_frame(&self) -> Result<Vec<u8>> {
        self.good(&picture_command(Mode::Calibrate, &self.calibration, &self.factory)?)?;
        average(&self.line.receive(0x82, 256 * 1024, 10_000)?)
    }

    /// Takes the calibration from the file. Without one, or for a `fresh` one, it is measured. No finger may be on the sensor then.
    pub fn calibrate(&mut self, file: &Path, fresh: bool) -> Result<()> {
        if !fresh && let Ok(lines) = fs::read(file) && lines.len() == LINES * LINE_BYTES && self.has_empty_picture()? {
            self.calibration.lines = lines;
            return Ok(());
        }
        self.calibration = Calibration::default();
        for _ in 0..ROUNDS {
            let frame = self.empty_frame()?;
            self.calibration.add(&frame);
        }
        let empty = self.empty_frame()?;
        if unevenness(&empty) > 8.0 {
            return other("keep your finger off the sensor at first, and try again");
        }
        let empty = [bytes!(empty.len() as u16), empty, vec![0; 2]].concat();
        let all = [bytes!(0x5002u16, empty.len() as u16), hash(&empty), vec![0; 32], empty].concat();
        self.write(&[0x3f, Self::EMPTY])?;
        for (index, piece) in all.chunks(0x1000).enumerate() {
            self.write(&[bytes!(0x41u8, Self::EMPTY, 1u8, 0u16, index as u32 * 0x1000, piece.len() as u32), piece.to_vec()].concat())?;
        }
        if !self.has_empty_picture()? {
            return other("the fingerprint reader could not be calibrated");
        }
        fs::write(file, &self.calibration.lines).map_err(|error| Trouble::Other(format!("{}: {error}", file.display())))
    }

    // ---- Fingers

    /// Waits for a finger and takes its picture, which stays in the reader.
    fn look(&self, mode: Mode, stop: &dyn Fn() -> bool) -> Result<()> {
        let done = self.look_now(mode, stop).map_err(|error| match error {
            Trouble::Refused(code) => Trouble::Finger(format!("touch it once more ({code:04x})")),
            error => error,
        });
        let _ = self.ask(&[4]); // Ends it, however far it got.
        done
    }

    fn look_now(&self, mode: Mode, stop: &dyn Fn() -> bool) -> Result<()> {
        self.good(&picture_command(mode, &self.calibration, &self.factory)?)?;
        if self.line.soon()?.first() != Some(&0) {
            return Err(Trouble::Finger("the sensor did not start".into()));
        }
        while self.line.event(stop)?.first() != Some(&2) {}
        loop {
            let event = self.line.soon()?;
            if event.first() != Some(&3) {
                return Err(Trouble::Finger("hold the finger still a little longer".into()));
            }
            if event.get(2).is_some_and(|state| state & 4 != 0) {
                break;
            }
        }
        let answer = self.good(&bytes!(0x51u8, 0x2000u32))?;
        match u32_at(&answer, 12)? {
            0 => Ok(()),
            code => Err(Trouble::Finger(format!("the finger could not be read well ({code:x})"))),
        }
    }

    /// Waits for a finger. True if it is one that was saved here.
    pub fn is_known(&self, stop: &dyn Fn() -> bool) -> Result<bool> {
        let us: Vec<u16> = self.owners()?.into_iter().filter(|owner| owner.is_us).map(|owner| owner.record).collect();
        self.look(Mode::Identify, stop)?;
        let found = self.compare();
        let _ = self.ask(&bytes!(0x62u8, 0u32));
        Ok(found?.is_some_and(|owner| us.contains(&owner)))
    }

    /// Whose print it is, of all that are in the reader
    fn compare(&self) -> Result<Option<u16>> {
        self.good(&bytes!(0x5eu8, 2u8, 0xffu8, 0u16, 0u16, 1u16, 0u16, 0u16))?;
        if self.line.soon()?.first() != Some(&3) {
            return Ok(None);
        }
        let answer = self.good(&bytes!(0x60u8, 0u32))?;
        let mut rest = part(&answer, 2, usize::from(u16_at(&answer, 0)?))?;
        while !rest.is_empty() {
            let (kind, size) = (u16_at(rest, 0)?, usize::from(u16_at(rest, 2)?));
            let value = part(rest, 4, size)?;
            if kind == 1 {
                return Ok(u16::try_from(u32_at(value, 0)?).ok());
            }
            rest = &rest[4 + size..];
        }
        Ok(None)
    }

    /// Saves a finger, which has to be put on the sensor several times. `tell` hears how often it worked, or what went wrong.
    pub fn enroll(&self, finger: u16, stop: &dyn Fn() -> bool, tell: &mut dyn FnMut(std::result::Result<usize, &str>)) -> Result<()> {
        self.good(&bytes!(0x69u8, 1u32))?;
        let (mut key, mut count, mut template) = (0, 0, Vec::new());
        let id = loop {
            let done = self.look(Mode::Enroll, stop).and_then(|()| self.add_picture(&mut key, &mut template));
            let ended = self.good(&bytes!(0x69u8, 0u32));
            match done {
                Ok(id) => {
                    ended?;
                    count += 1;
                    tell(Ok(count));
                    if let Some(id) = id {
                        break id;
                    }
                }
                Err(Trouble::Finger(text)) => tell(Err(&text)),
                Err(Trouble::Refused(code)) => tell(Err(&format!("try again ({code:04x})"))),
                Err(error) => return Err(error),
            }
            if stop() {
                return Err(Trouble::Stopped);
            }
        };
        let _ = self.good(&bytes!(0x69u8, 0u32));
        let body = [bytes!(1u16, template.len() as u16), template, bytes!(2u16, id.len() as u16), id].concat();
        let all = [bytes!(finger, 3u16, body.len() as u16, 0x20u16), body, vec![0; 32]].concat();
        let storage = self.storage()?.0;
        let us = self.owners()?.into_iter().find(|owner| owner.is_us).map(|owner| owner.record);
        let us = match us {
            Some(us) => us,
            None => self.add(storage, 5, storage, &self.identity)?,
        };
        self.add(us, 0xb, storage, &all)?;
        self.line.soon().map(drop)
    }

    /// Adds the last picture to the print. Gives its number when it is complete.
    fn add_picture(&self, key: &mut u32, template: &mut Vec<u8>) -> Result<Option<Vec<u8>>> {
        *key = u32_at(&self.good(&bytes!(0x68u8, *key, 0u32))?, 0)?;
        self.line.soon()?;
        let command = [&[0x6b], &template[..]].concat();
        self.write(&command)?;
        self.line.soon()?;
        let answer = self.write(&command)?;
        let mut rest = part(&answer, 2, usize::from(u16_at(&answer, 0)?))?;
        let mut id = None;
        const HEAD: usize = 0x38;
        while !rest.is_empty() {
            let (kind, size) = (u16_at(rest, 0)?, usize::from(u16_at(rest, 2)?));
            let all = part(rest, 0, HEAD + size)?;
            match kind {
                0 => *template = all.to_vec(),
                3 => id = Some(all[HEAD..].to_vec()),
                _ => {}
            }
            rest = &rest[HEAD + size..];
        }
        Ok(id.filter(|id| !id.is_empty()))
    }

    // ---- What is saved

    /// Where Windows keeps its prints, and this program too, and the users there
    fn storage(&self) -> Result<(u16, Vec<u16>)> {
        const NAME: &[u8] = b"StgWindsor\0";
        let ask = || self.good(&[bytes!(0x4bu8, 0u16, NAME.len() as u16), NAME.to_vec()].concat());
        let answer = match ask() {
            Err(Trouble::Refused(0x04b3)) => {
                self.add(1, 4, 3, NAME)?;
                ask()?
            }
            answer => answer?,
        };
        let users = (0..usize::from(u16_at(&answer, 2)?)).map(|index| u16_at(&answer, 8 + index * 4));
        Ok((u16_at(&answer, 0)?, users.collect::<Result<_>>()?))
    }

    pub fn owners(&self) -> Result<Vec<Owner>> {
        self.storage()?.1.into_iter().map(|record| {
            let answer = self.good(&bytes!(0x4au8, record, 0u16, 0u16))?;
            let count = usize::from(u16_at(&answer, 2)?);
            let prints = (0..count).map(|index| {
                let at = 8 + index * 8;
                Ok(Print { record: u16_at(&answer, at)?, finger: u16_at(&answer, at + 2)? })
            }).collect::<Result<_>>()?;
            let name = part(&answer, 8 + count * 8, usize::from(u16_at(&answer, 6)?))?;
            // The size may differ, but not the name in it.
            let length = name.len().min(self.identity.len());
            let is_us = length >= 36 && name[..length] == self.identity[..length];
            Ok(Owner { record, is_us, prints })
        }).collect()
    }

    fn add(&self, parent: u16, kind: u16, storage: u16, data: &[u8]) -> Result<u16> {
        self.good(&[0x45])?;
        let answer = self.write(&[bytes!(0x47u8, parent, kind, storage, data.len() as u16), data.to_vec()].concat())?;
        u16_at(&answer, 0)
    }

    /// Deletes the prints that were saved here, and no others
    pub fn forget(&self) -> Result<()> {
        for owner in self.owners()?.iter().filter(|owner| owner.is_us) {
            self.good(&bytes!(0x48u8, owner.record))?;
        }
        Ok(())
    }
}

impl Drop for Reader {
    /// Without a restart the reader keeps every connection, until it has no memory left.
    fn drop(&mut self) {
        let _ = self.ask(&[5, 2, 0]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The commands must be the same, byte for byte, as those of python-validity for the same (made-up) pictures.
    #[test]
    fn commands_are_those_of_python_validity() {
        // What the maker measured for a sensor of this kind, from the logs of python-validity
        let factory = factory();
        let same = |mode, calibration: &Calibration, hash: &str| assert!(sha256(&picture_command(mode, calibration, &factory).unwrap()).starts_with(hash), "{hash}");
        let mut calibration = Calibration::default();
        same(Mode::Calibrate, &calibration, "fac6354781ff390b");
        // Its three rounds give the same as the last two of ours.
        for seed in 2..=3u32 {
            let mut number = seed;
            let raw: Vec<u8> = (0..FRAMES * LINES * REPEAT * LINE_BYTES).map(|_| {
                number = number.wrapping_mul(1_103_515_245).wrapping_add(12345) & 0x7fff_ffff;
                98 + ((number >> 16) % 61) as u8
            }).collect();
            calibration.add(&average(&raw).unwrap());
        }
        assert!(sha256(&calibration.lines).starts_with("6e6b2f678c2e851b"));
        same(Mode::Calibrate, &calibration, "0ff121a9731757fd");
        same(Mode::Enroll, &calibration, "1ad61d410bba7852");
        // One byte says whether a picture is for saving or for comparing.
        let [enroll, identify] = [Mode::Enroll, Mode::Identify].map(|mode| picture_command(mode, &calibration, &factory).unwrap());
        let other: Vec<_> = enroll.iter().zip(&identify).filter(|(one, other)| one != other).collect();
        assert_eq!((enroll.len(), other), (identify.len(), vec![(&0x23, &2)]));
    }

    fn factory() -> Vec<u8> {
        unhex("7e807f78817d737b827e7e7b74868088888285898987898b8b8a8d8e8d86878d868a888689898486827a8a8c8188878b8e8c90918f85848b8a8c8f908a828f8494938a8e928d8f8d8a8f8e8d90918f8e898987838d8d8287888582898a90938282898c8d8e8a848479797d7b72787e80")
    }

    /// A sensor that answers as it should gets even, and stays so in every further round.
    #[test]
    fn every_round_makes_the_picture_more_even() {
        let own = |at: usize| (at * 37 % 101) as f32 - 50.0;
        let mut calibration = Calibration::default();
        let mut last = f32::MAX;
        for _ in 0..6 {
            let frame: Vec<u8> = (0..LINES * LINE_BYTES).map(|at| {
                let known = calibration.lines.get(at).map_or(0.0, |point| f32::from(*point as i8));
                (128.0 + own(at) - known * 2.7) as u8
            }).collect();
            assert!(unevenness(&frame) <= last.max(3.0), "{} after {last}", unevenness(&frame));
            last = unevenness(&frame);
            calibration.add(&frame);
        }
        assert!(last < 3.0, "{last}");
    }

    #[test]
    fn keys_agree() {
        // RFC 4231, test 2
        assert_eq!(hmac(b"Jefe", b"what do ya want for nothing?"), unhex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"));
        let [one, two] = [[1; 32], [2; 32]].map(|number| crypto::Key::private(&number).unwrap());
        let public = |key: &crypto::Key| crypto::Key::public(&key.point().unwrap()[1..33], &key.point().unwrap()[33..]).unwrap();
        assert_eq!(one.shared_with(&public(&two)).unwrap(), two.shared_with(&public(&one)).unwrap());
        let signature = one.sign(&hash(b"text")).unwrap();
        assert!(public(&one).verify(&hash(b"text"), &signature).is_ok());
        assert!(public(&one).verify(&hash(b"other"), &signature).is_err());
        assert!(public(&two).verify(&hash(b"text"), &signature).is_err());
    }

    #[test]
    fn what_was_changed_on_the_way_is_refused() {
        let keys = Keys { sign: vec![1; 32], check: vec![1; 32], encrypt: vec![2; 32], decrypt: vec![2; 32] };
        for length in 0..40 {
            let text = vec![7; length];
            let mut closed = keys.close(DATA, &text).unwrap();
            assert_eq!(keys.open(DATA, &closed).unwrap(), text);
            assert!(keys.open(HANDSHAKE, &closed).is_err());
            closed[17] ^= 1;
            assert!(keys.open(DATA, &closed).is_err());
        }
        assert!(keys.open(DATA, &[]).is_err());
    }

    #[test]
    fn another_computer_is_refused() {
        let body = [&[2], &[0; 16 + 96 + 16 + 32][..]].concat();
        let flash = [bytes!(4u16, body.len() as u16), hash(&body), body].concat();
        let error = Pairing::read(&flash, &computer_keys("HP", "1")).err().unwrap().to_string();
        assert!(error.contains("another computer"), "{error}");
        assert!(Pairing::read(&[0xff; 100], &computer_keys("HP", "1")).is_err());
    }

    #[test]
    fn each_installation_has_its_own_name() {
        assert_ne!(identity("a"), identity("b"));
        assert_eq!(identity("a").len(), 0x4c);
    }
}
