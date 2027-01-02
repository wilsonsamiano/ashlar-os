//! Who may do what as administrator: the PIN, which belongs to root since `sudo` asks for it, and what the program
//! `ashlar-approve` needs to know about whoever asks. Other programs reach it with `ask`.

use crate::accounts::{FIRST, my_uid};
use crate::lock::{self, Tries, has_pin};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

pub const PROGRAM: &str = "/usr/local/bin/ashlar-approve";

/// Where the PIN of an account and the number of wrong ones are
pub struct Safe {
    pin: PathBuf,
    tries: PathBuf,
    /// Where older versions kept it. Any program of the user could change that one. Only the first account has it.
    old: Option<PathBuf>,
    /// Other PINs that count as well
    others: Vec<PathBuf>,
}

/// Whether a PIN was right
#[derive(Debug, PartialEq)]
pub enum Answer {
    Right,
    Wrong,
    /// So long until the next one is looked at
    Wait(Duration),
    /// The PIN was right, but this account cannot be used now. Why, for the user
    Closed(String),
}

impl Answer {
    /// As one line for another program
    pub fn line(&self) -> String {
        match self {
            Answer::Right => "right".into(),
            Answer::Wrong => "wrong".into(),
            Answer::Wait(time) => format!("wait {}", time.as_millis()),
            Answer::Closed(why) => format!("closed {why}"),
        }
    }

    pub fn read(line: &str) -> Option<Self> {
        match line.trim() {
            "right" => Some(Answer::Right),
            "wrong" => Some(Answer::Wrong),
            line if line.starts_with("closed ") => Some(Answer::Closed(line["closed ".len()..].into())),
            line => Some(Answer::Wait(Duration::from_millis(line.strip_prefix("wait ")?.parse().ok()?))),
        }
    }
}

impl Default for Safe {
    /// That of whoever this program runs for
    fn default() -> Self {
        Self::of(my_uid())
    }
}

impl Safe {
    pub fn of(uid: u32) -> Self {
        Self::new(Path::new("/"), uid)
    }

    /// The folder with the PINs of everybody but the first account. Others may look whether there is one, not what it is.
    pub const PINS: &str = "/var/lib/ashlar/pins";

    fn new(root: &Path, uid: u32) -> Self {
        let state = root.join("var/lib/ashlar");
        if uid == FIRST {
            let old = Some(root.join("home/ashlar/.config/ashlar/pin.sha256"));
            return Self { pin: state.join("pin"), tries: state.join("pin-tries"), old, others: Vec::new() };
        }
        Self { pin: state.join(format!("pins/{uid}")), tries: state.join(format!("pins/{uid}-tries")), old: None, others: Vec::new() }
    }

    /// For somebody who is no administrator: the PINs of those who are. Wrong ones count for whoever asks, or a child
    /// could lock the administrator out.
    pub fn of_administrators(administrators: &[u32], asker: u32) -> Self {
        Self::joined(Path::new("/"), administrators, asker)
    }

    fn joined(root: &Path, administrators: &[u32], asker: u32) -> Self {
        let mut pins = administrators.iter().map(|uid| Self::new(root, *uid).pin).filter(|pin| has_pin(pin));
        let tries = root.join(format!("var/lib/ashlar/pins/{asker}-asks"));
        Self { pin: pins.next().unwrap_or_else(|| root.join("var/lib/ashlar/pins/none")), tries, old: None, others: pins.collect() }
    }

    /// Stores a PIN that an administrator chose for this account.
    pub fn give(&self, new: &str) -> Result<(), String> {
        if !crate::settings::is_pin(new) {
            return Err("A PIN has 4 to 12 digits, and nothing else.".into());
        }
        lock::store(&self.pin, new).map_err(|error| format!("The PIN could not be saved: {error}"))?;
        self.forget_tries();
        Ok(())
    }

    /// The account is gone.
    pub fn remove(&self) {
        let _ = fs::remove_file(&self.pin);
        self.forget_tries();
    }

    /// Whether there is a PIN. Everybody may know that.
    pub fn is_set(&self) -> bool {
        has_pin(&self.pin) || self.old.as_deref().is_some_and(has_pin)
    }

