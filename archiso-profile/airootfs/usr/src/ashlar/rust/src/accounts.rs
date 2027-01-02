//! Who has an account on this device, and what each of them may do.
//!
//! Everything here is only the rules and how they are stored. Root keeps the file, and programs of root carry the rules
//! out: a shell that hides a button stops no child. The plan is in ACCOUNTS.md in the repository.

use crate::json::{Json, object};
use crate::lock::write_whole;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Kind {
    /// Up to 7
    YoungChild,
    /// 8 to 12
    Child,
    /// 13 to 17
    Teen,
    Standard,
    Administrator,
}

impl Kind {
    const ALL: [(Kind, &'static str, &'static str); 5] = [
        (Kind::YoungChild, "young-child", "Young child"),
        (Kind::Child, "child", "Child"),
        (Kind::Teen, "teen", "Teen"),
        (Kind::Standard, "standard", "Standard"),
        (Kind::Administrator, "administrator", "Administrator"),
    ];

    pub fn of_age(age: u32) -> Kind {
        match age {
            0..=7 => Kind::YoungChild,
            8..=12 => Kind::Child,
            13..=17 => Kind::Teen,
            _ => Kind::Standard,
        }
    }

    pub fn word(self) -> &'static str {
        Kind::ALL.iter().find(|(kind, ..)| *kind == self).map_or("", |(_, word, _)| word)
    }

    pub fn title(self) -> &'static str {
        Kind::ALL.iter().find(|(kind, ..)| *kind == self).map_or("", |(.., title)| title)
    }

    /// What it means, in a sentence for everybody
    pub fn about(self) -> &'static str {
        match self {
            Kind::Administrator => "Can install apps and change everything on this device",
            Kind::Standard => "Uses this device. An administrator has to allow changes to it",
            _ => "An administrator looks after this account",
        }
    }

    pub fn read(word: &str) -> Option<Kind> {
        Kind::ALL.iter().find(|(_, known, _)| *known == word).map(|(kind, ..)| *kind)
    }

    /// Whether an administrator looks after this account
    pub fn is_minor(self) -> bool {
        self < Kind::Standard
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub struct Date {
    pub year: u32,
    pub month: u32,
    pub day: u32,
}

impl Date {
    /// "2018-05-09"
    pub fn read(text: &str) -> Option<Date> {
        let parts: Vec<&str> = text.split('-').collect();
        let [year, month, day] = parts[..] else { return None };
        if [year, month, day].map(str::len) != [4, 2, 2] || !text.bytes().all(|byte| byte == b'-' || byte.is_ascii_digit()) {
            return None;
        }
        let date = Date { year: year.parse().ok()?, month: month.parse().ok()?, day: day.parse().ok()? };
        let leap = date.year.is_multiple_of(4) && (!date.year.is_multiple_of(100) || date.year.is_multiple_of(400));
        let days = match date.month {
            2 => 28 + u32::from(leap),
            4 | 6 | 9 | 11 => 30,
            1..=12 => 31,
            _ => return None,
        };
        (date.year >= 1900 && (1..=days).contains(&date.day)).then_some(date)
    }

    pub fn text(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// The years since this day of birth. Who was born on 29 February has a birthday on 1 March in other years.
    pub fn age(self, today: Date) -> u32 {
        let had_birthday = (today.month, today.day) >= (self.month, self.day);
        today.year.saturating_sub(self.year).saturating_sub(u32::from(!had_birthday))
    }
}

/// Which apps somebody may install
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Apps {
    Everything,
    /// An administrator is asked each time.
    Ask,
    /// Nothing. There is only what an administrator installed for them.
    Chosen,
}

/// Which websites open
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Web {
    Everything,
    /// Not those for adults and dangerous ones
    Filtered,
    /// Only those that were chosen
    Chosen,
}

/// With one of these everything else could be started.
const TERMINALS: [&str; 4] = ["ashlar-terminal", "foot", "footclient", "foot-server"];

/// Minutes since midnight
pub type Clock = u32;
const DAY: Clock = 24 * 60;

#[derive(Clone, PartialEq, Debug)]
pub struct Rules {
    pub apps: Apps,
    pub web: Web,
    /// Websites that always open, and those that never do, with everything below them: "wikipedia.org"
    pub allowed: Vec<String>,
    pub blocked: Vec<String>,
    /// Apps that do not start, by the name of their launcher
    pub hidden_apps: Vec<String>,
    /// With `Apps::Chosen` only these start, by the name of their launcher
    pub approved: Vec<String>,
    pub terminal: bool,
    /// Minutes each day from Monday to Friday, and on the weekend. None is no limit.
    pub minutes: [Option<u32>; 2],
    /// From when until when the device stays locked. It may go past midnight.
    pub bedtime: Option<(Clock, Clock)>,
}

impl Rules {
    pub fn usual(kind: Kind) -> Rules {
        let (apps, web) = match kind {
            Kind::Administrator | Kind::Standard => (Apps::Everything, Web::Everything),
            Kind::Teen | Kind::Child => (Apps::Ask, Web::Filtered),
            Kind::YoungChild => (Apps::Chosen, Web::Chosen),
        };
        let (minutes, bedtime) = match kind {
            Kind::YoungChild => ([Some(60), Some(90)], Some((19 * 60, 7 * 60))),
            Kind::Child => ([Some(120), Some(180)], Some((21 * 60, 7 * 60))),
            _ => ([None; 2], None),
        };
        let terminal = kind >= Kind::Teen;
        Rules { apps, web, allowed: Vec::new(), blocked: Vec::new(), hidden_apps: Vec::new(), approved: Vec::new(), terminal, minutes, bedtime }
    }

    /// What is decided without the list of bad websites: Some(yes or no), or None if that list has to be asked.
    pub fn opens(&self, website: &str) -> Option<bool> {
        let Some(website) = website_of(website) else { return Some(false) };
        // The longer name is the more exact wish: games.example.org can be blocked while example.org is allowed.
        let longest = |list: &[String]| list.iter().filter(|known| is_below(&website, known)).map(String::len).max();
        match (longest(&self.allowed), longest(&self.blocked), self.web) {
            (allowed, Some(blocked), _) if allowed.is_none_or(|allowed| blocked >= allowed) => Some(false),
            (Some(_), ..) => Some(true),
            (None, _, Web::Chosen) => Some(false),
            (None, _, Web::Everything) => Some(true),
            (None, _, Web::Filtered) => None,
        }
    }

    /// Whether the app with this launcher may be used
    pub fn allows(&self, app: &str) -> bool {
        let has = |list: &[String]| list.iter().any(|known| known.eq_ignore_ascii_case(app));
        !has(&self.hidden_apps) && (self.terminal || !TERMINALS.contains(&app)) && (self.apps != Apps::Chosen || has(&self.approved))
    }

    pub fn limits_apps(&self) -> bool {
        self.apps != Apps::Everything || !self.terminal || !self.hidden_apps.is_empty()
    }

    pub fn limits_time(&self) -> bool {
        self.minutes != [None; 2] || self.bedtime.is_some()
    }

    /// Changes what is given as words: `apps=chosen approved=a,b hidden=c weekday=60 weekend=none bedtime=19:00-07:00 terminal=no`.
    /// Nothing is changed if one of them is wrong. An error is a sentence for the user.
    pub fn change(&mut self, words: &[&str]) -> Result<(), String> {
        let list = |text: &str| -> Option<Vec<String>> {
            let is_id = |id: &&str| id.len() <= 200 && id.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c));
            let ids: Vec<&str> = text.split(',').filter(|id| !id.is_empty()).collect();
            ids.iter().all(is_id).then(|| ids.iter().map(|id| id.to_lowercase()).collect())
        };
        let minutes = |text: &str| if text == "none" { Some(None) } else { text.parse().ok().filter(|minutes| *minutes <= DAY).map(Some) };
        let time = |text: &str| {
            let (hour, minute) = text.split_once(':')?;
            let (hour, minute): (Clock, Clock) = (hour.parse().ok()?, minute.parse().ok()?);
            (hour < 24 && minute < 60).then_some(hour * 60 + minute)
        };
        let bedtime = |text: &str| match text.split_once('-') {
            _ if text == "none" => Some(None),
            Some((from, to)) => Some(Some((time(from)?, time(to)?))).filter(|times| times.is_none_or(|(from, to)| from != to)),
            None => None,
        };
        let mut new = self.clone();
        for word in words {
            let wrong = || format!("This is no limit: {word}");
            let (key, value) = word.split_once('=').ok_or_else(wrong)?;
            match key {
                "apps" => new.apps = match value {
                    "everything" => Apps::Everything,
                    "ask" => Apps::Ask,
                    "chosen" => Apps::Chosen,
                    _ => return Err(wrong()),
                },
                "approved" => new.approved = list(value).ok_or_else(wrong)?,
                "hidden" => new.hidden_apps = list(value).ok_or_else(wrong)?,
                "weekday" => new.minutes[0] = minutes(value).ok_or_else(wrong)?,
                "weekend" => new.minutes[1] = minutes(value).ok_or_else(wrong)?,
                "bedtime" => new.bedtime = bedtime(value).ok_or_else(wrong)?,
                "terminal" => new.terminal = match value {
                    "yes" => true,
                    "no" => false,
                    _ => return Err(wrong()),
                },
                _ => return Err(wrong()),
            }
        }
        *self = new;
        Ok(())
    }

    /// What every program may know: the shell shows only what may be used. Not which websites were chosen for somebody.
    fn public(&self) -> Json {
        Rules { allowed: Vec::new(), blocked: Vec::new(), ..self.clone() }.save()
    }

    pub fn is_bedtime(&self, now: Clock) -> bool {
        match self.bedtime {
            Some((from, to)) if from <= to => (from..to).contains(&now),
            Some((from, to)) => now >= from || now < to,
            None => false,
        }
    }

    /// For how many minutes more it can be used, None for no end. `more` is what an administrator gave on top today, which
    /// counts for the limit and not for bedtime.
    pub fn minutes_left(&self, used: u32, more: u32, now: Clock, weekend: bool) -> Option<u32> {
        if self.is_bedtime(now) {
            return Some(0);
        }
        let limit = self.minutes[usize::from(weekend)].map(|limit| (limit + more).saturating_sub(used));
        let to_bed = self.bedtime.filter(|(from, to)| from != to).map(|(from, _)| (from + DAY - now) % DAY);
        limit.into_iter().chain(to_bed).min()
    }

    fn save(&self) -> Json {
        let list = |list: &[String]| Json::List(list.iter().map(|word| word.as_str().into()).collect());
        let apps = match self.apps {
            Apps::Everything => "everything",
            Apps::Ask => "ask",
            Apps::Chosen => "chosen",
        };
        let web = match self.web {
            Web::Everything => "everything",
            Web::Filtered => "filtered",
            Web::Chosen => "chosen",
        };
        // Words, as a missing number could be a mistake, and that must not become "no limit".
        let minutes = |minutes: Option<u32>| minutes.map_or("none".to_string(), |minutes| minutes.to_string());
        let bedtime = self.bedtime.map_or("none".to_string(), |(from, to)| format!("{from}-{to}"));
        object([
            ("apps", apps.into()),
            ("web", web.into()),
            ("allowed", list(&self.allowed)),
            ("blocked", list(&self.blocked)),
            ("hidden_apps", list(&self.hidden_apps)),
            ("approved", list(&self.approved)),
            ("terminal", if self.terminal { "yes" } else { "no" }.into()),
            ("weekday", minutes(self.minutes[0]).as_str().into()),
            ("weekend", minutes(self.minutes[1]).as_str().into()),
            ("bedtime", bedtime.as_str().into()),
        ])
    }

    /// What is missing or cannot be read is as usual for this kind of account, which is never more than was meant.
    fn read(saved: &Json, kind: Kind) -> Rules {
        let usual = Rules::usual(kind);
        let list = |key: &str| match saved.get(key) {
            Some(Json::List(words)) => words.iter().filter_map(|word| if let Json::Text(word) = word { Some(word.clone()) } else { None }).collect(),
            _ => Vec::new(),
        };
        let minutes = |key: &str, usual: Option<u32>| match saved.text(key) {
            "none" => None,
            number => number.parse().ok().filter(|minutes| *minutes <= DAY).or(usual),
        };
        let times = |text: &str| {
            let (from, to) = text.split_once('-')?;
            let time = |text: &str| text.parse().ok().filter(|time| *time < DAY);
            Some((time(from)?, time(to)?))
        };
        Rules {
            apps: match saved.text("apps") {
                "everything" => Apps::Everything,
                "ask" => Apps::Ask,
                "chosen" => Apps::Chosen,
                _ => usual.apps,
            },
            web: match saved.text("web") {
                "everything" => Web::Everything,
                "filtered" => Web::Filtered,
                "chosen" => Web::Chosen,
                _ => usual.web,
            },
            allowed: list("allowed"),
            blocked: list("blocked"),
            hidden_apps: list("hidden_apps"),
            approved: list("approved"),
            terminal: match saved.text("terminal") {
                "yes" => true,
                "no" => false,
                _ => usual.terminal,
            },
            minutes: [minutes("weekday", usual.minutes[0]), minutes("weekend", usual.minutes[1])],
            bedtime: if saved.text("bedtime") == "none" { None } else { times(saved.text("bedtime")).or(usual.bedtime) },
        }
    }
}

