//! Updates in words that everybody understands. AshlarOS says itself what is new in it (`/usr/share/ashlar/news`). Apps are
//! shown with their names, and the hundreds of parts that the system is made of in a few groups.

use crate::apps::read_launcher;
use crate::output;
use crate::recipes::there_is;
use std::fs;
use std::path::Path;

const SELF_UPDATE: &str = "/usr/local/sbin/ashlar-self-update";
const UPDATER: &str = "/usr/local/sbin/ashlar-updater";

/// Something that is new: an app or a change in AshlarOS, and a few words about it
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub about: String,
}

/// Parts of the system that belong together
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub name: &'static str,
    pub about: &'static str,
    pub parts: Vec<Item>,
}

/// All updates there are
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// A new version of AshlarOS, with what is new in it
    pub os: Option<Vec<Item>>,
    pub apps: Vec<Item>,
    pub system: Vec<Group>,
    /// The newest AshlarOS is what was made on this device.
    pub is_from_here: bool,
    /// Not everybody could be asked.
    pub failed: bool,
}

/// The first one that fits counts. Names end with "*" when more may follow.
const GROUPS: [(&str, &str, &[&str]); 8] = [
    ("The Core", "Runs everything else. It takes effect after a restart", &["linux", "linux-*", "systemd*", "glibc*", "surface-*", "iptsd", "amd-ucode", "intel-ucode", "mkinitcpio*", "cryptsetup", "util-linux*", "dbus*", "pam*", "sudo"]),
    ("Graphics and Windows", "Draws what you see", &["mesa*", "lib32-mesa*", "vulkan-*", "lib32-vulkan-*", "wayfire*", "wlroots*", "wayland*", "xorg-*", "libdrm*", "gtk*", "libadwaita*", "cairo*", "pango*", "intel-media-driver", "libva*", "nvidia*", "qt5-*", "qt6-*", "vte*"]),
    ("Sound and Video", "Plays music and films, and hears the microphone", &["pipewire*", "wireplumber*", "libpipewire", "alsa-*", "ffmpeg*", "libass*", "gst*", "x264*", "x265*", "dav1d*", "libvpx*", "opus*", "flac*"]),
    ("Internet and Bluetooth", "Connects this device", &["networkmanager*", "libnm*", "wpa_supplicant*", "iwd*", "bluez*", "curl*", "openssh*", "tailscale*", "nftables*", "bind*", "wireless-regdb", "modemmanager*"]),
    ("Security", "Keeps what is private private", &["openssl*", "gnutls*", "gnupg*", "ca-certificates*", "archlinux-keyring", "nss*", "libgcrypt*", "tpm2-*", "sbctl*", "pcsc*", "opensc*", "polkit*", "gnome-keyring", "gcr*", "libsecret"]),
    ("Printers, Cameras and Devices", "Makes what you plug in work", &["cups*", "sane*", "libcamera*", "libinput*", "udisks2*", "usbutils*", "fwupd*", "v4l-utils*", "libusb*", "ntfs-3g*", "exfatprogs*", "sof-firmware"]),
    ("Fonts and Icons", "How texts and symbols look", &["ttf-*", "otf-*", "noto-*", "fontconfig*", "freetype2*", "harfbuzz*", "papirus-*", "adwaita-*", "hicolor-*"]),
    ("Small Helpers", "Parts that apps and the system share", &["*"]),
];

fn fits(package: &str, pattern: &str) -> bool {
    pattern.strip_suffix('*').map_or(package == pattern, |start| package.starts_with(start))
}

/// "1:26.1.0-1" is version 26.1.0.
fn short(version: &str) -> &str {
    let version = version.split_once(':').map_or(version, |(_, version)| version);
    version.rsplit_once('-').map_or(version, |(version, _)| version)
}

