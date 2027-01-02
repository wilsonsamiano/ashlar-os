//! What search finds: apps, AI assistants, pages of Settings, files, apps in the App Store and websites. It also calculates
//! and runs commands.

use crate::accounts::Person;
use crate::ai_apps::command_of;
use crate::apps::{self, App, Icons};
use crate::calculator::calculate;
use crate::json::Json;
use crate::store::{self, Installed};
use crate::terminal;
use crate::{files, guard, home, quote_word};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub title: String,
    pub about: String,
    /// A file, or a name in the icon theme
    pub icon: String,
    /// What kind of thing it is, in a word
    pub kind: &'static str,
    pub command: String,
    /// For a file: shows it in its folder
    pub place: Option<String>,
}

const MOST_HITS: usize = 22;
const MOST_FAVORITES: usize = 10;
const MOST_APPS: usize = 6;
const MOST_FILES: usize = 6;
const MOST_IN_STORE: usize = 4;
/// Of all files in the home folder. Those near its top come first.
const MOST_KNOWN_FILES: usize = 30_000;
const FILES: &str = "/usr/local/bin/ashlar-files";
/// In the file manager that was chosen
const SHOW: &str = "/usr/local/bin/ashlar-stand-in show";
const STORE_ICON: &str = "/usr/share/ashlar/icons/app-store.svg";

const SETTINGS_ICON: &str = "/usr/share/ashlar/icons/app-settings.svg";
const AIRBORNE_ICON: &str = "/usr/share/ashlar/icons/app-airborne.svg";
const FAVORITES: [&str; 6] = ["ashlar-brave", "ashlar-files", "ashlar-terminal", "ashlar-store", "ashlar-settings", "localsend"];
const WEB_ENDINGS: [&str; 10] = ["com", "org", "net", "io", "dev", "ai", "gg", "tv", "edu", "gov"];

/// Title, what is there, the page's option, and other words for it
const SETTINGS: [(&str, &str, &str, &str); 10] = [
    ("Appearance & Themes", "Day/Night mode, colors, wallpaper, Glass vs Tile mode", "look", "theme color dark light wallpaper background picture photo glass"),
    ("Cursor & Pointer", "Cursor styles, sizes, theme colors, ripples, trails and shake to locate", "cursor", "cursor pointer mouse size color ripple trail spark aurora animation shake locate"),
    ("Display & Brightness", "Screen brightness, Night Eye Protection, auto-rotate", "display", "brightness night light rotate portrait screen"),
    ("Sound & Studio Speakers", "Volume and tuned speakers", "audio", "volume audio speaker dsp sound mute"),
    ("Wi-Fi, Bluetooth & LocalSend", "Connect Wi-Fi, pair Bluetooth devices, LocalSend", "wifi", "wifi network internet bluetooth localsend"),
    ("Battery & Power", "Power Saver, Balanced, Performance profiles, battery health", "power", "battery power saver performance energy"),
    ("Security & PIN", "Face unlock, PIN, encryption, Secure Boot, administrator rights", "security", "face unlock pin lock password security encryption recovery key secure boot firewall administrator"),
    ("Backup", "Copy your files to your Umbrel, and bring them back", "backup", "backup restore umbrel copy sync cloud files lost deleted"),
    ("Apps, AI & Gaming", "App Store, default apps, AI CLI subscriptions, Portrait Game Mode", "apps", "default apps open with standard store games brightguard ember ai agents"),
    ("System, Updates & Timezone", "Update AshlarOS, show my changes, timezone, RAM", "system", "update system changes timezone clock ram"),
];

const AGY_ADMIN: &str = "agy-admin";

/// Program, title, what it does, and other words for it
const ASSISTANTS: [(&str, &str, &str, &str); 5] = [
    ("agy", "Antigravity CLI (agy)", "Launch interactive Antigravity AI coding session in Terminal", "ai agent antigravity agy gemini code cli"),
    (AGY_ADMIN, "Antigravity as administrator", "Asks for your PIN once. Then it works without questions until it ends", "ai agent antigravity agy admin administrator root sudo"),
    ("claude", "Claude Code CLI", "Launch interactive Claude Code session in Terminal", "ai agent claude anthropic code cli"),
    ("grok", "Grok CLI", "Launch interactive Grok CLI session in Terminal", "ai agent grok xai cli"),
    ("airborne", "Airborne Voice AI", "Talk hands-free to your on-device AI assistant", "voice ai assistant airborne talk mic"),
];

