//! Finds the AshlarOS files that were edited on this tablet, and writes them down as one file to send
//!
//! A file counts as edited when it differs from the version of AshlarOS that the tablet was last updated to. Personal
//! files, passwords, Wi-Fi details and sign-ins are never collected.
//!
//! `os_changes.py` finds edits in the same way for updates, which need that before they can compile anything: change
//! both. What must not be sent is decided only here.

use crate::clock;
use crate::json::{Json, object};
use crate::recipes::{Result, Workplace, program};
use crate::rotation;
use crate::sync_repo::source_of;
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, chown};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const HOME: &str = "home/ashlar/";
const OVERLAY: &str = "archiso-profile/airootfs";
const PACKAGES: &str = "archiso-profile/packages.x86_64";
const WAYFIRE: &str = "home/ashlar/.config/wayfire.ini";
/// The installer sets these up for each tablet, so a difference is no edit.
const PER_TABLET: [&str; 10] = [
    "etc/ashlar-update.conf", "etc/hostname", "etc/hosts", "etc/locale.conf", "etc/locale.gen", "etc/localtime",
    "etc/mkinitcpio.conf.d", "etc/mkinitcpio.d", "etc/pacman.d", "etc/vconsole.conf",
];
/// The files of AshlarOS in the home folder. Those of the theme are left out: picking a theme writes them anew.
const IN_HOME: [&str; 8] = [
    ".bashrc", "AGENTS.md", "CLAUDE.md", ".config/wayfire.ini", ".config/foot/foot.ini",
    // An update never replaces these.
    ".config/ashlar/shell.css", ".config/ashlar/store-catalog.json", "ashlar-changes.md",
];
/// Where a file that AshlarOS does not have was most likely added on purpose
const NEW_FILES: [&str; 21] = [
    "usr/local/bin", "usr/local/sbin", "usr/local/lib/ashlar", "usr/src/ashlar", "usr/share/applications",
    "usr/share/ashlar/icons", "usr/share/ashlar/people", "usr/share/ashlar/news", "usr/share/ashlar/wallpapers", "usr/share/wayfire/metadata",
    "etc/systemd/system", "etc/systemd/user", "etc/udev/rules.d", "etc/profile.d", "etc/modprobe.d", "etc/sysctl.d",
    "etc/wireplumber/wireplumber.conf.d",
    "home/ashlar/.local/bin", "home/ashlar/.local/share/applications", "home/ashlar/.config/systemd/user", "home/ashlar/.config/autostart",
];
const LARGEST: u64 = 1_000_000;

/// What must not be sent, as patterns for `grep -P`
const SECRETS: [(&str, &str); 4] = [
    ("a sign-in key", concat!(
        r"-----BEGIN [A-Z ]*PRIVATE KEY|\bgh[pousr]_\w{20}|\bgithub_pat_\w{20}|\bsk-[\w-]{20}|\bAIza[\w-]{30}|\bxox[abprs]-[\w-]{10}",
        r"|\bAKIA[A-Z0-9]{16}|\btskey-[\w-]{10}|\beyJ[\w-]{15,}\.[\w-]{10,}|\bBearer\s+[\w.-]{20}")),
    ("a password", r#"(?i)(?:passw(?:or)?d|passphrase|psk|secret|token|api[_-]?key)["']?\s*[=:]\s*["'][^"'{}$\s]{6,}["']"#),
    ("an email address", r"\b[\w.+-]+@(?!example\.)[\w-]+\.(?:com|net|org|edu|io|me|co|us)\b(?!:)"),
    ("a password", r#"(?im)^\s*(?:export\s+)?\w*(?:passw(?:or)?d|passphrase|psk|secret|token|api_?key)\w*\s*=\s*[^\s"'$({]{6,}\s*$"#),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Changed,
    New,
    Removed,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Changed => "changed",
            Kind::New => "new",
            Kind::Removed => "removed",
        }
    }
}

pub struct Change {
    /// Without the first slash
    pub path: String,
    pub kind: Kind,
    old: Vec<u8>,
    pub new: Vec<u8>,
    /// Why it must not be sent
    pub skipped: Option<String>,
    /// The repository has had exactly this file.
    pub uploaded: bool,
}

fn at(path: &Path) -> impl Fn(std::io::Error) -> String {
    move |error| format!("{}: {error}", path.display())
}

fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn is_link(path: &Path) -> bool {
    path.is_symlink()
}

fn is_binary(content: &[u8]) -> bool {
    content[..content.len().min(8192)].contains(&0)
}

fn read(path: &Path) -> Result<Vec<u8>> {
    if is_link(path) {
        let goal = fs::read_link(path).map_err(at(path))?;
        return Ok([b"link to ", goal.as_os_str().as_bytes(), b"\n"].concat());
    }
    fs::read(path).map_err(at(path))
}

