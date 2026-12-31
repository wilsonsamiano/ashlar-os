//! What a paired computer can ask this one for. It is everything `ashlar-link serve` does: there is no command line, and
//! nothing here runs a command that came from the other side.

use crate::json::{Json, object};
use crate::link::Device;
use crate::share::Edge;
use crate::{apps, home, output, power, screen_locked, spawn, spawn_shell, volume};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MOST_TEXT: u64 = 1 << 20;

/// What can be asked, as it came over the line
#[derive(Debug, PartialEq)]
pub enum Request {
    Status,
    Lock,
    Restart,
    Update,
    Mute,
    Volume(u8),
    Apps,
    /// The id of an installed app
    Open(String),
    Text,
    Clipboard,
    File { size: u64, name: String },
    /// Its keyboard and pointer work here, and go back over this edge. `share.rs` does it.
    Input(Option<Edge>),
    /// The same files and chats on both. `link_sync.rs` does it.
    Sync { how: String, kinds: String },
}

impl Request {
    pub fn read(line: &str) -> Option<Request> {
        let words: Vec<&str> = line.split(' ').collect();
        Some(match words[..] {
            ["status"] => Request::Status,
            ["lock"] => Request::Lock,
            ["restart"] => Request::Restart,
            ["update"] => Request::Update,
            ["mute"] => Request::Mute,
            ["volume", percent] => Request::Volume(percent.parse().ok().filter(|percent| *percent <= 100)?),
            ["apps"] => Request::Apps,
            ["open", id] => Request::Open(id.into()),
            ["text"] => Request::Text,
            ["clipboard"] => Request::Clipboard,
            ["file", size, name] => Request::File { size: size.parse().ok()?, name: file_name(name)? },
            ["sync", "1", how @ ("now" | "quiet" | "clipboard"), kinds] => Request::Sync { how: how.into(), kinds: kinds.into() },
            ["input", "none"] => Request::Input(None),
            ["input", edge] => Request::Input(Some(Edge::read(edge)?)),
            _ => return None,
        })
    }

    /// Somebody who has only one of the computers must not get past the lock of the other. What is kept the same is on both
    /// anyway, and people lock one before they go to the other.
    fn works_while_locked(&self) -> bool {
        matches!(self, Request::Status | Request::Lock | Request::Mute | Request::Volume(_) | Request::File { .. } | Request::Sync { .. })
    }
}

/// The name of a file that came as hex digits, without anything that would put it somewhere else or hide it
fn file_name(hex: &str) -> Option<String> {
    if !hex.is_ascii() || !hex.len().is_multiple_of(2) || hex.len() > 1000 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok()).collect();
    let name = String::from_utf8(bytes?).ok()?;
    let name: String = name.rsplit('/').next()?.chars().filter(|c| !c.is_control()).collect();
    let name = name.trim().trim_start_matches('.');
    // Not longer than a file system takes, with room for a number
    let end = (0..=name.len().min(200)).rev().find(|end| name.is_char_boundary(*end))?;
    Some(if name.is_empty() { "File".into() } else { name[..end].into() })
}

/// A name that is still free in this folder: "a.txt", "a (2).txt"
fn free_place(folder: &Path, name: &str) -> PathBuf {
    let (start, end) = name.rfind('.').filter(|at| *at > 0).map_or((name, ""), |at| name.split_at(at));
    let names = std::iter::once(name.to_string()).chain((2..).map(|number| format!("{start} ({number}){end}")));
    names.map(|name| folder.join(name)).find(|path| fs::symlink_metadata(path).is_err()).unwrap_or_default()
}

/// Saves what comes in as a file. Until all of it is there it has another name.
fn take_file(folder: &Path, name: &str, size: u64, from: impl Read) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let part = folder.join(format!(".ashlar-link-{}.part", std::process::id()));
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&part)?;
    let saved = io::copy(&mut from.take(size), &mut file).and_then(|got| {
        file.flush()?;
        if got == size { Ok(()) } else { Err(io::Error::other("the connection ended")) }
    });
    let place = free_place(folder, name);
    let saved = saved.and_then(|()| fs::rename(&part, &place));
    if saved.is_err() {
        let _ = fs::remove_file(&part);
    }
    saved.map(|()| place)
}

fn status() -> Json {
    let battery = power::battery();
    let level = volume(&output(2, &["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"]).1);
    object([
        ("name", crate::link::own_name().as_str().into()),
        ("version", fs::read_to_string("/etc/ashlar-version").unwrap_or_default().trim().into()),
        ("battery", battery.percent.map_or(Json::Null, |percent| (percent as f64).into())),
        ("power", battery.state.as_str().into()),
        ("volume", level.map_or(Json::Null, Json::from)),
        ("locked", screen_locked().into()),
    ])
}