/// What one line of `pacman -Qu` says: "mesa 1:26.1.0-1 -> 1:26.1.1-1"
fn line(text: &str) -> Option<Item> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let [name, old, "->", new, ..] = words[..] else { return None };
    let about = match (short(old), short(new)) {
        (old, new) if old == new => "Corrections".into(), // only the package was made again
        (old, new) => format!("{old} → {new}"),
    };
    Some(Item { name: name.into(), about })
}

/// What a package is called in Start, if it is an app that one sees there
fn app_name(installed: &Path, root: &Path, package: &str) -> Option<String> {
    let folder = fs::read_dir(installed).ok()?.flatten().find(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        // After the name come the version and the number of the package.
        name.rsplitn(3, '-').nth(2) == Some(package)
    })?;
    let files = fs::read_to_string(folder.path().join("files")).ok()?;
    let launchers = files.lines().filter(|file| file.starts_with("usr/share/applications/") && file.ends_with(".desktop"));
    launchers.filter_map(|file| read_launcher(&root.join(file))).map(|app| app.title).next()
}

/// Sorts packages into apps and the groups of the system.
fn sorted(printed: &str, app_name: impl Fn(&str) -> Option<String>) -> (Vec<Item>, Vec<Group>) {
    let mut apps = Vec::new();
    let mut groups: Vec<Group> = GROUPS.iter().map(|(name, about, _)| Group { name, about, parts: Vec::new() }).collect();
    for item in printed.lines().filter_map(line) {
        let at = GROUPS.iter().position(|(.., patterns)| patterns.iter().any(|pattern| fits(&item.name, pattern))).unwrap_or(GROUPS.len() - 1);
        // What the system needs is no app, also when it has a launcher.
        match (at == GROUPS.len() - 1).then(|| app_name(&item.name)).flatten() {
            Some(name) => apps.push(Item { name, ..item }),
            None => groups[at].parts.push(item),
        }
    }
    groups.retain(|group| !group.parts.is_empty());
    (apps, groups)
}

/// What `ashlar-self-update --news` printed: the news, if there are any, whether it is from here, and whether it failed
fn news(printed: &str) -> (Option<Vec<Item>>, bool, bool) {
    let mut lines = printed.lines().map(str::trim).filter(|line| !line.is_empty());
    match lines.next() {
        Some("update") => {
            let item = |line: &str| {
                let (name, about) = line.split_once('\t').unwrap_or((line, ""));
                Item { name: name.trim().into(), about: about.trim().into() }
            };
            (Some(lines.map(item).collect()), false, false)
        }
        Some("mine") => (None, true, false),
        Some("current") => (None, false, false),
        _ => (None, false, true),
    }
}

/// Looks for updates. Not for the thread that draws.
pub fn look() -> Found {
    std::thread::scope(|scope| {
        let os = scope.spawn(|| news(&output(90, &[SELF_UPDATE, "--news"]).1));
        let flathub = scope.spawn(|| {
            let words = ["flatpak", "remote-ls", "--updates", "--app", "--columns=name,version"];
            if there_is("flatpak") { output(25, &words).1 } else { String::new() }
        });
        let (worked, printed) = if there_is("pacman") { output(90, &["sudo", UPDATER, "list"]) } else { (true, String::new()) };
        let (mut apps, system) = if worked { sorted(&printed, |name| app_name(Path::new("/var/lib/pacman/local"), Path::new("/"), name)) } else { Default::default() };
        for app in flathub.join().unwrap_or_default().lines() {
            let (name, version) = app.split_once('\t').unwrap_or((app, ""));
            if !name.trim().is_empty() {
                let about = if version.trim().is_empty() { "A new version".into() } else { format!("Version {}", version.trim()) };
                apps.push(Item { name: name.trim().into(), about });
            }
        }
        apps.sort_by_key(|app| app.name.to_lowercase());
        let (os, is_from_here, unknown) = os.join().unwrap_or((None, false, true));
        Found { os, apps, system, is_from_here, failed: unknown || !worked }
    })
}