/// Every file below this folder, sorted, without what Python and Rust compile. It does not follow links.
fn files(top: &Path) -> Vec<String> {
    fn look(folder: &Path, before: &str, found: &mut Vec<String>) {
        let inside: Vec<_> = fs::read_dir(folder).into_iter().flatten().flatten().collect();
        let is_rust = inside.iter().any(|entry| entry.file_name() == "Cargo.toml");
        for entry in inside {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = format!("{before}{name}");
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if name != "__pycache__" && !(is_rust && name == "target") {
                    look(&entry.path(), &format!("{path}/"), found);
                }
            } else if !name.ends_with(".pyc") {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    look(top, "", &mut found);
    found.sort();
    found
}

/// The start of a section that ashlar-autorotate adds for a screen or touchscreen that has none
fn generated_section(text: &str) -> Option<&str> {
    let rest = |text: &'static str, from: &mut &str| from.strip_prefix(text).map(|rest| *from = rest).is_some();
    let mut left = text;
    let is_screen = rest("\n[output:", &mut left);
    if !is_screen && !rest("\n[input-device:", &mut left) {
        return None;
    }
    let name = left.find([']', '\n']).filter(|length| *length > 0)?;
    left = &left[name..];
    if is_screen {
        if !rest("]\nmode = auto\nscale = 1.", &mut left) || !(rest("0\n", &mut left) || rest("5\n", &mut left)) {
            return None;
        }
    } else {
        if !rest("]\noutput = ", &mut left) {
            return None;
        }
        left = &left[left.find(char::is_whitespace).filter(|length| *length > 0)?..];
        if !rest("\ncalibration = 1 0 0 0 1 0\n", &mut left) {
            return None;
        }
    }
    Some(&text[..text.len() - left.len()])
}

/// What `ashlar-theme` and cursor settings write into wayfire.ini
const THEME_LINES: [&str; 14] = [
    "active_color =", "inactive_color =", "kawase_offset =",
    "cursor_theme =", "cursor_size =",
    "cursor_anim_style =", "cursor_anim_color =", "cursor_anim_accent =",
    "cursor_anim_click =", "cursor_anim_trail =", "cursor_anim_shake =",
    "cursor_anim_intensity =", "cursor_anim_speed =", "cursor_anim_size =",
];

/// wayfire.ini with the scale AshlarOS comes with, where `ashlar-autorotate fit-screen` chose the one for this screen.
/// Otherwise the scale of one computer would be published for all of them.
fn with_shipped_scale(root: &Path, text: &str, shipped: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(Into::into).collect();
    for (output, pixels) in rotation::built_in_sizes(root) {
        let fitted = rotation::fitted(shipped, &output, pixels);
        let heading = format!("[output:{output}]");
        let scale_in = |lines: &[String]| {
            let range = rotation::section(lines, &heading)?;
            range.into_iter().find(|&i| lines[i].replace(' ', "").starts_with("scale="))
        };
        let shipped: Vec<String> = shipped.lines().map(Into::into).collect();
        let fitted: Vec<String> = fitted.iter().flat_map(|text| text.lines()).map(Into::into).collect();
        if let (Some(here), Some(old), Some(new)) = (scale_in(&lines), scale_in(&shipped), scale_in(&fitted))
            && lines[here] == fitted[new]
        {
            lines[here] = shipped[old].clone();
        }
    }
    lines.join("\n") + "\n"
}

/// The tablet's file without what AshlarOS itself writes into it: the colors of the theme, how clear the glass is, the
/// scale that fits the screen, and the rotation
fn without_own_marks(root: &Path, path: &str, tablet: Vec<u8>, shipped: &[u8]) -> Vec<u8> {
    let (Ok(text), Ok(shipped)) = (std::str::from_utf8(&tablet), std::str::from_utf8(shipped)) else { return tablet };
    if path != WAYFIRE {
        return tablet;
    }
    let text = with_shipped_scale(root, text, shipped);
    let turns = |line: &&str| line.replace(' ', "").starts_with("transform=");
    let theme = |line: &str| THEME_LINES.into_iter().find(|name| line.starts_with(name));
    let turn = shipped.lines().find(turns);
    let mut lines = String::new();
    for line in text.lines() {
        let line = match theme(line) {
            Some(name) => shipped.lines().find(|line| line.starts_with(name)).or(Some(line)),
            None if turns(&line) => turn,
            None => Some(line),
        };
        line.into_iter().for_each(|line| lines.extend([line, "\n"]));
    }
    let (mut left, mut kept) = (lines.as_str(), String::new());
    while let Some(first) = left.chars().next() {
        match generated_section(left) {
            Some(section) if !shipped.contains(section) => left = &left[section.len()..],
            _ => {
                kept.push(first);
                left = &left[first.len_utf8()..];
            }
        }
    }
    kept.into_bytes()
}

fn is_ours(path: &str) -> bool {
    match path.strip_prefix("home/") {
        Some(_) => path.strip_prefix(HOME).is_some_and(|path| IN_HOME.contains(&path)),
        None => !PER_TABLET.iter().any(|own| path.strip_prefix(own).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))),
    }
}