struct Assistant {
    program: &'static str,
    title: &'static str,
    about: &'static str,
    words: &'static str,
    installed: bool,
}

/// What takes longer to read, so that search opens at once: every file, and the apps of the App Store that are not here
#[derive(Default)]
pub struct More {
    files: Vec<PathBuf>,
    store: Vec<Json>,
}

impl More {
    /// Not for the thread that draws.
    pub fn load() -> More {
        let store = std::thread::spawn(|| {
            let installed = Installed::read();
            store::catalog().into_iter().filter(|item| !installed.has(item)).collect()
        });
        let files = files::everything_below(&home(""), MOST_KNOWN_FILES);
        More { files, store: store.join().unwrap_or_default() }
    }
}

/// Everything that can be found. Read once when search opens.
pub struct Search {
    apps: Vec<App>,
    icons: Icons,
    more: More,
    assistants: Vec<Assistant>,
    /// Not everything may be used by this account.
    limited: bool,
}

fn is_installed(program: &str) -> bool {
    let own = [".local/bin", ".antigravity/bin", ".grok/bin", ".opencode/bin", ".npm-global/bin"].map(home);
    let folders = own.into_iter().chain(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    let runs = |path: PathBuf| fs::metadata(path).is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0);
    folders.map(|folder| folder.join(program)).any(runs)
}

