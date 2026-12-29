//! What the recipes for apps that are in neither Arch nor Flathub share: downloading, unpacking, and running programs

use crate::json::Json;
use crate::output;
use std::ffi::OsStr;
use std::fs::{self, DirBuilder};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What went wrong, in words for the user
pub type Result<T = ()> = std::result::Result<T, String>;

const BROWSER: &str = "Mozilla/5.0 (X11; Linux x86_64)";

pub fn say(line: &str) {
    println!("{line}");
}

/// Runs a program to its end. What it prints is seen as it comes.
pub fn run(command: &mut Command) -> Result {
    let name = command.get_program().to_string_lossy().into_owned();
    match command.stdin(Stdio::null()).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => Err(format!("{name} did not finish its work")),
        Err(error) => Err(format!("{name}: {error}")),
    }
}

/// A program with its words, for `run`
pub fn program(words: &[&str]) -> Command {
    let mut command = Command::new(words[0]);
    command.args(&words[1..]);
    command
}

/// Whether there is a program with this name
pub fn there_is(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| is_in(name, &path))
}

/// Whether there is a program with this name in one of these folders, "a:b"
pub fn is_in(name: &str, folders: &OsStr) -> bool {
    std::env::split_paths(folders).any(|folder| is_program(&folder.join(name)))
}

/// A file that may be started
pub fn is_program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

