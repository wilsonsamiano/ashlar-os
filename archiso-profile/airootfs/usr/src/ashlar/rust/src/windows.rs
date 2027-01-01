//! Programs for Windows, with Wine from the App Store (it is not part of AshlarOS).
//!
//! Every program has a place of its own, and sees nothing of the user's files but ~/Documents/Windows, which all of them
//! share. A Windows of Wine takes 390 MB, so there is one for all (`base-…`), and a program's folder only has what it
//! changed (an overlay, which bubblewrap puts together). Its windows come over Xwayland, as Wine draws a title bar of its
//! own on Wayland, and there it gets ours.

use crate::apps::read_launcher;
use crate::recipes::{Result, Workplace, delete, files_in, write};
use crate::{home, quote_word, runtime_dir, split_words};
use std::ffi::OsString;
use std::fs::{self, File, Permissions};
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Its entry in the App Store
pub const STORE_ID: &str = "windows-programs";
const PROGRAM: &str = "/usr/local/bin/ashlar-pkg-install";

unsafe extern "C" {
    fn flock(fd: i32, how: i32) -> i32;
    fn fcntl(fd: i32, what: i32, to: i32) -> i32;
}

/// Wine's version, or None if it is not installed
pub fn version() -> Option<String> {
    let found = fs::read_dir("/var/lib/pacman/local").ok()?.flatten().find_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let version = name.strip_prefix("wine-")?;
        version.starts_with(|c: char| c.is_ascii_digit()).then(|| version.to_string())
    })?;
    Path::new("/usr/bin/wine").exists().then_some(found)
}

/// What a file for Windows is
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Program,
    /// An .msi file, which Windows' own installer reads
    Package,
    /// For a processor that this device does not have
    Foreign,
}

pub fn kind_of(file: &Path) -> Option<Kind> {
    let name = file.file_name()?.to_string_lossy().to_lowercase();
    let mut source = File::open(file).ok()?;
    let mut start = [0; 64];
    source.read_exact(&mut start).ok()?;
    if name.ends_with(".msi") {
        return start.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]).then_some(Kind::Package);
    }
    if !name.ends_with(".exe") || !start.starts_with(b"MZ") {
        return None;
    }
    let at = u32::from_le_bytes([start[60], start[61], start[62], start[63]]);
    let mut head = [0; 6];
    let read = source.seek(SeekFrom::Start(at.into())).and_then(|_| source.read_exact(&mut head));
    // Without this mark it is from the time of DOS, which Wine cannot run.
    if read.is_err() || !head.starts_with(b"PE\0\0") {
        return Some(Kind::Foreign);
    }
    Some(if matches!(u16::from_le_bytes([head[4], head[5]]), 0x14c | 0x8664) { Kind::Program } else { Kind::Foreign })
}

/// A lock that lasts as long as somebody has the file open, also the program that this one becomes
struct Lock(File);

impl Lock {
    fn on(file: &Path, alone: bool) -> Option<Lock> {
        let file = File::options().create(true).truncate(false).write(true).open(file).ok()?;
        // SAFETY: the file is open. 1 is shared, 2 alone, 4 does not wait.
        (unsafe { flock(file.as_raw_fd(), 4 | if alone { 2 } else { 1 }) } == 0).then_some(Lock(file))
    }

    /// The next program keeps it, too.
    fn hand_on(&self) {
        // SAFETY: the file is open. 2 is F_SETFD, and 0 takes away that it is closed.
        unsafe { fcntl(self.0.as_raw_fd(), 2, 0) };
    }
}

/// A program in Start, after it was installed
#[derive(Clone, PartialEq, Debug)]
pub struct Start {
    pub name: String,
    pub command: String,
}

/// Where everything is
pub struct Places {
    root: PathBuf,
    launchers: PathBuf,
    documents: PathBuf,
}

impl Default for Places {
    fn default() -> Self {
        Places {
            root: home(".local/share/ashlar-windows"),
            launchers: home(".local/share/applications"),
            documents: home("Documents/Windows"),
        }
    }
}