fn change(path: &str, kind: Kind, old: Vec<u8>, new: Vec<u8>) -> Change {
    Change { path: path.into(), kind, old, new, skipped: None, uploaded: false }
}

/// Files of AshlarOS that are no longer the same
fn edited(root: &Path, base: &Path, shipped: &[String]) -> Result<Vec<Change>> {
    let mut found = Vec::new();
    for path in shipped.iter().filter(|path| is_ours(path)) {
        let (here, old) = (root.join(path), read(&base.join(path))?);
        if !is_there(&here) {
            found.push(change(path, Kind::Removed, old, Vec::new()));
        } else if is_link(&here) || !here.is_dir() {
            let new = without_own_marks(root, path, read(&here)?, &old);
            if new != old {
                found.push(change(path, Kind::Changed, old, new));
            }
        }
    }
    Ok(found)
}

/// Those that a package put there
fn from_packages(root: &Path, paths: &[String]) -> HashSet<String> {
    let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let packages = fs::read_dir(root.join("var/lib/pacman/local")).into_iter().flatten().flatten();
    let lists = packages.filter_map(|package| fs::read(package.path().join("files")).ok());
    lists.flat_map(|list| {
        let list = String::from_utf8_lossy(&list);
        list.lines().filter(|line| wanted.contains(line)).map(String::from).collect::<Vec<_>>()
    }).collect()
}

fn added(root: &Path, shipped: &[String]) -> Result<Vec<Change>> {
    let shipped: HashSet<&String> = shipped.iter().collect();
    let mut paths = Vec::new();
    for folder in NEW_FILES {
        paths.extend(files(&root.join(folder)).into_iter().map(|file| format!("{folder}/{file}")));
    }
    paths.extend(IN_HOME[5..].iter().map(|file| format!("{HOME}{file}")).filter(|file| root.join(file).is_file()));
    paths.retain(|path| !shipped.contains(path));
    let owned = from_packages(root, &paths);
    let mut found = Vec::new();
    for path in paths.iter().filter(|path| !owned.contains(*path) && !path.ends_with(".cache")) {
        // Apps from the App Store and Brave make launchers of their own, and turning a service on makes a link.
        let name = path.rsplit('/').next().unwrap_or_default();
        let is_launcher = name.ends_with(".desktop") && ["brave", "chrome", "steam", "wine"].iter().any(|app| name.starts_with(app));
        let file = root.join(path);
        if is_launcher || is_link(&file) || !fs::metadata(&file).is_ok_and(|about| about.is_file() && about.len() <= LARGEST) {
            continue;
        }
        let new = read(&file)?;
        if !is_binary(&new) {
            found.push(change(path, Kind::New, Vec::new(), new));
        }
    }
    Ok(found)
}

/// The names and passwords of the saved networks, to make sure that none is sent
fn wifi_secrets(root: &Path) -> Result<Vec<Vec<u8>>> {
    let folder = root.join("etc/NetworkManager/system-connections");
    let mut found = Vec::new();
    if !folder.exists() {
        return Ok(found);
    }
    for saved in fs::read_dir(&folder).map_err(at(&folder))?.flatten() {
        // Not knowing them could give them away.
        for line in fs::read(saved.path()).map_err(at(&saved.path()))?.split(|byte| *byte == b'\n') {
            let Some(place) = line.iter().position(|byte| *byte == b'=') else { continue };
            let (key, value) = (line[..place].trim_ascii(), line[place + 1..].trim_ascii());
            if [&b"ssid"[..], b"psk", b"password", b"identity"].contains(&key) && value.len() >= 6 {
                found.push(value.to_vec());
            }
        }
    }
    Ok(found)
}

/// Whether the pattern is in the text. An error is not a no.
fn has(pattern: &str, text: &[u8]) -> Result<bool> {
    // The whole text at once, as a password may be on the line after its name
    let grep = program(&["env", "LC_ALL=C.UTF-8", "grep", "-qzaP", "--", pattern]).stdin(Stdio::piped()).stderr(Stdio::null()).spawn();
    let mut grep = grep.map_err(|error| format!("grep: {error}"))?;
    // It stops reading once it has found something, so not every byte has to arrive.
    let _ = grep.stdin.take().map(|mut to| to.write_all(text));
    match grep.wait().ok().and_then(|status| status.code()) {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err("grep could not look through it".into()),
    }
}

