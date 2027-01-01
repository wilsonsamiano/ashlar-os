//! Brightguard and Ember OS: downloading them from their releases on GitHub, and starting them

use crate::brave::Notice;
use crate::json::{Json, object};
use crate::recipes::{self, Result, Workplace, delete, download_telling, fetch_json, is_program, program, say, write};
use crate::wayfire::Wayfire;
use crate::{home, runtime_dir};
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const RELEASES: &str = "https://api.github.com/repos/wilsonsamiano/emberos/releases";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Game {
    Brightguard,
    Ember,
}

pub const GAMES: [Game; 2] = [Game::Brightguard, Game::Ember];

impl Game {
    pub fn named(id: &str) -> Option<Game> {
        GAMES.into_iter().find(|game| game.id() == id)
    }

    /// Its name in commands and in the list of removed apps. The names of its windows start with it, too.
    pub fn id(self) -> &'static str {
        match self {
            Game::Brightguard => "brightguard",
            Game::Ember => "ember",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Game::Brightguard => "Brightguard",
            Game::Ember => "Ember OS",
        }
    }
}

/// Which way the screen is held while the game runs
#[derive(Clone, PartialEq, Debug)]
pub enum Turn {
    /// As it is, and it may turn
    Follow,
    /// Upright, for controllers that hold the tablet: "90" or "270", or what Settings says
    Portrait(Option<String>),
}

/// What follows `launch <game>`. The last word about the screen counts.
pub fn turn(words: &[&str]) -> Turn {
    let (mut portrait, mut transform) = (false, None);
    let mut words = words.iter();
    while let Some(word) = words.next() {
        match *word {
            "--portrait" => portrait = true,
            "--landscape" | "--follow" => portrait = false,
            "--transform" => {
                if let Some(angle) = words.next() {
                    transform = Some(angle.to_string());
                    portrait = true;
                }
            }
            _ => {}
        }
    }
    if portrait { Turn::Portrait(transform) } else { Turn::Follow }
}

/// Where everything is. The tests have a place of their own.
pub struct Places {
    releases: String,
    /// What was downloaded
    games: PathBuf,
    /// What came with the system
    system_brightguard: PathBuf,
    system_ember: PathBuf,
    ember_touch: PathBuf,
    settings: PathBuf,
    saves: PathBuf,
    runtime: PathBuf,
    /// AshlarOS's own programs
    tools: PathBuf,
    notify: PathBuf,
    /// False in the tests, or they would reach for the windows of whoever runs them
    desktop: bool,
}

impl Default for Places {
    fn default() -> Self {
        Places {
            releases: RELEASES.into(),
            games: home(".local/share/ashlar-games"),
            system_brightguard: "/usr/local/bin/brightguard".into(),
            system_ember: "/opt/emberos".into(),
            ember_touch: "/usr/lib/ashlar/libashlar-ember-touch.so".into(),
            settings: home(".config/ashlar/settings.json"),
            saves: home(".local/share/brightguard"),
            runtime: runtime_dir(),
            tools: "/usr/local/bin".into(),
            notify: "notify-send".into(),
            desktop: true,
        }
    }
}

fn ember_in(folder: &Path) -> Option<PathBuf> {
    // AppRun is in the released package, and sets the paths that Ember needs.
    let names = ["AppRun", "ember", "ember-launcher", "bin/ember", "Ember", "run.sh"];
    names.iter().map(|name| folder.join(name)).find(|file| is_program(file))
}

/// The newest Linux build in this release: its number, and the file
fn newest_brightguard(release: &Json) -> Option<(u32, &Json)> {
    let builds = release.get("assets").map(Json::list).unwrap_or_default().iter().filter_map(|file| {
        let number = file.text("name").strip_prefix("brightguard-")?.strip_suffix("-linux-x86_64")?;
        Some((number.parse().ok()?, file))
    });
    builds.max_by_key(|(number, _)| *number)
}

/// The package in the newest release that has one
fn newest_ember(releases: &Json) -> Option<&Json> {
    let files = releases.list().iter().flat_map(|release| release.get("assets").map(Json::list).unwrap_or_default());
    let mut files = files.filter(|file| file.text("name").starts_with("ember-desktop-"));
    files.find(|file| file.text("name").ends_with("-linux-x86_64.tar.gz"))
}

fn rename(from: &Path, to: &Path) -> Result {
    fs::rename(from, to).map_err(|error| format!("{}: {error}", to.display()))
}