/// Runs the words with Wine and waits for everything they start. The line tells that the first program is done.
const RUN: &str = "wine \"$@\" >/dev/null 2>&1; echo done; exec wineserver -w";

impl Places {
    fn program(&self, id: &str) -> PathBuf {
        self.root.join("programs").join(id)
    }

    /// Bubblewrap with all that a Windows program may see. `own` are the folders for what it changes.
    fn sandbox(&self, own: &[OsString]) -> Command {
        let mut command = Command::new("/usr/bin/bwrap");
        for link in [["usr/bin", "/bin"], ["usr/lib", "/lib"], ["usr/lib", "/lib64"]] {
            command.arg("--symlink").args(link);
        }
        for folder in ["/usr", "/etc", "/sys", "/run/systemd/resolve"] {
            command.args(["--ro-bind-try", folder, folder]);
        }
        command.args(["--proc", "/proc", "--dev", "/dev", "--dev-bind-try", "/dev/dri", "/dev/dri", "--dev-bind-try", "/dev/ntsync", "/dev/ntsync"]);
        command.args(["--tmpfs", "/tmp", "--tmpfs", "/home", "--dir", "/run/windows", "--chmod", "0700", "/run/windows"]);
        command.args(own).arg("--clearenv");
        let language = std::env::var("LANG").unwrap_or("C.UTF-8".into());
        for (name, value) in [
            ("PATH", "/usr/bin"),
            ("LANG", &language),
            ("USER", "windows"),
            ("HOME", "/home/windows"),
            ("XDG_RUNTIME_DIR", "/run/windows"),
            ("XDG_DATA_HOME", "/windows/share"),
            ("XDG_CURRENT_DESKTOP", "wayfire"), // Without one, Wine does not write down what it puts into Start.
            ("WINEPREFIX", "/windows/c"),
            ("WINEDEBUG", "-all"),
        ] {
            command.args(["--setenv", name, value]);
        }
        command.args(["--unshare-all", "--share-net", "--hostname", "windows"]);
        command.stdin(Stdio::null()).stderr(Stdio::null());
        command
    }

    /// The screen and the sound
    fn connect(command: &mut Command) {
        if let Some(number) = std::env::var("DISPLAY").ok().and_then(|display| Some(display.strip_prefix(':')?.split('.').next()?.to_string())) {
            let socket = format!("/tmp/.X11-unix/X{number}");
            command.args(["--ro-bind-try", &socket, &socket, "--setenv", "DISPLAY", &format!(":{number}")]);
        }
        command.arg("--ro-bind-try").arg(runtime_dir().join("pulse/native")).arg("/run/windows/pulse/native");
    }

    /// The Windows that all programs start from, made for this version of Wine. It takes about 15 seconds, once.
    fn base(&self, version: &str) -> Result<PathBuf> {
        let base = self.root.join(format!("base-{version}"));
        if !base.join("c/system.reg").exists() {
            let work = Workplace::new(&self.root)?;
            let new = work.0.join("new");
            fs::create_dir(&new).map_err(|error| error.to_string())?;
            // Wine only links its folders to those that are there now.
            let folders = ["--dir", "/home/windows/Documents", "--dir", "/home/windows/Desktop"].map(OsString::from);
            let own = ["--bind".into(), new.clone().into(), "/windows".into()].into_iter().chain(folders).collect::<Vec<_>>();
            let mut command = self.sandbox(&own);
            // It only changes what belongs to Windows: nothing it installs may become the app for a kind of file here.
            let words = "mkdir /windows/c; wine reg add 'HKCU\\Software\\Wine\\FileOpenAssociations' /v Enable /d N /f; wineserver -w";
            let done = command.args(["timeout", "180", "sh", "-c", words]).stdout(Stdio::null()).status();
            // Without room Wine goes on and says nothing, so the libraries for older programs, which come last, are counted.
            let count = |folder: &str| fs::read_dir(new.join("c/drive_c/windows").join(folder)).map_or(0, Iterator::count);
            let is_whole = new.join("c/system.reg").exists() && count("syswow64") * 10 > count("system32") * 9;
            if !done.is_ok_and(|done| done.success()) || !is_whole {
                return Err("Windows support could not be set up. Is there enough free space?".into());
            }
            let _ = delete(&base);
            fs::rename(&new, &base).map_err(|error| error.to_string())?;
        }
        // Older ones, when no program runs with them
        for entry in fs::read_dir(&self.root).into_iter().flatten().flatten() {
            let is_old = entry.file_name().to_string_lossy().starts_with("base-") && entry.path() != base;
            if is_old && Lock::on(&entry.path().join("lock"), true).is_some() {
                let _ = delete(&entry.path());
            }
        }
        Ok(base)
    }

