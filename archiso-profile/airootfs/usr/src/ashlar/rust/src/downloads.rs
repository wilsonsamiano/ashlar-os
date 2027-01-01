//! Installing an app from a file in Downloads: what kind of file it is, what the app is called, and how it gets its
//! place in Home, Start and search

use crate::ai_apps::{find_program, is_elf};
use crate::apps::{read_launcher, removed_apps};
use crate::json::{Json, object};
use crate::recipes::{self, Result, Workplace, delete, files_in, is_program, write};
use crate::store::{self, reason};
use crate::windows;
use crate::{each_line, home, output, quote_word, split_words, tiles};
use std::fs::{self, File, Permissions};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    AppImage,
    Flatpak,
    /// A package of Arch Linux
    Package,
    /// A folder with the app in it, packed
    Archive,
    /// A program for Windows, or its installer
    Windows,
    /// For Debian, Ubuntu or Fedora
    Foreign,
    Unknown,
}

const ARCHIVES: [&str; 8] = [".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tar.zst", ".tar", ".zip"];
const PACKAGES: [&str; 3] = [".pkg.tar.zst", ".pkg.tar.xz", ".pkg.tar.gz"];

/// The start of a file, as far as it tells what the file is
fn start_of(file: &Path) -> [u8; 20] {
    let mut start = [0; 20];
    let _ = File::open(file).and_then(|mut file| file.read_exact(&mut start));
    start
}

impl Kind {
    pub fn of(file: &Path) -> Kind {
        let name = file.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let ends = |ends: &[&str]| ends.iter().any(|end| name.ends_with(end));
        let for_windows = || windows::kind_of(file).is_some_and(|kind| kind != windows::Kind::Foreign);
        if ends(&[".appimage"]) || start_of(file)[8..10] == *b"AI" {
            Kind::AppImage // It has this mark in it, whatever its name is.
        } else if ends(&[".flatpakref", ".flatpak"]) {
            Kind::Flatpak
        } else if ends(&PACKAGES) {
            Kind::Package
        } else if ends(&ARCHIVES) {
            Kind::Archive
        } else if ends(&[".deb", ".rpm"]) {
            Kind::Foreign
        } else if ends(&[".exe", ".msi"]) && for_windows() {
            Kind::Windows
        } else {
            Kind::Unknown
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Kind::AppImage => "Linux app (AppImage)",
            Kind::Flatpak => "Flatpak app",
            Kind::Package => "Arch Linux package",
            Kind::Archive => "Packed folder with an app in it",
            Kind::Windows => "Program for Windows",
            Kind::Foreign => "Package for Debian, Ubuntu or Fedora",
            Kind::Unknown => "Not an app this device knows",
        }
    }
}

/// Whether a word of a file's name is about the version or the kind of computer, and no longer the app's name
fn is_detail(word: &str) -> bool {
    let word = word.to_lowercase();
    let number = word.strip_prefix('v').unwrap_or(&word);
    let is_version = number.starts_with(|c: char| c.is_ascii_digit())
        && (number.contains('.') || number.chars().all(|c| c.is_ascii_digit()));
    is_version || ["linux", "linux64", "x86", "x64", "amd64", "x86.64", "aarch64", "arm64", "setup"].contains(&word.as_str())
}

/// The name of the app, from that of its file: "my-app_1.2.3-linux-x86_64.AppImage" is My App.
pub fn name_of(file: &Path) -> String {
    let whole: String = file.file_name().unwrap_or_default().to_string_lossy().chars().filter(|c| !c.is_control()).collect();
    let small = whole.to_ascii_lowercase();
    let ends = PACKAGES.iter().chain(&ARCHIVES).chain(&[".appimage", ".flatpakref", ".flatpak", ".deb", ".rpm", ".exe", ".msi"]);
    let end = ends.filter(|end| small.ends_with(*end)).map(|end| end.len()).max().unwrap_or(0);
    let mut name = &whole[..whole.len() - end];
    // org.gimp.GIMP
    let last = name.rsplit('.').next().unwrap_or(name);
    if Kind::of(file) == Kind::Flatpak && name.split('.').count() > 2 && last.starts_with(|c: char| c.is_alphabetic()) {
        name = last;
    }
    let words: Vec<&str> = name.split(['-', '_', ' ']).filter(|word| !word.is_empty()).collect();
    let count = words.iter().skip(1).position(|word| is_detail(word)).map_or(words.len(), |at| at + 1);
    let word = |word: &&str| {
        let mut letters = word.chars();
        let first = letters.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
        first + letters.as_str()
    };
    let name = words[..count].iter().map(word).collect::<Vec<_>>().join(" ");
    if name.is_empty() { "App".into() } else { name }
}

