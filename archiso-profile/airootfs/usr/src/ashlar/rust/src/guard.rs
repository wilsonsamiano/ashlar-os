//! What somebody may start, and for how long: the limits that an administrator gave an account (`Rules` in accounts.rs)
//!
//! The shell hides what may not be used, but that alone is no protection. `bin/ashlar-guard.rs`, which runs as root,
//! refuses it in the kernel, counts the time, and locks the screen. Everything that decides is in here.

use crate::accounts::{Accounts, Apps, Kind, Person, Rules};
use crate::apps::{self, App};
use crate::clock;
use crate::lock::write_whole;
use std::collections::HashSet;
use std::fs;
use std::io::Result;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

// ---- Apps

/// One program for several apps. Which one it is shows only the word after it, and these look for themselves (`may_start`).
const SHARED: [&str; 4] = ["ashlar-tools", "ashlar-play", "ashlar-games", "ashlar-webapp"];
/// Parts of the desktop itself. Some launchers start one of them, and it has to work anyway.
const DESKTOP: [&str; 16] = [
    "ashlar-open", "ashlar-desktop", "ashlar-blackout", "ashlar-home", "ashlar-rail", "ashlar-cascade", "ashlar-switcher", "ashlar-start", "ashlar-search",
    "ashlar-prism-bar", "ashlar-lock", "ashlar-ctl", "bash", "sh", "env", "gio",
];
/// With these somebody could run what was never approved. Only an approved app may use them, as some are written in Python.
const TOOLS: [&str; 42] = [
    "foot", "footclient", "ashlar-terminal", "xterm", "kitty", "alacritty", "konsole", "xdg-terminal-exec", "flatpak", "pacman", "makepkg", "yay", "paru", "pkexec", "python", "python3",
    "perl", "ruby", "node", "npm", "bun", "deno", "lua", "luajit", "php", "gdb", "gcc", "cc", "g++", "clang", "rustc", "cargo", "go", "wine", "qemu-system-x86_64", "ashlar-ai",
    "agy-admin", "claude", "gjs", "ashlar-store", "ashlar-pkg-install", "podman",
];
/// The program behind the one in the launcher
const BEHIND: [(&str, &[&str]); 1] = [("ashlar-brave", &["/usr/bin/brave", "/opt/brave-bin/brave", "/opt/brave.com/brave/brave", "/opt/brave.com/brave/brave-browser"])];

/// The program that a command starts and the words after it, without what only prepares it. None if it is not plain.
fn start_of(command: &str) -> Option<Vec<String>> {
    let mut words = apps::program_words(command)?;
    if words.first().is_some_and(|word| word == "env") {
        words.remove(0);
    }
    while words.first().is_some_and(|word| word.contains('=')) {
        words.remove(0);
    }
    let first = words.first_mut()?;
    *first = first.rsplit('/').next()?.to_string();
    Some(words)
}

/// Whether this command starts that app. `ashlar-browser --app=…` is the browser, too.
fn starts(command: &[String], app: &App) -> bool {
    let Some(launcher) = start_of(&app.command) else { return false };
    if SHARED.contains(&launcher[0].as_str()) { command.starts_with(&launcher) } else { command.first() == launcher.first() }
}

fn allows_command(rules: &Rules, command: &str, launchers: &[App]) -> bool {
    if !rules.limits_apps() {
        return true;
    }
    let Some(words) = start_of(command) else { return false };
    let program = words[0].as_str();
    if program == "airborne-voice" || words.get(1).is_some_and(|screen| program == "ashlar-open" && screen == "airborne") {
        return rules.allows("ashlar-airborne");
    }
    if DESKTOP[..11].contains(&program) {
        return true;
    }
    let mut same = launchers.iter().filter(|app| starts(&words, app)).peekable();
    if same.peek().is_none() {
        // Nobody knows what that is.
        return rules.apps != Apps::Chosen && !TOOLS.contains(&program);
    }
    same.any(|app| rules.allows(&app.id))
}

/// Whether whoever uses this program may start that: for tiles, pins, and what search finds
pub fn opens(command: &str) -> bool {
    let rules = Person::me().rules;
    !rules.limits_apps() || allows_command(&rules, command, &for_everybody())
}

