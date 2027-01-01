//! Copies the user's files to their own Umbrel at home, and brings them back
//!
//! Every backup is a folder with a date that holds everything, readable in the Umbrel's Files app. Files that did not
//! change are hard links to the backup before, and take no room (`rsync --link-dest`). The Umbrel's password is needed
//! once: with it the tablet leaves a key there that opens nothing but its own backup folder (`rrsync`). The Umbrel is
//! recognized by its own key afterwards, so nothing is ever sent to another device at the same address.
//!
//! A backup counts only once its name is in the folder `.complete`, which is written last. What an interrupted one left
//! behind helps the next one along, and is then removed.

use crate::json::{Json, object};
use crate::recipes::{Result, Workplace, write};
use crate::{clock, each_line_after, home, output, quote_word, runtime_dir};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

pub const PROGRAM: &str = "/usr/local/bin/ashlar-backup";
/// What an Umbrel is called. When there are more, the later ones get a number, in the order in which they were started.
const USUAL_NAMES: [&str; 4] = ["umbrel.local", "umbrel-2.local", "umbrel-3.local", "umbrel-4.local"];
/// With this in its environment the program only hands the password to `ssh`.
pub const ASKS: &str = "ASHLAR_BACKUP_ASKS";
const PASSWORD: &str = "ashlar-backup-ask";
const TIMER: &str = "ashlar-backup.timer";
/// The folder in the Umbrel's Files app
pub const FOLDER: &str = "AshlarOS-Backup";
const COMPLETE: &str = ".complete";
const DAY: i64 = 86_400;

/// Settings and saved games, without anything that signs in somewhere, and without what the keyboard learned
const SETTINGS: [&str; 16] = [
    ".config/ashlar/settings.json", ".config/ashlar/tiles.json", ".config/ashlar/taskbar.json", ".config/ashlar/shell.css",
    ".config/ashlar/wallpaper.png", ".config/keyboardpop/keyboardpop.conf", ".config/xdg-terminals.list",
    ".local/share/ashlar-play", ".local/share/ashlar-web", ".local/share/brightguard", ".local/share/ember",
    ".local/share/applications", ".local/share/ashlar-calculator.json", ".local/share/ashlar-notepad.json", ".local/share/ashlar-notepad", ".local/share/ashlar-files.json",
];
/// What was said to the AIs and what they remember. Their sign-ins are in other files, and stay here.
const CHATS: [&str; 5] = [".claude/projects", ".claude/history.jsonl", ".claude/plans", ".claude/skills", ".codex/sessions"];
const AGY: [&str; 3] = ["antigravity", "antigravity-cli", "antigravity-ide"];
const AGY_CHATS: [&str; 3] = ["conversations", "brain", "annotations"];
/// Folders that a restore made are copies already.
const RESTORED: &str = "Restored from ";

/// Runs on the Umbrel, once, with the password. It keeps all other keys there.
const SETUP: &str = r#"set -e
umask 077
[ -d "$HOME/umbrel/home" ] || exit 41
limit=$(command -v rrsync) || exit 42
command -v rsync >/dev/null || exit 42
folder="$HOME/umbrel/home/@FOLDER@/@NAME@"
mkdir -p "$folder/.complete" "$HOME/.ssh"
keys="$HOME/.ssh/authorized_keys"
touch "$keys"
grep -v ' ashlar-backup-@NAME@$' "$keys" > "$keys.ashlar" || [ $? -eq 1 ]
echo "restrict,command=\"$limit $folder\" ssh-ed25519 @KEY@ ashlar-backup-@NAME@" >> "$keys.ashlar"
mv "$keys.ashlar" "$keys"
echo "machine $(cat /sys/class/dmi/id/sys_vendor /sys/class/dmi/id/product_name 2>/dev/null | tr '\n' ' ')"
"#;

pub struct Backup {
    home: PathBuf,
    /// The key, the Umbrel's own key and `state.json`. In no snapshot and not in the repository.
    folder: PathBuf,
    ssh: PathBuf,
}

impl Default for Backup {
    fn default() -> Self {
        Backup { home: home(""), folder: home(".local/share/ashlar-backup"), ssh: "ssh".into() }
    }
}

/// How files are brought back
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    /// Only those that are no longer there
    Missing,
    /// All as they were. What they replace is kept.
    All,
    /// Into a folder of their own
    Folder,
}

impl How {
    pub fn named(name: &str) -> Option<How> {
        [("missing", How::Missing), ("all", How::All), ("folder", How::Folder)].into_iter().find(|(id, _)| *id == name).map(|(_, how)| how)
    }
}

/// What is on the Umbrel, oldest first
#[derive(Debug, Default, PartialEq)]
struct There {
    complete: Vec<String>,
    unfinished: Vec<String>,
}

/// Why it did not work
#[derive(Debug, PartialEq)]
enum Problem {
    /// Not at home, or the Umbrel is off
    Away,
    Other(String),
}

impl Problem {
    fn text(self) -> String {
        match self {
            Problem::Away => "The Umbrel cannot be reached. Is the device in the same network?".into(),
            Problem::Other(text) => text,
        }
    }
}

/// A name or a number of a device in the network, and nothing that `ssh` could take for an option
pub fn is_address(text: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-:".contains(c);
    !text.is_empty() && text.len() < 254 && !text.starts_with(['-', '.']) && text.chars().all(plain)
}