/// The plain name of a website, from what somebody typed or a program asked for. None if it is none.
pub fn website_of(text: &str) -> Option<String> {
    let text = text.trim().to_lowercase();
    let text = text.split_once("://").map_or(&*text, |(_, rest)| rest);
    let name = text.split(['/', '?', '#']).next()?;
    let name = name.rsplit('@').next()?.split(':').next()?.trim_end_matches('.');
    let name = name.strip_prefix("www.").unwrap_or(name);
    let is_part = |part: &str| {
        (1..=63).contains(&part.len()) && !part.starts_with('-') && !part.ends_with('-') && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    (name.len() <= 253 && name.contains('.') && name.split('.').all(is_part)).then(|| name.to_string())
}

/// Whether a website is this one or belongs to it: "en.wikipedia.org" and "wikipedia.org", but not "notwikipedia.org"
fn is_below(website: &str, known: &str) -> bool {
    website.strip_suffix(known).is_some_and(|front| front.is_empty() || front.ends_with('.'))
}

#[derive(Clone, PartialEq, Debug)]
pub struct Account {
    /// The user of Linux
    pub uid: u32,
    pub user: String,
    /// What is shown
    pub name: String,
    /// One of `PICTURES`, or nothing
    pub picture: String,
    pub kind: Kind,
    pub born: Option<Date>,
    pub rules: Rules,
    /// Goes up with every change, so that the newest one counts when two computers changed it.
    pub version: u32,
}

impl Account {
    /// The kind for the age that somebody has now, if it is time to ask an administrator about it
    pub fn grew_into(&self, today: Date) -> Option<Kind> {
        let kind = Kind::of_age(self.born?.age(today));
        (self.kind.is_minor() && kind > self.kind).then_some(kind)
    }
}

/// A name for a new user of Linux: "Anna Maria" is anna-maria, or anna-maria2 if there is one.
pub fn user_name(name: &str, is_taken: impl Fn(&str) -> bool) -> String {
    let plain = |c: char| match c {
        'ä' | 'à' | 'á' | 'â' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ö' | 'ó' | 'ò' | 'ô' | 'õ' | 'ø' => 'o',
        'ü' | 'ú' | 'ù' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        c if c.is_ascii_alphanumeric() => c,
        _ => '-',
    };
    let small: String = name.to_lowercase().chars().map(plain).collect();
    let words: Vec<&str> = small.split('-').filter(|word| !word.is_empty()).collect();
    let mut base: String = words.join("-").chars().take(24).collect();
    base = base.trim_end_matches('-').to_string();
    if !base.starts_with(|c: char| c.is_ascii_lowercase()) {
        base = format!("user{}{base}", if base.is_empty() { "" } else { "-" });
    }
    (1..).map(|number| if number == 1 { base.clone() } else { format!("{base}{number}") }).find(|name| !is_taken(name)).unwrap_or(base)
}

/// What somebody entered for a new account
#[derive(Clone, PartialEq, Debug)]
pub struct New {
    pub name: String,
    pub picture: String,
    pub kind: Kind,
    pub born: Option<Date>,
}

impl New {
    /// Checks it. An error is a sentence for the user.
    pub fn read(name: &str, picture: &str, kind: &str, born: &str, today: Date) -> Result<New, String> {
        let name = shown_name(name).ok_or("A name has 1 to 32 letters.")?;
        let picture = self::picture(picture).ok_or("Choose a picture.")?.into();
        let kind = Kind::read(kind).ok_or("There is no such kind of account.")?;
        if !kind.is_minor() {
            return Ok(New { name, picture, kind, born: None });
        }
        // The rules for a child follow from the age.
        let born = Date::read(born).filter(|born| *born <= today).ok_or("Enter the date of birth as year-month-day, such as 2018-05-31.")?;
        match Kind::of_age(born.age(today)) {
            kind if kind.is_minor() => Ok(New { name, picture, kind, born: Some(born) }),
            _ => Err("Who is 18 or older gets a standard account.".into()),
        }
    }
}

/// The account that is there from the start: the system, its updates and its settings belong to it.
pub const FIRST: u32 = 1000;

/// All accounts of this device
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Accounts(pub Vec<Account>);

impl Accounts {
    pub fn file() -> PathBuf {
        "/var/lib/ashlar/accounts".into()
    }

    /// None if the file is damaged. Without one it is a device from before there were accounts, with one administrator.
    pub fn load(file: &Path) -> Option<Accounts> {
        let text = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(Accounts::first()),
            Err(_) => return None,
        };
        let Some(Json::List(list)) = Json::parse(&text) else { return None };
        let accounts = list.iter().map(|saved| {
            let kind = Kind::read(saved.text("kind"))?;
            Some(Account {
                uid: saved.number("uid").filter(|uid| (1000.0..60000.0).contains(uid) && uid.fract() == 0.0)? as u32,
                user: Some(saved.text("user")).filter(|user| !user.is_empty())?.to_string(),
                name: saved.text("name").to_string(),
                picture: saved.text("picture").to_string(),
                kind,
                born: Date::read(saved.text("born")),
                rules: Rules::read(saved.get("rules").unwrap_or(&Json::Null), kind),
                version: saved.number("version").unwrap_or(0.0) as u32,
            })
        });
        let accounts = Accounts(accounts.collect::<Option<_>>()?);
        accounts.is_sound().then_some(accounts)
    }

    /// The list as root has it. With a damaged one only the first account is there, or nobody could repair it.
    pub fn of_this_device() -> Accounts {
        Accounts::load(&Accounts::file()).unwrap_or_else(Accounts::first)
    }

    fn first() -> Accounts {
        let kind = Kind::Administrator;
        Accounts(vec![Account { uid: FIRST, user: "ashlar".into(), name: "ashlar".into(), picture: String::new(), kind, born: None, rules: Rules::usual(kind), version: 0 }])
    }

    /// Somebody has to be the administrator, and nobody can be there twice.
    fn is_sound(&self) -> bool {
        let is_double = |at: usize, account: &Account| self.0[..at].iter().any(|other| other.uid == account.uid || other.user == account.user);
        self.0.iter().any(|account| account.kind == Kind::Administrator) && !self.0.iter().enumerate().any(|(at, account)| is_double(at, account))
    }

    /// An error is a sentence for the user.
    pub fn save(&self, file: &Path) -> Result<(), String> {
        if !self.is_sound() {
            return Err("There has to be an administrator.".into());
        }
        let account = |account: &Account| {
            object([
                ("uid", f64::from(account.uid).into()),
                ("user", account.user.as_str().into()),
                ("name", account.name.as_str().into()),
                ("picture", account.picture.as_str().into()),
                ("kind", account.kind.word().into()),
                ("born", account.born.map(Date::text).unwrap_or_default().as_str().into()),
                ("version", f64::from(account.version).into()),
                ("rules", account.rules.save()),
            ])
        };
        write_whole(file, &Json::List(self.0.iter().map(account).collect()).to_string()).map_err(|error| format!("It could not be saved: {error}"))
    }

    /// Writes down what everybody may see: a screen with names needs no birthdays.
    pub fn show_people(&self, file: &Path) -> std::io::Result<()> {
        let person = |account: &Account| {
            object([("uid", f64::from(account.uid).into()), ("name", account.name.as_str().into()), ("picture", account.picture.as_str().into()), ("kind", account.kind.word().into()), ("limits", account.rules.public())])
        };
        write_whole(file, &Json::List(self.0.iter().map(person).collect()).to_string())?;
        fs::set_permissions(file, fs::Permissions::from_mode(0o644))
    }

    /// Gives an account another name or picture. An error is a sentence for the user.
    pub fn change(&mut self, user: &str, name: Option<&str>, picture: Option<&str>) -> Result<(), String> {
        let account = self.0.iter_mut().find(|account| account.user == user).ok_or("There is no such account.")?;
        if let Some(name) = name {
            account.name = shown_name(name).ok_or("A name has 1 to 32 letters.")?;
        }
        if let Some(picture) = picture {
            account.picture = self::picture(picture).ok_or("There is no such picture.")?.into();
        }
        account.version += 1;
        Ok(())
    }

    /// Gives an account other limits. An administrator has none, or nobody could take them away again.
    pub fn limit(&mut self, user: &str, words: &[&str]) -> Result<(), String> {
        let account = self.0.iter_mut().find(|account| account.user == user).ok_or("There is no such account.")?;
        if account.kind == Kind::Administrator {
            return Err("An administrator has no limits.".into());
        }
        account.rules.change(words)?;
        account.version += 1;
        Ok(())
    }

    /// Adds an account for this user of Linux. An error is a sentence for the user.
    pub fn add(&mut self, new: New, user: &str, uid: u32) -> Result<(), String> {
        let (kind, rules) = (new.kind, Rules::usual(new.kind));
        self.0.push(Account { uid, user: user.into(), name: new.name, picture: new.picture, kind, born: new.born, rules, version: 1 });
        if self.is_sound() { Ok(()) } else { Err("There is such an account already.".into()) }
    }

    /// Takes an account off the list. The first one stays, as the system itself belongs to it.
    pub fn remove(&mut self, user: &str) -> Result<Account, String> {
        let at = self.0.iter().position(|account| account.user == user).ok_or("There is no such account.")?;
        if self.0[at].uid == FIRST {
            return Err("The first account cannot be deleted.".into());
        }
        Ok(self.0.remove(at))
    }

    pub fn is_administrator(&self, uid: u32) -> bool {
        self.of(uid).is_some_and(|account| account.kind == Kind::Administrator)
    }

    pub fn of(&self, uid: u32) -> Option<&Account> {
        self.0.iter().find(|account| account.uid == uid)
    }
}