    /// A command for a program in its place. None of the words yet.
    fn inside(&self, id: &str, more: &[OsString]) -> Result<Command> {
        let version = version().ok_or("Windows support is not installed.")?;
        fs::create_dir_all(&self.root).map_err(|error| error.to_string())?;
        // Two programs that start at the same moment would both make the base.
        let making = self.root.join("making");
        let _making = (0..400).find_map(|_| Lock::on(&making, true).or_else(|| {
            std::thread::sleep(Duration::from_millis(500));
            None
        }));
        let (base, place) = (self.base(&version)?, self.program(id));
        for folder in [place.join("own"), place.join("work"), place.join("desktop"), self.documents.clone()] {
            fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        }
        // Two at the same time would write over each other.
        let lock = Lock::on(&place.join("lock"), true).ok_or("It is already open.")?;
        let shared = Lock::on(&base.join("lock"), false).ok_or("Windows support is just being renewed. Try again.")?;
        let mut own: Vec<OsString> = vec!["--overlay-src".into(), base.into(), "--overlay".into(), place.join("own").into(), place.join("work").into(), "/windows".into()];
        own.extend(["--bind".into(), self.documents.clone().into(), "/home/windows/Documents".into()]);
        own.extend(["--bind".into(), place.join("desktop").into(), "/home/windows/Desktop".into()]);
        own.extend_from_slice(more);
        let mut command = self.sandbox(&own);
        Self::connect(&mut command);
        // SAFETY: fcntl is allowed between fork and exec. The locks move into the function and stay open.
        unsafe {
            command.pre_exec(move || {
                lock.hand_on();
                shared.hand_on();
                Ok(())
            })
        };
        Ok(command)
    }

    /// Installs what is in this file, or takes the program itself. It ends when the installer does.
    pub fn install(&self, file: &Path, name: &str, id: &str) -> Result<Vec<Start>> {
        let kind = kind_of(file).filter(|kind| *kind != Kind::Foreign).ok_or("This file can't be installed here.")?;
        let is_new = !self.program(id).exists();
        let done = self.try_install(file, name, id, kind);
        if done.is_err() && is_new {
            let _ = self.forget(id);
        }
        done
    }

    fn try_install(&self, file: &Path, name: &str, id: &str, kind: Kind) -> Result<Vec<Start>> {
        let place = self.program(id);
        let file_name = file.file_name().unwrap_or_default();
        let (from, to) = match folder_of(file) {
            Some(folder) => (folder, PathBuf::from("/install")),
            None => (file.to_path_buf(), Path::new("/install").join(file_name)),
        };
        let more: Vec<OsString> = vec!["--ro-bind".into(), from.clone().into(), to.into()];
        let inside = Path::new("/install").join(file_name);
        let mut command = self.inside(id, &more)?;
        command.args(["sh", "-c", RUN, "sh"]);
        if kind == Kind::Package {
            command.args(["msiexec", "/i"]);
        }
        let mut child = command.arg(&inside).stdout(Stdio::piped()).spawn().map_err(|error| error.to_string())?;
        drop(command); // and with it our end of the locks
        self.wait(&mut child, &place);
        let mut found = self.shortcuts(&place);
        if found.is_empty() {
            if kind == Kind::Package || is_setup(file) {
                return Err("Nothing was installed.".into());
            }
            self.keep(id, name, &from, file_name, &more)?;
            found = self.shortcuts(&place);
        }
        self.write_launchers(id, &found)
    }