/// The address in what somebody typed or copied from a browser, like "http://umbrel.local/"
fn address_in(text: &str) -> &str {
    let text = text.trim();
    let text = text.split_once("://").map_or(text, |(_, rest)| rest);
    let text = text.split('/').next().unwrap_or_default();
    // A number behind it is that of the web page. More than one colon is an IPv6 address.
    text.split_once(':').filter(|(_, port)| !port.contains(':')).map_or(text, |(name, _)| name)
}

// ---- Which Umbrels there are

/// An Umbrel in this network
#[derive(Clone, Debug, PartialEq)]
pub struct Umbrel {
    pub address: String,
    pub ip: String,
    /// Who made its network adapter, which is mostly who made the computer. Empty if nobody knows.
    pub maker: String,
}

/// Gives every Umbrel in this network to `found` as soon as it answers. Nobody signs in anywhere for this. It takes a few
/// seconds, as a name that nobody has is noticed late.
pub fn find(found: impl Fn(Umbrel) + Sync) {
    std::thread::scope(|all| {
        for name in USUAL_NAMES {
            let found = &found;
            all.spawn(move || {
                let (_, numbers) = output(4, &["getent", "ahostsv4", name]);
                let ip = numbers.split_whitespace().next().and_then(|ip| ip.parse::<IpAddr>().ok());
                if let Some(ip) = ip.filter(|ip| is_umbrel(*ip)) {
                    found(Umbrel { address: name.into(), ip: ip.to_string(), maker: maker_of(ip) });
                }
            });
        }
    });
}

/// Whether umbrelOS answers there. Its web page tells everybody its version.
fn is_umbrel(ip: IpAddr) -> bool {
    let ask = || -> std::io::Result<String> {
        let wait = Duration::from_secs(3);
        let mut line = TcpStream::connect_timeout(&SocketAddr::new(ip, 80), wait)?;
        line.set_read_timeout(Some(wait))?;
        line.write_all(format!("GET /trpc/system.version HTTP/1.0\r\nHost: {ip}\r\n\r\n").as_bytes())?;
        let mut answer = Vec::new();
        // One that does not end its answer is not waited for.
        let _ = line.take(4096).read_to_end(&mut answer);
        Ok(String::from_utf8_lossy(&answer).into_owned())
    };
    ask().is_ok_and(|answer| answer.contains("umbrelOS"))
}

fn maker_of(ip: IpAddr) -> String {
    let near = fs::read_to_string("/proc/net/arp").unwrap_or_default();
    let Some(prefix) = prefix_of(&near, &ip.to_string()) else { return String::new() };
    let (_, known) = output(3, &["systemd-hwdb", "query", &format!("OUI:{prefix}")]);
    known.lines().find_map(|line| line.strip_prefix("ID_OUI_FROM_DATABASE=")).map(short_maker).unwrap_or_default()
}

/// The part of a network adapter's number that tells its maker, from the kernel's list of devices nearby: "A41F72"
fn prefix_of(near: &str, ip: &str) -> Option<String> {
    let number = near.lines().map(|line| line.split_whitespace().collect::<Vec<_>>()).find(|words| words.first() == Some(&ip))?;
    let prefix: String = number.get(3)?.split(':').take(3).collect::<String>().to_uppercase();
    (prefix.len() == 6 && prefix != "000000" && prefix.chars().all(|c| c.is_ascii_hexdigit())).then_some(prefix)
}

/// "Dell" for "Dell Inc."
fn short_maker(name: &str) -> String {
    let mut words: Vec<&str> = name.split([' ', ',']).filter(|word| !word.is_empty()).collect();
    let ends = ["inc", "ltd", "co", "corp", "corporation", "corporate", "llc", "gmbh", "limited", "technology", "technologies"];
    while words.len() > 1 && words.last().is_some_and(|word| ends.contains(&word.trim_matches('.').to_lowercase().as_str())) {
        words.pop();
    }
    words.join(" ")
}

/// "2026-12-29_21-40-05"
fn is_name(name: &str) -> bool {
    name.len() == 19 && name.bytes().enumerate().all(|(at, byte)| match at {
        4 | 7 | 13 | 16 => byte == b'-',
        10 => byte == b'_',
        _ => byte.is_ascii_digit(),
    })
}

/// Days since a fixed one, to compare the dates of two backups
fn day_of(name: &str) -> i64 {
    let part = |from: usize, to: usize| name[from..to].parse::<i64>().unwrap_or(0);
    let (year, month, day) = (part(0, 4), part(5, 7), part(8, 10));
    let (year, month) = if month <= 2 { (year - 1, month + 9) } else { (year, month - 3) };
    year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day
}

/// "December 29, 2026, 9:40 PM"
pub fn readable(name: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
    ];
    if !is_name(name) {
        return name.into();
    }
    let part = |from: usize, to: usize| name[from..to].parse::<usize>().unwrap_or(0);
    let (hour, half) = (part(11, 13), if part(11, 13) < 12 { "AM" } else { "PM" });
    let month = MONTHS.get(part(5, 7).wrapping_sub(1)).copied().unwrap_or("?");
    format!("{month} {}, {}, {}:{} {half}", part(8, 10), &name[..4], (hour + 11) % 12 + 1, &name[14..16])
}