    /// Takes over the PIN of an older version. Only for root.
    pub fn adopt(&self) -> std::io::Result<()> {
        let Some(old) = &self.old else { return Ok(()) };
        if !has_pin(&self.pin) && has_pin(old) {
            const NOFOLLOW: i32 = 0o400000;
            let mut text = String::new();
            File::options().read(true).custom_flags(NOFOLLOW).open(old)?.take(500).read_to_string(&mut text)?;
            lock::write_whole(&self.pin, &text)?;
        }
        // Also one that was put there later: only the PIN of root counts.
        match fs::remove_file(old) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// The opposite, for an older version. The answer is where the PIN is now, if there is one.
    pub fn give_back(&self) -> std::io::Result<Option<&Path>> {
        let Some(old) = self.old.as_deref().filter(|_| has_pin(&self.pin)) else { return Ok(None) };
        lock::write_whole(old, &fs::read_to_string(&self.pin)?)?;
        fs::remove_file(&self.pin)?;
        Ok(Some(old))
    }

    pub fn wait(&self, now: SystemTime) -> Duration {
        Tries::load(self.tries.clone()).wait(now)
    }

    /// For one program at a time, or many at once would get more guesses.
    pub fn check(&self, entered: &str, now: SystemTime) -> Answer {
        let mut tries = Tries::load(self.tries.clone());
        let wait = tries.wait(now);
        if !wait.is_zero() {
            return Answer::Wait(wait);
        }
        if entered.is_empty() {
            return Answer::Wrong;
        }
        tries.count(now);
        if [&self.pin].into_iter().chain(&self.others).any(|pin| lock::is_right(pin, entered)) {
            if self.others.is_empty() && lock::is_old(&self.pin) {
                // Stored by an older version. If this fails, the old one still works.
                let _ = lock::store(&self.pin, entered);
            }
            tries.forget();
            return Answer::Right;
        }
        let wait = tries.wait(now);
        if wait.is_zero() { Answer::Wrong } else { Answer::Wait(wait) }
    }

    /// After the user's face was recognized
    pub fn forget_tries(&self) {
        Tries::load(self.tries.clone()).forget();
    }

    /// Stores another PIN, or removes it. The answer is what to tell the user.
    pub fn change(&self, entered: &str, new: Option<&str>, now: SystemTime) -> Result<&'static str, String> {
        if has_pin(&self.pin) {
            if entered.is_empty() {
                return Err("Enter your current PIN first.".into());
            }
            match self.check(entered, now) {
                Answer::Right => {}
                Answer::Wrong => return Err("That is not your current PIN. Nothing was changed.".into()),
                Answer::Closed(why) => return Err(why),
                Answer::Wait(time) => return Err(format!("Too many wrong PINs. {}", lock::wait_text(time))),
            }
        }
        match new {
            Some(new) if !crate::settings::is_pin(new) => Err("Not saved: a PIN has 4 to 12 digits, and nothing else.".into()),
            Some(new) => match lock::store(&self.pin, new) {
                Ok(()) => Ok("PIN saved ✓ (Auto-lock on boot enabled)"),
                Err(_) => Err("Could not save the PIN. Try again.".into()),
            },
            None => {
                let _ = fs::remove_file(&self.pin);
                if has_pin(&self.pin) { Err("Could not clear the PIN. Try again.".into()) } else { Ok("PIN cleared") }
            }
        }
    }
}

/// How long one approval counts. The user chooses it in Settings, with the PIN.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lasts {
    /// Or until the screen is locked. 0 asks every time.
    Minutes(u32),
    UntilLocked,
    /// Nothing asks anymore, also after a restart and while the screen is locked.
    Always,
}

impl Lasts {
    /// Belongs to root, like the PIN: a program must not give itself more time.
    pub const FILE: &str = "/var/lib/ashlar/admin-lasts";
    pub const USUAL: Lasts = Lasts::Minutes(15);

    /// The choices there are, as `ashlar-approve admin-for-…` and the file name them
    pub fn read(word: &str) -> Option<Self> {
        match word.trim() {
            "lock" => Some(Lasts::UntilLocked),
            "always" => Some(Lasts::Always),
            word @ ("0" | "5" | "15" | "60" | "240") => word.parse().ok().map(Lasts::Minutes),
            _ => None,
        }
    }

