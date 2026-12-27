//! What the AIs and the phone page use to see and operate the tablet.

use crate::json::Json;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const CTL: &str = "/usr/local/bin/ashlar-ctl";

/// What a program printed
pub struct Printed {
    pub success: bool,
    pub code: i32,
    pub out: Vec<u8>,
    pub err: String,
}

impl Printed {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }
}

/// Runs a program to its end, but not for longer than this.
pub fn run(command: &mut Command, limit: Duration) -> Result<Printed, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let spawned = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = spawned.map_err(|error| format!("{name}: {error}"))?;
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let mut all = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut all);
            }
            let _ = send.send(all);
        });
        receive
    };
    let out = read(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let err = read(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let end = Instant::now() + limit;
    // Its output ends when it does. What it started may keep the output open for longer, so look at both.
    let (mut printed, mut pause) = (None, 2);
    let status = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break status;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{name} took longer than {} seconds", limit.as_secs()));
        }
        match printed {
            None => printed = out.recv_timeout(Duration::from_millis(50)).ok(),
            Some(_) => {
                std::thread::sleep(Duration::from_millis(pause));
                pause = (pause * 2).min(50);
            }
        }
    };
    let rest = Duration::from_millis(500);
    let out = printed.or_else(|| out.recv_timeout(rest).ok()).unwrap_or_default();
    let err = String::from_utf8_lossy(&err.recv_timeout(rest).unwrap_or_default()).into_owned();
    Ok(Printed { success: status.success(), code: status.code().unwrap_or(-1), out, err })
}

/// Gives a program what it needs to reach the desktop, also when this one was started outside of it.
pub fn on_desktop(command: &mut Command) -> &mut Command {
    let mut runtime = crate::runtime_dir();
    if !runtime.exists() && Path::new("/run/user/1000").exists() {
        runtime = PathBuf::from("/run/user/1000");
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|name| name.is_empty()) {
        let names = std::fs::read_dir(&runtime).into_iter().flatten().flatten();
        let names = names.map(|entry| entry.file_name().to_string_lossy().into_owned());
        let display = names.filter(|name| name.starts_with("wayland-") && !name.ends_with(".lock")).min();
        command.env("WAYLAND_DISPLAY", display.unwrap_or("wayland-0".into()));
    }
    command.env("YDOTOOL_SOCKET", runtime.join(".ydotool_socket")).env("XDG_RUNTIME_DIR", runtime)
}

pub fn ctl(words: &[&str], seconds: u64) -> Result<Printed, String> {
    run(on_desktop(&mut Command::new(CTL)).args(words), Duration::from_secs(seconds))
}

/// Width and height of the screen, in the points that a click is given in
pub fn screen_size() -> Option<(f64, f64)> {
    let size = Json::parse(&ctl(&["screen-size"], 10).ok()?.text())?;
    Some((size.number("width")?, size.number("height")?))
}

/// A picture of the screen, not wider than this, and its size
pub fn picture(max_width: f64, quality: u32, screen_width: f64) -> Result<(Vec<u8>, u32, u32), String> {
    let take = |scale: Option<f64>| {
        let mut grim = Command::new("grim");
        on_desktop(&mut grim).args(["-t", "jpeg", "-q", &quality.to_string()]);
        if let Some(scale) = scale {
            grim.args(["-s", &format!("{scale:.6}")]);
        }
        let printed = run(grim.arg("-"), Duration::from_secs(10))?;
        if !printed.success {
            return Err(format!("grim failed: {}", printed.err.trim()));
        }
        let (width, height) = jpeg_size(&printed.out).ok_or("grim made no picture")?;
        Ok((printed.out, width, height))
    };
    // grim makes it smaller by itself. It must not make it larger than the screen really is.
    let scale = max_width / screen_width.max(1.0);
    if scale <= 1.0 {
        return take(Some(scale));
    }
    let full = take(None)?;
    if f64::from(full.1) <= max_width { Ok(full) } else { take(Some(scale)) }
}

/// Width and height of a JPEG picture
pub fn jpeg_size(jpeg: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        let [0xff, kind, high, low] = *jpeg.get(at..at + 4)? else { return None };
        if matches!(kind, 0xc0..=0xc3) {
            let size = jpeg.get(at + 5..at + 9)?;
            return Some((u32::from(size[2]) << 8 | u32::from(size[3]), u32::from(size[0]) << 8 | u32::from(size[1])));
        }
        at += 2 + (usize::from(high) << 8 | usize::from(low));
    }
}

pub fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for part in bytes.chunks(3) {
        let bits = part.iter().fold(0, |bits, byte| bits << 8 | u32::from(*byte)) << (8 * (3 - part.len()));
        for i in 0..4 {
            let letter = LETTERS[(bits >> (18 - 6 * i)) as usize & 63];
            out.push(if i <= part.len() { letter.into() } else { '=' });
        }
    }
    out
}

/// Turns %20 and + of an address back into what they stand for.
pub fn unescape(text: &str) -> String {
    let (mut out, bytes) = (Vec::new(), text.as_bytes());
    let mut at = 0;
    while at < bytes.len() {
        let code = || u8::from_str_radix(std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?, 16).ok();
        match (bytes[at], code()) {
            (b'%', Some(byte)) => {
                out.push(byte);
                at += 2;
            }
            (b'+', _) => out.push(b' '),
            (byte, _) => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_base64() {
        let all = ["", "f", "fo", "foo", "foob"].map(|text| base64(text.as_bytes()));
        assert_eq!(all, ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg=="]);
        assert_eq!(base64(&[0xfb, 0xff]), "+/8=");
    }

    #[test]
    fn reads_the_size_of_a_picture() {
        let jpeg = [0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, 0xc0, 0, 11, 8, 3, 0x55, 5, 0, 3];
        assert_eq!(jpeg_size(&jpeg), Some((1280, 853)));
        assert_eq!((jpeg_size(&jpeg[..12]), jpeg_size(b"no picture")), (None, None));
    }

    #[test]
    fn reads_addresses() {
        assert_eq!(unescape("a%20b+c%C3%A9%zz%4"), "a b cé%zz%4");
    }

    #[test]
    fn programs_end_in_time() {
        let shell = |script: &str, ms| run(Command::new("sh").args(["-c", script]), Duration::from_millis(ms));
        let printed = shell("echo out; echo err >&2; exit 3", 5000).unwrap();
        assert_eq!((printed.text().as_str(), printed.err.as_str(), printed.code, printed.success), ("out\n", "err\n", 3, false));
        assert!(shell("sleep 5", 200).is_err());
        assert!(run(&mut Command::new("/no/such/program"), Duration::from_secs(1)).is_err());
        // More than fits in a pipe
        assert_eq!(shell("head -c 300000 /dev/zero", 5000).unwrap().out.len(), 300_000);
    }
}