/// Which backups can go: all of the last two days with one stay, then one a day for two weeks, one a week for two months
/// and one a month for a year.
fn too_many(names: &[String]) -> Vec<String> {
    let mut newest_first: Vec<&String> = names.iter().collect();
    newest_first.sort();
    newest_first.reverse();
    let (mut days, mut weeks, mut months) = (Vec::new(), Vec::new(), Vec::new());
    let mut gone = Vec::new();
    for name in newest_first {
        let (day, month) = (day_of(name), name[..7].to_string());
        let mut stays = false;
        if !days.contains(&day) && days.len() < 14 {
            days.push(day);
            stays = true;
        }
        stays |= days.iter().position(|had| *had == day).is_some_and(|at| at < 2);
        if !weeks.contains(&(day / 7)) && weeks.len() < 8 {
            weeks.push(day / 7);
            stays = true;
        }
        if !months.contains(&month) && months.len() < 12 {
            months.push(month);
            stays = true;
        }
        if !stays {
            gone.push(name.clone());
        }
    }
    gone
}

/// Reads what `rsync --list-only` prints about the folder.
fn what_is_there(printed: &str) -> There {
    let mut there = There::default();
    let mut folders = Vec::new();
    for line in printed.lines() {
        let Some(path) = line.split_whitespace().nth(4) else { continue };
        if let Some(name) = path.strip_prefix(".complete/").filter(|name| is_name(name)) {
            there.complete.push(name.into());
        } else if line.starts_with('d') && is_name(path) {
            folders.push(path.to_string());
        }
    }
    // One without its folder was being removed.
    there.complete.retain(|name| folders.contains(name));
    folders.retain(|name| !there.complete.contains(name));
    there.unfinished = folders;
    there.complete.sort();
    there.unfinished.sort();
    there
}

/// What to tell the user about an `rsync` that did not end with 0
fn explain(code: Option<i32>, errors: &str) -> Problem {
    let has = |text: &str| errors.contains(text);
    if has("HOST IDENTIFICATION HAS CHANGED") || has("Host key verification failed") {
        return Problem::Other("Another device answers at the Umbrel's address, so nothing was sent. If the Umbrel was set up anew, disconnect and connect it again.".into());
    }
    if has("Permission denied (") {
        return Problem::Other("The Umbrel no longer accepts this device. Disconnect, and connect it again with the password.".into());
    }
    if has("No space left") || has("Disk quota") {
        return Problem::Other("A disk is full, the Umbrel's or the device's.".into());
    }
    if code == Some(255) || ["Connection refused", "timed out", "No route to host", "Could not resolve"].into_iter().any(has) {
        return Problem::Away;
    }
    if [Some(10), Some(12), Some(30), Some(35)].contains(&code) {
        return Problem::Other("The connection to the Umbrel broke off.".into());
    }
    let last = errors.lines().rfind(|line| !line.trim().is_empty() && !line.starts_with("rsync error")).unwrap_or("rsync did not work");
    Problem::Other(last.trim().into())
}

/// How many files could not be read here. None if something else went wrong, too.
fn unreadable(errors: &str) -> Option<usize> {
    let problems: Vec<_> = errors.lines().filter(|line| line.starts_with("rsync: ")).collect();
    let is_here = |line: &&str| line.contains("[sender]") && line.contains("Permission denied (13)");
    (!problems.is_empty() && problems.iter().all(is_here)).then_some(problems.len())
}

/// The name of this tablet, as a folder
fn device() -> String {
    let name = fs::read_to_string("/etc/hostname").unwrap_or_default();
    let name: String = name.trim().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(60).collect();
    let name = name.trim_matches('-');
    if name.is_empty() { "ashlar".into() } else { name.into() }
}

fn now() -> i64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |time| time.as_secs() as i64)
}

/// `ssh` asks this program for the password. It is there for one answer.
pub fn answer_ssh() {
    let file = runtime_dir().join(PASSWORD);
    let password = fs::read_to_string(&file).unwrap_or_default();
    let _ = fs::remove_file(&file);
    println!("{password}");
}

impl Backup {
    // ---- What was chosen, and how it went

    pub fn state(&self) -> Json {
        let text = fs::read_to_string(self.folder.join("state.json")).ok();
        text.and_then(|text| Json::parse(&text)).filter(|state| matches!(state, Json::Object(_))).unwrap_or_else(|| object([]))
    }

    /// Changes this one part of it.
    pub fn set(&self, key: &str, value: Json) -> Result {
        let mut state = self.state();
        state.set(key, value);
        write(&self.folder.join("state.json"), &state.pretty())
    }

    pub fn is_connected(&self) -> bool {
        !self.state().text("address").is_empty() && self.folder.join("key").exists() && self.folder.join("umbrel").exists()
    }

    /// When the last one was finished
    pub fn last(&self) -> Option<i64> {
        self.state().number("last").map(|time| time as i64)
    }

    /// The folders that can be left out
    pub fn folders(&self) -> Vec<String> {
        let entries = fs::read_dir(&self.home).into_iter().flatten().flatten();
        let folders = entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
        let mut names: Vec<_> = folders.filter_map(|entry| entry.file_name().into_string().ok()).collect();
        names.retain(|name| !name.starts_with('.') && !name.starts_with(RESTORED));
        names.sort_by_key(|name| name.to_lowercase());
        names
    }

    pub fn is_left_out(&self, folder: &str) -> bool {
        self.state().get("left_out").is_some_and(|all| all.list().iter().any(|one| matches!(one, Json::Text(name) if name == folder)))
    }

    pub fn leave_out(&self, folder: &str, out: bool) -> Result {
        let mut all: Vec<String> = self.folders().into_iter().filter(|name| self.is_left_out(name) && name != folder).collect();
        if out {
            all.push(folder.into());
        }
        self.set("left_out", Json::List(all.iter().map(|name| name.as_str().into()).collect()))
    }