/// The same for names of files and tiles: "my-app"
pub fn id_of(name: &str) -> String {
    let small = name.to_lowercase();
    let parts: Vec<&str> = small.split(|c: char| !c.is_ascii_alphanumeric()).filter(|part| !part.is_empty()).collect();
    if parts.is_empty() { "app".into() } else { parts.join("-") }
}

/// An app that is installed now
#[derive(PartialEq, Debug)]
pub struct Installed {
    pub name: String,
    /// What starts it
    pub command: Option<String>,
}

/// A path as the Exec line of a launcher needs it
fn for_launcher(path: &Path) -> String {
    let mut out = String::from("\"");
    for c in path.to_string_lossy().chars() {
        match c {
            // Once for the quotes, and once more for the file
            '"' | '`' | '$' => out.extend(['\\', '\\', c]),
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out + "\""
}

/// Where apps from Downloads go
pub struct Places {
    app_images: PathBuf,
    folders: PathBuf,
    launchers: PathBuf,
}

impl Default for Places {
    fn default() -> Self {
        Places {
            app_images: home(".local/share/Applications"),
            folders: home(".local/share/ashlar-apps"),
            launchers: home(".local/share/applications"),
        }
    }
}

impl Places {
    fn files_of(&self, command: &str) -> Option<Vec<PathBuf>> {
        let program = PathBuf::from(split_words(command)?.first()?);
        let below = |folder: &Path| {
            let inside = program.strip_prefix(folder).ok()?;
            let plain = inside.components().all(|part| matches!(part, Component::Normal(_)));
            plain.then(|| inside.iter().next().map(|first| folder.join(first)))?
        };
        let place = below(&self.app_images).or_else(|| below(&self.folders))?;
        let is_ours = |path: &PathBuf| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let starts = || read_launcher(path).and_then(|app| split_words(&app.command)?.into_iter().next());
            name.starts_with("ashlar-user-") && name.ends_with(".desktop") && starts().is_some_and(|start| Path::new(&start) == program)
        };
        let mut files: Vec<_> = fs::read_dir(&self.launchers).ok()?.flatten().map(|entry| entry.path()).filter(is_ours).collect();
        if files.is_empty() {
            return None;
        }
        files.push(place);
        Some(files)
    }

    /// The launcher for Start and search
    fn launcher(&self, id: &str, name: &str, program: &Path) -> Result<Installed> {
        let folder = program.parent().unwrap_or(Path::new("/"));
        let text = format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec={}\nPath={}\nIcon=application-x-executable\nTerminal=false\n",
            name.replace('\\', "\\\\"),
            for_launcher(program),
            folder.to_string_lossy().replace('\\', "\\\\"),
        );
        write(&self.launchers.join(format!("ashlar-user-{id}.desktop")), &text)?;
        let _ = output(20, &["update-desktop-database", &self.launchers.to_string_lossy()]);
        Ok(Installed { name: name.into(), command: Some(quote_word(&program.to_string_lossy())) })
    }

    fn app_image(&self, file: &Path, name: &str) -> Result<Installed> {
        let start = start_of(file);
        if !start.starts_with(b"\x7fELF") || !is_complete(file).unwrap_or(false) {
            return Err("The file is damaged. Download it again.".into());
        }
        // The processor it was made for: this is any x86, and the two bytes say which.
        if start[18..20] != [0x3e, 0] {
            return Err("This app was made for another kind of processor. Look for the one named x86_64 or amd64.".into());
        }
        let id = id_of(name);
        // The same name for every version, so that the tile and the launcher stay right after an update
        let place = self.app_images.join(format!("{id}.AppImage"));
        let is_same = matches!((file.canonicalize(), place.canonicalize()), (Ok(file), Ok(place)) if file == place);
        if !is_same {
            // A program that is running can be replaced, but not written to.
            let work = Workplace::new(&self.app_images)?;
            let new = work.0.join("new");
            let failed = |error: std::io::Error| copy_error(&error);
            fs::copy(file, &new).map_err(failed)?;
            fs::set_permissions(&new, Permissions::from_mode(0o755)).map_err(failed)?;
            fs::rename(&new, &place).map_err(failed)?;
        } else if !is_program(&place) {
            fs::set_permissions(&place, Permissions::from_mode(0o755)).map_err(|error| error.to_string())?;
        }
        self.launcher(&id, name, &place)
    }

    fn archive(&self, file: &Path, name: &str) -> Result<Installed> {
        let id = id_of(name);
        let work = Workplace::new(&self.folders)?;
        let (new, old) = (work.0.join("new"), work.0.join("old"));
        fs::create_dir(&new).map_err(|error| copy_error(&error))?;
        let mut printed = Vec::new();
        let words = ["bsdtar", "-xf", &file.to_string_lossy(), "-C", &new.to_string_lossy()];
        if each_line(&words, |line| printed.push(line.to_string())).ok().flatten() != Some(0) {
            let full = printed.iter().any(|line| line.to_lowercase().contains("no space left"));
            return Err(if full { reason(&printed) } else { "The file is damaged. Download it again.".into() });
        }
        let Some(found) = main_program(&new, &id) else {
            return Err("There is no program for this device in it. It may be source code, or for Windows.".into());
        };
        let place = self.folders.join(&id);
        let moved = |from: &Path, to: &Path| fs::rename(from, to).map_err(|error| copy_error(&error));
        if fs::symlink_metadata(&place).is_ok() {
            moved(&place, &old)?;
        }
        moved(&new, &place).inspect_err(|_| {
            let _ = fs::rename(&old, &place);
        })?;
        let _ = delete(&old);
        self.launcher(&id, name, &place.join(found))
    }
}