    pub fn load(file: &Path) -> Self {
        fs::read_to_string(file).ok().and_then(|word| Self::read(&word)).unwrap_or(Self::USUAL)
    }

    pub fn word(self) -> String {
        match self {
            Lasts::Minutes(minutes) => minutes.to_string(),
            Lasts::UntilLocked => "lock".into(),
            Lasts::Always => "always".into(),
        }
    }

    /// For how many seconds more an approval from so many seconds ago counts
    pub fn left(self, since: Option<f64>) -> Option<f64> {
        match self {
            Lasts::Always => Some(f64::INFINITY),
            Lasts::UntilLocked => since.filter(|since| *since >= 0.0).map(|_| f64::INFINITY),
            Lasts::Minutes(minutes) => {
                let whole = f64::from(minutes) * 60.0;
                since.filter(|since| (0.0..whole).contains(since)).map(|since| whole - since)
            }
        }
    }

    /// What the window says about it
    pub fn note(self) -> String {
        let time = match self {
            Lasts::Minutes(0) => return "This is only for this one command. The next one asks again.".into(),
            Lasts::UntilLocked => return "Programs can then act as administrator until you lock the screen.".into(),
            Lasts::Always => return "Programs can act as administrator without asking.".into(),
            Lasts::Minutes(60) => "1 hour".into(),
            Lasts::Minutes(240) => "4 hours".into(),
            Lasts::Minutes(minutes) => format!("{minutes} minutes"),
        };
        format!("Programs can then act as administrator for {time}, or until you lock the screen.")
    }
}

/// Who is administrator now: the answer of `ashlar-approve admin-state`, for the user
pub fn state_text(state: &str) -> String {
    let mut words = state.split_whitespace();
    let agy = words.next().is_some_and(|count| count != "0");
    let every = match words.next().unwrap_or("0") {
        "0" => "",
        "always" => return "Every program is administrator, without a limit. Nothing asks you.".into(),
        "lock" => "until you lock the screen",
        minutes if agy => return format!("Antigravity (AGY) is administrator until it ends, and every program for {minutes} more min."),
        minutes => return format!("Every program can act as administrator for {minutes} more min, as you allowed it."),
    };
    match (agy, every) {
        (false, "") => "No program is administrator now.".into(),
        (true, "") => "Antigravity (AGY) is administrator until it ends.".into(),
        (false, every) => format!("Every program can act as administrator {every}, as you allowed it."),
        (true, every) => format!("Antigravity (AGY) is administrator until it ends, and every program {every}."),
    }
}

