//! Wilson's own web apps, for the App Store ("backend": "web") and `ashlar-webapp`
//!
//! Files are fetched from the public GitHub repositories into the home folder, without root, and served to the window
//! from there, so these apps work offline. An app that is only published as a website is opened from its address; its
//! own service worker keeps it available offline after the first visit.

use crate::home;
use crate::brave::download_first;
use crate::recipes::{self, Result, Workplace, delete, fetch_json, program, run, say, write};
use std::fs;
use std::path::{Component, Path, PathBuf};

const OWNER: &str = "wilsonsamiano";
/// Addresses of files inside an app begin with this.
pub const SCHEME: &str = "ashlar-app";
/// The web engine, and what it needs for sound and for online play
const PACKAGES: [&str; 4] = ["webkitgtk-6.0", "gst-plugins-good", "gst-plugins-bad", "libnice"];

pub enum Source {
    /// A folder of the repository's newest version: repository, folder
    Repository(&'static str, &'static str),
    /// The page inside the newest Android release, for an app whose repository lacks it: repository, folder
    Android(&'static str, &'static str),
    Site(&'static str),
}
use Source::{Android, Repository, Site};

pub struct WebApp {
    pub id: &'static str,
    pub name: &'static str,
    icon: &'static str,
    category: &'static str,
    pub source: Source,
    page: &'static str,
    pub size: (i32, i32),
}

pub const APPS: [WebApp; 7] = [
    WebApp {
        id: "tic-tac-toe",
        name: "Tic-Tac-Toe",
        icon: "web-tic-tac-toe.png",
        category: "Game",
        source: Repository("tic-tac-toe", ""),
        page: "index.html",
        size: (560, 800),
    },
    WebApp {
        id: "felt-solitaire",
        name: "Felt Solitaire",
        icon: "web-felt-solitaire.svg",
        category: "Game",
        source: Repository("felt-solitaire", "public/game"),
        page: "index.html",
        size: (1100, 740),
    },
    WebApp {
        id: "hex-isle-3d",
        name: "Hex Isle 3D",
        icon: "web-hex-isle-3d.svg",
        category: "Game",
        source: Repository("hex-isle-3d", ""),
        page: "index.html",
        size: (1100, 740),
    },
    WebApp {
        id: "manna-and-milk",
        name: "Manna & Milk",
        icon: "web-manna-and-milk.png",
        category: "Education",
        source: Repository("manna-and-milk", "www"),
        page: "index.html",
        size: (900, 740),
    },
    WebApp {
        id: "stencil",
        name: "Stencil",
        icon: "web-stencil.svg",
        category: "Utility",
        source: Android("stencil", "assets/www"),
        page: "_shell.html",
        size: (1000, 740),
    },
    WebApp {
        id: "aetherwake",
        name: "Aetherwake",
        icon: "web-aetherwake.png",
        category: "Game",
        source: Site("https://aetherwake.grok.me/"),
        page: "",
        size: (1100, 740),
    },
    WebApp {
        id: "army-whtr",
        name: "Army Height & Waist",
        icon: "web-army-whtr.png",
        category: "Utility",
        source: Site("https://us-army-height-waist-calculator.grok.me/"),
        page: "",
        size: (900, 740),
    },
];

pub fn app(id: &str) -> Result<&'static WebApp> {
    APPS.iter().find(|app| app.id == id).ok_or_else(|| format!("unknown app: {id}"))
}

/// The file an address inside an app stands for. Never one outside the app's folder.
fn file_for(www: &Path, page: &str, path: &str) -> Option<PathBuf> {
    let path = without_percents(path);
    let path = Path::new(path.trim_start_matches('/'));
    if path.components().any(|part| matches!(part, Component::ParentDir)) {
        return None;
    }
    let mut file = www.join(if path.as_os_str().is_empty() { Path::new(page) } else { path });
    if file.is_dir() {
        file.push("index.html");
    }
    if !file.is_file() && path.extension().is_none() {
        file = www.join(page); // an address the app handles by itself
    }
    let inside = file.canonicalize().ok()?.starts_with(www.canonicalize().ok()?);
    (inside && file.is_file()).then_some(file)
}