/// Why this must not be sent, if there is a reason
fn why_private(change: &Change, wifi: &[Vec<u8>]) -> Option<String> {
    let before: HashSet<&[u8]> = change.old.split(|byte| *byte == b'\n').collect();
    let new = change.new.split(|byte| *byte == b'\n').filter(|line| !before.contains(line)).collect::<Vec<_>>().join(&b'\n');
    if wifi.iter().any(|secret| new.windows(secret.len()).any(|part| part == secret)) {
        return Some("it contains Wi-Fi details".into());
    }
    if is_binary(&change.old) || is_binary(&change.new) {
        return Some("it is not a text file".into());
    }
    // grep takes nothing that is not proper text.
    let new = String::from_utf8_lossy(&new).replace('\0', "\n");
    let is_code = [".py", ".cpp", ".c"].iter().any(|end| change.path.ends_with(end));
    for (at, (what, pattern)) in SECRETS.iter().enumerate() {
        // In code, a name without quotes after such a word is a variable.
        if at == 3 && is_code {
            continue;
        }
        match has(pattern, new.as_bytes()) {
            Ok(false) => {}
            Ok(true) => return Some(format!("it seems to contain {what}")),
            Err(_) => return Some("it could not be checked for passwords".into()),
        }
    }
    None
}

/// Everything that was edited. What must stay on the tablet has `skipped` set.
fn collect(root: &Path, base: &Path) -> Result<Vec<Change>> {
    let (wifi, shipped) = (wifi_secrets(root)?, files(base));
    let mut found = edited(root, base, &shipped)?;
    found.extend(added(root, &shipped)?);
    let each = found.len().div_ceil(4).max(1);
    std::thread::scope(|scope| {
        for part in found.chunks_mut(each) {
            scope.spawn(|| part.iter_mut().for_each(|change| change.skipped = why_private(change, &wifi)));
        }
    });
    Ok(found)
}

/// Packages that were installed on the tablet, as a fix may depend on them
fn added_packages(root: &Path, base: &Path) -> Vec<String> {
    let Ok(shipped) = fs::read_to_string(base.join(PACKAGES)) else { return Vec::new() };
    let shipped: HashSet<&str> = shipped.lines().map(str::trim).collect();
    let done = Command::new("pacman").args(["-Qqe", "--dbpath"]).arg(root.join("var/lib/pacman")).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let printed = done.map(|done| String::from_utf8_lossy(&done.stdout).into_owned()).unwrap_or_default();
    let mut packages: Vec<_> = printed.split_whitespace().filter(|name| !shipped.contains(name)).map(String::from).collect();
    packages.sort();
    packages
}

/// One patch that `git apply` understands
fn diff(changes: &[&Change]) -> Result<String> {
    let place = Workplace::new(Path::new("/var/tmp"))?;
    for side in ["a", "b"] {
        fs::create_dir(place.0.join(side)).map_err(at(&place.0))?;
    }
    for change in changes {
        for (side, content, missing) in [("a", &change.old, Kind::New), ("b", &change.new, Kind::Removed)] {
            if change.kind != missing {
                let file = place.0.join(side).join(&change.path);
                file.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| fs::write(&file, content)).map_err(at(&file))?;
            }
        }
    }
    let words = ["git", "-c", "core.quotepath=off", "diff", "--no-index", "--no-color", "--no-ext-diff", "--no-prefix", "a", "b"];
    let done = program(&words).current_dir(&place.0).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let done = done.map_err(|error| format!("git: {error}"))?;
    // 1 means that there are differences.
    if !done.status.code().is_some_and(|code| code < 2) {
        return Err("git could not compare the files".into());
    }
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

fn report(changes: &[&Change], commit: &str, packages: &[String]) -> Result<String> {
    let (kept, sent): (Vec<&Change>, Vec<&Change>) = changes.iter().partition(|change| change.skipped.is_some());
    let commit = if commit.is_empty() { "unknown" } else { commit };
    let mut text = format!(
        "AshlarOS changes made on the device\nMade from AshlarOS version: {commit}\nSaved: {}\n\nFiles in this list:\n",
        clock::text("%Y-%m-%d"),
    );
    sent.iter().for_each(|change| text += &format!("  {:8} /{}\n", change.kind.name(), change.path));
    if sent.is_empty() {
        text += "  none\n";
    }
    if !kept.is_empty() {
        text += "\nLeft out:\n";
        kept.iter().for_each(|change| text += &format!("  /{}: {}\n", change.path, change.skipped.as_deref().unwrap_or_default()));
    }
    if !packages.is_empty() {
        text += &format!("\nPackages added on the device:\n  {}\n", packages.join(" "));
    }
    text.push('\n');
    if !sent.is_empty() {
        text += &diff(&sent)?;
    }
    Ok(text)
}