/// The apps of this device that are there for all accounts
pub fn for_everybody() -> Vec<App> {
    let folders = &apps::launcher_folders()[..2];
    let files = folders.iter().filter_map(|folder| fs::read_dir(folder).ok()).flatten().flatten().map(|entry| entry.path());
    let mut found: Vec<App> = files.filter(|file| file.extension().is_some_and(|end| end == "desktop")).filter_map(|file| apps::read_launcher(&file)).collect();
    found.sort_by_cached_key(|app| (app.title.to_lowercase(), app.id.clone()));
    found.dedup_by(|one, other| one.id == other.id);
    found
}

/// What an administrator can choose from for somebody: without what works only for an administrator, or opens everything
pub fn to_choose_from() -> Vec<App> {
    const NOT: [&str; 18] = [
        "ashlar-store", "ashlar-pkg-install", "ashlar-terminal", "foot", "footclient", "foot-server", "gparted", "ashlar-tasks", "ashlar-link",
        // Tools that came with something else
        "cmake-gui", "cups", "lstopo", "qv4l2", "qvidcap", "xfce4-about", "thunar-settings", "thunar-bulk-rename", "gcr-viewer",
    ];
    let removed = apps::removed_apps();
    let is_removed = |app: &App| apps::REMOVABLE.iter().any(|(id, launcher, _)| *launcher == app.id && removed.iter().any(|gone| gone == id));
    let mut found = for_everybody();
    found.retain(|app| !NOT.contains(&app.id.as_str()) && !is_removed(app));
    found
}

/// For a program that is several apps: false, with a message on the screen, if this one may not be used.
pub fn may_start(app: &str) -> bool {
    let may = Person::me().rules.allows(app);
    if !may {
        let words = ["This app is not open for you", "An administrator can allow it in Settings, Account."];
        let _ = std::process::Command::new("notify-send").args(words).status();
    }
    may
}

/// A file, whatever its name is
pub type File = (u64, u64);

pub fn id(path: &Path) -> Option<File> {
    fs::metadata(path).ok().filter(|file| file.is_file()).map(|file| (file.dev(), file.ino()))
}

/// What the kernel has to ask about
#[derive(Default, Debug, PartialEq)]
pub struct Doors {
    closed: HashSet<File>,
    tools: HashSet<File>,
    /// Approved apps whose own programs may run as well, such as the games of Steam
    trusted: HashSet<File>,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Verdict {
    No,
    Yes,
    /// It is an approved app, or belongs to one: what it starts is part of it.
    Trusted,
}

impl Doors {
    pub fn of(rules: &Rules) -> Doors {
        Doors::build(Path::new("/"), rules, &for_everybody())
    }

    fn build(root: &Path, rules: &Rules, launchers: &[App]) -> Doors {
        let mut doors = Doors::default();
        if !rules.limits_apps() {
            return doors;
        }
        let places = |name: &str| ["usr/local/bin", "usr/bin"].map(|folder| root.join(folder).join(name)).into_iter().filter_map(|path| id(&path)).collect::<Vec<_>>();
        let (mut open, mut closed) = (HashSet::new(), HashSet::new());
        for app in launchers {
            let Some(words) = start_of(&app.command) else { continue };
            let mut files = places(&words[0]);
            let full = apps::program_path(&app.command).map(|path| root.join(path.trim_start_matches('/')));
            files.extend(full.and_then(|path| id(&path)));
            let behind = BEHIND.iter().filter(|(launcher, _)| *launcher == app.id).flat_map(|(_, files)| files.iter());
            files.extend(behind.filter_map(|path| id(&root.join(path.trim_start_matches('/')))));
            if rules.allows(&app.id) {
                open.extend(files.iter().copied());
                // These open whatever they are given, so what they start is no part of them.
                let opens_files = ["FileManager", "TerminalEmulator", "WebBrowser", "PackageManager"].iter().any(|kind| app.categories.contains(kind));
                if !opens_files {
                    doors.trusted.extend(files);
                }
            } else {
                closed.extend(files);
            }
        }
        let desktop: HashSet<File> = DESKTOP.iter().flat_map(|name| places(name)).collect();
        doors.closed = closed.into_iter().filter(|file| !open.contains(file) && !desktop.contains(file)).collect();
        doors.tools = TOOLS.iter().flat_map(|name| places(name)).filter(|file| !open.contains(file) && !desktop.contains(file)).collect();
        doors.trusted.retain(|file| !desktop.contains(file));
        doors
    }

