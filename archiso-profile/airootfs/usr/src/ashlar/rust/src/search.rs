//! What search finds: apps, AI assistants, pages of Settings, files and websites. It also calculates and runs commands.

use crate::ai_apps::command_of;
use crate::apps::{self, App, Icons};
use crate::calculator::calculate;
use crate::{home, quote_word};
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
}

const MOST_HITS: usize = 14;
const MOST_FAVORITES: usize = 10;
const MOST_APPS: usize = 6;
const MOST_FILES: usize = 4;
/// Of all the files in the folders below, so that search opens at once
const MOST_KNOWN_FILES: usize = 180;

const SETTINGS_ICON: &str = "/usr/share/ashlar/icons/app-settings.svg";
const AIRBORNE_ICON: &str = "/usr/share/ashlar/icons/app-airborne.svg";
const FAVORITES: [&str; 6] = ["ashlar-brave", "thunar", "foot", "ashlar-store", "ashlar-settings", "localsend"];
const FOLDERS: [&str; 4] = ["Documents", "Downloads", "Pictures", "Music"];
const WEB_ENDINGS: [&str; 10] = ["com", "org", "net", "io", "dev", "ai", "gg", "tv", "edu", "gov"];

/// Title, what is there, the page's option, and other words for it
const SETTINGS: [(&str, &str, &str, &str); 9] = [
    ("Appearance & Themes", "Day/Night mode, colors, wallpaper, Glass vs Tile mode", "look", "theme color dark light wallpaper background picture photo glass"),
    ("Display & Brightness", "Screen brightness, Night Eye Protection, auto-rotate", "display", "brightness night light rotate portrait screen"),
    ("Sound & Studio Speakers", "Master volume, Surface Go 2 Studio Speaker DSP", "audio", "volume audio speaker dsp sound mute"),
    ("Wi-Fi, Bluetooth & LocalSend", "Connect Wi-Fi, pair Bluetooth devices, LocalSend", "wifi", "wifi network internet bluetooth localsend"),
    ("Battery & Power", "Power Saver, Balanced, Performance profiles, battery health", "power", "battery power saver performance energy"),
    ("Security & PIN", "Face unlock, PIN, encryption, Secure Boot, administrator rights", "security", "face unlock pin lock password security encryption recovery key secure boot firewall administrator"),
    ("Backup", "Copy your files to your Umbrel, and bring them back", "backup", "backup restore umbrel copy sync cloud files lost deleted"),
    ("Apps, AI & Gaming", "App Store, AI CLI subscriptions, Portrait Game Mode", "apps", "apps store games brightguard ember ai agents"),
    ("System, Updates & Timezone", "Update AshlarOS, show my changes, timezone, RAM", "system", "update system changes timezone clock ram"),
];

const AGY_ADMIN: &str = "agy-admin";

/// Program, title, what it does, and other words for it
const ASSISTANTS: [(&str, &str, &str, &str); 6] = [
    ("agy", "Antigravity CLI (agy)", "Launch interactive Antigravity AI coding session in Terminal", "ai agent antigravity agy gemini code cli"),
    (AGY_ADMIN, "Antigravity as administrator", "Asks for your PIN once. Then it works without questions until it ends", "ai agent antigravity agy admin administrator root sudo"),
    ("claude", "Claude Code CLI", "Launch interactive Claude Code session in Terminal", "ai agent claude anthropic code cli"),
    ("grok", "Grok CLI", "Launch interactive Grok CLI session in Terminal", "ai agent grok xai cli"),
    ("gemini", "Gemini CLI", "Launch interactive Gemini CLI session in Terminal", "ai agent gemini google cli"),
    ("airborne", "Airborne Voice AI", "Talk hands-free to your on-device AI assistant", "voice ai assistant airborne talk mic"),
];

struct Assistant {
    program: &'static str,
    title: &'static str,
    about: &'static str,
    words: &'static str,
    installed: bool,
}

/// Everything that can be found. Read once when search opens.
pub struct Search {
    apps: Vec<App>,
    icons: Icons,
    files: Vec<PathBuf>,
    assistants: Vec<Assistant>,
}

fn is_installed(program: &str) -> bool {
    let own = [".local/bin", ".antigravity/bin", ".grok/bin", ".opencode/bin", ".npm-global/bin"].map(home);
    let folders = own.into_iter().chain(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    let runs = |path: PathBuf| fs::metadata(path).is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0);
    folders.map(|folder| folder.join(program)).any(runs)
}