/// The pictures to choose from, in `/usr/share/ashlar/people`: photos and studio pieces
pub const PICTURES: [(&str, &str); 16] = [
    ("mountain", "Mountain"), ("nebula", "Nebula"), ("wave", "Wave"), ("city", "City"), ("saturn", "Saturn"), ("hills", "Hills"), ("tree", "Tree"), ("moon", "Moon"),
    ("spheres", "Spheres"), ("stones", "Stones"), ("knot", "Knot"), ("orb", "Glass"), ("dunes", "Dunes"), ("aurora", "Northern lights"), ("marble", "Marble"), ("vinyl", "Record"),
];

/// Drawn animals, for children
pub const ANIMALS: [(&str, &str); 8] =
    [("fox", "Fox"), ("cat", "Cat"), ("panda", "Panda"), ("owl", "Owl"), ("penguin", "Penguin"), ("whale", "Whale"), ("frog", "Frog"), ("bear", "Bear")];

/// What was there before, and what somebody who chose it has now
const OLDER: [(&str, &str); 6] = [("sunrise", "dunes"), ("flower", "tree"), ("rocket", "saturn"), ("gem", "orb"), ("music", "vinyl"), ("game", "spheres")];

/// The name of a picture that there is
fn picture(id: &str) -> Option<&'static str> {
    let id = OLDER.iter().find(|(old, _)| *old == id).map_or(id, |(_, new)| new);
    PICTURES.iter().chain(&ANIMALS).find(|(known, _)| *known == id).map(|(known, _)| *known)
}