/// Has `ashlar-approve` do this as root. The answer is what it prints, or None when it could not be reached.
pub fn ask(command: &str, input: &str) -> Option<String> {
    let mut child = Command::new("sudo")
        .args(["-n", PROGRAM, command])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let _ = child.stdin.take()?.write_all(input.as_bytes());
    let done = child.wait_with_output().ok()?;
    let text = String::from_utf8_lossy(&done.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

// ---- Who asks

/// The command that `sudo` was started with, on one line. Nothing in it can move or hide other letters.
pub fn command_text(words: &[String]) -> String {
    const MOST: usize = 400;
    let quoted: Vec<_> = words.iter().map(|word| {
        let plain = !word.is_empty() && word.chars().all(|c| c.is_alphanumeric() || "-_./:=+,@%".contains(c));
        if plain { word.clone() } else { format!("'{word}'") }
    }).collect();
    let is_odd = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    let text: String = quoted.join(" ").chars().map(|c| if c == '\n' { '⏎' } else if is_odd(c) { '�' } else { c }).collect();
    let length = text.chars().count();
    if length <= MOST {
        return text;
    }
    // The end is as telling as the start.
    let (start, end): (String, String) = (text.chars().take(MOST / 2).collect(), text.chars().skip(length - MOST / 2).collect());
    format!("{start} [… {} more letters …] {end}", length - MOST)
}

/// The name of a program for the user, or None for one that only passes on what another wants
pub fn name_of(program: &str) -> Option<String> {
    Some(match program {
        "sudo" | "bash" | "sh" | "dash" | "zsh" | "fish" | "env" | "timeout" | "setsid" | "nohup" | "xargs" | "nice" | "ionice" => return None,
        "claude" => "Claude Code".into(),
        "agy" | "antigravity" => "Antigravity".into(),
        "foot" | "ashlar-terminal" => "the terminal".into(),
        "ashlar-settings" => "Settings".into(),
        "ashlar-store" => "the App Store".into(),
        "airborne-mcp" | "airborne-web" => "Airborne".into(),
        other => other.into(),
    })
}

/// Whether `sudo` was told not to ask (`-n`). `words` are what it was started with, without its own name.
pub fn is_quiet(words: &[String]) -> bool {
    let mut words = words.iter();
    while let Some(word) = words.next() {
        if word == "--non-interactive" {
            return true;
        }
        let Some(letters) = word.strip_prefix('-').filter(|letters| !letters.is_empty() && !letters.starts_with('-')) else {
            // `--user=x` and the like are options, too. Everything else is the command.
            if word.starts_with("--") && word.len() > 2 { continue } else { return false }
        };
        for (at, letter) in letters.char_indices() {
            match letter {
                'n' => return true,
                // These take a value: the rest of this word, or the next one.
                'C' | 'D' | 'g' | 'h' | 'p' | 'R' | 'r' | 'T' | 't' | 'U' | 'u' => {
                    if at + 1 == letters.len() {
                        words.next();
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    false
}

/// A process, and when it started: its number alone may belong to another one later.
pub type Process = (u32, u64);

/// This process, its parent, and so on
pub fn ancestors(mut process: u32) -> Vec<Process> {
    let mut found = Vec::new();
    while process > 1 && found.len() < 100 {
        let stat = fs::read_to_string(format!("/proc/{process}/stat")).unwrap_or_default();
        let Some((parent, start)) = parent_and_start(&stat) else { break };
        found.push((process, start));
        process = parent;
    }
    found
}

fn parent_and_start(stat: &str) -> Option<(u32, u64)> {
    let mut words = stat.rsplit_once(')')?.1.split_whitespace();
    Some((words.nth(1)?.parse().ok()?, words.nth(17)?.parse().ok()?))
}

/// The AIs that the user has made administrator until they end. Whatever they start is, too.
pub struct Admins(pub PathBuf);

impl Admins {
    fn list(&self) -> Vec<Process> {
        let text = fs::read_to_string(&self.0).unwrap_or_default();
        text.lines().filter_map(|line| line.split_once(' ')).filter_map(|(id, start)| Some((id.parse().ok()?, start.parse().ok()?))).collect()
    }

    pub fn include(&self, ancestors: &[Process]) -> bool {
        self.list().iter().any(|admin| ancestors.contains(admin))
    }

    /// How many of them still run
    pub fn running(&self) -> usize {
        self.list().iter().filter(|admin| ancestors(admin.0).first() == Some(admin)).count()
    }

    pub fn add(&self, new: Process) -> std::io::Result<()> {
        let mut all = self.list();
        all.retain(|(id, start)| ancestors(*id).first() == Some(&(*id, *start)));
        all.push(new);
        lock::write_whole(&self.0, &all.iter().map(|(id, start)| format!("{id} {start}\n")).collect::<String>())
    }
}

/// The name and the parent of a process, from /proc
pub fn process(stat: &str) -> Option<(&str, u32)> {
    let (start, rest) = stat.rsplit_once(')')?;
    Some((start.split_once('(')?.1, rest.split_whitespace().nth(1)?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::Workplace;
    use std::time::UNIX_EPOCH;

    #[test]
    fn the_pin_moves_to_root_and_guards_itself() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let safe = Safe::new(&place.0, FIRST);
        let old = safe.old.clone().unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        safe.adopt().unwrap();
        assert!(!safe.is_set());
        for file in [&safe.pin, &old] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
        }
        fs::write(&old, lock::sha256(b"2580")).unwrap();
        assert!(safe.is_set());
        safe.adopt().unwrap();
        assert!(safe.is_set() && !old.exists() && lock::is_old(&safe.pin));
        assert_eq!(safe.check("2580", now), Answer::Right);
        assert!(!lock::is_old(&safe.pin), "stored the new way from now on");
        // A program of the user puts its own there: it does not count.
        fs::write(&old, lock::sha256(b"0000")).unwrap();
        safe.adopt().unwrap();
        assert!(!old.exists());
        assert_eq!(safe.check("0000", now), Answer::Wrong);

        // To an older version, and back again
        assert_eq!(safe.give_back().unwrap(), Some(old.as_path()));
        assert!(!safe.pin.exists() && old.exists());
        safe.adopt().unwrap();
        assert!(safe.pin.exists() && !old.exists());

        assert!(safe.change("", Some("123456"), now).unwrap_err().contains("current PIN first"));
        assert!(safe.change("1111", None, now).unwrap_err().contains("not your current"));
        assert!(safe.change("2580", Some("12"), now).unwrap_err().contains("4 to 12"));
        assert!(safe.change("2580", Some("123456"), now).is_ok());
        assert_eq!(safe.check("123456", now), Answer::Right);
        for _ in 0..4 {
            assert_eq!(safe.check("1111", now), Answer::Wrong);
        }
        assert_eq!(safe.check("1111", now), Answer::Wait(Duration::from_secs(30)));
        assert!(safe.change("123456", None, now).unwrap_err().contains("0:30"));
        assert_eq!(safe.wait(now), Duration::from_secs(30));
        safe.forget_tries();
        assert!(safe.change("123456", None, now).is_ok() && !safe.is_set());
        assert_eq!(safe.check("123456", now), Answer::Wrong, "without a PIN none is right");
        safe.forget_tries();
        assert!(safe.change("", Some("2580"), now).is_ok(), "the first one needs no other");
    }

    #[test]
    fn everybody_has_a_pin_of_their_own() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let [wilson, mia, anna] = [FIRST, 1001, 1002].map(|uid| Safe::new(&place.0, uid));
        wilson.give("2580").unwrap();
        mia.give("1111").unwrap();
        anna.give("9999").unwrap();
        assert!(mia.give("12").is_err() && mia.adopt().is_ok() && mia.is_set());
        assert_eq!(mia.check("2580", now), Answer::Wrong, "nobody else's opens it");
        assert_eq!(mia.check("1111", now), Answer::Right);

        // Mia asks for something that an administrator has to allow: Wilson or Anna.
        let ask = Safe::joined(&place.0, &[FIRST, 1002, 1007], 1001);
        assert_eq!([ask.check("2580", now), ask.check("9999", now)], [Answer::Right, Answer::Right]);
        for _ in 0..4 {
            assert_eq!(ask.check("1111", now), Answer::Wrong, "her own is not enough");
        }
        assert!(matches!(ask.check("1111", now), Answer::Wait(_)) && matches!(ask.check("2580", now), Answer::Wait(_)));
        assert_eq!(wilson.check("2580", now), Answer::Right, "her guesses lock nobody else out");
        assert_eq!(mia.check("1111", now), Answer::Right);
        // Without any administrator who has a PIN, nothing is right.
        let nobody = Safe::joined(&place.0, &[1007], 1002);
        assert!(!nobody.is_set() && nobody.check("2580", now) == Answer::Wrong && nobody.check("", now) == Answer::Wrong);
        mia.remove();
        assert!(!mia.is_set() && mia.check("1111", now) == Answer::Wrong);
    }

    #[test]
    fn only_what_an_admin_starts_is_admin() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let admins = Admins(place.0.join("admins"));
        let mine = ancestors(std::process::id());
        assert!(mine.len() > 1 && mine[0].0 == std::process::id() && !admins.include(&mine));
        fs::write(&admins.0, "999999999 5\nnonsense\n").unwrap();
        admins.add(mine[1]).unwrap();
        assert!(admins.include(&mine));
        assert_eq!(fs::read_to_string(&admins.0).unwrap(), format!("{} {}\n", mine[1].0, mine[1].1), "those that ended are gone");
        // Its parent is none, and neither is a later process with the same number.
        assert!(!admins.include(&mine[2..]) && !admins.include(&[(mine[1].0, mine[1].1 + 1)]));
        assert_eq!(parent_and_start("7 (a) b) S 34 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 999 21"), Some((34, 999)));
    }

    #[test]
    fn tells_who_is_administrator() {
        assert_eq!(state_text("0 0"), "No program is administrator now.");
        assert_eq!(state_text(""), "No program is administrator now.");
        assert!(state_text("0 7").contains("7 more min"));
        assert!(state_text("1 0").contains("AGY") && !state_text("1 0").contains("every program"));
        assert!(state_text("1 3").contains("every program for 3"));
        assert!(state_text("0 lock 15").contains("until you lock") && state_text("1 lock lock").contains("AGY"));
        assert!(state_text("0 always always").contains("without a limit"));
    }

    #[test]
    fn an_approval_lasts_as_long_as_chosen() {
        for word in ["0", "5", "15", "60", "240", "lock", "always"] {
            assert_eq!(Lasts::read(word).unwrap().word(), word);
        }
        assert_eq!(["", "7", "-1", "999999", "Always"].map(Lasts::read), [None; 5]);
        assert_eq!(Lasts::load(Path::new("/nonexistent")), Lasts::USUAL);
        let quarter = Lasts::Minutes(15);
        assert_eq!([quarter.left(Some(0.0)), quarter.left(Some(890.0)), quarter.left(Some(900.0)), quarter.left(Some(-1.0)), quarter.left(None)], [Some(900.0), Some(10.0), None, None, None]);
        assert_eq!(Lasts::Minutes(0).left(Some(0.0)), None, "asks every time");
        assert!(Lasts::UntilLocked.left(Some(1e6)).is_some() && Lasts::UntilLocked.left(None).is_none());
        assert!(Lasts::Always.left(None).is_some());
        assert!(quarter.note().contains("15 minutes") && Lasts::Minutes(60).note().contains("1 hour"));
    }

    #[test]
    fn knows_when_not_to_ask() {
        let quiet = |text: &str| is_quiet(&text.split(' ').map(String::from).collect::<Vec<_>>());
        for text in ["-n true", "-kn true", "-u root -n id", "-uroot -n id", "--non-interactive id", "--user=n -n id", "-E -n -- id"] {
            assert!(quiet(text), "{text}");
        }
        for text in ["true -n", "-un id", "-u n id", "-- id -n", "sort -n", "--user=n id", "-p -n id", ""] {
            assert!(!quiet(text), "{text}");
        }
    }

    #[test]
    fn a_link_is_no_pin() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let safe = Safe::new(&place.0, FIRST);
        let old = safe.old.clone().unwrap();
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::write(place.0.join("secret"), "for root").unwrap();
        std::os::unix::fs::symlink(place.0.join("secret"), &old).unwrap();
        assert!(safe.adopt().is_err() && !has_pin(&safe.pin));
    }

    #[test]
    fn answers_reach_other_programs() {
        for answer in [Answer::Right, Answer::Wrong, Answer::Wait(Duration::from_millis(29_500)), Answer::Closed("Time is up".into())] {
            assert_eq!(Answer::read(&(answer.line() + "\n")), Some(answer));
        }
        assert_eq!([Answer::read(""), Answer::read("wait x"), Answer::read("Right")], [None, None, None]);
    }

    #[test]
    fn shows_what_is_asked_for() {
        let text = |words: &[&str]| command_text(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>());
        assert_eq!(text(&["pacman", "-S", "steam"]), "pacman -S steam");
        assert_eq!(text(&["sh", "-c", "rm x\n\u{202e}y\u{1b}[2J"]), "sh -c 'rm x⏎�y�[2J'");
        let long = text(&["sh", "-c", &format!("{}; rm -rf /", "a".repeat(5000))]);
        assert!(long.contains("more letters") && long.ends_with("rm -rf /'") && long.chars().count() < 450);
        assert_eq!(process("12 (my (odd) name) S 34 5 6"), Some(("my (odd) name", 34)));
        assert_eq!((name_of("bash"), name_of("claude"), name_of("evil")), (None, Some("Claude Code".into()), Some("evil".into())));
    }
}
