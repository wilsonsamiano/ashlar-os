//! AI and creative apps that are in neither the Arch repos nor Flathub, for the App Store and `ashlar-ai`
//!
//! Every recipe fetches from the maker's own site or npm package and installs into the user's home folder, without
//! root.
//!
//! Left out on purpose: apps that need AVX/AVX2, which this tablet's processor lacks (Jan and LM Studio say so
//! themselves).

use crate::apps::App;
use crate::json::Json;
use crate::recipes::{self, Result, Workplace, fetch, fetch_json, files_in, is_in, is_program, program, run, say, write};
use crate::{home, quote_word};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Tools whose maker ships an install script: id, command, script, the shell that runs it, and what "Remove" deletes.
/// Logins and settings are kept.
type Script = (&'static str, &'static str, &'static str, &'static str, &'static [&'static str]);
const SCRIPTS: [Script; 12] = [
    ("agy", "agy", "https://antigravity.google/cli/install.sh", "bash", &[".local/bin/agy"]),
    ("claude-code", "claude", "https://claude.ai/install.sh", "bash", &[".local/bin/claude", ".local/share/claude"]),
    ("grok", "grok", "https://x.ai/cli/install.sh", "bash", &[".grok/bin"]),
    (
        "cursor-agent",
        "cursor-agent",
        "https://cursor.com/install",
        "bash",
        &[".local/bin/cursor-agent", ".local/bin/agent", ".local/share/cursor-agent"],
    ),
    ("copilot-cli", "copilot", "https://gh.io/copilot-install", "bash", &[".local/bin/copilot"]),
    ("amp", "amp", "https://ampcode.com/install.sh", "bash", &[".local/bin/amp", ".amp/bin"]),
    (
        "kiro-cli",
        "kiro-cli",
        "https://cli.kiro.dev/install",
        "bash",
        &[".local/bin/kiro-cli", ".local/bin/kiro-cli-chat", ".local/bin/kiro-cli-term"],
    ),
    (
        "mistral-vibe",
        "vibe",
        "https://mistral.ai/vibe/install.sh",
        "bash",
        &[".local/bin/vibe", ".local/bin/vibe-acp", ".local/share/uv/tools/mistral-vibe"],
    ),
    ("aider", "aider", "https://aider.chat/install.sh", "sh", &[".local/bin/aider", ".local/share/uv/tools/aider-chat"]),
    (
        "goose",
        "goose",
        "https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh",
        "bash",
        &[".local/bin/goose"],
    ),
    (
        "coderabbit",
        "coderabbit",
        "https://cli.coderabbit.ai/install.sh",
        "sh",
        &[".local/bin/coderabbit", ".local/bin/cr"],
    ),
    ("junie", "junie", "https://junie.jetbrains.com/install.sh", "bash", &[".local/bin/junie", ".local/share/junie"]),
];

/// Tools published on npm: id, command, package
const NPM: [(&str, &str, &str); 18] = [
    ("droid", "droid", "@factory/cli"),
    ("crush", "crush", "@charmland/crush"),
    ("auggie", "auggie", "@augmentcode/auggie"),
    ("kilo", "kilo", "@kilocode/cli"),
    ("cline", "cline", "cline"),
    ("continue-cli", "cn", "@continuedev/cli"),
    ("pi-agent", "pi", "@earendil-works/pi-coding-agent"),
    ("kimi-code", "kimi", "@moonshot-ai/kimi-code"),
    ("codebuddy", "codebuddy", "@tencent-ai/codebuddy-code"),
    ("iflow", "iflow", "@iflow-ai/iflow-cli"),
    ("openclaw", "openclaw", "openclaw"),
    ("letta-code", "letta", "@letta-ai/letta-code"),
    ("forgecode", "forge", "forgecode"),
    ("qoder-cli", "qodercli", "@qoder-ai/qodercli"),
    ("nanocoder", "nanocoder", "@nanocollective/nanocoder"),
    ("jules", "jules", "@google/jules"),
    ("abacus-cli", "abacusai", "@abacus-ai/cli"),
    ("ccusage", "ccusage", "ccusage"),
];