pub fn picture_file(id: &str) -> Option<PathBuf> {
    let id = picture(id)?;
    let end = if ANIMALS.iter().any(|(animal, _)| *animal == id) { "svg" } else { "png" };
    Some(Path::new("/usr/share/ashlar/people").join(format!("{id}.{end}")))
}

/// A name as it is shown, or None if it cannot be one
fn shown_name(text: &str) -> Option<String> {
    let name = text.split_whitespace().collect::<Vec<_>>().join(" ");
    // Some signs turn the text around or cannot be seen, and could make one account look like another.
    let is_hidden = |letter: char| letter.is_control() || matches!(letter, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    ((1..=32).contains(&name.chars().count()) && !name.chars().any(is_hidden)).then_some(name)
}

/// What every program may know about whoever uses it
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub uid: u32,
    pub name: String,
    pub kind: Kind,
    pub picture: Option<PathBuf>,
    /// Without the websites
    pub rules: Rules,
}

impl Person {
    pub const FILE: &str = "/var/lib/ashlar/people";

    /// The one whose program this is
    pub fn me() -> Person {
        Person::read(Path::new(Person::FILE), my_uid())
    }

    /// Everybody with an account, whoever is using the device first
    pub fn all() -> Vec<Person> {
        let (me, file) = (Person::me(), Path::new(Person::FILE));
        let others = Person::saved(file).list().iter().filter_map(|person| person.number("uid")).map(|uid| uid as u32).filter(|uid| *uid != me.uid).collect::<Vec<_>>();
        [me].into_iter().chain(others.into_iter().map(|uid| Person::read(file, uid))).collect()
    }