/// "%2e" is a dot.
fn without_percents(text: &str) -> String {
    let (mut out, bytes) = (Vec::new(), text.as_bytes());
    let mut at = 0;
    while at < bytes.len() {
        let code = bytes.get(at + 1..at + 3).filter(|_| bytes[at] == b'%');
        let code = code.filter(|code| code.iter().all(u8::is_ascii_hexdigit));
        match code.and_then(|code| u8::from_str_radix(std::str::from_utf8(code).ok()?, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn content_type(file: &Path) -> &'static str {
    let end = file.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    match end.as_str() {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        "txt" | "md" => "text/plain",
        "xml" => "text/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/vnd.microsoft.icon",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/x-wav",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "pdf" => "application/pdf",
        "glb" => "model/gltf-binary",
        "gltf" => "model/gltf+json",
        _ => "application/octet-stream",
    }
}

impl WebApp {
    /// <id>/www is the app, <id>/data its saved games and settings.
    pub fn folder(&self) -> PathBuf {
        home(".local/share/ashlar-web").join(self.id)
    }

    /// What its window calls itself
    pub fn window_id(&self) -> String {
        let capital = |part: &str| part[..1].to_uppercase() + &part[1..];
        format!("io.github.{OWNER}.{}", self.id.split('-').map(capital).collect::<String>())
    }

    /// The address it starts with
    pub fn address(&self) -> String {
        match self.source {
            Site(address) => address.to_string(),
            _ => format!("{SCHEME}://{}/", self.id),
        }
    }

    pub fn installed(&self) -> bool {
        self.folder().join("version").is_file()
    }

    /// What is at this address inside the app, and what kind of file it is
    pub fn file(&self, path: &str) -> Option<(Vec<u8>, &'static str)> {
        let file = file_for(&self.folder().join("www"), self.page, path)?;
        Some((fs::read(&file).ok()?, content_type(&file)))
    }

    /// Its icon, a file
    pub fn icon(&self) -> String {
        format!("/usr/share/ashlar/icons/{}", self.icon)
    }

    fn launcher(&self) -> PathBuf {
        home(".local/share/applications").join(format!("{}.desktop", self.window_id()))
    }

    /// The name of the newest version, its address, and its checksum if GitHub gives one
    pub fn newest(&self) -> Result<(String, String, String)> {
        let api = |path: &str| fetch_json(&format!("https://api.github.com/repos/{OWNER}/{path}"));
        match self.source {
            Repository(repository, _) => {
                let answer = api(&format!("{repository}/commits/HEAD"))?;
                let version = answer.text("sha");
                if version.is_empty() {
                    return Err("GitHub does not tell the newest version".into());
                }
                Ok((version.into(), format!("https://codeload.github.com/{OWNER}/{repository}/tar.gz/{version}"), String::new()))
            }
            Android(repository, _) => {
                // Betas count: some apps have no other release.
                let releases = api(&format!("{repository}/releases?per_page=10"))?;
                let found = releases.list().iter().filter(|release| !release.flag("draft", false)).find_map(|release| {
                    let file = release.get("assets")?.list().iter().find(|file| file.text("name").ends_with(".apk"))?;
                    let checksum = file.text("digest").trim_start_matches("sha256:");
                    Some((release.text("tag_name").to_string(), file.text("browser_download_url").to_string(), checksum.to_string()))
                });
                found.ok_or_else(|| "there is no release to download".into())
            }
            Site(address) => Ok((address.into(), String::new(), String::new())),
        }
    }

    /// Downloads the app into `place`. The answer is the folder with its page.
    fn download(&self, address: &str, checksum: &str, place: &Path) -> Result<PathBuf> {
        let (file, mut files) = (place.join("download"), place.join("files"));
        recipes::download(address, checksum, &file)?;
        fs::create_dir(&files).map_err(|error| error.to_string())?;
        run(program(&["bsdtar", "-xf"]).arg(&file).arg("-C").arg(&files))?;
        let folder = match self.source {
            Repository(_, folder) => {
                // GitHub puts everything in one folder.
                let mut inside = fs::read_dir(&files).map_err(|error| error.to_string())?.flatten();
                files = inside.find(|entry| entry.path().is_dir()).ok_or("the download is empty")?.path();
                folder
            }
            Android(_, folder) => folder,
            Site(_) => "",
        };
        let www = files.join(folder);
        if www.join(self.page).is_file() { Ok(www) } else { Err("the download has no page to open".into()) }
    }

    fn install(&self) -> Result {
        let error = |error: std::io::Error| error.to_string();
        let missing = |package: &&&str| !crate::output(20, &["pacman", "-Q", package]).0;
        let missing: Vec<&str> = PACKAGES.iter().filter(missing).copied().collect();
        if !missing.is_empty() {
            say("==> Installing the web engine...");
            run(program(&["sudo", "/usr/local/sbin/ashlar-updater", "install"]).args(missing))?;
        }
        let (folder, www) = (self.folder(), self.folder().join("www"));
        let (version, address, checksum) = self.newest()?;
        if !matches!(self.source, Site(_)) {
            if www.is_dir() && fs::read_to_string(folder.join("version")).is_ok_and(|old| old == version) {
                say(&format!("{} is already up to date.", self.name));
                return Ok(());
            }
            say(&format!("==> Downloading {}...", self.name));
            let place = Workplace::new(&folder)?;
            let new = self.download(&address, &checksum, &place.0)?;
            if www.exists() {
                fs::rename(&www, place.0.join("old")).map_err(error)?;
            }
            fs::rename(new, &www).map_err(error)?;
        }
        write(&folder.join("version"), &version)?;
        let (id, window) = (self.id, self.window_id());
        let text = format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec=ashlar-webapp run {id}\nIcon={}\n\
             Categories={};\nStartupWMClass={window}\n",
            self.name,
            self.icon(),
            self.category
        );
        write(&self.launcher(), &text)
    }
}

/// Installs the app if it was opened for the first time: some have a tile and a launcher from the start. False if it
/// is not there after that.
pub fn get_ready(app: &WebApp) -> bool {
    app.installed() || download_first(app.id, app.name, || app.installed(), |_| app.install())
}

pub fn installed(id: &str) -> bool {
    app(id).is_ok_and(WebApp::installed)
}

pub fn install(id: &str) -> Result {
    app(id)?.install()
}

/// Saved games and settings stay in <id>/data, for when the app is installed again.
pub fn remove(id: &str) -> Result {
    let app = app(id)?;
    [app.folder().join("www"), app.folder().join("version"), app.launcher()].iter().try_for_each(|file| delete(file))?;
    // The launcher that came with AshlarOS would show up again. The user's own replaces it.
    if Path::new("/usr/share/applications").join(format!("{}.desktop", app.window_id())).exists() {
        write(&app.launcher(), &format!("[Desktop Entry]\nType=Application\nName={}\nHidden=true\n", app.name))?;
    }
    Ok(())
}

pub fn update_all() -> bool {
    let mut all_worked = true;
    for app in APPS.iter().filter(|app| app.installed()) {
        if let Err(error) = app.install() {
            say(&format!("Could not update {}: {error}", app.id));
            all_worked = false;
        }
    }
    all_worked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_files_of_the_app_only() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let www = place.0.join("www");
        for (file, text) in [("www/index.html", "page"), ("www/js/a.js", "code"), ("www/a b.txt", "x"), ("private.txt", "private")] {
            write(&place.0.join(file), text).unwrap();
        }
        std::os::unix::fs::symlink(place.0.join("private.txt"), www.join("link.txt")).unwrap();
        let find = |path| file_for(&www, "index.html", path);
        for (path, file) in [("/", "index.html"), ("", "index.html"), ("/js/a.js", "js/a.js"), ("/settings", "index.html"), ("/a%20b.txt", "a b.txt")] {
            assert_eq!(find(path), Some(www.join(file)), "{path}");
        }
        for path in ["/../private.txt", "/%2e%2e/private.txt", "/js/%2E%2E/%2e./private.txt", "/link.txt", "/missing.png", "//etc/passwd.x"] {
            assert_eq!(find(path), None, "{path}");
        }
    }

    #[test]
    fn names_windows_and_files() {
        assert_eq!(app("hex-isle-3d").unwrap().window_id(), "io.github.wilsonsamiano.HexIsle3d");
        assert_eq!(app("stencil").unwrap().address(), "ashlar-app://stencil/");
        assert_eq!(content_type(Path::new("x.WASM")), "application/wasm");
        assert_eq!(without_percents("%41%zz%4"), "A%zz%4");
    }
}