/// The game's window, or that of one of Ember's small games. Not by title: a terminal's can have the same words in it.
fn window_of(game: Game, views: &Json) -> Option<Json> {
    let ours = |view: &&Json| view.text("type") == "toplevel" && view.text("app-id").to_lowercase().starts_with(game.id());
    views.list().iter().find(ours)?.get("id").cloned()
}

/// Makes the game's window fill the screen. False when it has none yet.
fn fill_screen(game: Game, desktop: &mut Wayfire, in_front: bool) -> bool {
    let views = desktop.call("window-rules/list-views", object([]));
    let Some(id) = views.and_then(|views| window_of(game, &views)) else { return false };
    if in_front {
        desktop.call("wm-actions/set-minimized", object([("view_id", id.clone()), ("state", Json::Bool(false))]));
        desktop.call("window-rules/focus-view", object([("id", id.clone())]));
    }
    desktop.call("wm-actions/set-fullscreen", object([("view_id", id), ("state", Json::Bool(true))]));
    true
}

impl Places {
    pub fn find(&self, game: Game) -> Option<PathBuf> {
        match game {
            Game::Brightguard => {
                [self.games.join("brightguard"), self.system_brightguard.clone()].into_iter().find(|file| is_program(file))
            }
            Game::Ember => ember_in(&self.games.join("emberos")).or_else(|| ember_in(&self.system_ember)),
        }
    }