    /// `is_roots`: installed by an administrator, and nobody else can change it. `by_trusted`: started by an approved app.
    pub fn verdict(&self, file: File, is_roots: bool, by_trusted: bool) -> Verdict {
        match () {
            () if self.closed.contains(&file) => Verdict::No,
            () if self.trusted.contains(&file) || by_trusted => Verdict::Trusted,
            () if !is_roots || self.tools.contains(&file) => Verdict::No,
            () => Verdict::Yes,
        }
    }
}

pub fn is_roots(file: &fs::Metadata) -> bool {
    file.uid() == 0 && file.permissions().mode() & 0o002 == 0
}

// ---- Time

const TIMES: &str = "/var/lib/ashlar/times";
/// What the PIN of an administrator gives on the lock screen
pub const MORE: u32 = 30;

/// What the clock says
#[derive(Clone, Debug, PartialEq)]
pub struct Now {
    pub day: String,
    /// Minutes since midnight
    pub minute: u32,
    pub weekend: bool,
    /// Seconds since 1970
    pub seconds: u64,
}

impl Now {
    pub fn read() -> Now {
        let text = clock::text("%Y-%m-%d %H %M %u");
        let mut words = text.split(' ');
        let day = words.next().unwrap_or_default().to_string();
        let mut number = || words.next().and_then(|word| word.parse::<u32>().ok()).unwrap_or(0);
        let (hour, minute, weekday) = (number(), number(), number());
        let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
        Now { day, minute: hour * 60 + minute, weekend: weekday >= 6, seconds }
    }
}

/// How long somebody used the device today
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Used {
    day: String,
    seconds: u64,
    /// Until then it stays open, whatever the rules say
    more_until: u64,
}

impl Used {
    /// Everybody may read it, only root can write it.
    pub fn load(uid: u32) -> Used {
        Used::load_from(Path::new(TIMES), uid)
    }

    fn load_from(folder: &Path, uid: u32) -> Used {
        let text = fs::read_to_string(folder.join(uid.to_string())).unwrap_or_default();
        let mut words = text.split_whitespace();
        let day = words.next().unwrap_or_default().to_string();
        let seconds = words.next().and_then(|word| word.parse().ok()).unwrap_or(0);
        let more_until = fs::read_to_string(folder.join(format!("{uid}-more"))).ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0);
        Used { day, seconds, more_until }
    }

    pub fn add(&mut self, seconds: u64, now: &Now) {
        if self.day != now.day {
            (self.day, self.seconds) = (now.day.clone(), 0);
        }
        self.seconds += seconds;
    }

    /// Goes on with what was counted and not saved yet.
    pub fn take_time_of(&mut self, own: Used) {
        (self.day, self.seconds) = (own.day, own.seconds);
    }

    pub fn save(&self, uid: u32) -> Result<()> {
        save(Path::new(TIMES), &uid.to_string(), &format!("{} {}", self.day, self.seconds))
    }

    pub fn minutes(&self, now: &Now) -> u32 {
        if self.day == now.day { (self.seconds / 60) as u32 } else { 0 }
    }

    /// The minutes that are left, None for no end
    pub fn left(&self, rules: &Rules, now: &Now) -> Option<u32> {
        let left = rules.minutes_left(self.minutes(now), 0, now.minute, now.weekend)?;
        // No longer than it can have been given for, whatever happened to the clock
        let more = self.more_until.saturating_sub(now.seconds).div_ceil(60);
        Some(left.max(if more <= u64::from(MORE) { more as u32 } else { 0 }))
    }
}

/// Two files for each account, as two programs write them: what was used, and what was given on top
fn save(folder: &Path, name: &str, text: &str) -> Result<()> {
    let file: PathBuf = folder.join(name);
    write_whole(&file, text)?;
    fs::set_permissions(folder, fs::Permissions::from_mode(0o755))?;
    fs::set_permissions(file, fs::Permissions::from_mode(0o644))
}

pub fn give_more(uid: u32) -> Result<()> {
    save(Path::new(TIMES), &format!("{uid}-more"), &(Now::read().seconds + u64::from(MORE) * 60).to_string())
}

/// The account is gone, and its number may be given to somebody else.
pub fn forget(uid: u32) {
    for name in [uid.to_string(), format!("{uid}-more")] {
        let _ = fs::remove_file(Path::new(TIMES).join(name));
    }
}