    /// Until everything is closed, or what was installed is there and its installer is done: many offer to open the program
    /// at the end, or leave something running.
    fn wait(&self, child: &mut Child, place: &Path) {
        let printed = child.stdout.take();
        let first = std::thread::spawn(move || printed.map(|mut printed| printed.read(&mut [0; 8])));
        let mut since = None;
        while let Ok(None) = child.try_wait() {
            if first.is_finished() && !self.shortcuts(place).is_empty() {
                if since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(5) {
                    return;
                }
            } else {
                since = None;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    }

    /// A program without an installer: it is copied into its place, and gets a shortcut as an installer would make it.
    fn keep(&self, id: &str, name: &str, from: &Path, file_name: &std::ffi::OsStr, more: &[OsString]) -> Result {
        let target = format!("C:\\Program Files\\{id}\\{}", file_name.to_string_lossy());
        let link = format!("C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\{}.lnk", plain(name));
        let text = |text: &str| text.replace('"', "\"\"");
        let script = format!(
            "Set s = CreateObject(\"WScript.Shell\").CreateShortcut(\"{}\")\r\ns.TargetPath = \"{}\"\r\ns.WorkingDirectory = \"C:\\Program Files\\{id}\"\r\ns.Save\r\n",
            text(&link),
            text(&target),
        );
        let file = self.program(id).join("desktop/.shortcut.vbs");
        // Windows reads scripts in UTF-16.
        let bytes: Vec<u8> = "\u{feff}".chars().chain(script.chars()).collect::<String>().encode_utf16().flat_map(u16::to_le_bytes).collect();
        fs::write(&file, bytes).map_err(|error| error.to_string())?;
        let words = "f=\"/windows/c/drive_c/Program Files/$1\"; mkdir -p \"$f\" && cp -r /install/. \"$f\" && chmod -R u+rwX \"$f\" && \
                     timeout 60 wine cscript /windows-script.vbs; wineserver -w";
        let mut more = more.to_vec();
        more.extend(["--ro-bind".into(), file.clone().into(), "/windows-script.vbs".into()]);
        // The lock of the one before is gone only when all of it has ended.
        let mut command = self.inside(id, &more)?;
        let done = command.args(["sh", "-c", words, "sh", id]).stdout(Stdio::null()).status();
        let _ = fs::remove_file(&file);
        match done {
            Ok(_) if !self.shortcuts(&self.program(id)).is_empty() => Ok(()),
            _ => Err(format!("{} could not be copied. Is there enough free space?", from.display())),
        }
    }

    /// What Wine wrote down about the shortcuts in Windows' Start menu and on its desktop: name, launcher and what it starts
    fn shortcuts(&self, place: &Path) -> Vec<(String, PathBuf, String)> {
        let mut found = Vec::<(String, PathBuf, String)>::new();
        let mut files = files_in(&place.join("own/share/applications/wine/Programs"));
        files.sort();
        files.extend(files_in(&place.join("desktop")));
        for file in files.into_iter().filter(|file| file.extension().is_some_and(|end| end == "desktop")) {
            let Some(app) = read_launcher(&file) else { continue };
            // Wine quotes every backslash twice.
            let Some(start) = split_words(&app.command).and_then(|words| Some(words.last()?.replace("\\\\", "\\"))) else { continue };
            if start.to_lowercase().ends_with(".lnk") && !is_extra(&app.title) && !found.iter().any(|(name, ..)| *name == app.title) {
                found.push((app.title, file, start));
            }
        }
        found
    }

    fn write_launchers(&self, id: &str, found: &[(String, PathBuf, String)]) -> Result<Vec<Start>> {
        let place = self.program(id);
        for old in self.launchers_of(id) {
            let _ = fs::remove_file(old);
        }
        let mut list = String::new();
        let mut starts = Vec::new();
        for (number, (name, file, start)) in found.iter().enumerate() {
            let text = fs::read_to_string(file).unwrap_or_default();
            let value = |key: &str| text.lines().find_map(|line| line.strip_prefix(key)).unwrap_or_default().to_string();
            let icon = place.join(format!("icon-{number}.png"));
            let has_icon = largest_icon(&place, &value("Icon=")).is_some_and(|from| fs::copy(from, &icon).is_ok());
            let icon = if has_icon { icon.to_string_lossy().into_owned() } else { "application-x-executable".into() };
            let command = format!("{PROGRAM} --start {} {number}", quote_word(id));
            let launcher = format!(
                "[Desktop Entry]\nType=Application\nName={}\nComment=Windows program\nExec={command}\nIcon={icon}\nStartupWMClass={}\nTerminal=false\n",
                name.replace('\\', "\\\\"),
                value("StartupWMClass="),
            );
            write(&self.launchers.join(format!("ashlar-windows-{id}-{number}.desktop")), &launcher)?;
            list += &format!("{}\t{start}\n", value("StartupWMClass="));
            starts.push(Start { name: name.clone(), command });
        }
        write(&place.join("starts"), &list)?;
        Ok(starts)
    }

    fn launchers_of(&self, id: &str) -> Vec<PathBuf> {
        let prefix = format!("ashlar-windows-{id}-");
        let ours = |path: &PathBuf| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let number = name.strip_prefix(&prefix).and_then(|rest| rest.strip_suffix(".desktop"));
            number.is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
        };
        fs::read_dir(&self.launchers).into_iter().flatten().flatten().map(|entry| entry.path()).filter(ours).collect()
    }

    /// Becomes the program. It only comes back if that fails: then it says the window to bring forward, or why.
    pub fn start(&self, id: &str, number: usize) -> std::result::Result<std::convert::Infallible, (Option<String>, String)> {
        let list = if is_id(id) { fs::read_to_string(self.program(id).join("starts")).unwrap_or_default() } else { String::new() };
        let Some((class, start)) = list.lines().nth(number).and_then(|line| line.split_once('\t')) else {
            return Err((None, "This program is not installed anymore.".into()));
        };
        let mut command = self.inside(id, &[]).map_err(|error| (Some(class.to_string()).filter(|_| error.contains("already")), error))?;
        let error = command.args(["sh", "-c", RUN, "sh", start]).stdout(Stdio::null()).exec();
        Err((None, error.to_string()))
    }

    /// What there is to delete of the program that this command starts, and everything that starts it
    fn files_of(&self, command: &str) -> Option<(String, Vec<PathBuf>, Vec<String>)> {
        let words = split_words(command)?;
        let at = words.iter().position(|word| word == PROGRAM)?;
        let [flag, id, _] = words.get(at + 1..)? else { return None };
        let place = self.program(id);
        if flag != "--start" || !is_id(id) || !place.is_dir() {
            return None;
        }
        let mut files = self.launchers_of(id);
        let starts = (0..files.len()).map(|number| format!("{PROGRAM} --start {} {number}", quote_word(id))).collect();
        files.push(place);
        Some((id.clone(), files, starts))
    }

    /// Deletes a program with everything it saved, but not ~/Documents/Windows.
    fn forget(&self, id: &str) -> Result {
        let place = self.program(id);
        // It may have been closed just now: Wine needs about 4 seconds to end.
        let is_closed = || (0..20).any(|_| Lock::on(&place.join("lock"), true).is_some() || {
            std::thread::sleep(Duration::from_millis(if cfg!(test) { 1 } else { 300 }));
            false
        });
        if place.is_dir() && !is_closed() {
            return Err("Close it first.".into());
        }
        // The kernel leaves a folder there that nobody may open.
        let _ = fs::set_permissions(place.join("work/work"), Permissions::from_mode(0o700));
        self.launchers_of(id).iter().chain([&place]).try_for_each(|file| delete(file))
    }
}

/// The id of the program that this command starts, with all commands that start it
pub fn find(command: &str) -> Option<(String, Vec<String>)> {
    Places::default().files_of(command).map(|(id, _, starts)| (id, starts))
}

pub fn uninstall(id: &str) -> Result {
    if is_id(id) { Places::default().forget(id) } else { Err("There is no such program.".into()) }
}

/// Only names that we give: it becomes the name of a folder.
fn is_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The folder that an installer needs as a whole, as when it was unpacked. Not Downloads or another of the user's folders.
fn folder_of(file: &Path) -> Option<PathBuf> {
    let folder = file.parent()?;
    let inside = folder.strip_prefix(home("")).ok()?;
    (inside.components().count() > 1).then(|| folder.to_path_buf())
}

/// A name that Windows allows for a file
fn plain(name: &str) -> String {
    name.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { ' ' } else { c }).collect()
}