/// Puts it on the clipboard. `wl-copy` stays in the background with it, so it must not keep the connection open.
fn copy(text: &str) -> io::Result<()> {
    let mut program = Command::new("wl-copy");
    program.args(["--type", "text/plain;charset=utf-8"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = program.spawn()?;
    if let Some(mut to) = child.stdin.take() {
        to.write_all(text.as_bytes())?;
    }
    if child.wait()?.success() { Ok(()) } else { Err(io::Error::other("The clipboard does not answer there.")) }
}

/// A single web address, which can be opened
pub fn is_link(text: &str) -> bool {
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://"));
    rest.is_some_and(|rest| !rest.is_empty()) && text.len() < 2000 && !text.contains(|c: char| c.is_whitespace() || c.is_control())
}

/// Does what the computer with this name asks for. The answer is for its user, and so is the reason why not.
pub fn serve(device: &Device, line: &str, mut input: impl Read) -> Result<String, String> {
    let from = device.card.name.as_str();
    let request = Request::read(line).ok_or("This computer does not know that yet. Update AshlarOS on it.")?;
    if screen_locked() && !request.works_while_locked() {
        return Err("It is locked. Unlock it there first.".into());
    }
    let tell = |what: &str| spawn(&["notify-send", "-a", "Ashlar Link", "-t", "5000", from, what]);
    let failed = |error: io::Error| error.to_string();
    Ok(match request {
        Request::Status => status().to_string(),
        Request::Lock => {
            spawn(&["/usr/local/bin/ashlar-lock"]);
            "Locked".into()
        }
        Request::Restart => {
            tell("restarts this computer");
            spawn_shell("sleep 3; systemctl reboot");
            "It restarts now".into()
        }
        Request::Update => {
            tell("starts an update of AshlarOS here");
            // The window that asks for the PIN or the face opens here, on this computer.
            spawn_shell(
                "sudo /usr/local/sbin/ashlar-updater os --ask >/dev/null 2>&1; case $? in \
                 0) notify-send 'AshlarOS is up to date' 'Restart to finish.';; \
                 *) notify-send 'AshlarOS was not updated' 'Look in Settings, System & Updates.';; esac",
            );
            "The update has started. It may ask for the PIN or the face there.".into()
        }
        Request::Input(edge) => crate::share::receive(from, edge).map(|()| String::new())?,
        Request::Sync { how, kinds } => crate::link_sync::receive(device, &how, &kinds).map(|()| String::new())?,
        Request::Mute => {
            spawn(&["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]);
            "Done".into()
        }
        Request::Volume(percent) => {
            output(3, &["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "0"]);
            let (worked, _) = output(3, &["wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{percent}%")]);
            worked.then(|| "Done".to_string()).ok_or("Its volume could not be changed.")?
        }
        Request::Apps => {
            let app = |app: apps::App| object([("id", app.id.as_str().into()), ("title", app.title.as_str().into())]);
            Json::List(apps::installed_apps().into_iter().map(app).collect()).to_string()
        }
        Request::Open(id) => {
            let app = apps::installed_apps().into_iter().find(|app| app.id == id).ok_or("That app is not installed there.")?;
            tell(&format!("opens {}", app.title));
            spawn_shell(&app.command);
            format!("{} opens", app.title)
        }
        Request::Text => {
            let mut text = String::new();
            input.take(MOST_TEXT + 1).read_to_string(&mut text).map_err(|_| "That is no text.")?;
            if text.len() as u64 > MOST_TEXT {
                return Err("That is too long. Send it as a file.".into());
            }
            copy(&text).map_err(failed)?;
            if is_link(text.trim()) {
                tell("sent a link");
                spawn(&["/usr/local/bin/ashlar-browser", text.trim()]);
                "The link opens there".into()
            } else {
                tell("sent text. It is ready to paste.");
                "Sent. It is ready to paste there.".into()
            }
        }
        Request::Clipboard => {
            tell("copied the clipboard of this computer");
            output(3, &["wl-paste", "--no-newline", "--type", "text"]).1
        }
        Request::File { size, name } => {
            let place = take_file(&home("Downloads"), &name, size, &mut input).map_err(failed)?;
            let name = place.file_name().unwrap_or_default().to_string_lossy().into_owned();
            tell(&format!("sent {name}. It is in Downloads."));
            format!("{name} is in Downloads there")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> String {
        text.bytes().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn only_known_requests_are_read() {
        assert_eq!(Request::read("volume 40"), Some(Request::Volume(40)));
        for wrong in ["", "volume 101", "volume -1", "lock now", "open a b", "sh", "status; id", "file x 61", "file 3 6"] {
            assert_eq!(Request::read(wrong), None, "{wrong}");
        }
        assert!(!Request::Clipboard.works_while_locked() && !Request::Open("x".into()).works_while_locked() && Request::Lock.works_while_locked());
    }

    #[test]
    fn files_stay_in_their_folder() {
        for (sent, kept) in [("../../.bashrc", "bashrc"), ("/etc/passwd", "passwd"), ("a\nb.txt", "ab.txt"), ("..", "File"), ("Fotos 1.jpg", "Fotos 1.jpg")] {
            assert_eq!(file_name(&hex(sent)).as_deref(), Some(kept));
        }
        assert_eq!(file_name(&hex(&"ä".repeat(150))).unwrap().len(), 200);
        assert_eq!(file_name("é6"), None);
    }

    #[test]
    fn a_file_arrives_whole_or_not_at_all() {
        let folder = std::env::temp_dir().join(format!("ashlar-link-files-{}", std::process::id()));
        let names = || fs::read_dir(&folder).unwrap().count();
        assert_eq!(take_file(&folder, "a.txt", 3, &b"abcdef"[..]).unwrap(), folder.join("a.txt"));
        assert_eq!(take_file(&folder, "a.txt", 3, &b"xyz"[..]).unwrap(), folder.join("a (2).txt"));
        assert_eq!((fs::read(folder.join("a.txt")).unwrap(), names()), (b"abc".to_vec(), 2));
        assert!(take_file(&folder, "b.txt", 9, &b"xyz"[..]).is_err());
        assert_eq!(names(), 2);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_web_addresses_are_opened() {
        assert!(is_link("https://example.org/a?b=c"));
        for wrong in ["file:///etc/passwd", "https://", "https://a b", "javascript:x", "--app=https://x", "text"] {
            assert!(!is_link(wrong), "{wrong}");
        }
    }
}