/// AshlarOS as this tablet was last updated to, and what was edited since
pub struct Changes {
    root: PathBuf,
    commit: String,
    pub packages: Vec<String>,
    pub all: Vec<Change>,
}

impl Changes {
    /// `history` is where the repository's past comes from. Empty means GitHub.
    pub fn find(root: &Path, history: &str) -> Result<Changes> {
        let commit = fs::read_to_string(root.join("var/lib/ashlar/commit")).unwrap_or_default().trim().to_string();
        let settings = fs::read_to_string(root.join("etc/ashlar-update.conf")).unwrap_or_default();
        let (address, branch) = source_of(&settings, "main");
        let place = Workplace::new(Path::new("/var/tmp"))?;
        let base = base(root, &commit, &address, &place.0)?;
        let mut all = collect(root, &base.join(OVERLAY))?;
        let history = if history.is_empty() { &address } else { history };
        if !all.is_empty() {
            // Without the Wi-Fi, they just all count as not sent yet.
            let _ = mark_uploaded(&mut all, history, &branch, &commit, &place.0);
        }
        Ok(Changes { root: root.into(), packages: added_packages(root, &base), commit, all })
    }

    pub fn json(&self) -> Result<Json> {
        let one = |change: &Change| {
            let diff = if change.skipped.is_some() || change.uploaded { String::new() } else { diff(&[change])? };
            Ok(object([
                ("path", change.path.as_str().into()),
                ("kind", change.kind.name().into()),
                ("skipped", change.skipped.as_deref().unwrap_or_default().into()),
                ("uploaded", change.uploaded.into()),
                ("diff", diff.as_str().into()),
            ]))
        };
        let changes = self.all.iter().map(one).collect::<Result<Vec<_>>>()?;
        let packages = self.packages.iter().map(|name| name.as_str().into()).collect();
        Ok(object([("packages", Json::List(packages)), ("changes", Json::List(changes))]))
    }

    /// Saves the chosen ones in Downloads, or else all that are not on GitHub yet. The answer is the name of the file.
    pub fn save(&self, chosen: &[String]) -> Result<String> {
        let is_chosen = |change: &&Change| chosen.iter().any(|path| path.trim_start_matches('/') == change.path);
        let changes: Vec<_> = self.all.iter().filter(|change| if chosen.is_empty() { !change.uploaded } else { is_chosen(change) }).collect();
        let text = report(&changes, &self.commit, &self.packages)?;
        let home = self.root.join(HOME);
        let owner = fs::metadata(&home).map_err(at(&home))?;
        let folder = home.join("Downloads");
        let name = format!("ashlar-changes-{}.txt", clock::text("%Y-%m-%d-%H%M"));
        let file = folder.join(&name);
        fs::create_dir_all(&folder).and_then(|()| fs::write(&file, text)).map_err(at(&file))?;
        if fs::metadata(&file).is_ok_and(|about| about.uid() != owner.uid()) {
            for path in [&folder, &file] {
                chown(path, Some(owner.uid()), Some(owner.gid())).map_err(at(path))?;
            }
        }
        Ok(name)
    }
}

/// The unedited version. It is kept on the tablet, or else downloaded.
fn base(root: &Path, commit: &str, address: &str, place: &Path) -> Result<PathBuf> {
    let kept = root.join("var/lib/ashlar/base");
    if !commit.is_empty() && fs::read_to_string(kept.join("commit")).is_ok_and(|text| text.trim() == commit) {
        return Ok(kept);
    }
    let unknown = "It is not known which AshlarOS version this device came from. Run Update AshlarOS once first.";
    if commit.len() != 40 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(unknown.into());
    }
    let failed = "Could not download the version to compare with. Check the Wi-Fi, then try again.";
    let repo = address.trim_start_matches("https://github.com/").trim_end_matches(".git");
    let (archive, folder) = (place.join("base.tar.gz"), place.join("base"));
    let from = format!("https://codeload.github.com/{repo}/tar.gz/{commit}");
    let curl = program(&["curl", "-sSL", "--retry", "3", "--retry-all-errors", "-w", "%{http_code}", &from, "-o"]).arg(&archive).stdin(Stdio::null()).output();
    match curl {
        Ok(done) if done.status.success() && done.stdout == b"404" => return Err(unknown.into()),
        Ok(done) if done.status.success() && done.stdout == b"200" => {}
        _ => return Err(failed.into()),
    }
    fs::create_dir(&folder).map_err(at(&folder))?;
    let tar = program(&["tar", "--strip-components=1", "-xzf"]).arg(&archive).arg("-C").arg(&folder).stdin(Stdio::null()).status();
    if tar.is_ok_and(|status| status.success()) { Ok(folder) } else { Err(failed.into()) }
}