fn copy_error(error: &std::io::Error) -> String {
    reason(&[error.to_string()])
}

/// The program to start in an unpacked folder, as a path in it
fn main_program(folder: &Path, id: &str) -> Option<PathBuf> {
    let known = [id.to_string(), id.replace('-', ""), id.split('-').next().unwrap_or(id).to_string()];
    let found = known.iter().find_map(|name| find_program(folder, name)).or_else(|| {
        let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let is_script = |path: &Path| start_of(path).starts_with(b"#!");
        let helps = |name: &str| {
            let words = ["install", "uninstall", "setup", "update", "sandbox", "crash", "helper", "postinst", "configure"];
            name.contains(".so") || words.iter().any(|word| name.contains(word))
        };
        let files = files_in(folder).into_iter().filter(|path| !path.is_symlink() && is_program(path) && (is_elf(path) || is_script(path)));
        // The app's own name first, then what is no helper, what lies on top, and programs before scripts
        files.min_by_key(|path| {
            let name = name(path);
            let is_named = known.iter().any(|known| name.split('.').next() == Some(known));
            (!is_named, helps(&name), path.components().count(), is_script(path), name)
        })
    })?;
    found.strip_prefix(folder).ok().map(Path::to_path_buf)
}

/// Whether nothing is missing at the end, as after a download that stopped. An AppImage is a small program with the app
/// packed behind it, and both say how long they are.
fn is_complete(file: &Path) -> std::io::Result<bool> {
    let mut file = File::open(file)?;
    let size = file.metadata()?.len();
    let mut head = [0; 64];
    file.read_exact(&mut head)?;
    let number = |bytes: &[u8]| bytes.iter().rev().fold(0u64, |all, byte| all << 8 | u64::from(*byte));
    // The table at the end of the program: where it starts, and how large and how many its entries are
    let program = number(&head[0x28..0x30]).saturating_add(number(&head[0x3a..0x3c]) * number(&head[0x3c..0x3e]));
    if program > size {
        return Ok(false);
    }
    let mut packed = [0; 48];
    file.seek(SeekFrom::Start(program))?;
    if file.read_exact(&mut packed).is_err() || !packed.starts_with(b"hsqs") {
        return Ok(true); // packed in another way, which does not tell
    }
    Ok(program.saturating_add(number(&packed[40..48])) <= size)
}

/// What there is to delete of the app from Downloads that is started like this: its launcher, and then its program.
/// None if it is not such an app.
pub fn files_of(command: &str) -> Option<Vec<PathBuf>> {
    Places::default().files_of(command)
}