fn curl(words: &[&str]) -> Result<String> {
    let all = [&["curl", "-fsSL", "--proto", "=https", "--max-time", "60", "-A", BROWSER], words].concat();
    let done = Command::new("curl").args(&all[1..]).stdin(Stdio::null()).output().map_err(|error| format!("curl: {error}"))?;
    if !done.status.success() {
        return Err(String::from_utf8_lossy(&done.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

/// The text at this address
pub fn fetch(address: &str) -> Result<String> {
    curl(&[address])
}

pub fn fetch_json(address: &str) -> Result<Json> {
    Json::parse(&fetch(address)?).ok_or_else(|| "the maker's site gave an answer that makes no sense".to_string())
}

/// The address that this one leads to, and what tells its versions apart. Only the start of the file is downloaded.
pub fn version_at(address: &str) -> Result<(String, String)> {
    // Not every server answers a question for the headers alone. This one ends as soon as they are there.
    let words = ["-sSL", "--proto", "=https", "--max-time", "60", "-A", BROWSER, "--max-filesize", "1", "-o", "/dev/null"];
    let done = Command::new("curl").args(words).args(["-D", "-", "-w", "\naddress: %{url_effective}\n", address]).stdin(Stdio::null()).output();
    let done = done.map_err(|error| format!("curl: {error}"))?;
    // 63: the file is bigger than allowed, which is what is wanted here
    if !done.status.success() && done.status.code() != Some(63) {
        return Err(String::from_utf8_lossy(&done.stderr).trim().to_string());
    }
    version_in_headers(&String::from_utf8_lossy(&done.stdout)).ok_or_else(|| "the maker's site did not answer".to_string())
}

fn version_in_headers(printed: &str) -> Option<(String, String)> {
    // Every address on the way has headers of its own. Those of the last one count.
    let last = printed.rfind("HTTP/").map(|start| &printed[start..])?;
    let get = |wanted: &str| {
        let mut lines = last.lines().filter_map(|line| line.split_once(':'));
        lines.find(|(name, _)| name.eq_ignore_ascii_case(wanted)).map(|(_, value)| value.trim().to_string())
    };
    let address = get("address")?;
    let version = get("etag").or_else(|| get("last-modified")).unwrap_or_else(|| address.clone());
    Some((address, version.trim_matches('"').to_string()))
}

/// Downloads a file, and compares it with the checksum unless that is empty.
pub fn download(address: &str, checksum: &str, file: &Path) -> Result {
    run(program(&["curl", "-fsSL", "--proto", "=https", "--retry", "3", address, "-o"]).arg(file))?;
    if !checksum.is_empty() && !has_checksum(file, checksum) {
        return Err("the download does not match the maker's checksum".into());
    }
    Ok(())
}

/// Downloads a file of a release on GitHub, and tells how many percent of it are here: not every one, or that would be
/// more work than the download.
pub fn download_telling(asset: &Json, file: &Path, tell: &mut dyn FnMut(u64)) -> Result {
    let size = asset.number("size").unwrap_or_default() as u64;
    let address = asset.text("browser_download_url").to_string();
    let checksum = asset.text("digest").strip_prefix("sha256:").unwrap_or_default().to_string();
    let to = file.to_path_buf();
    let work = std::thread::spawn(move || download(&address, &checksum, &to));
    let mut last = 0;
    while !work.is_finished() {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let here = fs::metadata(file).map_or(0, |file| file.len());
        let percent = (here * 100).checked_div(size).unwrap_or(0).min(100) / 5 * 5;
        if percent > last {
            last = percent;
            tell(percent);
        }
    }
    work.join().unwrap_or_else(|_| Err("the download stopped".into()))
}

/// Whether the file is there and has this SHA-256 checksum
pub fn has_checksum(file: &Path, checksum: &str) -> bool {
    let (worked, printed) = output(300, &["sha256sum", "--", &file.to_string_lossy()]);
    // It puts a backslash before the sum when the name of the file has special characters.
    let sum = printed.split_whitespace().next().unwrap_or_default().trim_start_matches('\\');
    worked && sum.eq_ignore_ascii_case(checksum)
}

/// Unpacks a file. What kind it is, its address tells.
pub fn unpack(archive: &Path, address: &str, to: &Path) -> Result {
    fs::create_dir_all(to).map_err(|error| error.to_string())?;
    let name = address.split('?').next().unwrap_or_default();
    let bsdtar = |words: &[&str], file: &Path| {
        let mut command = Command::new("bsdtar");
        command.args(words).arg(file);
        command
    };
    if name.ends_with(".AppImage") {
        fs::set_permissions(archive, fs::Permissions::from_mode(0o755)).map_err(|error| error.to_string())?;
        return run(Command::new(archive).arg("--appimage-extract").current_dir(to).stdout(Stdio::null()));
    }
    if !name.ends_with(".deb") {
        return run(bsdtar(&["-xf"], archive).arg("-C").arg(to));
    }
    let list = bsdtar(&["-tf"], archive).output().map_err(|error| error.to_string())?;
    let list = String::from_utf8_lossy(&list.stdout).into_owned();
    let inner = list.lines().find(|line| line.starts_with("data.tar")).ok_or("the download is damaged")?;
    let mut data = bsdtar(&["-xOf"], archive).arg(inner).stdout(Stdio::piped()).spawn().map_err(|error| error.to_string())?;
    let packed = data.stdout.take().ok_or("the download is damaged")?;
    let unpacked = Command::new("bsdtar").args(["-xf", "-", "-C"]).arg(to).stdin(packed).status();
    if !data.wait().is_ok_and(|status| status.success()) || !unpacked.is_ok_and(|status| status.success()) {
        return Err("the download is damaged".into());
    }
    Ok(())
}

/// A new folder that is deleted when this is dropped
pub struct Workplace(pub PathBuf);

impl Workplace {
    pub fn new(parent: &Path) -> Result<Workplace> {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        for number in 0..100 {
            let folder = parent.join(format!(".ashlar-new-{}-{number}", std::process::id()));
            // Only for this user. A folder that is there already is somebody else's.
            match DirBuilder::new().mode(0o700).create(&folder) {
                Ok(()) => return Ok(Workplace(folder)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        Err(format!("there is no place for a new folder in {}", parent.display()))
    }
}

impl Drop for Workplace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every file in this folder and those in it. It does not follow links to folders.
pub fn files_in(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => files.extend(files_in(&entry.path())),
            Ok(_) => files.push(entry.path()),
            Err(_) => {}
        }
    }
    files
}

/// Deletes a file, a link or a whole folder. Nothing there is fine, too.
pub fn delete(path: &Path) -> Result {
    let deleted = match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => Ok(()),
    };
    deleted.map_err(|error| format!("{}: {error}", path.display()))
}

pub fn write(file: &Path, text: &str) -> Result {
    let folder = file.parent().map_or(Ok(()), fs::create_dir_all);
    folder.and_then(|()| fs::write(file, text)).map_err(|error| format!("{}: {error}", file.display()))
}

pub const FLATHUB: &str = "https://flathub.org/repo/flathub.flatpakrepo";

/// Adds Flathub, for this user, where apps and what they need come from.
pub fn add_flathub() -> Result {
    run(&mut program(&["flatpak", "remote-add", "--if-not-exists", "--user", "flathub", FLATHUB]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_versions_apart_by_the_last_headers() {
        let printed = "HTTP/2 302 \r\netag: \"old\"\r\nlocation: x\r\n\r\nHTTP/2 200 \r\nETag: \"abc-1\"\r\n\r\n\naddress: https://x.y/z.deb\n";
        assert_eq!(version_in_headers(printed), Some(("https://x.y/z.deb".into(), "abc-1".into())));
        let dated = "HTTP/1.1 200 OK\r\nLast-Modified: Mon, 01 Jan\r\n\r\n\naddress: https://x.y/z\n";
        assert_eq!(version_in_headers(dated).unwrap().1, "Mon, 01 Jan");
        assert_eq!(version_in_headers("HTTP/2 200\r\n\r\n\naddress: https://x.y/z\n").unwrap().1, "https://x.y/z");
        assert_eq!(version_in_headers(""), None);
    }

    #[test]
    fn a_workplace_is_gone_afterwards() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let folder = place.0.clone();
        write(&folder.join("a/b/c.txt"), "x").unwrap();
        std::os::unix::fs::symlink("/usr", folder.join("a/link")).unwrap();
        let mut files = files_in(&folder);
        files.sort();
        assert_eq!(files, [folder.join("a/b/c.txt"), folder.join("a/link")]);
        delete(&folder.join("a/link")).unwrap();
        assert!(Path::new("/usr/bin").is_dir());
        drop(place);
        assert!(!folder.exists());
    }
}