    /// Which way is upright, from Settings
    fn upright(&self) -> &'static str {
        let settings = fs::read_to_string(&self.settings).ok().and_then(|text| Json::parse(&text));
        let key = "portrait_game_transform";
        let turned = settings.is_some_and(|all| all.text(key) == "270" || all.number(key) == Some(270.0));
        if turned { "270" } else { "90" }
    }

    pub fn status(&self) -> String {
        let path = |game| self.find(game).map(|file| file.to_string_lossy().into_owned()).unwrap_or_default();
        let (brightguard, ember) = (path(Game::Brightguard), path(Game::Ember));
        object([
            ("brightguard", brightguard.as_str().into()),
            ("ember", ember.as_str().into()),
            ("portrait_transform", self.upright().into()),
        ])
        .pretty()
    }

    /// Downloads the newest version. The one that is there stays until the new one is complete.
    pub fn update(&self, game: Game) -> Result {
        self.update_telling(game, &mut |_| {})
    }

    /// The same, and tells how many percent are downloaded.
    fn update_telling(&self, game: Game, tell: &mut dyn FnMut(u64)) -> Result {
        say(&format!("==> Looking for the newest {}...", game.name()));
        let place = Workplace::new(&self.games)?;
        match game {
            Game::Brightguard => {
                let release = fetch_json(&format!("{}/tags/brightguard", self.releases))?;
                let (number, file) = newest_brightguard(&release).ok_or("there is no Brightguard for this device in its release")?;
                say(&format!("==> Downloading build {number}..."));
                let new = place.0.join("brightguard");
                download_telling(file, &new, tell)?;
                fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).map_err(|error| error.to_string())?;
                rename(&new, &self.games.join("brightguard"))?;
                write(&self.games.join("brightguard.build"), &number.to_string())?;
            }
            Game::Ember => {
                let releases = fetch_json(&format!("{}?per_page=15", self.releases))?;
                let file = newest_ember(&releases).ok_or("there is no Ember OS for this device in its releases")?;
                say(&format!("==> Downloading {}...", file.text("name")));
                let packed = place.0.join("ember.tar.gz");
                download_telling(file, &packed, tell)?;
                self.install_ember(&packed, &place.0)?;
            }
        }
        say(&format!("==> {} is up to date.", game.name()));
        Ok(())
    }

    fn install_ember(&self, packed: &Path, place: &Path) -> Result {
        let mut new = place.join("new");
        fs::create_dir(&new).map_err(|error| error.to_string())?;
        recipes::run(program(&["tar", "-xzf"]).arg(packed).arg("-C").arg(&new))?;
        // The package has everything in one folder.
        let inside: Vec<PathBuf> = fs::read_dir(&new).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
        if let [folder] = &inside[..]
            && folder.is_dir()
        {
            new = folder.clone();
        }
        ember_in(&new).ok_or("the download has no Ember OS in it")?;
        let (installed, old) = (self.games.join("emberos"), place.join("old"));
        if fs::symlink_metadata(&installed).is_ok() {
            rename(&installed, &old)?;
        }
        rename(&new, &installed).inspect_err(|_| {
            let _ = fs::rename(&old, &installed);
        })?;
        delete(&old)
    }

    /// `update`, for these games or for all that are here: the others are downloaded when they are first opened. False
    /// when one did not work.
    pub fn update_all(&self, wanted: &[&str], removed: &[String]) -> bool {
        let every = GAMES.iter().map(|game| game.id()).filter(|id| !removed.iter().any(|app| app == id));
        let every: Vec<&str> = every.filter(|id| Game::named(id).is_some_and(|game| self.find(game).is_some())).collect();
        let wanted = if wanted.is_empty() { &every } else { wanted };
        let mut worked = true;
        for id in wanted {
            let done = Game::named(id).ok_or_else(|| "there is no such game".to_string()).and_then(|game| self.update(game));
            if let Err(error) = done {
                eprintln!("ashlar-games: {id}: {error}");
                worked = false;
            }
        }
        worked
    }

    fn tell(&self, title: &str, text: &str, seconds: u32) {
        let time = (seconds * 1000).to_string();
        let _ = Command::new(&self.notify).args(["-t", &time, title, text]).stdin(Stdio::null()).status();
    }

    /// Runs one of AshlarOS's own programs to its end.
    fn tool(&self, name: &str, words: &[&str]) {
        let _ = Command::new(self.tools.join(name)).args(words).stdin(Stdio::null()).status();
    }

    /// Home closed itself and the taskbar to start the game, so without it the screen would stay empty. The desktop
    /// has neither to bring back.
    fn back_home(&self) {
        if !self.runtime.join("ashlar-desktop-mode").exists() {
            self.tool("ashlar-home", &["open"]);
        }
    }

    fn command(&self, game: Game, file: &Path) -> Command {
        let mut command = Command::new(file);
        command.current_dir(file.parent().unwrap_or(Path::new("/")));
        command.envs([
            ("SDL_VIDEODRIVER", "wayland"),
            // They fill the screen, and asking GTK for a title bar can keep Brightguard from ever showing its window.
            ("SDL_VIDEO_WAYLAND_ALLOW_LIBDECOR", "0"),
            ("SDL_JOYSTICK_HIDAPI", "1"),
            ("SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD", "1"),
        ]);
        command.env("BRIGHTGUARD_SAVES", &self.saves);
        if game == Game::Ember {
            // It ignores taps on its window unless it is the one that made it fullscreen.
            command.arg("--fullscreen");
            if self.ember_touch.is_file() {
                let mut libraries = self.ember_touch.clone().into_os_string();
                if let Some(others) = std::env::var_os("LD_PRELOAD").filter(|others| !others.is_empty()) {
                    libraries.push(":");
                    libraries.push(others);
                }
                command.env("LD_PRELOAD", libraries);
            }
        }
        command
    }

    /// Starts the game, downloading it first if it is not there, and waits until it was closed. The answer is its exit
    /// code.
    pub fn launch(&self, game: Game, turn: &Turn) -> u8 {
        // Held until the game closes, so a second tap can't download or start it twice.
        let lock = File::create(self.runtime.join(format!("ashlar-games-{}.lock", game.id())));
        if lock.as_ref().is_ok_and(|lock| lock.try_lock().is_err()) {
            if !(self.desktop && fill_screen(game, &mut Wayfire::default(), true)) {
                self.tell(&format!("{} is on its way", game.name()), "It is still downloading or starting.", 5);
            }
            return 0;
        }
        let Some(file) = self.find(game).or_else(|| self.first_download(game)) else {
            self.back_home();
            return 1;
        };
        // Ctrl+C ends the game, too. Everything after it still has to be done.
        crate::stop_on_signals();
        if let Turn::Portrait(angle) = turn {
            self.tool("ashlar-autorotate", &["game-portrait-enter", angle.as_deref().unwrap_or(self.upright())]);
        }
        let _ = fs::create_dir_all(&self.saves);
        let code = match self.command(game, &file).spawn() {
            Ok(running) => self.wait(game, running),
            Err(error) => {
                eprintln!("ashlar-games: {}: {error}", file.display());
                self.tell(&format!("{} did not start", game.name()), &error.to_string(), 5);
                1
            }
        };
        if let Turn::Portrait(_) = turn {
            self.tool("ashlar-autorotate", &["game-portrait-exit"]);
        }
        self.back_home();
        code
    }

    fn first_download(&self, game: Game) -> Option<PathBuf> {
        let mut notice = Notice::new(&self.notify);
        notice.downloading(game.name(), 0);
        if self.desktop {
            std::thread::sleep(Duration::from_millis(400)); // Home is still closing
        }
        self.back_home();
        let done = self.update_telling(game, &mut |percent| notice.downloading(game.name(), percent));
        if let Err(error) = &done {
            eprintln!("ashlar-games: {error}");
            notice.failed(game.name());
            return None;
        }
        notice.show(&format!("{} is ready", game.name()), "It is opening now.", None, 3);
        if !self.runtime.join("ashlar-desktop-mode").exists() {
            self.tool("ashlar-home", &["close"]);
        }
        self.find(game)
    }

    fn wait(&self, game: Game, mut running: Child) -> u8 {
        // Wayfire's window rules cannot set fullscreen, so ask once the window appears.
        let mut desktop = Wayfire::default();
        for _ in 0..if self.desktop { 80 } else { 0 } {
            if !matches!(running.try_wait(), Ok(None)) || fill_screen(game, &mut desktop, false) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        drop(desktop);
        running.wait().ok().and_then(|status| status.code()).and_then(|code| code.try_into().ok()).unwrap_or(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(file: &Path, text: &str) {
        write(file, &format!("#!/bin/sh\n{text}\n")).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A tablet without any game and without internet. Every program that is started writes a line into `log`.
    fn tablet() -> (Workplace, Places) {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let at = |name: &str| place.0.join(name);
        for name in ["ashlar-home", "ashlar-autorotate", "notify"] {
            script(&at(name), "echo \"$(basename \"$0\") $*\" >> \"$(dirname \"$0\")/log\"");
        }
        fs::create_dir(at("run")).unwrap();
        let places = Places {
            releases: "https://127.0.0.1:1".into(),
            games: at("games"),
            system_brightguard: at("system/brightguard"),
            system_ember: at("system/emberos"),
            ember_touch: at("touch.so"),
            settings: at("settings.json"),
            saves: at("saves"),
            runtime: at("run"),
            tools: at(""),
            notify: at("notify"),
            desktop: false,
        };
        (place, places)
    }

    fn log(place: &Workplace) -> Vec<String> {
        fs::read_to_string(place.0.join("log")).unwrap_or_default().lines().map(String::from).collect()
    }

    /// A game that writes down how it was started
    const PRETEND: &str = "echo \"$* | $PWD | $LD_PRELOAD | $SDL_VIDEO_WAYLAND_ALLOW_LIBDECOR | $BRIGHTGUARD_SAVES\" > \"$BRIGHTGUARD_SAVES/started\"; exit 7";

    #[test]
    fn finds_the_released_package_and_prefers_the_downloaded_one() {
        let (_place, places) = tablet();
        assert_eq!((places.find(Game::Ember), places.find(Game::Brightguard)), (None, None));
        for folder in [&places.system_ember, &places.games.join("emberos")] {
            write(&folder.join("AppRun"), "not a program").unwrap();
            script(&folder.join("ember"), "");
            assert_eq!(places.find(Game::Ember), Some(folder.join("ember")));
            script(&folder.join("AppRun"), "");
            assert_eq!(places.find(Game::Ember), Some(folder.join("AppRun")));
        }
        script(&places.system_brightguard, "");
        assert_eq!(places.find(Game::Brightguard), Some(places.system_brightguard.clone()));
    }

    #[test]
    fn a_failed_download_says_so_and_returns_home() {
        let (place, places) = tablet();
        assert_eq!(places.launch(Game::Ember, &Turn::Portrait(None)), 1);
        let log = log(&place);
        assert!(log[0].contains("Downloading Ember OS") && log[2].contains("Ember OS could not be downloaded"), "{log:?}");
        assert_eq!([&log[1], &log[3]], ["ashlar-home open"; 2]); // Home stays there meanwhile, and after it
        assert!(!places.update_all(&["pong"], &[]));
        assert!(places.update_all(&[], &[])); // an update does not bring a game that was never opened
        script(&places.system_brightguard, "");
        assert!(!places.update_all(&[], &[]));
        assert!(places.update_all(&[], &["brightguard".into()]));
    }

    #[test]
    fn starts_each_game_as_it_needs_it() {
        let (place, places) = tablet();
        write(&places.ember_touch, "").unwrap();
        script(&places.system_brightguard, PRETEND);
        script(&places.system_ember.join("AppRun"), PRETEND);
        let started = || fs::read_to_string(places.saves.join("started")).unwrap();
        let (saves, touch) = (places.saves.display(), places.ember_touch.display());

        assert_eq!(places.launch(Game::Brightguard, &Turn::Follow), 7);
        assert_eq!(started(), format!(" | {} |  | 0 | {saves}\n", place.0.join("system").display()));
        assert_eq!(log(&place), ["ashlar-home open"]); // and nothing turned the screen

        write(&places.runtime.join("ashlar-desktop-mode"), "").unwrap();
        assert_eq!(places.launch(Game::Ember, &Turn::Portrait(Some("270".into()))), 7);
        assert_eq!(started(), format!("--fullscreen | {} | {touch} | 0 | {saves}\n", places.system_ember.display()));
        assert_eq!(log(&place)[1..], ["ashlar-autorotate game-portrait-enter 270", "ashlar-autorotate game-portrait-exit"]);
    }

    #[test]
    fn a_second_tap_does_not_start_it_twice() {
        let (place, places) = tablet();
        script(&places.system_brightguard, PRETEND);
        let lock = File::create(places.runtime.join("ashlar-games-brightguard.lock")).unwrap();
        lock.lock().unwrap();
        assert_eq!(places.launch(Game::Brightguard, &Turn::Follow), 0);
        assert!(!places.saves.join("started").exists());
        assert!(log(&place).iter().all(|line| line.starts_with("notify")));
    }

    #[test]
    fn follows_the_screen_unless_told_otherwise() {
        let angle = |angle: &str| Turn::Portrait(Some(angle.into()));
        assert_eq!((turn(&[]), turn(&["--landscape"]), turn(&["--follow"])), (Turn::Follow, Turn::Follow, Turn::Follow));
        assert_eq!((turn(&["--portrait"]), turn(&["--transform", "270"])), (Turn::Portrait(None), angle("270")));
        assert_eq!((turn(&["--transform"]), turn(&["--portrait", "--follow"])), (Turn::Follow, Turn::Follow));
    }

    #[test]
    fn upright_is_what_settings_says() {
        let (_place, places) = tablet();
        for (text, angle) in [("", "90"), (r#"{"portrait_game_transform":"270"}"#, "270"), (r#"{"portrait_game_transform":270}"#, "270"), (r#"{"portrait_game_transform":"45"}"#, "90")] {
            write(&places.settings, text).unwrap();
            assert_eq!(places.upright(), angle, "{text}");
        }
        assert_eq!(places.status(), "{\n  \"brightguard\": \"\",\n  \"ember\": \"\",\n  \"portrait_transform\": \"90\"\n}\n");
    }

    #[test]
    fn picks_the_newest_build() {
        let release = r#"{"assets":[{"name":"brightguard-99-linux-x86_64"},{"name":"brightguard-123-linux-x86_64"},
            {"name":"brightguard-124-linux-aarch64"},{"name":"brightguard-x-linux-x86_64"}]}"#;
        assert_eq!(newest_brightguard(&Json::parse(release).unwrap()).unwrap().0, 123);
        assert!(newest_brightguard(&Json::Null).is_none());
        let releases = r#"[{"assets":[{"name":"ember-flasher-linux-x86_64.tar.gz"}]},{},{"assets":[{"name":"ember-desktop-2-linux-x86_64.tar.gz"}]},
            {"assets":[{"name":"ember-desktop-1-linux-x86_64.tar.gz"}]}]"#;
        assert_eq!(newest_ember(&Json::parse(releases).unwrap()).unwrap().text("name"), "ember-desktop-2-linux-x86_64.tar.gz");
    }

    #[test]
    fn a_new_ember_replaces_the_old_one_only_when_it_is_complete() {
        let (place, places) = tablet();
        let installed = places.games.join("emberos");
        write(&installed.join("old-file"), "").unwrap();
        let pack = |name: &str| {
            let work = place.0.join(format!("work-{name}"));
            fs::create_dir(&work).unwrap();
            let packed = work.join("ember.tar.gz");
            recipes::run(program(&["tar", "-czf"]).arg(&packed).arg("-C").arg(place.0.join(name)).arg(".")).unwrap();
            places.install_ember(&packed, &work)
        };
        write(&place.0.join("wrong/ember-1/README"), "").unwrap();
        assert!(pack("wrong").is_err());
        assert!(installed.join("old-file").exists());
        script(&place.0.join("right/ember-2/AppRun"), "");
        pack("right").unwrap();
        assert!(installed.join("AppRun").exists() && !installed.join("old-file").exists());
        script(&place.0.join("flat/AppRun"), "");
        write(&place.0.join("flat/usr/file"), "").unwrap();
        pack("flat").unwrap();
        assert!(installed.join("usr/file").exists());
    }

    #[test]
    fn knows_its_own_window() {
        let views = r#"[{"id":1,"type":"toplevel","app-id":"foot","title":"fix ember"},{"id":2,"type":"background","app-id":"ember"},
            {"id":3,"type":"toplevel","app-id":"ember-brightguard","title":""}]"#;
        let views = Json::parse(views).unwrap();
        assert_eq!(window_of(Game::Ember, &views), Some(Json::Number(3.0)));
        assert_eq!(window_of(Game::Brightguard, &views), None);
    }
}