/// Finds those that the repository has had since the tablet's last update.
fn mark_uploaded(changes: &mut [Change], from: &str, branch: &str, commit: &str, place: &Path) -> Result {
    let folder = place.join("history.git");
    let git = |words: &[&str]| -> Result<String> {
        let mut git = program(&["timeout", "120", "git", "-C"]);
        let done = git.arg(&folder).args(words).env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null()).stderr(Stdio::null()).output();
        match done {
            Ok(done) if done.status.success() => Ok(String::from_utf8_lossy(&done.stdout).into_owned()),
            _ => Err("git could not read the history".into()),
        }
    };
    fs::create_dir(&folder).map_err(at(&folder))?;
    git(&["init", "-q", "--bare"])?;
    // Only the list of versions, without their content
    for (key, value) in [("url", from), ("promisor", "true"), ("partialclonefilter", "blob:none")] {
        git(&["config", &format!("remote.origin.{key}"), value])?;
    }
    git(&["fetch", "-q", "--no-tags", "--filter=blob:none", "origin", branch])?;
    let is_known = !commit.is_empty() && git(&["merge-base", "--is-ancestor", commit, "FETCH_HEAD"]).is_ok();
    let span = if is_known { format!("{commit}..FETCH_HEAD") } else { "FETCH_HEAD".into() };
    let log = git(&["-c", "core.quotepath=off", "log", "--format=", "--raw", "--no-abbrev", "--no-renames", "-m", "--full-history", &span, "--", OVERLAY])?;
    // ":100644 100644 <old> <new> M\t<path>"
    let versions: HashSet<(&str, &str)> = log.lines().filter_map(|line| {
        let (about, path) = line.strip_prefix(':')?.split_once('\t')?;
        Some((path.strip_prefix(OVERLAY)?.strip_prefix('/')?, about.split(' ').nth(3)?))
    }).collect();

    // git names every version by its content.
    let contents = place.join("contents");
    fs::create_dir(&contents).map_err(at(&contents))?;
    let files: Vec<_> = (0..changes.len()).map(|number| contents.join(number.to_string()).to_string_lossy().into_owned()).collect();
    for (file, change) in files.iter().zip(changes.iter()) {
        fs::write(file, &change.new).map_err(at(&contents))?;
    }
    let names = git(&[&["hash-object", "--no-filters", "--"], files.iter().map(String::as_str).collect::<Vec<_>>().as_slice()].concat())?;
    for (change, name) in changes.iter_mut().zip(names.lines()) {
        change.uploaded = change.kind != Kind::Removed && versions.contains(&(change.path.as_str(), name));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::{run, write};

    const RAIL: &str = "usr/local/bin/rail";

    /// A tablet, the version it came from, and the repository
    struct World(Workplace, String);

    impl World {
        fn new() -> World {
            let place = Workplace::new(&std::env::temp_dir()).unwrap();
            let world = World(place, "a".repeat(40));
            world.both(RAIL, &script(""));
            world.both(WAYFIRE, "[output:eDP-1]\nscale = 1.5\n\n[input]\ncursor_theme = Adwaita\ncursor_size = 24\n\n[glass]\nkawase_offset = 2\nactive_color = 1 1 1 1\ninactive_color = 1 1 1 1\n\n[ashlar-cursor]\ncursor_anim_style = glass_ripple\n");
            write(&world.root().join("var/lib/ashlar/commit"), &world.1).unwrap();
            write(&world.root().join("var/lib/ashlar/base/commit"), &world.1).unwrap();
            world
        }

        fn root(&self) -> PathBuf {
            self.0.0.join("root")
        }

        fn edit(&self, path: &str, text: &str) {
            write(&self.root().join(path), text).unwrap();
        }

        fn both(&self, path: &str, text: &str) {
            write(&self.root().join("var/lib/ashlar/base").join(OVERLAY).join(path), text).unwrap();
            self.edit(path, text);
        }

        fn find(&self) -> Changes {
            Changes::find(&self.root(), &self.0.0.join("github").to_string_lossy()).unwrap()
        }

        fn why(&self, path: &str) -> Option<String> {
            self.find().all.into_iter().find(|change| change.path == path).unwrap_or_else(|| panic!("{path} is missing")).skipped
        }
    }

    fn script(more: &str) -> String {
        let lines: String = (0..20).map(|number| format!("echo {number}\n")).collect();
        format!("#!/bin/bash\n{lines}{more}")
    }

    #[test]
    fn private_details_are_left_out() {
        let world = World::new();
        world.edit("etc/NetworkManager/system-connections/x.nmconnection", "ssid=Blue Lantern\npsk=river-stone-44\n");
        let key = format!("K=ghp_{}", "a1B2".repeat(9));
        // With a ~ inside, as this file has to pass the check itself
        let lines = [
            ("wifi", "nmcli dev wifi connect 'Blue Lantern'"), ("psk", "x river-stone-44"), ("key", &key), ("pass", "PASS~WORD=hunter2hunter2"),
            ("mail", "git config user.email someone~@mail.com"), ("json", "\"api~_key\":\n  \"hunter2hunter2\""), ("code.py", "tok~en = 'hunter2hunter2'"),
            ("pem", "-----BEGIN OPENSSH PRIV~ATE KEY-----"), ("last", "ok\n  export MY_TOK~EN=hunter2hunter2  \nok"), ("ümläut", "é Sec~ret: 'hunter2hunter2'"),
        ];
        lines.iter().for_each(|(name, line)| world.edit(&format!("usr/local/bin/{name}"), &format!("#!/bin/bash\n{line}\n").replace('~', "")));
        world.edit(RAIL, &script("# fixed\n"));
        world.edit("home/ashlar/Documents/diary.txt", "dear diary\n");
        // What is not proper text is checked all the same.
        fs::write(world.root().join("usr/local/bin/odd"), b"\xff\xfe\nPASSWORD=hunter2hunter2\n").unwrap();
        let found = world.find();
        for name in lines.iter().map(|(name, _)| *name).chain(["odd"]) {
            let path = format!("usr/local/bin/{name}");
            assert!(found.all.iter().any(|change| change.path == path && change.skipped.is_some()), "{name}");
        }
        assert!(!found.all.iter().any(|change| change.path.contains("diary") || change.path.contains("NetworkManager")));
        let name = found.save(&[]).unwrap();
        let text = fs::read_to_string(world.root().join("home/ashlar/Downloads").join(name)).unwrap() + &found.json().unwrap().to_string();
        for secret in ["Blue Lantern", "river-stone", "ghp_", "hunter2", "someone@", "OPENSSH"] {
            assert!(!text.contains(secret), "{secret}");
        }
        assert!(text.contains("+# fixed"));
    }

    #[test]
    fn ordinary_code_can_be_sent() {
        let world = World::new();
        for (name, text) in [("ok.py", "password = entry.get_text()\npin_token = make_token(x)\nsecret = something\n"),
                             ("ok", "TOKEN=$(cat x)\npassword=\"$1\"\nmail a@example.com\ngit@github.com:x/y\n")] {
            world.edit(&format!("usr/local/bin/{name}"), text);
            assert_eq!(world.why(&format!("usr/local/bin/{name}")), None);
        }
        // Only what is new counts.
        world.both("usr/local/bin/old", "PASSWORD=hunter2hunter2\n");
        world.edit("usr/local/bin/old", "PASSWORD=hunter2hunter2\necho new\n");
        assert_eq!(world.why("usr/local/bin/old"), None);
        assert!(has("(", b"x").is_err()); // not a no
    }

    #[test]
    fn what_is_no_edit_is_not_listed() {
        let world = World::new();
        world.both("etc/hostname", "x\n");
        world.edit("etc/hostname", "mine\n");
        world.edit("usr/src/ashlar/rust/Cargo.toml", "[package]\n");
        world.edit("usr/src/ashlar/rust/target/debug/leftover.d", "compiled\n");
        world.edit("usr/src/ashlar/rust/src/target/mine.rs", "written\n");
        world.edit("usr/share/applications/steam-game.desktop", "x\n");
        world.edit("usr/share/applications/packaged.desktop", "x\n");
        world.edit("var/lib/pacman/local/x-1/files", "%FILES%\nusr/share/applications/packaged.desktop\n");
        let turned = "[output:eDP-1]\ntransform = 90\nscale = 1.5\n\n[input]\ncursor_theme = ashlar-cursor-deadbeef\ncursor_size = 40\n\n[glass]\nkawase_offset = 3\nactive_color = 0 1 0 1\ninactive_color = 0 1 0 1\n\n[ashlar-cursor]\ncursor_anim_style = crystal_spark\n\n[output:DP-1]\ntransform = normal\nmode = auto\n\
                      scale = 1.0\n\n[input-device:ELAN9038:00 04F3:2A1C]\noutput = eDP-1\ncalibration = 1 0 0 0 1 0\n";
        world.edit(WAYFIRE, turned);
        let paths = |world: &World| world.find().all.into_iter().map(|change| change.path).collect::<Vec<_>>();
        assert_eq!(paths(&world), ["usr/src/ashlar/rust/Cargo.toml", "usr/src/ashlar/rust/src/target/mine.rs"]);
        world.edit(WAYFIRE, &turned.replace("scale = 1.5", "scale = 2"));
        let found = world.find();
        let wayfire = found.all.iter().find(|change| change.path == WAYFIRE).unwrap();
        assert_eq!(String::from_utf8_lossy(&wayfire.new), "[output:eDP-1]\nscale = 2\n\n[input]\ncursor_theme = Adwaita\ncursor_size = 24\n\n[glass]\nkawase_offset = 2\nactive_color = 1 1 1 1\ninactive_color = 1 1 1 1\n\n[ashlar-cursor]\ncursor_anim_style = glass_ripple\n");
    }

    #[test]
    fn the_scale_that_fits_the_screen_is_no_edit() {
        let world = World::new();
        let ini = |scale: &str| format!("[output:eDP-1]\ntransform = 90\nscale = {scale}\n\n[output:DP-1]\nscale = {scale}\n");
        world.both(WAYFIRE, &ini("1.5").replace("transform = 90\n", "").replace("[output:DP-1]\nscale = 1.5", "[output:DP-1]\nscale = 1.25"));
        world.edit("sys/class/drm/card1-eDP-1/modes", "1920x1080\n1280x720\n");
        world.edit(WAYFIRE, &ini("1.25"));
        assert!(world.find().all.is_empty());
        world.edit(WAYFIRE, &ini("1.25").replacen("1.25", "1.75", 1)); // chosen by the user
        assert_eq!(world.find().all.len(), 1);
    }

    #[test]
    fn the_saved_file_is_a_patch() {
        let world = World::new();
        world.both("usr/local/bin/gone", "x\n");
        world.edit(RAIL, &script("").replace("echo 5\n", "echo mine\n"));
        world.edit("usr/local/bin/extra", "#!/bin/sh\necho extra\n");
        fs::remove_file(world.root().join("usr/local/bin/gone")).unwrap();
        fs::write(world.root().join("usr/local/bin/program"), b"\x7fELF\0").unwrap();
        let found = world.find();
        let saved = world.root().join("home/ashlar/Downloads").join(found.save(&[]).unwrap());
        let base = world.root().join("var/lib/ashlar/base").join(OVERLAY);
        run(program(&["patch", "-s", "-p1", "-i"]).arg(&saved).arg("-d").arg(&base)).unwrap();
        for path in [RAIL, "usr/local/bin/extra"] {
            assert_eq!(fs::read(base.join(path)).unwrap(), fs::read(world.root().join(path)).unwrap());
        }
        assert!(!base.join("usr/local/bin/gone").exists());
        // Only the chosen one
        found.save(&["/usr/local/bin/extra".into()]).unwrap();
        let text = fs::read_to_string(&saved).unwrap();
        assert!(text.contains("echo extra") && !text.contains("echo mine"));
    }

    #[test]
    fn what_is_on_github_is_marked() {
        let mut world = World::new();
        let github = world.0.0.join("github");
        let git = |words: &[&str]| run(program(&["git", "-c", "user.name=o", "-c", "user.email=o@example.com", "-C"]).arg(&github).args(words)).unwrap();
        run(program(&["git", "init", "-q", "-b", "main"]).arg(&github)).unwrap();
        let mine = script("").replace("echo 5\n", "echo mine\n");
        let (rail, other) = (github.join(OVERLAY).join(RAIL), "usr/local/bin/ö");
        for text in [script(""), mine.clone(), script("later\n")] {
            write(&rail, &text).unwrap();
            write(&github.join(OVERLAY).join(other), &text).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", "x"]);
        }
        let first = program(&["git", "-C"]).arg(&github).args(["rev-list", "--max-parents=0", "HEAD"]).output().unwrap();
        world.1 = String::from_utf8_lossy(&first.stdout).trim().into();
        for file in ["commit", "base/commit"] {
            world.edit(&format!("var/lib/ashlar/{file}"), &world.1);
        }
        world.edit(RAIL, &mine);
        world.edit(other, &mine);
        world.edit("usr/local/bin/extra", "x\n");
        let found = world.find();
        assert_eq!(found.all.iter().map(|change| change.uploaded).collect::<Vec<_>>(), [true, false, true]);
        assert!(found.json().unwrap().to_string().contains("+x"));
        world.edit(RAIL, &script("not sent yet\n"));
        assert!(!world.find().all[0].uploaded);
        fs::remove_dir_all(&github).unwrap(); // no Wi-Fi
        assert!(world.find().all.iter().all(|change| !change.uploaded));
    }
}