    /// Everything to copy, as paths below the home folder
    fn sources(&self) -> Vec<String> {
        let state = self.state();
        let entries = fs::read_dir(&self.home).into_iter().flatten().flatten();
        let mut all: Vec<String> = entries.filter_map(|entry| entry.file_name().into_string().ok()).collect();
        all.retain(|name| !name.starts_with('.') && !name.starts_with(RESTORED) && !self.is_left_out(name));
        all.sort();
        if state.flag("settings", true) {
            all.extend(SETTINGS.map(String::from));
        }
        if state.flag("chats", false) {
            all.extend(CHATS.map(String::from));
            all.extend(AGY.iter().flat_map(|app| AGY_CHATS.map(|part| format!(".gemini/{app}/{part}"))));
        }
        all.retain(|path| self.home.join(path).symlink_metadata().is_ok());
        all
    }

    // ---- The connection

    /// The options of `ssh` that every connection has
    fn ssh_options(&self, address: &str, known: &str) -> Vec<String> {
        let port = self.state().number("port").unwrap_or(22.0);
        let mut words: Vec<String> = ["-F", "none", "-T"].map(String::from).into();
        let known = format!("UserKnownHostsFile={}", self.folder.join(known).display());
        let host = [format!("HostName={address}"), format!("Port={port}"), known];
        let fixed = [
            "GlobalKnownHostsFile=/dev/null", "HostKeyAlias=umbrel", "UpdateHostKeys=no", "ConnectTimeout=6",
            "ServerAliveInterval=15", "IdentityAgent=none", "IdentitiesOnly=yes", "ForwardAgent=no", "ForwardX11=no",
        ];
        for option in host.into_iter().chain(fixed.map(String::from)) {
            words.extend(["-o".into(), option]);
        }
        words
    }

    /// Who signs in, and where. The address is among the options.
    fn umbrel(&self) -> String {
        let state = self.state();
        let user = state.text("user");
        format!("{}@umbrel", if user.is_empty() { "umbrel" } else { user })
    }

    fn rsync(&self, address: &str) -> Command {
        let mut ssh = vec![self.ssh.display().to_string()];
        ssh.extend(self.ssh_options(address, "umbrel"));
        ssh.extend(["-i".into(), self.folder.join("key").display().to_string()]);
        ssh.extend(["-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes"].map(String::from));
        let ssh = ssh.iter().map(|word| quote_word(word)).collect::<Vec<_>>().join(" ");
        let mut command = Command::new("rsync");
        command.args(["--timeout=180", "-e", &ssh]).env("LC_ALL", "C.UTF-8").stdin(Stdio::null());
        command
    }

    /// One that says how far it is, for `run`
    fn telling_rsync(&self, address: &str) -> Command {
        let mut command = self.rsync(address);
        command.args(["--no-inc-recursive", "--info=progress2"]);
        command
    }

    /// Looks what is on the Umbrel. It may have another number than last time, so its name comes first.
    fn look(&self) -> std::result::Result<(String, There), Problem> {
        let state = self.state();
        let mut worst = Problem::Away;
        for address in [state.text("address"), state.text("ip")].into_iter().filter(|address| is_address(address)) {
            let mut list = self.rsync(address);
            list.args(["-r", "--list-only", "--include=/*/", "--include=/.complete/*", "--exclude=*"]);
            let done = list.arg(format!("{}:/", self.umbrel())).output();
            let done = done.map_err(|error| Problem::Other(format!("rsync: {error}")))?;
            if done.status.success() {
                return Ok((address.into(), what_is_there(&String::from_utf8_lossy(&done.stdout))));
            }
            let problem = explain(done.status.code(), &String::from_utf8_lossy(&done.stderr));
            if problem != Problem::Away {
                worst = problem;
            }
        }
        Err(worst)
    }

    /// The backups that can be restored, newest first
    pub fn list(&self) -> Result<Vec<String>> {
        let (_, there) = self.look().map_err(Problem::text)?;
        Ok(there.complete.into_iter().rev().collect())
    }

    /// Signs in once with the password and leaves a key there. Gives what kind of computer it is.
    pub fn connect(&self, address: &str, password: &str) -> Result<String> {
        let address = address_in(address);
        if !is_address(address) {
            return Err("This is not an address. It looks like umbrel.local or 192.168.1.20.".into());
        }
        if password.is_empty() {
            return Err("Enter the password of the Umbrel.".into());
        }
        let failed = |error: std::io::Error| format!("The key could not be made: {error}");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.folder).map_err(failed)?;
        let key = self.folder.join("key");
        if !key.exists() {
            let (done, _) = output(20, &["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "ashlar-backup", "-f", &key.display().to_string()]);
            if !done {
                return Err("The key could not be made.".into());
            }
        }
        let public = fs::read_to_string(self.folder.join("key.pub")).map_err(failed)?;
        let is_key = |key: &&str| key.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c));
        let public = public.split_whitespace().nth(1).filter(is_key).ok_or("The key of this device cannot be read.")?;
        let setup = SETUP.replace("@FOLDER@", FOLDER).replace("@NAME@", &device()).replace("@KEY@", public);