/// Runs an installer. When it fails, the error is one line a person can act on.
fn installer(words: &[&str]) -> Result {
    let mut printed = Vec::new();
    match each_line(words, |line| printed.push(line.to_string())) {
        Ok(Some(0)) => Ok(()),
        Ok(_) => Err(reason(&printed)),
        Err(error) => Err(error.to_string()),
    }
}

fn from_launcher(name: &str, launcher: &Path) -> Installed {
    match read_launcher(launcher) {
        Some(app) => Installed { name: app.title, command: Some(app.command) },
        None => Installed { name: name.into(), command: None },
    }
}

fn flatpak(file: &Path, name: &str) -> Result<Installed> {
    let all = || output(20, &["flatpak", "list", "--user", "--app", "--columns=application"]).1;
    let before = all();
    let _ = recipes::add_flathub(); // What the app needs may come from there.
    installer(&["flatpak", "install", "--user", "-y", "--", &file.to_string_lossy()])?;
    let _ = output(20, &["/usr/local/bin/ashlar-theme", "flatpak"]);
    let after = all();
    // A .flatpakref says which app it is. A whole app in a file does not, but then it is the new one in the list.
    let text = fs::read(file).map(|bytes| String::from_utf8_lossy(&bytes[..bytes.len().min(1 << 16)]).into_owned()).unwrap_or_default();
    let named = text.lines().filter(|_| text.trim_start().starts_with("[Flatpak Ref]")).find_map(|line| line.strip_prefix("Name="));
    let new = after.lines().find(|app| !before.lines().any(|known| known == *app));
    let id = named.map(str::trim).or(new).unwrap_or_default();
    Ok(from_launcher(name, &home(".local/share/flatpak/exports/share/applications").join(format!("{id}.desktop"))))
}

fn package(file: &Path, name: &str) -> Result<Installed> {
    let path = file.to_string_lossy();
    installer(&["sudo", "pacman", "-U", "--noconfirm", "--", &path])?;
    let files = output(20, &["pacman", "-Qlqp", "--", &path]).1;
    let is_launcher = |file: &&str| file.starts_with("/usr/share/applications/") && file.ends_with(".desktop");
    let launcher = files.lines().filter(is_launcher).map(Path::new).find(|file| read_launcher(file).is_some());
    Ok(from_launcher(name, launcher.unwrap_or(Path::new(""))))
}

/// Installs the app in this file. An error is a sentence for the user. Not for the thread that draws.
pub fn install(file: &Path, pin: bool) -> Result<Installed> {
    let (kind, name, places) = (Kind::of(file), name_of(file), Places::default());
    let installed = match kind {
        Kind::AppImage => places.app_image(file, &name),
        Kind::Archive => places.archive(file, &name),
        Kind::Flatpak => flatpak(file, &name),
        Kind::Package => package(file, &name),
        Kind::Windows => windows::Places::default().install(file, &name, &id_of(&name)).map(|starts| {
            let first = starts.into_iter().next();
            Installed { name: first.as_ref().map_or(name.clone(), |start| start.name.clone()), command: first.map(|start| start.command) }
        }),
        Kind::Foreign | Kind::Unknown => Err("This file can't be installed here.".into()),
    }?;
    if let Some(command) = &installed.command {
        let mut tiles = tiles::load(&removed_apps());
        if renew_tile(&mut tiles, &id_of(&installed.name), command) {
            tiles::save(&tiles).map_err(|error| copy_error(&error))?;
        }
        if pin {
            store::pin(&tile(&installed.name, command));
        }
    }
    Ok(installed)
}

/// The tile of an older version: its program is often in a folder named after that version, and gone now.
fn renew_tile(tiles: &mut [Json], id: &str, command: &str) -> bool {
    let ours = |command: &str| ["/.local/share/Applications/", "/.local/share/ashlar-apps/"].iter().any(|folder| command.contains(folder));
    let is_old = |tile: &&mut Json| tile.text("id") == id && tile.text("cmd") != command && ours(tile.text("cmd"));
    let Some(tile) = tiles.iter_mut().find(is_old) else { return false };
    tile.set("cmd", command.into());
    true
}