fn known_files() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for folder in FOLDERS.iter().map(|folder| home(folder)).chain([home("")]) {
        let mut files: Vec<_> = fs::read_dir(&folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
        files.retain(|file| !name(file).starts_with('.') && !FOLDERS.iter().any(|folder| *file == home(folder)));
        files.sort();
        found.append(&mut files);
        if found.len() >= MOST_KNOWN_FILES {
            break;
        }
    }
    found.truncate(MOST_KNOWN_FILES);
    found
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
    format!("foot -e bash -lc {}", quote_word(command))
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
        Search { icons: Icons::of_apps(&apps), files: known_files(), assistants: assistants.collect(), apps }
    }

    fn app(&self, app: &App) -> Hit {
        Hit {
            title: app.title.clone(),
            about: "Application".into(),
            icon: self.icons.of_app(app),
            kind: "App",
            command: app.command.clone(),
        }
    }

    fn assistant(assistant: &Assistant, kind: &'static str) -> Hit {
        let Assistant { program, title, about, installed, .. } = assistant;
        let voice = *program == "airborne";
        Hit {
            title: title.to_string(),
            about: if *installed { about.to_string() } else { format!("Install & sign in to {title}") },
            icon: if voice { AIRBORNE_ICON } else { "foot" }.into(),
            kind,
            command: match installed {
                _ if voice => "/usr/local/bin/airborne-voice open".into(),
                true => in_terminal(&format!("{program}; exec bash")),
                false => in_terminal(&format!("ashlar-agents signin {program} || exec bash")),
            },
        }
    }

    /// Shown before anything is typed
    fn favorites(&self) -> Vec<Hit> {
        let assistants = self.assistants.iter().filter(|assistant| assistant.installed);
        let apps = FAVORITES.iter().filter_map(|id| self.apps.iter().find(|app| app.id == *id));
        assistants.map(|assistant| Search::assistant(assistant, "AI")).chain(apps.map(|app| self.app(app))).take(MOST_FAVORITES).collect()
    }

    /// The best first
    pub fn find(&self, typed: &str) -> Vec<Hit> {
        let typed = typed.trim();
        if typed.is_empty() {
            return self.favorites();
        }
        let wanted = typed.to_lowercase();
        let mut hits = Vec::new();
        if let Some(command) = typed.strip_prefix('>').map(str::trim).filter(|command| !command.is_empty()) {
            let then_wait = "; echo; read -n 1 -s -r -p \"Press any key to close…\"";
            hits.push(Hit {
                title: format!("Run: {command}"),
                about: "Execute command in Foot Terminal".into(),
                icon: "foot".into(),
                kind: "Terminal",
                command: in_terminal(&format!("{command}{then_wait}")),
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
                });
            }
        }
        let files = self.files.iter().filter(|file| name(file).to_lowercase().contains(&wanted));
        hits.extend(files.take(MOST_FILES).map(|file| {
            let folder = file.is_dir();
            let short = file.strip_prefix(home("")).map(|path| format!("~/{}", path.display()));
            Hit {
                title: name(file),
                about: short.unwrap_or_else(|_| file.display().to_string()),
                icon: if folder { "org.xfce.thunar" } else { "text-x-generic" }.into(),
                kind: if folder { "Folder" } else { "File" },
                command: format!("xdg-open {}", quote_word(&file.to_string_lossy())),
            }
        }));
        let browser = |title: String, about: &str, address: &str| Hit {
            title,
            about: about.into(),
            icon: "brave".into(),
            kind: "Web",
            command: format!("/usr/local/bin/ashlar-browser {}", quote_word(address)),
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
        }));
        hits.truncate(MOST_HITS - last.len());
        hits.append(&mut last);
        hits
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
    fn what_is_typed_cannot_leave_its_quotes() {
        let search = Search { apps: Vec::new(), icons: Icons::of_apps(&[]), files: Vec::new(), assistants: Vec::new() };
        let hits = search.find("a'; rm b & c");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].command, "/usr/local/bin/ashlar-browser 'https://duckduckgo.com/?q=a%27%3B+rm+b+%26+c'");
        let run = &search.find(">echo 'x'")[0].command;
        assert_eq!(crate::split_words(run).map(|words| words.len()), Some(5));
    }
}