impl Found {
    pub fn is_empty(&self) -> bool {
        self.os.is_none() && self.apps.is_empty() && self.system.is_empty()
    }

    /// All of it in one line: "A new AshlarOS, 2 apps and 31 parts of the system"
    pub fn summary(&self) -> String {
        let count = |number: usize, one: &str, many: &str| (number > 0).then(|| format!("{number} {}", if number == 1 { one } else { many }));
        let system = self.system.iter().map(|group| group.parts.len()).sum();
        let parts = [self.os.as_ref().map(|_| "a new AshlarOS".to_string()), count(self.apps.len(), "app", "apps"), count(system, "part of the system", "parts of the system")];
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        let text = match &parts[..] {
            [] => return "Everything is up to date".into(),
            [one] => one.clone(),
            [first @ .., last] => format!("{} and {last}", first.join(", ")),
        };
        let mut letters = text.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::{Workplace, write};

    fn item(name: &str, about: &str) -> Item {
        Item { name: name.into(), about: about.into() }
    }

    #[test]
    fn packages_become_apps_and_a_few_groups() {
        let printed = "mesa 1:26.1.0-1 -> 1:26.1.1-1\nkrita 5.3.0-1 -> 5.3.1-2\nlinux-surface 7.3.11-1 -> 7.3.12-1\nzlib 1.3-1 -> 1.3-2\ngcc-libs 16-1 -> 17-1 [ignored]\n\nwarning: something\n";
        let (apps, system) = sorted(printed, |name| (name == "krita" || name == "mesa").then(|| "Krita".into()));
        assert_eq!(apps, [item("Krita", "5.3.0 → 5.3.1")]);
        assert_eq!(system.iter().map(|group| (group.name, group.parts.len())).collect::<Vec<_>>(), [("The Core", 1), ("Graphics and Windows", 1), ("Small Helpers", 2)]);
        assert_eq!(system[2].parts, [item("zlib", "Corrections"), item("gcc-libs", "16 → 17")]);
        let mut found = Found { apps, system, ..Found::default() };
        assert_eq!(found.summary(), "1 app and 4 parts of the system");
        found.os = Some(Vec::new());
        assert_eq!(found.summary(), "A new AshlarOS, 1 app and 4 parts of the system");
        assert!(Found::default().is_empty());
        assert_eq!(Found::default().summary(), "Everything is up to date");
    }

    #[test]
    fn apps_are_called_as_in_start() {
        let work = Workplace::new(&std::env::temp_dir()).unwrap();
        let (installed, root) = (work.0.join("local"), work.0.join("root"));
        for (package, launcher) in [("gimp-3.2-1", "gimp"), ("gimp-help-3-1", ""), ("hidden-1-1", "hidden")] {
            write(&installed.join(package).join("files"), &format!("%FILES%\nusr/bin/x\nusr/share/applications/{launcher}.desktop\n")).unwrap();
        }
        write(&root.join("usr/share/applications/gimp.desktop"), "[Desktop Entry]\nName=GIMP\nExec=gimp %U\n").unwrap();
        write(&root.join("usr/share/applications/hidden.desktop"), "[Desktop Entry]\nName=X\nExec=x\nNoDisplay=true\n").unwrap();
        let name = |package: &str| app_name(&installed, &root, package);
        assert_eq!(["gimp", "gimp-help", "hidden", "gone"].map(name), [Some("GIMP".to_string()), None, None, None]);
    }

    #[test]
    fn reads_the_news() {
        assert_eq!(news("update\nFrosted windows\tAll windows look the same\nOnly a title\n"), (Some(vec![item("Frosted windows", "All windows look the same"), item("Only a title", "")]), false, false));
        assert_eq!([news("mine"), news("current\n"), news("unknown"), news("")], [(None, true, false), (None, false, false), (None, false, true), (None, false, true)]);
    }
}