/// Why this account cannot be used now
fn why_closed(rules: &Rules, used: &Used, now: &Now) -> Option<String> {
    if used.left(rules, now) != Some(0) {
        return None;
    }
    Some(match rules.bedtime {
        Some((_, to)) if rules.is_bedtime(now.minute) => format!("It is bedtime until {}", time_text(to)),
        _ => "Time is up for today".into(),
    })
}

pub fn time_text(minute: u32) -> String {
    let (hour, half) = (minute / 60, if minute < 12 * 60 { "AM" } else { "PM" });
    format!("{}:{:02} {half}", if hour % 12 == 0 { 12 } else { hour % 12 }, minute % 60)
}

/// The same for an account of this device, for root
pub fn closed(uid: u32) -> Option<String> {
    let accounts = Accounts::of_this_device();
    let account = accounts.of(uid).filter(|account| account.kind != Kind::Administrator)?;
    why_closed(&account.rules, &Used::load(uid), &Now::read())
}

/// What is said when so many minutes are left, and `before` there were more
pub fn warning(before: Option<u32>, left: Option<u32>) -> Option<String> {
    let left = left?;
    let crossed = |mark: u32| left <= mark && before.is_none_or(|before| before > mark);
    (left > 0 && (crossed(10) || crossed(2))).then(|| format!("{left} {} left", if left == 1 { "minute" } else { "minutes" }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::Workplace;
    use std::os::unix::fs::symlink;

    fn app(id: &str, command: &str, categories: &str) -> App {
        App { id: id.into(), title: id.into(), icon: String::new(), command: command.into(), window_class: String::new(), categories: categories.into() }
    }

    fn launchers() -> Vec<App> {
        vec![
            app("ashlar-calculator", "ashlar-tools calculator", ""),
            app("ashlar-notepad", "ashlar-tools notepad", ""),
            app("ashlar-brave", "/usr/local/bin/ashlar-browser", "Network;WebBrowser;"),
            app("ashlar-airborne", "/usr/local/bin/airborne-voice open", ""),
            app("ashlar-terminal", "ashlar-terminal", "TerminalEmulator;"),
            app("steam", "/usr/bin/steam", "Game;"),
            app("vlc", "env A=1 /usr/bin/vlc --started-from-file", ""),
        ]
    }

    fn rules(words: &[&str]) -> Rules {
        let mut rules = Rules::usual(Kind::YoungChild);
        rules.change(words).unwrap();
        rules
    }

    #[test]
    fn only_approved_commands_are_shown() {
        let all = launchers();
        let none = rules(&[]);
        for command in ["ashlar-tools calculator", "/usr/local/bin/ashlar-desktop enter /usr/local/bin/ashlar-browser", "steam", "unknown", "a; b", "airborne-voice open", "ashlar-open airborne open", "ashlar-terminal -e bash", "python3"] {
            assert!(!allows_command(&none, command, &all), "{command}");
        }
        for command in ["/usr/local/bin/ashlar-desktop enter", "/usr/local/bin/ashlar-blackout", "/usr/local/bin/ashlar-open touchpad toggle"] {
            assert!(allows_command(&none, command, &all), "{command}");
        }
        let some = rules(&["approved=ashlar-calculator,ashlar-brave,vlc"]);
        for (command, may) in [("ashlar-tools calculator graph", true), ("ashlar-tools notepad", false), ("ashlar-tools", false), ("ashlar-browser --app=https://x.org", true), ("/usr/bin/vlc", true), ("steam", false)] {
            assert_eq!(allows_command(&some, command, &all), may, "{command}");
        }
        let ask = rules(&["apps=ask", "hidden=steam"]);
        for (command, may) in [("steam", false), ("vlc", true), ("something", true), ("ashlar-terminal", false), ("python3 x", false)] {
            assert_eq!(allows_command(&ask, command, &all), may, "{command}");
        }
        assert!(allows_command(&Rules::usual(Kind::Standard), "a; b", &all));
    }

    #[test]
    fn the_kernel_is_told_which_files() {
        let work = Workplace::new(&std::env::temp_dir()).unwrap();
        let root = &work.0;
        for folder in ["usr/bin", "usr/local/bin", "opt/brave-bin", "home"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let files = ["usr/local/bin/ashlar-tools", "usr/local/bin/ashlar-browser", "opt/brave-bin/brave", "usr/local/bin/ashlar-open", "usr/local/bin/ashlar-terminal", "usr/bin/steam", "usr/local/bin/steam", "usr/bin/vlc", "usr/bin/python3", "usr/bin/ls", "home/game"];
        files.iter().for_each(|file| fs::write(root.join(file), "x").unwrap());
        symlink("ashlar-open", root.join("usr/local/bin/airborne-voice")).unwrap();
        let verdict = |rules: &Rules, file: &str, by_trusted| {
            let doors = Doors::build(root, rules, &launchers());
            doors.verdict(id(&root.join(file)).unwrap(), !file.starts_with("home"), by_trusted)
        };
        use Verdict::*;
        let some = rules(&["approved=ashlar-calculator,vlc"]);
        for (file, wanted) in [
            ("usr/local/bin/ashlar-tools", Trusted), // it looks for itself whether this is Notepad
            ("usr/local/bin/ashlar-browser", No), ("opt/brave-bin/brave", No), ("usr/local/bin/ashlar-terminal", No), ("usr/bin/steam", No), ("usr/local/bin/steam", No),
            ("usr/bin/python3", No), ("home/game", No), ("usr/bin/vlc", Trusted), ("usr/bin/ls", Yes), ("usr/local/bin/ashlar-open", Yes),
        ] {
            assert_eq!(verdict(&some, file, false), wanted, "{file}");
        }
        assert_eq!(["usr/bin/python3", "home/game", "usr/bin/steam"].map(|file| verdict(&some, file, true)), [Trusted, Trusted, No]);
        let web = rules(&["approved=ashlar-brave"]);
        assert_eq!(["opt/brave-bin/brave", "home/game", "usr/local/bin/ashlar-tools"].map(|file| verdict(&web, file, false)), [Yes, No, No]);
        assert_eq!(Doors::build(root, &Rules::usual(Kind::Standard), &launchers()), Doors::default());
    }

    #[test]
    fn time_is_counted_by_the_day() {
        let work = Workplace::new(&std::env::temp_dir()).unwrap();
        let rules = rules(&[]); // 60 minutes, 90 on the weekend, in bed from 19:00 to 7:00
        let at = |day: &str, minute, weekend| Now { day: day.into(), minute, weekend, seconds: 1_000_000 };
        let (friday, night, saturday) = (at("2027-01-01", 600, false), at("2027-01-01", 1200, false), at("2027-01-02", 600, true));
        let mut used = Used::default();
        assert_eq!(used.left(&rules, &friday), Some(60));
        used.add(50 * 60 + 30, &friday);
        assert_eq!((used.left(&rules, &friday), why_closed(&rules, &used, &friday)), (Some(10), None));
        assert_eq!(why_closed(&rules, &used, &night).unwrap(), "It is bedtime until 7:00 AM");
        used.add(600, &friday);
        assert_eq!(why_closed(&rules, &used, &friday).unwrap(), "Time is up for today");
        assert_eq!(used.left(&rules, &saturday), Some(90), "another day");

        save(&work.0, "1001", &format!("{} {}", used.day, used.seconds)).unwrap();
        save(&work.0, "1001-more", &(1_000_000 + 1800).to_string()).unwrap();
        let given = Used::load_from(&work.0, 1001);
        assert_eq!((given.seconds, given.left(&rules, &friday), given.left(&rules, &night)), (used.seconds, Some(30), Some(30)));
        let later = Now { seconds: 1_000_000 + 1800, ..night.clone() };
        assert_eq!(given.left(&rules, &later), Some(0));
        let wrong_clock = Now { seconds: 5, ..night };
        assert_eq!(given.left(&rules, &wrong_clock), Some(0));
        assert_eq!(Used::load_from(&work.0, 1002), Used::default());
    }

    #[test]
    fn warns_twice() {
        let said = [(None, Some(60)), (Some(60), Some(11)), (Some(11), Some(10)), (Some(10), Some(9)), (Some(3), Some(2)), (Some(2), Some(1)), (Some(1), Some(0)), (None, None), (None, Some(1))]
            .map(|(before, left)| warning(before, left));
        let wanted = [None, None, Some("10 minutes left"), None, Some("2 minutes left"), None, None, None, Some("1 minute left")];
        assert_eq!(said, wanted.map(|text| text.map(String::from)));
        assert_eq!([0, 7 * 60, 12 * 60, 19 * 60 + 5].map(time_text), ["12:00 AM", "7:00 AM", "12:00 PM", "7:05 PM"]);
    }
}