fn name(file: &Path) -> String {
    file.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// For the part of an address after the question mark
pub fn encode(text: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_.-~".contains(&byte);
    let encoded = text.bytes().map(|byte| match byte {
        b' ' => "+".to_string(),
        byte if plain(byte) => char::from(byte).to_string(),
        byte => format!("%{byte:02X}"),
    });
    encoded.collect()
}

/// The address, if this looks like one
fn address(typed: &str) -> Option<String> {
    let small = typed.to_lowercase();
    if ["http://", "https://"].iter().any(|start| small.starts_with(start)) {
        return Some(typed.to_string());
    }
    let host = small.split('/').next().unwrap_or("");
    let part = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let site = host.rsplit_once('.').is_some_and(|(name, end)| WEB_ENDINGS.contains(&end) && name.split('.').all(part));
    (site || small.starts_with("www.")).then(|| format!("https://{typed}"))
}

fn in_terminal(command: &str) -> String {
    format!("ashlar-terminal -e bash -lc {}", quote_word(command))
}

impl Search {
    pub fn load() -> Search {
        let mut apps = apps::installed_apps();
        // These have their own entry here.
        let own = |app: &App| ASSISTANTS.iter().any(|(program, ..)| app.is_ai_tool() && command_of(&app.id) == *program);
        apps.retain(|app| !own(app));
        let removed = apps::removed_apps();
        let assistants = ASSISTANTS.iter().filter(|(program, ..)| !removed.iter().any(|app| app == program));
        let assistants = assistants.filter(|(program, ..)| *program != AGY_ADMIN || is_installed("agy"));
        let assistants = assistants.map(|&(program, title, about, words)| {
            let installed = program == "airborne" || is_installed(program);
            Assistant { program, title, about, words, installed }
        });
        Search { icons: Icons::of_apps(&apps), more: More::default(), assistants: assistants.collect(), apps, limited: Person::me().rules.limits_apps() }
    }

    pub fn learn(&mut self, more: More) {
        self.more = more;
    }

    /// The files with all of these words in their name. Those that begin with them come first.
    fn files(&self, wanted: &str) -> Vec<Hit> {
        let words: Vec<&str> = wanted.split_whitespace().collect();
        let small = |file: &PathBuf| name(file).to_lowercase();
        let mut found: Vec<&PathBuf> = self.more.files.iter().filter(|file| words.iter().all(|word| small(file).contains(word))).collect();
        found.sort_by_key(|file| !small(file).starts_with(wanted));
        let more = found.len() > MOST_FILES;
        found.truncate(MOST_FILES);
        let hit = |file: &PathBuf| {
            let path = quote_word(&file.to_string_lossy());
            let folder = file.is_dir();
            let short = file.strip_prefix(home("")).map(|path| format!("~/{}", path.display()));
            Hit {
                title: name(file),
                about: short.unwrap_or_else(|_| file.display().to_string()),
                icon: if folder { "folder" } else { "text-x-generic" }.into(),
                kind: if folder { "Folder" } else { "File" },
                command: if folder { format!("gio open {path}") } else { format!("xdg-open {path}") },
                place: Some(format!("{SHOW} {path}")),
            }
        };
        let mut hits: Vec<Hit> = found.into_iter().map(hit).collect();
        if more {
            hits.push(Hit {
                title: "Show all files that were found".into(),
                about: format!("Search for “{wanted}” in Files"),
                icon: "/usr/share/ashlar/icons/app-files.svg".into(),
                kind: "Files",
                command: format!("{FILES} --search {}", quote_word(wanted)),
                place: None,
            });
        }
        hits
    }

    /// Apps that can be installed: those with this in their name, and then those that are about it
    fn in_store(&self, wanted: &str) -> impl Iterator<Item = Hit> {
        let rank = |item: &Json| {
            let name = item.text("name").to_lowercase();
            let about = || item.text("desc").to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|word| word == wanted);
            match () {
                _ if name.starts_with(wanted) => Some(0),
                _ if name.contains(wanted) => Some(1),
                _ if wanted.len() > 2 && about() => Some(2),
                _ => None,
            }
        };
        let mut found: Vec<(i32, &Json)> = self.more.store.iter().filter_map(|item| Some((rank(item)?, item))).collect();
        found.sort_by_key(|(rank, _)| *rank);
        found.into_iter().take(MOST_IN_STORE).map(|(_, item)| Hit {
            title: item.text("name").into(),
            about: item.text("desc").into(),
            icon: STORE_ICON.into(),
            kind: "Get",
            command: format!("/usr/local/bin/ashlar-store --show {}", quote_word(item.text("id"))),
            place: None,
        })
    }

    fn app(&self, app: &App) -> Hit {
        Hit {
            title: app.title.clone(),
            about: "Application".into(),
            icon: self.icons.of_app(app),
            kind: "App",
            command: app.command.clone(),
            place: None,
        }
    }

    fn assistant(assistant: &Assistant, kind: &'static str) -> Hit {
        let Assistant { program, title, about, installed, .. } = assistant;
        let voice = *program == "airborne";
        Hit {
            title: title.to_string(),
            about: if *installed { about.to_string() } else { format!("Install & sign in to {title}") },
            icon: if voice { AIRBORNE_ICON } else { terminal::ICON }.into(),
            kind,
            command: match installed {
                _ if voice => "/usr/local/bin/airborne-voice open".into(),
                true => in_terminal(&format!("{program}; exec bash")),
                false => in_terminal(&format!("ashlar-agents signin {program} || exec bash")),
            },
            place: None,
        }
    }

    /// Shown before anything is typed
    fn favorites(&self) -> Vec<Hit> {
        let assistants = self.assistants.iter().filter(|assistant| assistant.installed);
        let apps = FAVORITES.iter().filter_map(|id| self.apps.iter().find(|app| app.id == *id));
        assistants.map(|assistant| Search::assistant(assistant, "AI")).chain(apps.map(|app| self.app(app))).take(MOST_FAVORITES).collect()
    }

    /// Without what an administrator has not allowed
    fn only_open(&self, mut hits: Vec<Hit>) -> Vec<Hit> {
        if self.limited {
            hits.retain(|hit| match hit.kind {
                "Calc" => true,
                "File" | "Folder" => guard::opens(FILES),
                _ => guard::opens(&hit.command),
            });
        }
        hits
    }

    /// The best first
    pub fn find(&self, typed: &str) -> Vec<Hit> {
        let typed = typed.trim();
        if typed.is_empty() {
            return self.only_open(self.favorites());
        }
        let wanted = typed.to_lowercase();
        let mut hits = Vec::new();
        if let Some(command) = typed.strip_prefix('>').map(str::trim).filter(|command| !command.is_empty()) {
            let then_wait = "; echo; read -n 1 -s -r -p \"Press any key to close…\"";
            hits.push(Hit {
                title: format!("Run: {command}"),
                about: "Run this command in the terminal".into(),
                icon: terminal::ICON.into(),
                kind: "Terminal",
                command: in_terminal(&format!("{command}{then_wait}")),
                place: None,
            });
        }
        if let Some(result) = calculate(typed) {
            let copied = quote_word(&result);
            hits.push(Hit {
                title: format!("= {result}"),
                about: format!("Copy result ({typed}) to clipboard"),
                icon: "accessories-calculator".into(),
                kind: "Calc",
                command: format!("printf '%s' {copied} | wl-copy && notify-send -t 1500 'Copied' {copied}"),
                place: None,
            });
        }
        hits.extend(apps::matching(&self.apps, &wanted).into_iter().take(MOST_APPS).map(|app| self.app(app)));
        let assistants = self.assistants.iter().filter(|a| a.title.to_lowercase().contains(&wanted) || a.words.contains(&wanted));
        hits.extend(assistants.map(|assistant| Search::assistant(assistant, "AI CLI")));
        for (title, about, page, words) in SETTINGS {
            if [title, about, words].iter().any(|text| text.to_lowercase().contains(&wanted)) {
                hits.push(Hit {
                    title: title.into(),
                    about: about.into(),
                    icon: SETTINGS_ICON.into(),
                    kind: "Settings",
                    command: format!("/usr/local/bin/ashlar-settings --{page}"),
                    place: None,
                });
            }
        }
        hits.extend(self.files(&wanted));
        hits.extend(self.in_store(&wanted));
        let browser = |title: String, about: &str, address: &str| Hit {
            title,
            about: about.into(),
            icon: "brave".into(),
            kind: "Web",
            command: format!("/usr/local/bin/ashlar-browser {}", quote_word(address)),
            place: None,
        };
        hits.extend(address(typed).map(|address| browser(format!("Open {address}"), "Open website in Brave Browser", &address)));
        // The last two are always there, however much has been found before.
        let mut last = vec![browser(format!("Search Web: {typed}"), "Search in Brave Browser", &format!("https://duckduckgo.com/?q={}", encode(typed)))];
        let asks = ["agy", "claude"].iter().find(|program| self.assistants.iter().any(|a| a.installed && a.program == **program));
        last.extend(asks.map(|program| Hit {
            title: format!("Ask {}: {typed}", program.to_uppercase()),
            about: format!("Send prompt to {program} CLI in Terminal"),
            icon: AIRBORNE_ICON.into(),
            kind: "AI CLI",
            command: in_terminal(&format!("{program} {}; exec bash", quote_word(typed))),
            place: None,
        }));
        hits.truncate(MOST_HITS - last.len());
        hits.append(&mut last);
        self.only_open(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_addresses() {
        for (typed, wanted) in [
            ("example.com", Some("https://example.com")),
            ("mail.example.com/inbox", Some("https://mail.example.com/inbox")),
            ("www.example.at", Some("https://www.example.at")),
            ("http://a.b", Some("http://a.b")),
            ("notes.txt", None),
            (".com", None),
            ("what is example.com", None),
            ("com", None),
        ] {
            assert_eq!(address(typed).as_deref(), wanted, "{typed}");
        }
    }

    #[test]
    fn finds_files_and_apps_to_get() {
        let item = |id: &str, name: &str, desc: &str| {
            Json::parse(&format!(r#"{{"id":"{id}","name":"{name}","desc":"{desc}"}}"#)).unwrap()
        };
        let files = (0..9).map(|at| home(&format!("Music/a song {at}.ogg"))).chain([home("Song list.txt")]).collect();
        let store = vec![item("tag", "Tagger", "Names every song"), item("x", "Other", "Nothing"), item("song's", "Songbird", "Plays")];
        let search = Search { apps: Vec::new(), icons: Icons::of_apps(&[]), more: More { files, store }, assistants: Vec::new(), limited: false };
        let hits = search.find("song");
        assert_eq!(hits[0].title, "Song list.txt");
        assert_eq!(hits.iter().filter(|hit| hit.kind == "File").count(), MOST_FILES);
        assert!(hits.iter().any(|hit| hit.command.ends_with("--search song")));
        let get: Vec<_> = hits.iter().filter(|hit| hit.kind == "Get").map(|hit| hit.title.as_str()).collect();
        assert_eq!(get, ["Songbird", "Tagger"]);
        assert!(hits.iter().any(|hit| crate::split_words(&hit.command).is_some_and(|words| words.ends_with(&["--show".into(), "song's".into()]))));
        assert_eq!(search.find("list song").len(), 2); // the file and the web
    }

    #[test]
    fn what_is_typed_cannot_leave_its_quotes() {
        let search = Search { apps: Vec::new(), icons: Icons::of_apps(&[]), more: More::default(), assistants: Vec::new(), limited: false };
        let hits = search.find("a'; rm b & c");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].command, "/usr/local/bin/ashlar-browser 'https://duckduckgo.com/?q=a%27%3B+rm+b+%26+c'");
        let run = &search.find(">echo 'x'")[0].command;
        assert_eq!(crate::split_words(run).map(|words| words.len()), Some(5));
    }
}
