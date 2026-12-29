//! Brave, which is downloaded when it is first opened, and what the user sees while an app is on its way

use crate::json::Json;
use crate::recipes::{Result, Workplace, download_telling, fetch_json, program, run};
use crate::{home, runtime_dir};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const RELEASE: &str = "https://api.github.com/repos/brave/brave-browser/releases/latest";
const UPDATER: &str = "/usr/local/sbin/ashlar-updater";
const HOME_SCREEN: &str = "/usr/local/bin/ashlar-home";
/// The same places as in the script ashlar-browser
const PROGRAMS: [&str; 3] = ["/opt/brave-bin/brave", "/usr/bin/brave", "/usr/bin/brave-browser"];

pub fn is_installed() -> bool {
    PROGRAMS.iter().any(|file| crate::recipes::is_program(Path::new(file)))
}

/// A notification whose text changes while it is on the screen
pub struct Notice {
    program: PathBuf,
    id: String,
}

impl Notice {
    pub fn new(program: &Path) -> Notice {
        Notice { program: program.into(), id: String::new() }
    }

    /// Shows this instead of what it showed before. With 0 seconds it stays until then.
    pub fn show(&mut self, title: &str, text: &str, percent: Option<u64>, seconds: u32) {
        let mut command = Command::new(&self.program);
        command.args(["-p", "-t", &(seconds * 1000).to_string()]);
        if !self.id.is_empty() {
            command.args(["-r", &self.id]);
        }
        if let Some(percent) = percent {
            command.args(["-h", &format!("int:value:{percent}")]);
        }
        let done = command.args([title, text]).stdin(Stdio::null()).stderr(Stdio::null()).output();
        let id = done.map(|done| String::from_utf8_lossy(&done.stdout).trim().to_string()).unwrap_or_default();
        if !id.is_empty() && id.bytes().all(|letter| letter.is_ascii_digit()) {
            self.id = id;
        }
    }

    /// An app is on its way, and this much of it is here.
    pub fn downloading(&mut self, name: &str, percent: u64) {
        let text = format!("{percent} %. This happens once. It opens by itself when it's ready.");
        self.show(&format!("Downloading {name}"), &text, Some(percent), 0);
    }

    /// The same, when nobody tells how much is here
    pub fn fetching(&mut self, name: &str) {
        self.show(&format!("Downloading {name}"), "This happens once. It opens by itself when it's ready.", None, 0);
    }

    pub fn failed(&mut self, name: &str) {
        self.show(&format!("{name} could not be downloaded"), "Check the Wi-Fi and the free space, then tap it again.", None, 8);
    }
}

/// The package for this tablet in Brave's release
fn package(release: &Json) -> Option<&Json> {
    let fits = |file: &&Json| file.text("name").starts_with("brave-browser-") && file.text("name").ends_with("-linux-amd64.zip");
    release.get("assets").map(Json::list).unwrap_or_default().iter().find(fits)
}

fn install(notice: &mut Notice) -> Result {
    let release = fetch_json(RELEASE)?;
    let file = package(&release).ok_or("there is no Brave for this tablet in its release")?;
    // Not in /tmp, which is in memory
    let place = Workplace::new(&home(".cache"))?;
    let packed = place.0.join("brave.zip");
    download_telling(file, &packed, &mut |percent| notice.downloading("Brave", percent))?;
    notice.show("Installing Brave", "It opens by itself in a moment.", None, 0);
    run(program(&["sudo", UPDATER, "brave"]).arg(&packed))
}

/// Downloads Brave. False if that did not work, or if it is on its way already.
pub fn first_download() -> bool {
    download_first("brave", "Brave", is_installed, install)
}

/// Downloads an app that was opened for the first time. False if that did not work, or if it is on its way already.
pub fn download_first(id: &str, name: &str, is_here: impl Fn() -> bool, install: impl FnOnce(&mut Notice) -> Result) -> bool {
    let mut notice = Notice::new(Path::new("notify-send"));
    // Held until it is installed, so a second tap can't download it twice.
    let lock = File::create(runtime_dir().join(format!("ashlar-get-{id}.lock")));
    if lock.as_ref().is_ok_and(|lock| lock.try_lock().is_err()) {
        notice.show(&format!("{name} is on its way"), "It is still downloading.", None, 5);
        return false;
    }
    if is_here() {
        return true;
    }
    notice.fetching(name);
    // Home closed itself to open the app. Without it, the screen would stay empty all the while.
    let home_screen = |action| {
        if !runtime_dir().join("ashlar-desktop-mode").exists() {
            let _ = Command::new(HOME_SCREEN).arg(action).stdin(Stdio::null()).status();
        }
    };
    std::thread::sleep(Duration::from_millis(400));
    home_screen("open");
    if let Err(error) = install(&mut notice) {
        eprintln!("{name}: {error}");
        notice.failed(name);
        return false;
    }
    notice.show(&format!("{name} is ready"), "It is opening now.", None, 3);
    home_screen("close");
    is_here()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::write;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn picks_the_package_for_this_tablet() {
        let release = r#"{"assets":[{"name":"brave-browser-1.2.3-linux-arm64.zip"},{"name":"brave-browser-1.2.3-linux-amd64.zip.sha256"},
            {"name":"brave-v1.2.3-linux-amd64-symbols.zip"},{"name":"brave-browser-1.2.3-linux-amd64.zip"}]}"#;
        assert_eq!(package(&Json::parse(release).unwrap()).unwrap().text("name"), "brave-browser-1.2.3-linux-amd64.zip");
        assert!(package(&Json::Null).is_none());
    }

    #[test]
    fn a_notice_replaces_itself() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let file = place.0.join("notify");
        write(&file, "#!/bin/sh\necho \"$*\" >> \"$0.log\"\necho 7\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        let mut notice = Notice::new(&file);
        notice.downloading("X", 0);
        notice.show("A", "B", None, 3);
        let log = fs::read_to_string(place.0.join("notify.log")).unwrap();
        let lines: Vec<_> = log.lines().collect();
        assert!(lines[0].starts_with("-p -t 0 -h int:value:0 Downloading X 0 %."), "{log}");
        assert_eq!(lines[1], "-p -t 3000 -r 7 A B");
    }
}