    fn saved(file: &Path) -> Json {
        fs::read_to_string(file).ok().and_then(|text| Json::parse(&text)).unwrap_or(Json::Null)
    }

    fn read(file: &Path, uid: u32) -> Person {
        let people = Person::saved(file);
        let saved = people.list().iter().find(|person| person.number("uid") == Some(f64::from(uid)));
        let name = saved.and_then(|person| shown_name(person.text("name"))).unwrap_or_else(|| "ashlar".into());
        // Before there were accounts, everybody was the administrator.
        let usual = if uid == FIRST { Kind::Administrator } else { Kind::Standard };
        let kind = saved.and_then(|person| Kind::read(person.text("kind"))).unwrap_or(usual);
        let rules = match kind {
            Kind::Administrator => Rules::usual(kind),
            _ => Rules::read(saved.and_then(|person| person.get("limits")).unwrap_or(&Json::Null), kind),
        };
        Person { uid, name, kind, picture: saved.and_then(|person| picture_file(person.text("picture"))), rules }
    }
}

/// The user of Linux that this program runs for
pub fn my_uid() -> u32 {
    fs::metadata("/proc/self").map_or(FIRST, |about| about.uid())
}

/// The name of a user of Linux
pub fn user_of(uid: u32) -> Option<String> {
    users(&fs::read_to_string("/etc/passwd").ok()?).find(|(_, id)| *id == uid).map(|(name, _)| name.into())
}