/// Flatpak apps whose maker publishes them as a file on GitHub, not on Flathub
struct Bundle {
    id: &'static str,
    name: &'static str,
    flatpak: &'static str,
    repository: &'static str,
    /// What the file's name ends with
    ending: &'static str,
}
const BUNDLES: [Bundle; 1] = [Bundle {
    id: "artcraft-launcher",
    name: "ArtCraft Launcher",
    flatpak: "ai.storyteller.artcraft-launcher",
    repository: "storytold/craft-launcher",
    ending: "-linux-x86_64.flatpak",
}];

/// Where the newest version of a desktop app is found
enum Source {
    /// Anthropic's list of packages for Debian
    Claude,
    /// A file with this name that Antigravity's download page links to
    Antigravity(&'static str),
    Cursor,
    /// Grok Bot's download link from grok.com/product/download
    GrokBot,
    Kiro,
    Devin,
    /// The files of a release on GitHub: repository, tag, and what the name of the file for Linux ends with
    Release(&'static str, &'static str, &'static str),
    /// An address that always serves the newest version
    Latest(&'static str),
}

/// Desktop apps, unpacked to ~/.local/opt/<id>, with a launcher: id, name, source, the program inside the download, and
/// extra words or NAME=value settings for it
type Desktop = (&'static str, &'static str, Source, &'static str, &'static [&'static str]);
/// Every app has to use Wayland itself: that is lighter than Xwayland.
const ELECTRON: &[&str] = &["--ozone-platform=wayland", "--enable-wayland-ime", "--wayland-text-input-version=3"];
const DESKTOP: [Desktop; 12] = [
    ("claude-desktop", "Claude Desktop", Source::Claude, "claude-desktop", ELECTRON),
    (
        "chatgpt-desktop",
        "ChatGPT",
        Source::Latest("https://persistent.oaistatic.com/codex-app-prod/linux/deb/latest/chatgpt_amd64.deb"),
        "chatgpt",
        ELECTRON,
    ),
    ("antigravity", "Antigravity", Source::Antigravity("Antigravity.tar.gz"), "antigravity", ELECTRON),
    ("antigravity-ide", "Antigravity IDE", Source::Antigravity("Antigravity%20IDE.tar.gz"), "antigravity-ide", ELECTRON),
    ("cursor", "Grok Build", Source::Cursor, "cursor", ELECTRON),
    ("grok-bot", "Grok Bot", Source::GrokBot, "grok-bot", ELECTRON),
    ("kiro", "Kiro", Source::Kiro, "kiro", ELECTRON),
    ("devin-desktop", "Devin (Windsurf)", Source::Devin, "devin", ELECTRON),
    (
        "warp",
        "Warp",
        Source::Latest("https://app.warp.dev/download?package=pacman"),
        "warp",
        &["WARP_ENABLE_WAYLAND=1"],
    ),
    (
        "msty",
        "Msty Studio",
        Source::Latest("https://next-assets.msty.studio/app/latest/linux/MstyStudio_x86_64.AppImage"),
        "mstystudio",
        ELECTRON,
    ),
    (
        "anythingllm",
        "AnythingLLM",
        Source::Latest("https://cdn.anythingllm.com/latest/AnythingLLMDesktop.AppImage"),
        "anythingllm-desktop",
        ELECTRON,
    ),
    // Wilson's own. It asks for administrator rights with pkexec: the folder "ask" turns that into the window for the PIN.
    (
        "ember-flasher",
        "Ember Flasher",
        Source::Release("wilsonsamiano/emberos", "flasher", "-linux-x86_64.tar.gz"),
        "ember-flasher-gui",
        // Without the second its window does not open, and with "ember" in its name it would be taken for the game.
        &["PATH=/usr/local/lib/ashlar/ask:/usr/local/bin:/usr/bin", "SDL_VIDEO_WAYLAND_ALLOW_LIBDECOR=0", "SDL_VIDEO_WAYLAND_WMCLASS=flasher"],
    ),
];
/// Apps that open files: their kinds. The others get links.
const OPENS: [(&str, &str); 1] =
    [("ember-flasher", "application/vnd.efi.iso;application/x-cd-image;application/vnd.efi.img;application/x-raw-disk-image;")];

enum Recipe {
    Script(&'static Script),
    Npm(&'static str, &'static str),
    Desktop(&'static Desktop),
    Bundle(&'static Bundle),
}

fn recipe(id: &str) -> Option<Recipe> {
    let script = SCRIPTS.iter().find(|app| app.0 == id).map(Recipe::Script);
    let npm = || NPM.iter().find(|app| app.0 == id).map(|app| Recipe::Npm(app.1, app.2));
    let desktop = || DESKTOP.iter().find(|app| app.0 == id).map(Recipe::Desktop);
    let bundle = || BUNDLES.iter().find(|app| app.id == id).map(Recipe::Bundle);
    script.or_else(npm).or_else(desktop).or_else(bundle)
}

fn known(id: &str) -> Result<Recipe> {
    recipe(id).ok_or_else(|| format!("unknown app: {id}"))
}

/// Where the tools are, before all other places
pub fn path() -> OsString {
    let own = [".local/bin", ".grok/bin", ".amp/bin", ".npm-global/bin"].map(home);
    let others = std::env::var_os("PATH").unwrap_or("/usr/local/bin:/usr/bin:/bin".into());
    std::env::join_paths(own.into_iter().chain(std::env::split_paths(&others))).unwrap_or(others)
}

/// The program is to find and install the tools in the user's folder.
fn at_home(command: &mut Command) -> &mut Command {
    command.env("PATH", path()).env("NPM_CONFIG_PREFIX", home(".npm-global"))
}

// ---- Desktop apps

/// A version of an app: its name, its address and its checksum, "" when the maker gives none
#[derive(Debug, PartialEq)]
pub struct Version {
    pub name: String,
    pub address: String,
    pub checksum: String,
}

/// The numbers in a version, by which versions are compared
fn numbers(version: &str) -> Vec<u64> {
    version.split(|c: char| !c.is_ascii_digit()).filter_map(|number| number.parse().ok()).collect()
}

/// The newest version in a list of packages for Debian, and its place there
fn newest_package(list: &str, name: &str) -> Option<Version> {
    let packages = list.split("\n\n").filter_map(|block| {
        let get = |key: &str| block.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(": ")).map(str::to_string);
        (get("Package")? == name).then_some(Version { name: get("Version")?, address: get("Filename")?, checksum: get("SHA256")? })
    });
    packages.max_by_key(|package| numbers(&package.name))
}

/// The address of this file for Linux on a page, and the version in it
fn linked(page: &str, file: &str) -> Option<Version> {
    let ending = format!("/linux-x64/{file}");
    let address = page.match_indices("https://").find_map(|(start, _)| {
        let rest = &page[start..];
        let link = &rest[..rest.find(|c: char| c.is_whitespace() || "\"'<>\\".contains(c)).unwrap_or(rest.len())];
        link.rfind(&ending).map(|at| link[..at + ending.len()].to_string())
    })?;
    let version = address.split('/').find_map(|part| {
        let digits = part.split(|c: char| !c.is_ascii_digit() && c != '.').next()?;
        let mut numbers = digits.split('.');
        let three = [numbers.next()?, numbers.next()?, numbers.next()?];
        three.iter().all(|number| !number.is_empty()).then(|| three.join("."))
    })?;
    Some(Version { name: version, address, checksum: String::new() })
}

/// The file for this tablet in a release that is kept up to date. The one with the highest number in its name counts; one
/// without a checksum does not.
fn newest_file(release: &Json, ending: &str) -> Option<Version> {
    let files = release.get("assets").map_or(&[][..], |files| files.list());
    let files = files.iter().filter_map(|file| {
        let (name, address) = (file.text("name").strip_suffix(ending)?, file.text("browser_download_url"));
        let checksum = file.text("digest").strip_prefix("sha256:")?;
        let number = name.rsplit('-').next().filter(|number| number.parse::<u64>().is_ok())?;
        address.starts_with("https://").then(|| Version { name: number.into(), address: address.into(), checksum: checksum.into() })
    });
    files.max_by_key(|file| numbers(&file.name))
}

/// The Linux .deb (x64) link for Grok Bot on grok.com/product/download
fn grok_bot_link(page: &str) -> Option<String> {
    let (_, after) = page.split_once(r#"data-track="download.bot.linux.deb-x64""#)?;
    let start = after.find("https://")?;
    let rest = &after[start..];
    let end = rest.find(|c: char| c.is_whitespace() || "\"'<>\\".contains(c)).unwrap_or(rest.len());
    let link = &rest[..end];
    link.contains("grok-bot").then(|| link.to_string())
}

/// The version in a Debian package name like ".../grok-bot_1.17.1_amd64.deb"
fn deb_version(address: &str) -> Option<String> {
    let name = address.split('?').next()?.rsplit('/').next()?;
    let version = name.split('_').nth(1)?;
    (version.starts_with(|c: char| c.is_ascii_digit()) && version.contains('.')).then(|| version.to_string())
}

impl Source {
    fn newest(&self) -> Result<Version> {
        let version = |name: &str, address: &str, checksum: &str| {
            let found = Version { name: name.into(), address: address.into(), checksum: checksum.into() };
            (!name.is_empty() && address.starts_with("https://")).then_some(found)
        };
        let found = match self {
            Source::Claude => {
                let base = "https://downloads.claude.ai/claude-desktop/apt/stable/";
                let list = fetch(&format!("{base}dists/stable/main/binary-amd64/Packages"))?;
                newest_package(&list, "claude-desktop").map(|found| Version { address: format!("{base}{}", found.address), ..found })
            }
            Source::Antigravity(file) => linked(&fetch("https://antigravity.google/download/")?, file),
            Source::Cursor => {
                let answer = fetch_json("https://cursor.com/api/download?platform=linux-x64&releaseTrack=stable")?;
                version(answer.text("version"), answer.text("debUrl"), "")
            }
            Source::GrokBot => {
                let page = fetch("https://grok.com/product/download")?;
                match grok_bot_link(&page) {
                    Some(link) => {
                        let (address, etag) = recipes::version_at(&link)?;
                        let name = deb_version(&address).unwrap_or(etag);
                        version(&name, &address, "")
                    }
                    None => None,
                }
            }
            Source::Kiro => {
                let answer = fetch_json("https://prod.download.desktop.kiro.dev/stable/metadata-linux-x64-stable.json")?;
                let releases = answer.get("releases").map_or(&[][..], |releases| releases.list());
                let mut addresses = releases.iter().filter_map(|release| Some(release.get("updateTo")?.text("url")));
                let address = addresses.find(|address| address.ends_with(".tar.gz")).unwrap_or_default();
                version(answer.text("currentRelease"), address, "")
            }
            Source::Devin => {
                let answer = fetch_json("https://windsurf-stable.codeium.com/api/update/linux-x64/stable/latest")?;
                version(answer.text("windsurfVersion"), answer.text("url"), answer.text("sha256hash"))
            }
            Source::Release(repository, tag, ending) => {
                let release = fetch_json(&format!("https://api.github.com/repos/{repository}/releases/tags/{tag}"))?;
                newest_file(&release, ending)
            }
            Source::Latest(address) => {
                let (address, name) = recipes::version_at(address)?;
                version(&name, &address, "")
            }
        };
        found.ok_or_else(|| "the maker's site has no download, or it has changed".to_string())
    }
}

pub(crate) fn is_elf(path: &Path) -> bool {
    let mut start = [0; 4];
    fs::File::open(path).and_then(|mut file| file.read_exact(&mut start)).is_ok() && start == *b"\x7fELF"
}

/// The app's main program: the one next to Electron's resources, or else the one with this name
pub(crate) fn find_program(folder: &Path, name: &str) -> Option<PathBuf> {
    let file_name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let files = files_in(folder).into_iter().filter(|path| !path.is_symlink() && is_program(path) && is_elf(path));
    let (mut beside, mut named) = (Vec::new(), Vec::new());
    for path in files {
        let own = file_name(&path);
        if own.to_lowercase() == name {
            named.push(path.clone());
        }
        let helper = ["chrome-sandbox", "chrome_crashpad_handler"].contains(&own.as_str()) || own.contains(".so");
        if !helper && path.with_file_name("resources").is_dir() {
            beside.push(path);
        }
    }
    let size = |path: &PathBuf| fs::metadata(path).map_or(0, |file| file.len());
    let least_deep = |paths: Vec<PathBuf>| paths.into_iter().min_by_key(|path| (path.components().count(), u64::MAX - size(path)));
    least_deep(beside).or_else(|| least_deep(named))
}

/// Whether a picture inside an app is likely its icon
fn may_be_icon(path: &str) -> bool {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    ["icons/hicolor", "pixmaps", "resources/resources/linux", "resources/app/resources/linux"].iter().any(|part| path.contains(part))
        || (!folder.is_empty() && (name.starts_with("icon") || name.starts_with("logo")))
        || folder.ends_with("squashfs-root")
}

/// The words after each "x-scheme-handler/" in launchers: the kinds of links the app opens
fn link_kinds(launchers: &str) -> String {
    let kinds: BTreeSet<&str> = launchers
        .split("x-scheme-handler/")
        .skip(1)
        .map(|rest| rest.split(|c: char| !c.is_alphanumeric() && !"_.+-".contains(c)).next().unwrap_or_default())
        .filter(|kind| !kind.is_empty())
        .collect();
    kinds.iter().map(|kind| format!("x-scheme-handler/{kind};")).collect()
}

fn install_desktop((id, name, source, inside, words): &Desktop) -> Result {
    let error = |error: std::io::Error| error.to_string();
    let newest = source.newest()?;
    let opt = home(".local/opt");
    let folder = opt.join(id);
    if fs::read_to_string(folder.join(".ashlar-version")).is_ok_and(|version| version == newest.name) {
        say(&format!("{name} is already up to date."));
        return Ok(());
    }
    let place = Workplace::new(&opt)?;
    say(&format!("==> Downloading {name}..."));
    let (file, app) = (place.0.join("download"), place.0.join("app"));
    recipes::download(&newest.address, &newest.checksum, &file)?;
    say("==> Unpacking...");
    recipes::unpack(&file, &newest.address, &app)?;
    let main = find_program(&app, inside).ok_or("the download has no program in it")?;
    let main = folder.join(main.strip_prefix(&app).map_err(|error| error.to_string())?);
    write(&app.join(".ashlar-version"), &newest.name)?;
    if folder.exists() {
        fs::rename(&folder, place.0.join("old")).map_err(error)?;
    }
    fs::rename(&app, &folder).map_err(error)?;

    let launcher = home(".local/bin").join(id);
    let (flags, settings): (Vec<&str>, Vec<&str>) = words.iter().partition(|word| word.starts_with('-'));
    let main = main.to_string_lossy();
    let command: Vec<_> = ["env"].into_iter().chain(settings).chain([&*main]).chain(flags).map(quote_word).collect();
    write(&launcher, &format!("#!/bin/sh\nexec {} \"$@\"\n", command.join(" ")))?;
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).map_err(error)?;

    let files = files_in(&folder);
    let size = |path: &&PathBuf| fs::metadata(path).map_or(0, |file| file.len());
    let ends = |path: &Path, wanted: &str| path.extension().is_some_and(|end| end == wanted) && path.is_file();
    let pictures = files.iter().filter(|path| ends(path, "png") && size(path) > 2000 && may_be_icon(&path.to_string_lossy()));
    let own = format!("/usr/share/ashlar/icons/app-{id}.png");
    // For an app that ships none: ours, or else the one of the icon theme
    let mut icon = if Path::new(&own).exists() { own } else { id.to_string() };
    if let Some(picture) = pictures.max_by_key(size) {
        icon = format!("ashlar-ai-{id}");
        let icons = home(".local/share/icons/hicolor/512x512/apps");
        fs::create_dir_all(&icons).and_then(|()| fs::copy(picture, icons.join(format!("{icon}.png")))).map_err(error)?;
    }
    let shipped = files.iter().filter(|path| ends(path, "desktop")).filter_map(|path| fs::read(path).ok());
    let shipped: String = shipped.map(|text| String::from_utf8_lossy(&text).into_owned() + "\n").collect();
    let opens = OPENS.iter().find(|app| app.0 == *id);
    let kinds = opens.map_or_else(|| link_kinds(&shipped), |app| app.1.into());
    let given = if opens.is_some() { "%f" } else { "%U" };
    let own_class = words.iter().find_map(|word| word.strip_prefix("SDL_VIDEO_WAYLAND_WMCLASS="));
    let class = own_class.or_else(|| shipped.lines().find_map(|line| line.strip_prefix("StartupWMClass=")));
    let line = |key: &str, value: &str| if value.is_empty() { String::new() } else { format!("{key}={value}\n") };
    let launchers = home(".local/share/applications");
    let text = format!("[Desktop Entry]\nType=Application\nName={name}\nExec={} {given}\nIcon={icon}\nCategories=Development;\n", launcher.display());
    let text = text + &line("MimeType", &kinds) + &line("StartupWMClass", class.unwrap_or_default().trim());
    write(&launchers.join(format!("{id}.desktop")), &text)?;
    let _ = Command::new("update-desktop-database").arg(&launchers).stderr(std::process::Stdio::null()).status();
    Ok(())
}

// ---- Bundles

/// The installed version, or "". Asked of Flatpak, as the app may also update itself.
fn bundle_version(flatpak: &str) -> String {
    let done = Command::new("flatpak").args(["info", "--user", flatpak]).env("LC_ALL", "C").output();
    let printed = done.map(|done| String::from_utf8_lossy(&done.stdout).into_owned()).unwrap_or_default();
    printed.lines().find_map(|line| line.trim().strip_prefix("Version: ")).unwrap_or_default().trim().to_string()
}

fn install_bundle(app: &Bundle) -> Result {
    let release = fetch_json(&format!("https://api.github.com/repos/{}/releases/latest", app.repository))?;
    let newest = release.text("tag_name");
    if !newest.is_empty() && bundle_version(app.flatpak) == newest.trim_start_matches('v') {
        say(&format!("{} is already up to date.", app.name));
        return Ok(());
    }
    let files = release.get("assets").map_or(&[][..], |files| files.list());
    let file = files.iter().find(|file| file.text("name").ends_with(app.ending)).ok_or("the maker has no download for this device")?;
    let checksum = file.text("digest").trim_start_matches("sha256:");
    if checksum.is_empty() {
        return Err("the maker gives no checksum for this download".into());
    }
    recipes::add_flathub()?; // for the runtime it needs
    let place = Workplace::new(Path::new("/var/tmp"))?;
    let bundle = place.0.join("app.flatpak");
    say(&format!("==> Downloading {}...", app.name));
    recipes::download(file.text("browser_download_url"), checksum, &bundle)?;
    say(&format!("==> Installing {}...", app.name));
    run(program(&["flatpak", "install", "--user", "-y", "--noninteractive", "--or-update", "--bundle"]).arg(&bundle))
}

// ---- What the App Store and `ashlar-ai` use

/// The command that starts the app
pub fn command_of(id: &str) -> String {
    match recipe(id) {
        Some(Recipe::Script(app)) => app.1.to_string(),
        Some(Recipe::Npm(command, _)) => command.to_string(),
        Some(Recipe::Bundle(app)) => format!("flatpak run {}", app.flatpak),
        _ => id.to_string(),
    }
}

/// Whether it is an app with a window, not a tool for the terminal
pub fn has_window(id: &str) -> bool {
    matches!(recipe(id), Some(Recipe::Desktop(_) | Recipe::Bundle(_)))
}

/// What `ashlar-ai run` does in a terminal
fn in_terminal(id: &str) -> String {
    // Its bare command is not enough to start using it.
    match id {
        "ollama" => "pgrep -x ollama >/dev/null || { ollama serve >/dev/null 2>&1 & sleep 3; }; ollama".into(),
        "tgpt" => "tgpt -i".into(),
        _ => command_of(id),
    }
}

/// Starts the tool in this terminal, and leaves a shell open afterwards so that messages stay readable. Only returns
/// when that fails.
pub fn start(id: &str) -> String {
    use std::os::unix::process::CommandExt;
    let mut shell = Command::new("bash");
    shell.args(["-c", &format!("{}; exec bash", in_terminal(id))]).current_dir(home(""));
    at_home(&mut shell).exec().to_string()
}

pub fn installed(id: &str) -> bool {
    match recipe(id) {
        Some(Recipe::Script(app)) => is_in(app.1, &path()),
        Some(Recipe::Npm(command, _)) => home(".npm-global/bin").join(command).exists(),
        Some(Recipe::Desktop(app)) => home(".local/opt").join(app.0).join(".ashlar-version").is_file(),
        Some(Recipe::Bundle(app)) => home(".local/share/flatpak/app").join(app.flatpak).join("current").exists(),
        None => false,
    }
}

pub fn install(id: &str) -> Result {
    match known(id)? {
        Recipe::Desktop(app) => install_desktop(app)?,
        Recipe::Bundle(app) => install_bundle(app)?,
        Recipe::Npm(_, package) => {
            if !recipes::there_is("npm") {
                run(&mut program(&["sudo", "/usr/local/sbin/ashlar-updater", "install", "npm"]))?;
            }
            say(&format!("==> Installing {package} from npm..."));
            let latest = format!("{package}@latest");
            run(at_home(&mut program(&["npm", "install", "-g", "--no-fund", "--no-audit", "--loglevel=error", &latest])))?;
        }
        Recipe::Script((_, _, address, shell, _)) => {
            let place = Workplace::new(&std::env::temp_dir())?;
            let script = place.0.join("install.sh");
            recipes::download(address, "", &script)?;
            say(&format!("==> Running the installer from {address}..."));
            let mut installer = Command::new(shell);
            installer.arg(&script).current_dir(home(""));
            run(at_home(&mut installer).envs([("CI", "1"), ("NONINTERACTIVE", "1"), ("CONFIGURE", "false")]))?;
        }
    }
    if installed(id) { Ok(()) } else { Err("the installer finished but the app is missing".into()) }
}

pub fn remove(id: &str) -> Result {
    match known(id)? {
        Recipe::Desktop((id, ..)) => {
            let files = [
                home(".local/opt").join(id),
                home(".local/bin").join(id),
                home(".local/share/applications").join(format!("{id}.desktop")),
                home(".local/share/icons/hicolor/512x512/apps").join(format!("ashlar-ai-{id}.png")),
            ];
            files.iter().try_for_each(|file| recipes::delete(file))
        }
        Recipe::Bundle(app) => run(&mut program(&["flatpak", "uninstall", "--user", "-y", "--noninteractive", app.flatpak])),
        Recipe::Npm(_, package) => run(at_home(&mut program(&["npm", "uninstall", "-g", package]))),
        Recipe::Script((.., files)) => files.iter().try_for_each(|file| recipes::delete(&home(file))),
    }
}

/// Brings npm tools, desktop apps and bundles up to date. Tools with an install script update themselves.
pub fn update_all() -> bool {
    let ids = NPM.iter().map(|app| app.0).chain(DESKTOP.iter().map(|app| app.0)).chain(BUNDLES.iter().map(|app| app.id));
    let mut all_worked = true;
    for id in ids.filter(|id| installed(id)) {
        if let Err(error) = install(id) {
            say(&format!("Could not update {id}: {error}"));
            all_worked = false;
        }
    }
    all_worked
}

/// The installed tools for the terminal, as apps for Start, Home and search: they bring no launchers.
pub fn tools() -> Vec<App> {
    let ids = all().into_iter().filter(|id| !has_window(id) && installed(id)).collect::<Vec<_>>();
    if ids.is_empty() {
        return Vec::new();
    }
    let catalog = crate::store::catalog();
    let name = |id: &str| catalog.iter().find(|item| item.text("id") == id).map_or(id, |item| item.text("name")).to_string();
    let app = |id: &str| App {
        id: id.into(),
        title: name(id),
        icon: crate::terminal::ICON.into(),
        command: format!("ashlar-terminal -e ashlar-ai run {id}"),
        window_class: String::new(),
        categories: String::new(),
    };
    ids.into_iter().map(app).collect()
}

/// The id of every app there is a recipe for
pub fn all() -> Vec<&'static str> {
    let first = SCRIPTS.iter().map(|app| app.0).chain(NPM.iter().map(|app| app.0));
    first.chain(DESKTOP.iter().map(|app| app.0)).chain(BUNDLES.iter().map(|app| app.id)).collect()
}

/// The newest version of every desktop app, to see whether the makers' sites still are what the recipes expect
pub fn newest_versions() -> Vec<(&'static str, Result<Version>)> {
    DESKTOP.iter().map(|app| (app.0, app.2.newest())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_newest_package() {
        let package = |name: &str, version: &str| format!("Package: {name}\nVersion: {version}\nFilename: pool/{version}.deb\nSHA256: sum{version}\n");
        let list = [package("claude", "1.9.0"), package("claude", "1.10.0"), package("other", "9.0")].join("\n");
        let found = newest_package(&list, "claude").unwrap();
        assert_eq!((found.name.as_str(), found.address.as_str(), found.checksum.as_str()), ("1.10.0", "pool/1.10.0.deb", "sum1.10.0"));
        assert_eq!(newest_package(&list, "missing"), None);
    }

    #[test]
    fn finds_a_link_on_a_page() {
        let page = r#"<a href="https://x.y/a">x</a> "https:\/\/no" 'https://x.y/v/2.43.1-77/linux-x64/App.tar.gz' "https://x.y/3.0.0/linux-x64/App%20IDE.tar.gz""#;
        let found = linked(page, "App.tar.gz").unwrap();
        assert_eq!((found.name.as_str(), found.address.as_str()), ("2.43.1", "https://x.y/v/2.43.1-77/linux-x64/App.tar.gz"));
        assert_eq!(linked(page, "App%20IDE.tar.gz").unwrap().name, "3.0.0");
        assert_eq!(linked(page, "Other.tar.gz"), None);
    }

    #[test]
    fn finds_the_newest_file_of_a_release() {
        let file = |name: &str, digest: &str| format!(r#"{{"name":"{name}","browser_download_url":"https://x.y/{name}","digest":"{digest}"}}"#);
        let files = [
            file("app-linux.tgz", "sha256:a"),
            file("app-9-linux.tgz", "sha256:b"),
            file("app-10-linux.tgz", "sha256:c"),
            file("app-11-linux.tgz", ""),
            file("app-12-macos.zip", "sha256:d"),
        ];
        let release = Json::parse(&format!(r#"{{"assets":[{}]}}"#, files.join(","))).unwrap();
        let found = newest_file(&release, "-linux.tgz").unwrap();
        assert_eq!((found.name.as_str(), found.address.as_str(), found.checksum.as_str()), ("10", "https://x.y/app-10-linux.tgz", "c"));
        assert_eq!(newest_file(&release, "-windows.zip"), None);
    }

    #[test]
    fn takes_icon_and_links_from_an_app() {
        for (path, wanted) in [
            ("/o/usr/share/icons/hicolor/256x256/apps/x.png", true),
            ("/o/resources/icon.png", true),
            ("/o/squashfs-root/msty.png", true),
            ("/o/resources/app/resources/linux/code.png", true),
            ("/o/resources/picture.png", false),
            ("/o/icons/picture.png", false),
        ] {
            assert_eq!(may_be_icon(path), wanted, "{path}");
        }
        assert_eq!(link_kinds("MimeType=x-scheme-handler/b;x-scheme-handler/a+c;text/x\nx-scheme-handler/b"), "x-scheme-handler/a+c;x-scheme-handler/b;");
    }

    #[test]
    fn finds_grok_bot_download() {
        let page = r#"<a data-track="download.bot.linux.deb-x64" href="https://api2.cursor.sh/updates/download/stable/linux-x64/grok-bot-abc123">deb</a>"#;
        assert_eq!(
            grok_bot_link(page).as_deref(),
            Some("https://api2.cursor.sh/updates/download/stable/linux-x64/grok-bot-abc123")
        );
        assert_eq!(grok_bot_link("no link here"), None);
        assert_eq!(
            deb_version("https://downloads.cursor.com/grokbot/stable/deadbeef/linux/x64/grok-bot_1.17.1_amd64.deb").as_deref(),
            Some("1.17.1")
        );
        assert_eq!(deb_version("https://x.y/plain.deb"), None);
    }

    #[test]
    fn finds_the_program_of_an_app() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let add = |path: &str, text: &str| {
            let path = place.0.join(path);
            write(&path, text).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        assert_eq!(find_program(&place.0, "app"), None);
        add("usr/bin/deep/app", "\x7fELF");
        add("usr/bin/other", "\x7fELF 1");
        add("app", "#!/bin/sh");
        assert_eq!(find_program(&place.0, "app"), Some(place.0.join("usr/bin/deep/app")));
        for (file, size) in [("chrome-sandbox", 90), ("libx.so.1", 90), ("small", 1), ("App", 50)] {
            add(&format!("opt/x/{file}"), &format!("\x7fELF{}", "x".repeat(size)));
        }
        fs::create_dir_all(place.0.join("opt/x/resources")).unwrap();
        assert_eq!(find_program(&place.0, "app"), Some(place.0.join("opt/x/App")));
    }
}