fn tile(name: &str, command: &str) -> Json {
    let glyph = name.chars().next().map(String::from).unwrap_or_default();
    object([("id", id_of(name).as_str().into()), ("name", name.into()), ("glyph", glyph.as_str().into()), ("cmd", command.into())])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::{program, run};
    use std::process::{Command, Stdio};

    fn places() -> (Workplace, Places) {
        let work = Workplace::new(&std::env::temp_dir()).unwrap();
        let at = |name: &str| work.0.join(name);
        let places = Places { app_images: at("images"), folders: at("folders"), launchers: at("launchers") };
        (work, places)
    }

    fn script(file: &Path, text: &str) {
        write(file, text).unwrap();
        fs::set_permissions(file, Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn names_apps_after_their_files() {
        for (file, name) in [
            ("LocalSend-1.17.0-linux-x86-64.AppImage", "LocalSend"),
            ("my-app_1.2.3-linux-x86_64.AppImage", "My App"),
            ("tool-x86_64.appimage", "Tool"),
            ("2048-1.0.tar.gz", "2048"),
            ("7zip-v24.zip", "7zip"),
            ("foo-1.2-1-x86_64.pkg.tar.zst", "Foo"),
            ("org.gimp.GIMP.flatpakref", "GIMP"),
            ("io.github.somebody.cpu-x.flatpakref", "Cpu X"),
            ("Craft-1.2.3.flatpak", "Craft"),
            ("notes.tar.zst", "Notes"),
            ("app\n[x].zip", "App[x]"),
            ("été.zip", "Été"),
            ("-.zip", "App"),
        ] {
            assert_eq!(name_of(Path::new(file)), name, "{file}");
        }
        assert_eq!((id_of("My App 2!"), id_of("été"), id_of("…")), ("my-app-2".into(), "t".into(), "app".into()));
    }

    #[test]
    fn knows_what_can_be_installed() {
        let kind = |name: &str| Kind::of(Path::new(name));
        assert_eq!((kind("a.AppImage"), kind("a.flatpak"), kind("a.pkg.tar.zst")), (Kind::AppImage, Kind::Flatpak, Kind::Package));
        assert_eq!((kind("a.tar.zst"), kind("a.deb"), kind("a.zst"), kind("a.pdf")), (Kind::Archive, Kind::Foreign, Kind::Unknown, Kind::Unknown));
        let (work, _) = places();
        fs::write(work.0.join("download"), b"\x7fELF\x02\x01\x01\x00AI\x02\0\0\0\0\0\0\0\x3e\0").unwrap();
        assert_eq!(Kind::of(&work.0.join("download")), Kind::AppImage);
    }

    #[test]
    fn installs_an_app_image_also_over_a_running_one() {
        let (work, places) = places();
        let file = work.0.join("My App-1.0.AppImage");
        fs::copy("/usr/bin/bash", &file).unwrap();
        fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
        let place = work.0.join("images/my-app.AppImage");
        let done = places.app_image(&file, "My App").unwrap();
        assert_eq!(done.command.as_deref(), Some(place.to_str().unwrap()));
        let mut running = Command::new(&place).args(["-c", "read; exit 0"]).stdin(Stdio::piped()).spawn().unwrap();
        assert_eq!(places.app_image(&file, "My App").unwrap(), done);
        assert_eq!(places.app_image(&place, "My App").unwrap(), done); // tapped where it is installed
        drop(running.stdin.take());
        assert!(running.wait().unwrap().success());
        let launcher = work.0.join("launchers/ashlar-user-my-app.desktop");
        let app = read_launcher(&launcher).unwrap();
        assert_eq!((app.title.as_str(), crate::split_words(&app.command).unwrap()), ("My App", vec![place.to_string_lossy().into_owned()]));
        assert_eq!(files_in(&work.0.join("images")), [place.clone()]);
        // What uninstalling it deletes, and nothing for a program that is not installed like this
        assert_eq!(places.files_of(&app.command), Some(vec![launcher.clone(), place.clone()]));
        for other in ["/usr/bin/bash".to_string(), format!("{}/../other", work.0.join("images").display()), work.0.join("images/b").display().to_string()] {
            assert_eq!(places.files_of(&other), None, "{other}");
        }

        // The app packed behind the program, and then the end of it missing
        let mut whole = fs::read(&file).unwrap();
        let mut packed = [0; 60];
        packed[..4].copy_from_slice(b"hsqs");
        packed[40] = 60;
        whole.extend(packed);
        for (missing, works) in [(0, true), (1, false), (packed.len() + 1, false)] {
            fs::write(&file, &whole[..whole.len() - missing]).unwrap();
            assert_eq!(is_complete(&file).unwrap(), works, "{missing}");
        }
        fs::copy("/usr/bin/bash", &file).unwrap();
        places.app_image(&file, "My App").unwrap();

        let mut other = fs::read(&file).unwrap();
        other[18] = 0xb7; // for ARM
        fs::write(&file, &other).unwrap();
        assert!(places.app_image(&file, "My App").unwrap_err().contains("processor"));
        fs::write(&file, "<html>Not found").unwrap();
        assert!(places.app_image(&file, "My App").unwrap_err().contains("damaged"));
        assert_eq!(fs::read(&place).unwrap(), fs::read("/usr/bin/bash").unwrap());
    }

    fn pack(work: &Path, archive: &str) -> PathBuf {
        let file = work.join(archive);
        run(program(&["bsdtar", "-a", "-cf"]).arg(&file).arg("-C").arg(work.join("in")).arg(".")).unwrap();
        file
    }

    #[test]
    fn finds_the_app_in_a_packed_folder() {
        let (work, places) = places();
        for name in ["autorun.sh", "install.sh", "lib/helper", "bin/my app"] {
            script(&work.0.join("in/my-app-1.0").join(name), "#!/bin/sh\n");
        }
        write(&work.0.join("in/my-app-1.0/README"), "").unwrap();
        let command = |file: &Path, name: &str| places.archive(file, name).unwrap().command.unwrap();
        let folder = work.0.join("folders");
        let file = pack(&work.0, "a.tar.gz");
        assert_eq!(command(&file, "Other"), folder.join("other/my-app-1.0/autorun.sh").to_str().unwrap());
        script(&work.0.join("in/my-app-1.0/bin/other.sh"), "#!/bin/sh\n");
        for end in ["b.zip", "b.tar.xz"] {
            let file = pack(&work.0, end);
            assert_eq!(command(&file, "Other"), folder.join("other/my-app-1.0/bin/other.sh").to_str().unwrap());
        }
        fs::copy("/usr/bin/bash", work.0.join("in/my-app-1.0/other")).unwrap();
        assert_eq!(command(&pack(&work.0, "c.tar.gz"), "Other"), folder.join("other/my-app-1.0/other").to_str().unwrap());

        // What is there stays when the new one is of no use.
        fs::write(work.0.join("bad.zip"), "PK\x03\x04 no").unwrap();
        assert!(places.archive(&work.0.join("bad.zip"), "Other").unwrap_err().contains("damaged"));
        delete(&work.0.join("in")).unwrap();
        write(&work.0.join("in/main.c"), "").unwrap();
        assert!(places.archive(&pack(&work.0, "d.zip"), "Other").unwrap_err().contains("no program"));
        assert!(folder.join("other/my-app-1.0/other").exists());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }

    #[test]
    fn a_tile_opens_the_new_version() {
        let old = "/home/me/.local/share/ashlar-apps/my-app/my-app-1.0/run";
        let mut tiles = [tile("Other", old), tile("My App", old), tile("Mine", "foot")];
        assert!(renew_tile(&mut tiles, "my-app", "/new") && !renew_tile(&mut tiles, "my-app", "/new"));
        assert!(!renew_tile(&mut tiles, "mine", "/new")); // the user made it for something else
        assert_eq!(tiles.iter().map(|tile| tile.text("cmd")).collect::<Vec<_>>(), [old, "/new", "foot"]);
    }

    #[test]
    fn launchers_take_every_path() {
        let (work, places) = places();
        let path = PathBuf::from("/a b/it's \"$x\" 50%/y`z\\w");
        places.launcher("x", "X\\Y", &path).unwrap();
        let text = fs::read_to_string(work.0.join("launchers/ashlar-user-x.desktop")).unwrap();
        assert!(text.contains(r#"Exec="/a b/it's \\"\\$x\\" 50%%/y\\`z\\\\w""#), "{text}");
        assert!(text.contains("Name=X\\\\Y\n"));
    }
}