/// Whether this is an installer, and not the program itself. Most are made with one of a few tools, and nearly all ask for
/// administrator rights, which a program without an installer rarely does.
fn is_setup(file: &Path) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    if ["setup", "install"].iter().any(|word| name.contains(word)) {
        return true;
    }
    let mut start = Vec::new(); // What is packed in it comes after the program.
    let _ = File::open(file).and_then(|file| file.take(4 << 20).read_to_end(&mut start));
    let marks = ["requireAdministrator", "Nullsoft", "Inno Setup", "InstallShield"];
    marks.iter().any(|mark| start.windows(mark.len()).any(|part| part == mark.as_bytes()))
}

/// What installers put into Start next to the program
fn is_extra(title: &str) -> bool {
    let title = title.to_lowercase();
    ["uninstall", "remove ", "help", "readme", "read me", "manual", "website", "release notes", "documentation", "license", "changelog", "faq"]
        .iter()
        .any(|word| title.contains(word))
}

fn largest_icon(place: &Path, name: &str) -> Option<PathBuf> {
    let wanted = format!("{name}.png");
    let icons = files_in(&place.join("own/share/icons/hicolor")).into_iter().filter(|file| file.ends_with(&wanted));
    icons.max_by_key(|file| fs::metadata(file).map_or(0, |file| file.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(work: &Workplace) -> Places {
        Places { root: work.0.join("windows"), launchers: work.0.join("launchers"), documents: work.0.join("documents") }
    }

    #[test]
    fn knows_files_for_windows() {
        let work = Workplace::new(&std::env::temp_dir()).unwrap();
        let file = |name: &str, start: &[u8], processor: u16| {
            let mut bytes = vec![0; 70];
            bytes[..start.len()].copy_from_slice(start);
            bytes[60] = 64;
            bytes[64..68].copy_from_slice(b"PE\0\0");
            bytes[68..].copy_from_slice(&processor.to_le_bytes());
            fs::write(work.0.join(name), bytes).unwrap();
            kind_of(&work.0.join(name))
        };
        assert_eq!(file("a.exe", b"MZ", 0x8664), Some(Kind::Program));
        assert_eq!(file("B.EXE", b"MZ", 0x14c), Some(Kind::Program));
        assert_eq!(file("arm.exe", b"MZ", 0xaa64), Some(Kind::Foreign));
        assert_eq!(file("a.msi", &[0xd0, 0xcf, 0x11, 0xe0], 0), Some(Kind::Package));
        assert_eq!(file("page.exe", b"<html>", 0), None);
        assert_eq!(file("a.zip", b"PK", 0), None);
    }

    /// What Wine 11 writes for 7-Zip
    fn installed(places: &Places, id: &str) {
        let own = places.program(id).join("own/share");
        let launcher = |name: &str| {
            format!(
                "[Desktop Entry]\nName={name}\nExec=env \"WINEPREFIX=/windows/c\" wine \"C:\\\\\\\\ProgramData\\\\\\\\Start Menu\\\\\\\\{name}.lnk\"\nType=Application\nIcon=EA23_7zFM.0\nStartupWMClass=7zfm.exe\n"
            )
        };
        for name in ["7-Zip Help", "7-Zip File Manager", "Uninstall 7-Zip"] {
            write(&own.join(format!("applications/wine/Programs/7-Zip/{name}.desktop")), &launcher(name)).unwrap();
        }
        write(&places.program(id).join("desktop/7-Zip File Manager.desktop"), &launcher("7-Zip File Manager")).unwrap();
        write(&own.join("icons/hicolor/16x16/apps/EA23_7zFM.0.png"), "small").unwrap();
        write(&own.join("icons/hicolor/48x48/apps/EA23_7zFM.0.png"), "the large one").unwrap();
    }

    #[test]
    fn puts_programs_into_start_and_takes_them_out_again() {
        let work = Workplace::new(&std::env::temp_dir()).unwrap();
        let places = places(&work);
        installed(&places, "7z");
        installed(&places, "7z-2");
        let other = places.write_launchers("7z-2", &places.shortcuts(&places.program("7z-2"))).unwrap();
        let starts = places.write_launchers("7z", &places.shortcuts(&places.program("7z"))).unwrap();
        assert_eq!(starts, [Start { name: "7-Zip File Manager".into(), command: format!("{PROGRAM} --start 7z 0") }]);
        assert_eq!(fs::read_to_string(places.program("7z").join("starts")).unwrap(), "7zfm.exe\tC:\\ProgramData\\Start Menu\\7-Zip File Manager.lnk\n");
        let launcher = read_launcher(&places.launchers.join("ashlar-windows-7z-0.desktop")).unwrap();
        assert_eq!((&*launcher.command, &*launcher.window_class), (&*starts[0].command, "7zfm.exe"));
        assert_eq!(fs::read_to_string(launcher.icon).unwrap(), "the large one");

        let (id, files, commands) = places.files_of(&starts[0].command).unwrap();
        assert_eq!((&*id, files.len(), commands), ("7z", 2, vec![starts[0].command.clone()]));
        for no in ["--start ../7z 0", "--start .. 0", "--start 7z", "--start gone 0", "file.exe"] {
            assert!(places.files_of(&format!("{PROGRAM} {no}")).is_none(), "{no}");
        }
        let running = Lock::on(&places.program("7z").join("lock"), true);
        assert!(running.is_some() && places.forget("7z").is_err());
        drop(running);
        let closed = places.program("7z").join("work/work"); // as the kernel leaves it
        fs::create_dir_all(&closed).unwrap();
        fs::set_permissions(&closed, Permissions::from_mode(0)).unwrap();
        places.forget("7z").unwrap();
        assert!(!places.program("7z").exists() && places.launchers_of("7z").is_empty());
        assert!(places.files_of(&other[0].command).is_some());
    }

    #[test]
    fn shows_an_installer_only_what_belongs_to_it() {
        assert_eq!(folder_of(&home("Downloads/setup.exe")), None);
        assert_eq!(folder_of(&home("setup.exe")), None);
        assert_eq!(folder_of(Path::new("/run/media/setup.exe")), None);
        assert_eq!(folder_of(&home("Downloads/game/setup.exe")), Some(home("Downloads/game")));
        assert!(is_setup(Path::new("FooSetup-1.2.exe")) && !is_setup(Path::new("putty.exe")));
        let work = Workplace::new(&std::env::temp_dir()).unwrap();
        let file = work.0.join("foo-1.2.exe");
        fs::write(&file, "MZ … level='requireAdministrator' …").unwrap();
        assert!(is_setup(&file));
        assert!(is_extra("Uninstall Foo") && !is_extra("Notepad++"));
        assert_eq!(plain("a/b: c"), "a b  c");
    }
}