pub fn uid_of(user: &str) -> Option<u32> {
    users(&fs::read_to_string("/etc/passwd").ok()?).find(|(name, _)| *name == user).map(|(_, id)| id)
}

fn users(passwd: &str) -> impl Iterator<Item = (&str, u32)> {
    passwd.lines().filter_map(|line| {
        let mut parts = line.split(':');
        Some((parts.next()?, parts.nth(1)?.parse().ok()?))
    })
}

/// Where the face of a user is, once there is one (`faceunlock enroll`)
pub fn face_file(uid: u32) -> PathBuf {
    Path::new(crate::face::FACES).join(format!("{}.npy", user_of(uid).unwrap_or_else(|| "nobody".into())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::Workplace;

    fn date(text: &str) -> Date {
        Date::read(text).unwrap()
    }

    #[test]
    fn age_decides_the_kind() {
        assert_eq!(date("2018-05-09").age(date("2027-05-08")), 8);
        assert_eq!(date("2018-05-09").age(date("2027-05-09")), 9);
        assert_eq!(date("2020-02-29").age(date("2027-02-28")), 6);
        assert_eq!(date("2027-02-01").age(date("2027-01-01")), 0);
        assert_eq!([7, 8, 12, 13, 17, 18].map(Kind::of_age), [Kind::YoungChild, Kind::Child, Kind::Child, Kind::Teen, Kind::Teen, Kind::Standard]);
        for wrong in ["2023-02-29", "2023-13-01", "2023-00-01", "2023-1-1", "+023-01-01", "1899-01-01", "", "2023-01-01-"] {
            assert_eq!(Date::read(wrong), None, "{wrong}");
        }
        let mut account = Accounts::first().0.remove(0);
        account.born = Some(date("2010-01-01"));
        assert_eq!(account.grew_into(date("2027-01-01")), None); // an administrator stays one
        account.kind = Kind::Child;
        assert_eq!(account.grew_into(date("2027-01-01")), Some(Kind::Teen));
    }

    #[test]
    fn websites() {
        assert_eq!(website_of(" https://WWW.Example.org:80/a?b "), Some("example.org".into()));
        assert_eq!(website_of(&format!("https://example.org{}bad.com/", '@')), Some("bad.com".into()));
        for wrong in ["", "localhost", "a..b", "-a.org", "a b.org", "https://"] {
            assert_eq!(website_of(wrong), None, "{wrong}");
        }
        let mut rules = Rules::usual(Kind::YoungChild);
        rules.allowed = vec!["wikipedia.org".into()];
        rules.blocked = vec!["games.wikipedia.org".into()];
        assert_eq!(rules.opens("en.wikipedia.org"), Some(true));
        assert_eq!(rules.opens("notwikipedia.org"), Some(false));
        assert_eq!(rules.opens("a.games.wikipedia.org"), Some(false));
        rules.web = Web::Filtered;
        assert_eq!(rules.opens("example.org"), None);
        rules.allowed.push("games.wikipedia.org".into());
        assert_eq!(rules.opens("games.wikipedia.org"), Some(false), "what is on both lists stays closed");
        assert_eq!(Rules::usual(Kind::Standard).opens("example.org"), Some(true));
    }

    #[test]
    fn time() {
        let rules = Rules::usual(Kind::Child); // 2 hours, 3 on the weekend, in bed from 21:00 to 7:00
        assert_eq!(rules.minutes_left(30, 0, 12 * 60, false), Some(90));
        assert_eq!(rules.minutes_left(30, 0, 12 * 60, true), Some(150));
        assert_eq!(rules.minutes_left(200, 0, 12 * 60, true), Some(0));
        assert_eq!(rules.minutes_left(200, 30, 12 * 60, false), Some(0));
        assert_eq!(rules.minutes_left(120, 30, 12 * 60, false), Some(30));
        assert_eq!(rules.minutes_left(0, 0, 20 * 60 + 50, false), Some(10));
        for night in [21 * 60, 23 * 60 + 59, 0, 6 * 60 + 59] {
            assert_eq!(rules.minutes_left(0, 500, night, false), Some(0), "{night}");
        }
        assert_eq!(rules.minutes_left(0, 0, 7 * 60, false), Some(120));
        assert_eq!(Rules::usual(Kind::Standard).minutes_left(900, 0, 0, false), None);
    }

    #[test]
    fn are_kept_as_they_were() {
        let work = Workplace::new(&std::env::temp_dir()).unwrap();
        let file = work.0.join("accounts");
        let mut all = Accounts::load(&file).unwrap(); // from before there were accounts
        assert_eq!((all.0.len(), all.0[0].uid, all.0[0].kind), (1, 1000, Kind::Administrator));
        for (number, kind) in [Kind::Standard, Kind::Teen, Kind::Child, Kind::YoungChild].into_iter().enumerate() {
            let mut rules = Rules::usual(kind);
            rules.allowed = vec!["example.org".into()];
            rules.minutes[0] = None;
            rules.bedtime = None;
            let born = Some(date("2015-01-31"));
            all.0.push(Account { uid: 1001 + number as u32, user: format!("u{number}"), name: "Zoë \"Z\"".into(), picture: "owl".into(), kind, born, rules, version: 3 });
        }
        all.save(&file).unwrap();
        assert_eq!(Accounts::load(&file).unwrap(), all);

        let without = Accounts(all.0[1..].to_vec());
        assert!(without.save(&file).is_err());
        assert_eq!(Accounts::load(&file).unwrap(), all, "nothing was changed");
        for broken in ["", "[", "[]", "{}", r#"[{"uid":0,"user":"root","kind":"administrator"}]"#, r#"[{"uid":1000,"user":"a","kind":"king"}]"#] {
            fs::write(&file, broken).unwrap();
            assert_eq!(Accounts::load(&file), None, "{broken}");
        }
    }

    #[test]
    fn limits_are_changed_as_a_whole() {
        let mut all = Accounts::first();
        all.add(New::read("Mia", "moon", "child", "2022-03-04", date("2027-01-01")).unwrap(), "mia", 1001).unwrap();
        assert!(all.limit("ashlar", &["weekday=1"]).is_err(), "an administrator has none");
        for wrong in ["apps=all", "approved=a b", "approved=../x", "weekday=-1", "weekday=2000", "weekday=", "bedtime=19:00", "bedtime=24:00-07:00", "bedtime=7:00-7:00", "terminal=1", "x=1", "x"] {
            let before = all.clone();
            assert!(all.limit("mia", &["weekend=5", wrong]).is_err(), "{wrong}");
            assert_eq!(all, before, "{wrong}");
        }
        let rules = |all: &Accounts| all.of(1001).unwrap().rules.clone();
        assert!(!rules(&all).allows("ashlar-calculator"), "nothing at first");
        all.limit("mia", &["approved=ashlar-calculator,io.github.X,ashlar-terminal", "weekday=45", "weekend=none", "bedtime=20:30-06:15"]).unwrap();
        let now = rules(&all);
        assert_eq!((now.minutes, now.bedtime), ([Some(45), None], Some((20 * 60 + 30, 6 * 60 + 15))));
        assert_eq!(["ashlar-calculator", "io.github.X", "ashlar-terminal", "steam"].map(|app| now.allows(app)), [true, true, false, false]);
        all.limit("mia", &["apps=ask", "approved=", "hidden=steam"]).unwrap();
        assert_eq!(["ashlar-calculator", "ashlar-terminal", "steam"].map(|app| rules(&all).allows(app)), [true, false, false]);

        let work = Workplace::new(&std::env::temp_dir()).unwrap();
        let people = work.0.join("people");
        all.0[1].rules.blocked = vec!["private.example.org".into()];
        all.show_people(&people).unwrap();
        assert_eq!(Person::read(&people, 1001).rules, rules(&all.clone()).clone_without_websites());
        assert!(!fs::read_to_string(&people).unwrap().contains("private"));
    }

    impl Rules {
        fn clone_without_websites(mut self) -> Rules {
            self.blocked.clear();
            self
        }
    }

    #[test]
    fn damaged_rules_never_allow_more() {
        let broken = Json::parse(r#"{"apps":"all","web":7,"terminal":1,"weekday":"-5","weekend":"99999","bedtime":"1260-"}"#).unwrap();
        assert_eq!(Rules::read(&broken, Kind::Child), Rules::usual(Kind::Child));
        assert_eq!(Rules::read(&Json::Null, Kind::YoungChild), Rules::usual(Kind::YoungChild));
    }

    #[test]
    fn names_and_pictures() {
        let work = Workplace::new(&std::env::temp_dir()).unwrap();
        let (file, people) = (work.0.join("accounts"), work.0.join("people"));
        assert_eq!(Person::read(&people, 1000), Person { uid: 1000, name: "ashlar".into(), kind: Kind::Administrator, picture: None, rules: Rules::usual(Kind::Administrator) });
        let mut accounts = Accounts::load(&file).unwrap();
        accounts.change("ashlar", Some("  Anna   Maria "), None).unwrap();
        accounts.change("ashlar", None, Some("fox")).unwrap();
        for (user, name, picture) in [("bob", Some("Bob"), None), ("ashlar", Some(" "), None), ("ashlar", Some("a\u{202e}b"), None), ("ashlar", None, Some("../fox"))] {
            assert!(accounts.change(user, name, picture).is_err());
        }
        accounts.save(&file).unwrap();
        assert_eq!(Accounts::load(&file).unwrap(), accounts);
        accounts.show_people(&people).unwrap();
        assert_eq!(Person::read(&people, 1000), Person { uid: 1000, name: "Anna Maria".into(), kind: Kind::Administrator, picture: picture_file("fox"), rules: Rules::usual(Kind::Administrator) });
        assert_eq!(Person::read(&people, 1001).name, "ashlar");
        let mode = |file: &Path| fs::metadata(file).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&file), mode(&people)), (0o600, 0o644));
        assert!(!fs::read_to_string(&people).unwrap().contains("born"));
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../share/ashlar/people");
        assert!(PICTURES.iter().chain(&ANIMALS).all(|(id, _)| shipped.join(picture_file(id).unwrap().file_name().unwrap()).is_file()));
        assert!(OLDER.iter().all(|(old, _)| picture_file(old).is_some()), "nobody loses their picture");
    }

    #[test]
    fn come_and_go() {
        let today = date("2027-01-01");
        let new = |name, kind, born| New::read(name, "moon", kind, born, today);
        let mia = new(" Mia ", "child", "2022-03-04").unwrap();
        assert_eq!((mia.name.as_str(), mia.kind), ("Mia", Kind::YoungChild), "the age decides, not what was sent");
        for (name, kind, born) in [("", "standard", ""), ("Mia", "king", ""), ("Mia", "child", ""), ("Mia", "child", "2028-01-01"), ("Mia", "teen", "1990-01-01")] {
            assert!(new(name, kind, born).is_err(), "{name} {kind} {born}");
        }
        let mut all = Accounts::first();
        all.add(mia.clone(), "mia", 1001).unwrap();
        assert!(all.is_administrator(1000) && !all.is_administrator(1001) && !all.is_administrator(1002));
        assert_eq!(all.of(1001).unwrap().rules, Rules::usual(Kind::YoungChild));
        assert!(all.clone().add(mia.clone(), "mia", 1002).is_err() && all.clone().add(mia, "mia2", 1001).is_err());
        assert!(all.remove("ashlar").is_err() && all.remove("bob").is_err());
        assert_eq!(all.remove("mia").unwrap().uid, 1001);
        assert_eq!(all, Accounts::first());
    }

    #[test]
    fn users_of_linux() {
        let found: Vec<_> = users("root:x:0:0::/root:/bin/sh\nmia:x:1001:1001:Mia:/home/mia:/bin/bash\nbroken\n").collect();
        assert_eq!(found, [("root", 0), ("mia", 1001)]);
    }

    #[test]
    fn names_of_users() {
        let taken = |name: &str| ["root", "anna", "anna2"].contains(&name);
        for (name, user) in [("Anna", "anna3"), ("Anna Maria", "anna-maria"), ("Zoë", "zoe"), ("7up", "user-7up"), ("李", "user"), ("Root", "root2"), ("../x; rm", "x-rm")] {
            assert_eq!(user_name(name, taken), user);
        }
    }
}