        // Only for this one answer, in memory, and only for this user
        let asked = runtime_dir().join(PASSWORD);
        let _ = fs::remove_file(&asked);
        let file = File::options().write(true).create_new(true).mode(0o600).open(&asked);
        file.and_then(|mut file| std::io::Write::write_all(&mut file, password.as_bytes())).map_err(|error| error.to_string())?;
        let _ = fs::remove_file(self.folder.join("umbrel.new"));
        let me = std::env::current_exe().unwrap_or(PROGRAM.into()).display().to_string();
        let mut words: Vec<String> = ["env", "SSH_ASKPASS_REQUIRE=force", "LC_ALL=C.UTF-8"].map(String::from).into();
        words.extend([format!("SSH_ASKPASS={me}"), format!("{ASKS}=1"), self.ssh.display().to_string()]);
        words.extend(self.ssh_options(address, "umbrel.new"));
        for option in [
            "StrictHostKeyChecking=accept-new", "PubkeyAuthentication=no", "PreferredAuthentications=password,keyboard-interactive",
            "NumberOfPasswordPrompts=1",
        ] {
            words.extend(["-o".into(), option.into()]);
        }
        words.extend([self.umbrel(), "sh -s".into()]);
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let (mut machine, mut errors) = (None, String::new());
        let code = each_line_after(&words, &setup, |line| match line.strip_prefix("machine ") {
            Some(name) => machine = Some(name.trim().to_string()),
            None => errors += &format!("{line}\n"),
        });
        let _ = fs::remove_file(&asked);
        let machine = match (code.map_err(|error| error.to_string())?, machine) {
            (Some(0), machine) => machine.unwrap_or_default(),
            (Some(41), _) => return Err("The password is right, but this is not an Umbrel.".into()),
            (Some(42), _) => return Err("This Umbrel has no rsync. Update umbrelOS, and try again.".into()),
            (code, _) if errors.contains("Permission denied") || errors.contains("Too many authentication") => {
                let _ = code;
                return Err("The Umbrel did not accept this password.".into());
            }
            (_, _) if errors.contains("Connection refused") => return Err("The Umbrel does not let the device in: SSH is switched off in its settings.".into()),
            (code, _) => return Err(explain(code, &errors).text()),
        };
        fs::rename(self.folder.join("umbrel.new"), self.folder.join("umbrel")).map_err(|error| error.to_string())?;
        // Its number helps when the name is not found.
        let numbers = (address, 22).to_socket_addrs().into_iter().flatten();
        let number = numbers.filter(|to| to.is_ipv4()).map(|to| to.ip().to_string()).next().unwrap_or_default();
        self.set("ip", number.as_str().into())?;
        self.set("machine", machine.as_str().into())?;
        self.set("problem", "".into())?;
        self.set("address", address.into())?;
        // The key has to work without the password, or no backup would.
        if let Err(problem) = self.look() {
            self.set("address", "".into())?;
            return Err(format!("The password is right, but the new key does not work. {}", problem.text()));
        }
        Ok(machine)
    }

    /// Forgets the Umbrel. The backups stay there, and the key that opened them is gone.
    pub fn disconnect(&self) -> Result {
        for file in ["key", "key.pub", "umbrel"] {
            let _ = fs::remove_file(self.folder.join(file));
        }
        for part in ["address", "ip", "machine", "problem"] {
            self.set(part, "".into())?;
        }
        self.set("last", Json::Null)
    }

    // ---- Copying

    /// One at a time
    fn alone(&self) -> Result<File> {
        let file = File::create(self.folder.join("lock")).map_err(|error| error.to_string())?;
        // A program that is being started at this moment holds the lock of the step before a little longer.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while file.try_lock().is_err() {
            if std::time::Instant::now() > end {
                return Err("A backup is running already.".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Ok(file)
    }

    /// Runs it, and tells how far it is in percent.
    fn run(command: &mut Command, tell: &mut dyn FnMut(u32)) -> std::result::Result<String, Problem> {
        let broken = |error: std::io::Error| Problem::Other(format!("rsync: {error}"));
        let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(broken)?;
        let errors = child.stderr.take();
        let errors = std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = errors.map(|mut errors| errors.read_to_end(&mut text));
            String::from_utf8_lossy(&text).into_owned()
        });
        let (mut line, mut told, mut part) = (Vec::new(), None, [0; 4096]);
        let mut printed = child.stdout.take();
        while let Some(count) = printed.as_mut().and_then(|from| from.read(&mut part).ok()).filter(|count| *count > 0) {
            for byte in &part[..count] {
                if !matches!(byte, b'\r' | b'\n') {
                    line.push(*byte);
                    continue;
                }
                let text = String::from_utf8_lossy(&line).into_owned();
                line.clear();
                let percent = text.split_whitespace().find_map(|word| word.strip_suffix('%')?.parse().ok());
                if percent.is_some() && percent != told {
                    told = percent;
                    tell(percent.unwrap_or(0));
                }
            }
        }
        let code = child.wait().map_err(broken)?.code();
        let errors = errors.join().unwrap_or_default();
        match code {
            // 24: a file went away in the meantime.
            Some(0 | 24) => Ok(String::new()),
            Some(23) => match unreadable(&errors) {
                Some(count) => Ok(format!(" {count} files could not be read.")),
                None => Err(explain(code, &errors)),
            },
            code => Err(explain(code, &errors)),
        }
    }

    fn copy(&self, tell: &mut dyn FnMut(u32)) -> std::result::Result<String, Problem> {
        let other = |error: String| Problem::Other(error);
        let _alone = self.alone().map_err(other)?;
        let (address, there) = self.look()?;
        let sources = self.sources();
        if sources.is_empty() {
            return Err(Problem::Other("There is nothing to back up: every folder is left out.".into()));
        }
        let name = clock::text("%Y-%m-%d_%H-%M-%S");
        let mut copy = self.telling_rsync(&address);
        // Everything stays readable for its owner there, or the next backup could not remove it.
        copy.args(["-rltpR", "--chmod=Du+rwx,Fu+rw"]).current_dir(&self.home);
        for had in there.complete.last().into_iter().chain(there.unfinished.iter().rev().take(3)) {
            copy.arg(format!("--link-dest=/{had}"));
        }
        copy.arg("--").args(sources.iter().map(|path| format!("./{path}"))).arg(format!("{}:/{name}/", self.umbrel()));
        let note = Backup::run(&mut copy, tell)?;

        // Now it counts.
        let place = Workplace::new(&std::env::temp_dir()).map_err(other)?;
        write(&place.0.join(COMPLETE).join(&name), "").map_err(other)?;
        let mut mark = self.telling_rsync(&address);
        mark.args(["-r", "--"]).arg(format!("{}/", place.0.display())).arg(format!("{}:/", self.umbrel()));
        Backup::run(&mut mark, &mut |_| {})?;

        let mut complete = there.complete;
        complete.push(name);
        for old in too_many(&complete) {
            // First it stops counting.
            if self.remove(&address, &format!("{COMPLETE}/{old}")).is_ok() {
                let _ = self.remove(&address, &old);
            }
        }
        for left in &there.unfinished {
            let _ = self.remove(&address, left);
        }
        Ok(note)
    }

    /// Removes this file or folder on the Umbrel, by copying an empty folder over the one it is in.
    fn remove(&self, address: &str, path: &str) -> std::result::Result<(), Problem> {
        let empty = Workplace::new(&std::env::temp_dir()).map_err(Problem::Other)?;
        let (folder, name) = path.rsplit_once('/').map_or(("", path), |(folder, name)| (folder, name));
        let mut remove = self.telling_rsync(address);
        remove.args(["-r", "--delete", &format!("--include=/{name}"), &format!("--include=/{name}/**"), "--exclude=*", "--"]);
        remove.arg(format!("{}/", empty.0.display())).arg(format!("{}:/{folder}", self.umbrel()));
        Backup::run(&mut remove, &mut |_| {}).map(|_| ())
    }

    fn remember(&self, result: &std::result::Result<String, Problem>) -> Result {
        match result {
            Ok(note) => {
                self.set("last", Json::Number(now() as f64))?;
                self.set("note", note.trim().into())?;
                self.set("problem", "".into())
            }
            Err(Problem::Away) => Ok(()),
            Err(Problem::Other(text)) => self.set("problem", text.as_str().into()),
        }
    }

    /// Makes a backup now.
    pub fn make(&self, tell: &mut dyn FnMut(u32)) -> Result<String> {
        if !self.is_connected() {
            return Err("No Umbrel is connected. See Settings → Backup.".into());
        }
        let result = self.copy(tell);
        self.remember(&result)?;
        result.map(|note| format!("Backed up ✓{note}")).map_err(Problem::text)
    }

    /// What the timer starts every hour while the tablet charges: one backup a day. Gives what the user has to know.
    pub fn by_itself(&self) -> Option<String> {
        let state = self.state();
        let age = now() - self.last().unwrap_or(0);
        // A clock that was wrong must not stop it for years.
        if !state.flag("on", false) || !self.is_connected() || (0..20 * 3600).contains(&age) {
            return None;
        }
        let result = self.copy(&mut |_| {});
        let _ = self.remember(&result);
        let told_long_ago = now() - state.number("told").unwrap_or(0.0) as i64 > 3 * DAY;
        let text = match result {
            Ok(_) => return None,
            Err(Problem::Away) if self.last().is_some_and(|last| now() - last > 7 * DAY) => {
                format!("The last backup is {} days old. It needs the Umbrel in the same network, and the charger.", age / DAY)
            }
            Err(Problem::Away) => return None,
            Err(Problem::Other(text)) => text,
        };
        if !told_long_ago {
            return None;
        }
        let _ = self.set("told", Json::Number(now() as f64));
        Some(text)
    }

    /// Switches the daily backup on or off.
    pub fn switch(&self, on: bool) -> Result {
        self.set("on", on.into())?;
        let (done, _) = output(15, &["systemctl", "--user", if on { "enable" } else { "disable" }, "--now", TIMER]);
        if done { Ok(()) } else { Err("The daily backup could not be switched. Restart the device, and try again.".into()) }
    }

    /// Brings files back from this backup. Gives what to tell the user.
    pub fn restore(&self, name: &str, how: How, tell: &mut dyn FnMut(u32)) -> Result<String> {
        if !is_name(name) {
            return Err("There is no such backup.".into());
        }
        let _alone = self.alone()?;
        let (address, there) = self.look().map_err(Problem::text)?;
        if !there.complete.iter().any(|one| one == name) {
            return Err("There is no such backup.".into());
        }
        let mut bring = self.telling_rsync(&address);
        // The rights of folders that are there already stay as they are.
        bring.args(["-rltE", "--omit-dir-times"]);
        let mut to = self.home.clone();
        let text = match how {
            How::Missing => {
                bring.arg("--ignore-existing");
                "What was missing is back ✓".to_string()
            }
            How::All => {
                let kept = self.folder.join(format!("replaced-{}", clock::text("%Y-%m-%d_%H-%M-%S")));
                bring.arg("--backup").arg(format!("--backup-dir={}", kept.display()));
                "Everything is back as it was ✓ Restart the device to see restored settings. What was replaced is in the hidden folder .local/share/ashlar-backup.".into()
            }
            How::Folder => {
                let folder = format!("{RESTORED}{name}");
                to = to.join(&folder);
                format!("The files are in the folder “{folder}” ✓")
            }
        };
        bring.arg("--").arg(format!("{}:/{name}/", self.umbrel())).arg(format!("{}/", to.display()));
        Backup::run(&mut bring, tell).map_err(Problem::text)?;
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;

    fn names(all: &[&str]) -> Vec<String> {
        all.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn addresses_are_no_options() {
        for good in ["umbrel.local", "192.168.1.5", "fd00::5"] {
            assert!(is_address(good), "{good}");
        }
        for bad in ["", "-oProxyCommand=x", "a b", "a;b", "umbrel@x", ".x"] {
            assert!(!is_address(bad), "{bad}");
        }
    }

    #[test]
    fn an_address_from_the_browser_is_understood() {
        for text in ["192.168.1.5", " 192.168.1.5 ", "http://192.168.1.5", "https://192.168.1.5/", "192.168.1.5:80", "http://192.168.1.5:80/files?a=b"] {
            assert_eq!(address_in(text), "192.168.1.5", "{text}");
        }
        assert_eq!(address_in("http://umbrel-2.local/"), "umbrel-2.local");
        assert_eq!(address_in("fd00::5"), "fd00::5");
        assert!(!is_address(address_in("http://-oProxyCommand=x/")) && !is_address(address_in("http://")));
    }

    #[test]
    fn makers_are_known() {
        let near = "IP address       HW type     Flags       HW address            Mask     Device\n\
                    192.168.1.5      0x1         0x2         a4:1f:72:00:00:01     *        wlp1s0\n\
                    192.168.1.50     0x1         0x0         00:00:00:00:00:00     *        wlp1s0\n";
        assert_eq!(prefix_of(near, "192.168.1.5").as_deref(), Some("A41F72"));
        assert_eq!(prefix_of(near, "192.168.1.50"), None, "it did not answer");
        assert_eq!(prefix_of(near, "192.168.1"), None);
        assert_eq!(short_maker("Dell Inc."), "Dell");
        assert_eq!(short_maker("BIZLINK TECHNOLOGY, INC."), "BIZLINK");
        assert_eq!(short_maker("Micro-Star INTL CO., LTD."), "Micro-Star INTL");
        assert_eq!(short_maker("Inc."), "Inc.");
    }

    #[test]
    fn dates_are_told_apart() {
        assert_eq!(day_of("2027-01-01_00-00-00") - day_of("2026-12-31_23-59-59"), 1);
        assert_eq!(day_of("2028-03-01_00-00-00") - day_of("2028-02-28_00-00-00"), 2);
        assert_eq!(readable("2026-12-29_21-40-05"), "December 29, 2026, 9:40 PM");
        assert_eq!(readable("2026-01-02_00-05-00"), "January 2, 2026, 12:05 AM");
        assert!(!is_name("2026-12-29_21-40-0/") && !is_name("../../etc"));
    }

    #[test]
    fn old_backups_thin_out() {
        let mut all = names(&["2026-12-29_08-00-00", "2026-12-29_21-00-00"]);
        assert!(too_many(&all).is_empty(), "both of today stay");
        // One a day for 400 days, as they would be made and removed
        all.clear();
        for month in 1..=12 {
            for day in 1..=28 {
                all.push(format!("2026-{month:02}-{day:02}_12-00-00"));
                let gone = too_many(&all);
                all.retain(|name| !gone.contains(name));
            }
        }
        assert!(all.len() <= 14 + 8 + 12, "{}", all.len());
        assert!(all.iter().filter(|name| name.starts_with("2026-12")).count() >= 14);
        assert!(all.iter().any(|name| name.starts_with("2026-03")), "{all:?}");
        assert_eq!(all.last().unwrap(), "2026-12-28_12-00-00");
    }

    #[test]
    fn problems_are_explained() {
        assert_eq!(explain(Some(255), "ssh: connect to host x port 22: No route to host"), Problem::Away);
        assert!(explain(Some(255), "Host key verification failed.").text().contains("nothing was sent"));
        assert!(explain(Some(255), "umbrel@x: Permission denied (publickey).").text().contains("connect it again"));
        assert!(explain(Some(11), "rsync: [receiver] write failed: No space left on device (28)").text().contains("full"));
        let here = "rsync: [sender] send_files failed to open \"/x\": Permission denied (13)\nrsync error: some files";
        assert_eq!(unreadable(here), Some(1));
        assert_eq!(unreadable(&format!("{here}\nrsync: [receiver] mkstemp failed: Permission denied (13)")), None);
    }

    /// An `ssh` that stays on this computer, and what is behind it is limited as on the Umbrel
    fn pretend(place: &Path) -> Option<Backup> {
        let limit = output(5, &["which", "rrsync"]);
        if !limit.0 {
            return None;
        }
        let there = place.join("there");
        fs::create_dir_all(there.join(COMPLETE)).unwrap();
        let script = format!(
            "#!/bin/bash\n[ -e {place}/away ] && {{ echo 'No route to host' >&2; exit 255; }}\nwhile [ $# -gt 0 ] && [ \"$1\" != rsync ]; do shift; done\nSSH_CONNECTION='1 2 3 4' SSH_ORIGINAL_COMMAND=\"$*\" exec {} {}\n",
            limit.1, there.display(), place = place.display()
        );
        fs::write(place.join("ssh"), script).unwrap();
        fs::set_permissions(place.join("ssh"), fs::Permissions::from_mode(0o755)).unwrap();
        let backup = Backup { home: place.join("home"), folder: place.join("own"), ssh: place.join("ssh") };
        for file in ["key", "umbrel"] {
            write(&backup.folder.join(file), "").unwrap();
        }
        backup.set("address", "umbrel.local".into()).unwrap();
        Some(backup)
    }

    #[test]
    fn files_go_there_and_come_back() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let Some(backup) = pretend(&place.0) else { return };
        let (at, there) = (|path: &str| place.0.join("home").join(path), place.0.join("there"));
        for (file, text) in [
            ("Documents/letter with spaces.txt", "one"), ("Documents/same.txt", "same"), ("Secret/x", "x"), ("notes.md", "n"),
            (".config/ashlar/tiles.json", "[]"), (".config/ashlar/pin.sha256", "pin"), (".claude/projects/a", "chat"),
            (".claude/.credentials.json", "token"), (".ssh/id", "key"), ("Restored from 2026-01-01_00-00-00/y", "y"),
        ] {
            write(&at(file), text).unwrap();
        }
        fs::set_permissions(at(""), fs::Permissions::from_mode(0o700)).unwrap();
        backup.leave_out("Secret", true).unwrap();
        assert_eq!(backup.folders(), ["Documents", "Secret"]);

        assert_eq!(backup.make(&mut |_| {}).unwrap(), "Backed up ✓");
        let first = backup.list().unwrap().remove(0);
        let in_first = |path: &str| there.join(&first).join(path);
        assert_eq!(fs::read_to_string(in_first("Documents/letter with spaces.txt")).unwrap(), "one");
        assert!(in_first("notes.md").exists() && in_first(".config/ashlar/tiles.json").exists());
        for not in ["Secret", ".ssh", ".config/ashlar/pin.sha256", ".claude", "Restored from 2026-01-01_00-00-00"] {
            assert!(!in_first(not).exists(), "{not}");
        }

        // An interrupted one does not count, and is gone after the next.
        write(&there.join("2026-01-01_00-00-00/Documents/half"), "").unwrap();
        assert_eq!(backup.list().unwrap(), [first.clone()]);
        std::thread::sleep(std::time::Duration::from_millis(1100)); // Another name
        fs::write(at("Documents/letter with spaces.txt"), "changed").unwrap();
        fs::remove_file(at("notes.md")).unwrap();
        backup.set("chats", true.into()).unwrap();
        backup.make(&mut |_| {}).unwrap();
        assert!(!there.join("2026-01-01_00-00-00").exists());
        let all = backup.list().unwrap();
        assert_eq!((all.len(), &all[1]), (2, &first));
        let second = there.join(&all[0]);
        assert_eq!(fs::metadata(second.join("Documents/same.txt")).unwrap().nlink(), 2, "it takes no room");
        assert_eq!(fs::read_to_string(in_first("Documents/letter with spaces.txt")).unwrap(), "one", "the older one stays");
        assert!(second.join(".claude/projects/a").exists() && !second.join(".claude/.credentials.json").exists());

        backup.restore(&first, How::Missing, &mut |_| {}).unwrap();
        assert_eq!(fs::read_to_string(at("notes.md")).unwrap(), "n");
        assert_eq!(fs::read_to_string(at("Documents/letter with spaces.txt")).unwrap(), "changed");
        backup.restore(&first, How::Folder, &mut |_| {}).unwrap();
        assert!(at(&format!("Restored from {first}/Documents/same.txt")).exists());
        backup.restore(&first, How::All, &mut |_| {}).unwrap();
        assert_eq!(fs::read_to_string(at("Documents/letter with spaces.txt")).unwrap(), "one");
        let kept = fs::read_dir(&backup.folder).unwrap().flatten().find(|entry| entry.file_name().to_string_lossy().starts_with("replaced-"));
        assert_eq!(fs::read_to_string(kept.unwrap().path().join("Documents/letter with spaces.txt")).unwrap(), "changed");
        assert_eq!(fs::metadata(at("")).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(backup.restore("2026-01-01_00-00-00", How::All, &mut |_| {}).is_err());

        // Removing one really does.
        backup.remove("x", &first).unwrap();
        assert!(!there.join(&first).exists() && second.join("Documents/same.txt").exists());
    }

    #[test]
    fn it_works_by_itself_once_a_day_and_stays_quiet_away_from_home() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let Some(backup) = pretend(&place.0) else { return };
        write(&place.0.join("home/notes.md"), "n").unwrap();
        backup.by_itself();
        assert!(backup.last().is_none(), "it is switched off");
        backup.set("on", true.into()).unwrap();
        fs::write(place.0.join("away"), "").unwrap();
        assert_eq!(backup.by_itself(), None);
        assert_eq!(backup.make(&mut |_| {}).unwrap_err(), Problem::Away.text());
        fs::remove_file(place.0.join("away")).unwrap();
        assert_eq!(backup.by_itself(), None);
        assert!(backup.last().is_some());
        backup.by_itself();
        assert_eq!(backup.list().unwrap().len(), 1);
        fs::write(place.0.join("away"), "").unwrap();
        backup.set("last", Json::Number((now() - 9 * DAY) as f64)).unwrap();
        assert!(backup.by_itself().unwrap().contains("9 days"));
        assert_eq!(backup.by_itself(), None, "not every hour");
    }
}
