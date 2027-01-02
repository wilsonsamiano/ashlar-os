//! What `ashlar-ctl` can do. It operates the tablet for shortcuts, for the AIs, and for whoever comes in from outside.

use crate::device::Device;
use crate::json::{Json, object};
use crate::power::ChargeLimit;
use crate::recipes::program;
use crate::snapshots::{Snapshots, mount_card};
use crate::wayfire::Wayfire;
use crate::{browser, clipboard, clock, detached, home, media, output, screens, sound, quote_word, remote, runtime_dir, settings, tell_shell, used_memory, whole_memory};
use std::fs::{self, File};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const SOUND: &str = "@DEFAULT_AUDIO_SINK@";
const BIN: &str = "/usr/local/bin";

pub const USAGE: &str = "Usage: ashlar-ctl <command>
  status | ram | screen-size | screenshot [file|save]
  click <x> <y> [right] | doubleclick <x> <y> | move <x> <y> | scroll [up|down] [steps] | type <text> | key <alt+F4>
  home | start | rail | switcher | cascade | desktop | blackout [open|close|toggle] | lock | super
  snap <left|right|max> [window] | fullscreen <window> | show-desktop
  rotate | gamemode [enter|exit] | screens [next|extend|same|only]
  volume [get|set <percent>|up|down|mute] | microphone [on|off|toggle] | equalizer [on|off] | brightness [get|set <percent>|up|down]
  media <play-pause|stop|next|previous> | refresh | mail | charge-limit [80|full]
  browser [url <address>] | youtube [search <words>] | games | keyboard | update | power <reboot|poweroff|suspend>
  reload [all|css|wayfire|shell|gestures|autorotate|prism-bar] | rebuild | snapshot [note] | rollback";

/// The exit code. An error is a text for whoever asked.
type Done = Result<u8, String>;

// ---- Reaching the desktop

/// The first file in this folder with such a name
fn first(folder: &Path, start: &str, end: &str) -> Option<String> {
    let names = fs::read_dir(folder).ok()?.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned());
    names.filter(|name| name.starts_with(start) && name.ends_with(end) && !name.ends_with(".lock")).min()
}

/// What programs need to reach the desktop, as far as `known` does not have it already
fn desktop_settings(known: impl Fn(&str) -> Option<String>, runtime: &Path) -> Vec<(&'static str, String)> {
    let known = |name: &str| known(name).filter(|value| !value.is_empty());
    let in_runtime = |name: &str| runtime.join(name).to_string_lossy().into_owned();
    let mut settings = vec![("XDG_RUNTIME_DIR", runtime.to_string_lossy().into_owned()), ("YDOTOOL_SOCKET", in_runtime(".ydotool_socket"))];
    if known("WAYLAND_DISPLAY").is_none() {
        settings.push(("WAYLAND_DISPLAY", first(runtime, "wayland-", "").unwrap_or("wayland-0".into())));
    }
    if known("DBUS_SESSION_BUS_ADDRESS").is_none() && runtime.join("bus").exists() {
        settings.push(("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", in_runtime("bus"))));
    }
    if known("XDG_CURRENT_DESKTOP").is_none() {
        settings.push(("XDG_CURRENT_DESKTOP", "wayfire:GNOME".into()));
    }
    // That of a desktop which has ended leads nowhere.
    if known("WAYFIRE_SOCKET").is_none_or(|socket| !Path::new(&socket).exists())
        && let Some(socket) = first(runtime, "wayfire-", ".socket")
    {
        settings.push(("WAYFIRE_SOCKET", in_runtime(&socket)));
    }
    // Without a language, as in some services, `wtype` refuses every letter like é.
    if ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|name| known(name).is_none()) {
        settings.push(("LC_CTYPE", "C.UTF-8".into()));
    }
    let own = [".local/bin", ".antigravity/bin", ".grok/bin", ".opencode/bin", ".npm-global/bin"];
    let mut path: Vec<String> = own.iter().map(|folder| home(folder).to_string_lossy().into_owned()).collect();
    path.push(known("PATH").unwrap_or("/usr/local/bin:/usr/bin:/bin".into()));
    settings.push(("PATH", path.join(":")));
    settings
}

/// Makes this program, and all that it starts, part of the desktop, also when it was started from outside.
///
/// # Safety
/// No other thread may run yet.
pub unsafe fn join_desktop() {
    let mut runtime = runtime_dir();
    if !runtime.exists() && Path::new("/run/user/1000").exists() {
        runtime = PathBuf::from("/run/user/1000");
    }
    for (name, value) in desktop_settings(|name| std::env::var(name).ok(), &runtime) {
        // SAFETY: the caller promises that no other thread could read it at the same time.
        unsafe { std::env::set_var(name, value) };
    }
}

// ---- Starting programs

fn tool(name: &str) -> String {
    format!("{BIN}/{name}")
}

/// Runs a program to its end.
fn run(words: &[&str]) -> Done {
    let status = program(words).stdin(Stdio::null()).status().map_err(|error| format!("{}: {error}", words[0]))?;
    Ok(status.code().and_then(|code| code.try_into().ok()).unwrap_or(1))
}

/// Becomes this program, so that nothing waits for it in vain.
fn become_program(words: &[&str], more: &[&str]) -> Done {
    Err(format!("{}: {}", words[0], program(words).args(more).exec()))
}

/// Starts a program that goes on when this one has ended.
fn start(command: &mut Command) -> Done {
    let name = command.get_program().to_string_lossy().into_owned();
    detached(command.stdin(Stdio::null())).spawn().map(|_| 0).map_err(|error| format!("{name}: {error}"))
}

/// The same for one that has nothing to say here
fn start_quietly(name: &str, words: &[&str]) -> Done {
    start(Command::new(tool(name)).args(words).stdout(Stdio::null()).stderr(Stdio::null()))
}

/// Ends one of AshlarOS's programs, and starts it again.
fn restart(name: &str) -> Done {
    // Linux keeps only 15 letters of the name.
    run(&["pkill", "-x", &name[..name.len().min(15)]])?;
    start_quietly(name, &[])
}

// ---- What the tablet is like

/// Width and height of the screen in points, from what `wlr-randr` prints
fn screen_size(printed: &str) -> Option<(f64, f64)> {
    let (mut mode, mut scale, mut turned) = (None, 1.0, false);
    for line in printed.lines() {
        // The next screen starts at the edge.
        if !line.starts_with(' ') && mode.is_some() {
            break;
        }
        let line = line.trim();
        if line.contains(" px") && line.contains("current") {
            let (width, height) = line.split_whitespace().next()?.split_once('x')?;
            mode = Some((width.parse::<f64>().ok()?, height.parse::<f64>().ok()?));
        } else if let Some(value) = line.strip_prefix("Scale:") {
            scale = value.trim().parse().ok().filter(|scale| *scale > 0.0)?;
        } else if let Some(value) = line.strip_prefix("Transform:") {
            turned = value.trim().ends_with("90") || value.trim().ends_with("270");
        }
    }
    let (width, height) = mode?;
    let (width, height) = ((width / scale).round(), (height / scale).round());
    Some(if turned { (height, width) } else { (width, height) })
}

fn screen() -> Json {
    let (width, height) = screen_size(&output(5, &["wlr-randr"]).1).unwrap_or((1280.0, 853.0));
    object([("width", width.into()), ("height", height.into())])
}

fn memory() -> Json {
    let (used, whole) = (used_memory().unwrap_or(0) as f64, whole_memory().unwrap_or(0) as f64);
    object([("used_mb", used.into()), ("available_mb", (whole - used).into()), ("total_mb", whole.into())])
}

fn volume() -> String {
    output(5, &["wpctl", "get-volume", SOUND]).1
}

fn status() -> String {
    let version = fs::read_to_string("/etc/ashlar-version").unwrap_or("dev".into());
    object([
        ("os", format!("Ashlar OS ({})", Device::this().name()).as_str().into()),
        ("version", version.trim().into()),
        ("screen", screen()),
        ("ram", memory()),
        ("rotation_lock", output(5, &[&tool("ashlar-autorotate"), "status"]).1.as_str().into()),
        ("gamemode", runtime_dir().join("ashlar-gamemode").exists().into()),
        ("volume", volume().as_str().into()),
    ])
    .pretty()
}

// ---- Pointer and keyboard

/// A whole number, also when an AI writes it as 12.0
fn number(word: Option<&&str>, what: &str) -> Result<i64, String> {
    let number: Option<f64> = word.and_then(|word| word.parse().ok()).filter(|number: &f64| number.is_finite());
    number.map(|number| number.round() as i64).ok_or(format!("{what} has to be a number"))
}

fn pointer(command: &str, words: &[&str]) -> Done {
    let (x, y) = (number(words.first(), "x")?.to_string(), number(words.get(1), "y")?.to_string());
    let moved = run(&["ydotool", "mousemove", "--absolute", "-x", &x, "-y", &y])?;
    match command {
        "click" if words.get(2) == Some(&"right") => run(&["ydotool", "click", "0xC1"]),
        "click" => run(&["ydotool", "click", "0xC0"]),
        "doubleclick" => run(&["ydotool", "click", "0xC0", "0xC0"]),
        _ => Ok(moved),
    }
}

fn scroll(words: &[&str]) -> Done {
    let steps = if words.len() > 1 { number(words.get(1), "the steps")? } else { 3 };
    let down = words.first().is_none_or(|way| *way == "down");
    run(&["ydotool", "mousemove", "--wheel", "-x", "0", "-y", &if down { -steps } else { steps }.to_string()])
}

/// For the key of some keyboards: loads a page or a folder again. Few apps know that key, but most know F5.
fn refresh() -> Done {
    let front = crate::wayfire::windows().into_iter().find(|window| window.activated);
    if front.is_none_or(|window| clipboard::is_terminal(&window.app_id)) {
        return Ok(0); // It would only write something odd there.
    }
    run(&["wtype", "-k", "F5"])
}

/// The user's app for mails, or Gmail in the browser when there is none
fn open_mail() -> Done {
    let app = output(5, &["xdg-mime", "query", "default", "x-scheme-handler/mailto"]).1;
    match mail_app(&app) {
        Some(app) => start(Command::new("gtk-launch").arg(app)),
        None => open_address("https://mail.google.com"),
    }
}

/// A browser also says that it takes mail addresses, but would only show an empty window.
fn mail_app(launcher: &str) -> Option<&str> {
    let app = launcher.trim().trim_end_matches(".desktop");
    let browser = ["brave", "firefox", "chrom", "browser", "zen", "librewolf", "vivaldi"].iter().any(|name| app.to_lowercase().contains(name));
    (!app.is_empty() && !browser).then_some(app)
}

/// The words for `wtype` that press these keys together: "ctrl+shift+t"
fn keys(combination: &str) -> Result<Vec<String>, String> {
    let (held, last) = match combination.strip_suffix('+') {
        Some(held) => (held, "plus"),
        None => combination.rsplit_once('+').unwrap_or(("", combination)),
    };
    let mut holding = Vec::new();
    for name in held.split('+').map(str::trim).filter(|name| !name.is_empty()) {
        holding.push(match name.to_lowercase().as_str() {
            "ctrl" | "control" => "ctrl",
            "alt" => "alt",
            "shift" => "shift",
            "super" | "win" | "logo" | "meta" => "logo",
            // Pressing the rest without it could do anything.
            _ => return Err(format!("there is no key {name} to hold")),
        });
    }
    let (last, small) = (last.trim(), last.trim().to_lowercase());
    let key = match small.as_str() {
        "" => return Err("which key?".into()),
        "return" | "enter" => "Return",
        "esc" | "escape" => "Escape",
        "tab" => "Tab",
        "space" => "space",
        "backspace" => "BackSpace",
        "delete" | "del" => "Delete",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "home" => "Home",
        "end" => "End",
        "pageup" => "Page_Up",
        "pagedown" => "Page_Down",
        name if name.strip_prefix('f').is_some_and(|number| number.parse::<u8>().is_ok()) => &small.to_uppercase(),
        _ => last,
    };
    let pressed = holding.iter().flat_map(|name| ["-M", name]);
    let released = holding.iter().rev().flat_map(|name| ["-m", name]);
    Ok(pressed.chain(["-k", key]).chain(released).map(String::from).collect())
}

// ---- Windows

fn views(desktop: &mut Wayfire) -> Vec<Json> {
    let all = desktop.call("window-rules/list-views", object([]));
    let is_window = |view: &&Json| view.text("type") == "toplevel" && view.flag("mapped", true);
    all.iter().flat_map(Json::list).filter(is_window).cloned().collect()
}

/// The first window with this in the name of its app or in its title
fn named<'a>(windows: &'a [Json], name: &str) -> Option<&'a Json> {
    let name = name.to_lowercase();
    windows.iter().find(|view| ["app-id", "title"].iter().any(|key| view.text(key).to_lowercase().contains(&name)))
}

fn set(desktop: &mut Wayfire, what: &str, window: &Json, on: bool) -> bool {
    desktop.call(&format!("wm-actions/set-{what}"), object([("view_id", window.clone()), ("state", on.into())])).is_some()
}

/// Puts a window on one half of the screen, or on all of it: the named one, or the one in use.
fn snap(side: &str, name: Option<&str>) -> bool {
    let mut desktop = Wayfire::default();
    let Some(screen) = desktop.call("window-rules/get-focused-output", object([])) else { return false };
    let Some(output) = screen.get("info").and_then(|info| info.get("id")).cloned() else { return false };
    let windows = views(&mut desktop);
    let chosen = name.and_then(|name| named(&windows, name));
    let chosen = chosen.or_else(|| windows.iter().find(|view| view.flag("activated", false))).or(windows.first());
    let Some(window) = chosen.and_then(|view| view.get("id")).cloned() else { return false };
    set(&mut desktop, "minimized", &window, false);
    set(&mut desktop, "fullscreen", &window, false);
    // The places of ashlar-snap, so that the window gets its old size back when it is dragged off again
    let place = match side {
        "left" => "l",
        "right" => "r",
        _ => "c",
    };
    let words = object([("output_id", output), ("view_id", window.clone())]);
    let snapped = desktop.call(&format!("grid/slot_{place}"), words).is_some();
    desktop.call("window-rules/focus-view", object([("id", window)]));
    snapped
}

fn fullscreen(name: &str) -> bool {
    let mut desktop = Wayfire::default();
    let windows = views(&mut desktop);
    let window = named(&windows, name).and_then(|view| view.get("id"));
    window.is_some_and(|window| set(&mut desktop, "fullscreen", window, true))
}

/// Minimizes every window. The next time, it brings the same ones back.
fn show_desktop() -> Done {
    let mut desktop = Wayfire::default();
    let file = runtime_dir().join("ashlar-show-desktop.json");
    let windows = views(&mut desktop);
    let ids = |minimized: bool| -> Vec<Json> {
        windows.iter().filter(|view| view.flag("minimized", false) == minimized).filter_map(|view| view.get("id").cloned()).collect()
    };
    let visible = ids(false);
    if !visible.is_empty() {
        for window in &visible {
            set(&mut desktop, "minimized", window, true);
        }
        return fs::write(&file, Json::List(visible).to_string()).map(|()| 0).map_err(|error| error.to_string());
    }
    let hidden = ids(true);
    let before = fs::read_to_string(&file).ok().and_then(|text| Json::parse(&text)).unwrap_or(Json::Null);
    for window in before.list().iter().filter(|window| hidden.contains(window)) {
        set(&mut desktop, "minimized", window, false);
    }
    let _ = fs::remove_file(file);
    Ok(0)
}

// ---- Changing AshlarOS

fn is_desktop_mode() -> bool {
    runtime_dir().join("ashlar-desktop-mode").exists()
}

fn restart_shell(home_was_open: bool) -> Done {
    // Only the shell itself, and not an editor or a search with this name in its words
    const SHELL: &str = "^([^ ]*(bash|python3) )?/usr/local/bin/ashlar-shell";
    run(&["pkill", "-f", SHELL])?;
    // The old one removes its files at the end, and must not remove those of the new one.
    let pause = || std::thread::sleep(Duration::from_millis(100));
    for _ in 0..30 {
        if !output(5, &["pgrep", "-f", SHELL]).0 {
            break;
        }
        pause();
    }
    start_quietly("ashlar-shell-run", &[])?;
    for _ in 0..50 {
        pause();
        if runtime_dir().join("ashlar-shell.sock").exists() {
            break;
        }
    }
    if home_was_open { start_quietly("ashlar-home", &["open"]) } else { Ok(0) }
}

fn reload(what: &str) -> Done {
    let parts = ["css", "wayfire", "shell", "gestures", "autorotate", "prism-bar"];
    if what != "all" && !parts.contains(&what) {
        return Err(format!("there is no {what} to reload. It can be all, {}", parts.join(", ")));
    }
    let is = |part: &str| what == part || what == "all";
    let home_is_open = runtime_dir().join("ashlar-home.open").exists();
    if is("css") {
        tell_shell("css", "reload");
    }
    if is("wayfire") {
        touch(&home(".config/wayfire.ini"));
    }
    if is("shell") {
        restart_shell(home_is_open)?;
    }
    if is("gestures") {
        restart("ashlar-gestures")?;
    }
    if is("autorotate") {
        // An old monitor-sensor inherited the rotation lock and blocked the next start.
        run(&["pkill", "-f", "^monitor-sensor --accel"])?;
        restart("ashlar-autorotate")?;
    }
    // The new shell does not know that the taskbar was there. Home has none, and brings it back when it closes.
    if (is("prism-bar") || is("shell")) && is_desktop_mode() && !home_is_open {
        run(&[&tool("ashlar-prism-bar"), "close"])?;
        start_quietly("ashlar-prism-bar", &["open"])?;
    }
    println!("Reloaded {what}");
    Ok(0)
}

/// Wayfire reads its settings again when a program has had them open for writing.
fn touch(file: &Path) {
    let _ = File::options().append(true).open(file);
}

fn rebuild() -> Done {
    let code = run(&["sudo", "/usr/src/ashlar/build-native.sh", "/usr/src/ashlar", BIN, "/usr/lib/wayfire"])?;
    if code == 0 {
        for name in ["ashlar-gestures", "ashlar-palm", "ashlar-autobrightness", "ashlar-autorotate"] {
            restart(name)?;
        }
        println!("Rebuilt the Rust programs & Wayfire plugins (baseline x86-64)!");
    }
    Ok(code)
}

fn now() -> String {
    clock::text("%Y%m%d-%H%M%S")
}

fn roll_back() -> Done {
    let undone = Snapshots::default().roll_back(&now())?;
    // The rotation in wayfire.ini is that of back then.
    let _ = run(&[&tool("ashlar-autorotate"), "reapply"]);
    if let Some(folder) = undone.replaced {
        println!("What was replaced is in {}", folder.display());
    }
    if undone.rebuild {
        println!("The window effects changed, too: run `ashlar-ctl rebuild` and restart the device to undo them.");
    }
    if undone.pin_removed {
        println!("The older lock screen cannot read your PIN, so it was removed. SET IT AGAIN: Settings > Security & PIN.");
    }
    println!("Rolled back to {}", undone.snapshot.display());
    // By the program that was just put back
    become_program(&[&tool("ashlar-ctl"), "reload", "all"], &[])
}

// ---- Commands

fn open_address(address: &str) -> Done {
    if browser::show(address) {
        println!("Navigated Brave to {address}");
        return Ok(0);
    }
    println!("Launched Brave with {address}");
    start_quietly("ashlar-browser", &[address])
}

fn worked(done: bool) -> Done {
    Ok(u8::from(!done))
}

pub fn command(name: &str, words: &[&str]) -> Done {
    let word = |at: usize, otherwise: &'static str| words.get(at).copied().unwrap_or(otherwise);
    match (name, word(0, "")) {
        ("status", _) => print!("{}", status()),
        ("ram", _) => println!("{}", memory()),
        ("screen-size", _) => println!("{}", screen()),
        ("screenshot", "save") => return save_screenshot(),
        ("screenshot", _) => {
            let file = word(0, "/tmp/ashlar-screen.png");
            let code = run(&["grim", file])?;
            println!("{}", if code == 0 { file } else { "grim failed" });
            return Ok(code);
        }
        ("click" | "doubleclick" | "move", _) => return pointer(name, words),
        ("scroll", _) => return scroll(words),
        // After -- nothing is an option.
        ("type", _) => return run(&["wtype", "--", &words.join(" ")]),
        ("key", _) => {
            let keys = keys(word(0, "Return"))?;
            return run(&[&["wtype"], &keys.iter().map(String::as_str).collect::<Vec<_>>()[..]].concat());
        }
        ("snap", _) => return worked(snap(word(0, "left"), words.get(1).copied())),
        ("fullscreen", "") => return Err("which window?".into()),
        ("fullscreen", window) => return worked(fullscreen(window)),
        ("show-desktop", _) => return show_desktop(),
        // Like the key on Windows: the Start menu on the desktop, and Tile Home everywhere else
        ("super", _) => return become_program(&[&tool(if is_desktop_mode() { "ashlar-start" } else { "ashlar-home" }), "toggle"], &[]),
        ("super-nav", _) => {
            let way = word(0, "tab");
            if tell_shell("super-nav", way) {
                return Ok(0);
            }
            return match way {
                "left" | "right" => worked(snap(way, None)),
                "up" => worked(snap("max", None)),
                "tab" | "shift-tab" => start_quietly("ashlar-cascade", &["toggle"]),
                _ => Ok(0),
            };
        }
        ("home" | "start" | "rail" | "switcher" | "cascade" | "desktop" | "blackout", _) => {
            let words = if words.is_empty() { &["toggle"] } else { words };
            return start(Command::new(tool(&format!("ashlar-{name}"))).args(words));
        }
        ("lock", _) => return start(&mut Command::new(tool("ashlar-lock"))),
        ("reload", _) => return reload(word(0, "all")),
        ("charge-limit", choice) => {
            let limit = ChargeLimit::of_this_device().ok_or("This device cannot stop charging at 80 %, or its BIOS is too old for it.")?;
            match choice {
                "80" => limit.set(true)?,
                "full" => limit.set(false)?,
                "" | "status" => {}
                _ => return Err("Usage: sudo ashlar-ctl charge-limit <80|full>".into()),
            }
            println!("Charges to {} %", if limit.is_on() { ChargeLimit::STOPS_AT } else { 100 });
        }
        ("rebuild", _) => return rebuild(),
        ("snapshot", _) => {
            mount_card();
            let snapshots = Snapshots::default();
            println!("Snapshot saved: {}", snapshots.take(&now(), &words.join(" "))?.display());
            match snapshots.copy_to_card() {
                Ok(true) => println!("It is on the memory card, too."),
                Ok(false) => {}
                Err(error) => eprintln!("ashlar-ctl: it could not be copied to the memory card: {error}"),
            }
        }
        ("rollback", _) => return roll_back(),
        ("rotate", _) => return become_program(&[&tool("ashlar-autorotate")], if words.is_empty() { &["rotate"] } else { words }),
        ("gamemode", "" | "on" | "enter" | "portrait") => {
            return become_program(&[&tool("ashlar-autorotate"), "game-portrait-enter"], words.get(1..).unwrap_or_default());
        }
        ("gamemode", _) => return become_program(&[&tool("ashlar-autorotate"), "game-portrait-exit"], &[]),
        ("volume", "" | "get") => println!("{}", volume()),
        ("volume", "mute") => return run(&["wpctl", "set-mute", SOUND, "toggle"]),
        ("volume", "set") if words.len() > 1 => {
            let percent = percent(words[1]).trim_end_matches('%').parse().map_err(|_| format!("not a percentage: {}", words[1]))?;
            sound::set_volume(percent);
        }
        ("volume", way @ ("up" | "down")) => sound::step(way == "up"),
        ("microphone", what @ ("" | "on" | "off" | "toggle")) => return microphone(what),
        // What `ashlar-equalizer.service` runs
        ("equalizer", "run") => return Err(sound::run_equalizer().to_string()),
        // What `ashlar-voice.service` runs
        ("microphone", "run") => return Err(sound::run_voice().to_string()),
        ("equalizer", what @ ("on" | "off")) => {
            if !sound::turn_equalizer(what == "on") {
                return Err("the equalizer could not be switched".into());
            }
        }
        ("screens", what) => return arrange_screens(what),
        ("brightness", "set") if words.len() > 1 => return run(&["brightnessctl", "set", &percent(words[1])]),
        ("brightness", way @ ("up" | "down")) => return step_brightness(way == "up"),
        ("media", what) => return worked(media::press(what)?),
        ("refresh", _) => return refresh(),
        ("mail", _) => return open_mail(),
        ("brightness", "" | "get") => println!("{}", output(5, &["brightnessctl", "get"]).1),
        ("browser", "open" | "url") if words.len() > 1 => return open_address(words[1]),
        ("browser", _) => return start(Command::new(tool("ashlar-browser")).args(words)),
        ("youtube", "search") if words.len() > 1 => {
            return open_address(&format!("https://www.youtube.com/results?search_query={}", remote::escape(&words[1..].join(" "))));
        }
        ("youtube", _) => return open_address("https://www.youtube.com"),
        ("games", _) => return become_program(&[&tool("ashlar-games")], words),
        ("keyboard", _) => return become_program(&[&tool("keyboardpop")], if words.is_empty() { &["toggle"] } else { words }),
        ("update", _) => {
            return become_program(&["sudo", "/usr/local/sbin/ashlar-updater"], if words.is_empty() { &["apply"] } else { words });
        }
        ("power", what @ ("reboot" | "poweroff" | "suspend")) => return become_program(&["systemctl", what], &[]),
        ("help" | "--help" | "-h", _) => println!("{USAGE}"),
        ("volume" | "brightness" | "power" | "microphone" | "equalizer", _) => {
            return Err(format!("this makes no sense: {name} {}", words.iter().map(|word| quote_word(word)).collect::<Vec<_>>().join(" ")));
        }
        _ => return Err(format!("unknown command: {name}")),
    }
    Ok(0)
}

/// The keys for a call: the microphone on or off, with a card that shows it
fn microphone(what: &str) -> Done {
    let muted = sound::level_of(sound::Kind::Input).ok_or("there is no microphone")?.muted;
    let mute = match what {
        "on" => false,
        "off" => true,
        "toggle" => !muted,
        _ => {
            println!("{}", if muted { "off" } else { "on" });
            return Ok(0);
        }
    };
    sound::mute(sound::Kind::Input, mute);
    tell_shell("microphone", if mute { "off" } else { "on" });
    Ok(0)
}

fn arrange_screens(what: &str) -> Done {
    let now = screens::mode();
    let wanted = match (what, now) {
        ("", Some(now)) => {
            println!("{}", now.id());
            return Ok(0);
        }
        ("" | "next", None) => Err("No other screen is connected.".to_string()),
        ("next", Some(now)) => Ok(now.next()),
        (id, _) => screens::Mode::from(id).ok_or(format!("unknown: {id}")),
    };
    // Started by a key, so the answer has to be on the screen.
    match wanted.and_then(|mode| screens::set(mode).map(|()| mode)) {
        Ok(mode) => run(&["notify-send", "-t", "3000", "Screens", mode.name()]),
        Err(why) => {
            run(&["notify-send", "-t", "3000", "Screens", &why])?;
            Err(why)
        }
    }
}

/// The brightness keys: a step, and a card that shows it
fn step_brightness(up: bool) -> Done {
    let before = brightness_percent(&output(5, &["brightnessctl", "-m"]).1).and_then(|now| now.parse().ok()).unwrap_or(50);
    let code = run(&["brightnessctl", "-q", "set", &format!("{}%", next_brightness(before, up, settings::brightness_step(&settings::load())))])?;
    if let Some(now) = brightness_percent(&output(5, &["brightnessctl", "-m"]).1) {
        tell_shell("brightness", now);
    }
    Ok(code)
}

/// Where the next step leads, in percent. The darker the screen, the more a step is seen, so they are smaller there.
fn next_brightness(now: u8, up: bool, step: u8) -> u8 {
    match (now, up) {
        (..10, true) => now + step.min(2),
        (..=10, false) => now.saturating_sub(step.min(2)).max(1),
        (_, true) => now.saturating_add(step).min(100),
        (_, false) => now.saturating_sub(step).max(10),
    }
}

/// The percent in what `brightnessctl -m` prints: "intel_backlight,backlight,15,1%,1500"
fn brightness_percent(printed: &str) -> Option<&str> {
    printed.lines().next()?.split(',').nth(3)?.strip_suffix('%')
}

/// The Print Screen key: a picture in Pictures, which can also be pasted
fn save_screenshot() -> Done {
    let folder = home("Pictures");
    fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let file = folder.join(format!("screenshot-{}.png", now()));
    let code = run(&["grim", &file.to_string_lossy()])?;
    if code != 0 {
        run(&["notify-send", "-t", "3000", "The screenshot did not work"])?;
        return Ok(code);
    }
    println!("{}", file.display());
    let picture = File::open(&file).map_err(|error| error.to_string())?;
    // The clipboard is an extra: the picture is saved either way.
    let copied = Command::new("wl-copy").args(["--type", "image/png"]).stdin(picture).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let text = if copied.is_ok_and(|status| status.success()) { "In Pictures, and ready to paste" } else { "In Pictures" };
    run(&["notify-send", "-t", "3000", "Screenshot saved", text])
}

fn percent(word: &str) -> String {
    format!("{}%", word.trim_end_matches('%'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::{Workplace, write};

    #[test]
    fn finds_the_desktop_from_outside() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let folder = place.0.to_string_lossy().into_owned();
        for name in ["wayland-1.lock", "wayland-2", "wayland-1", "bus", "wayfire-wayland-1-.socket"] {
            write(&place.0.join(name), "").unwrap();
        }
        let get = |settings: &[(&str, String)], name: &str| settings.iter().find(|(key, _)| *key == name).map(|(_, value)| value.clone());
        let outside = desktop_settings(|_| None, &place.0);
        assert_eq!(get(&outside, "XDG_RUNTIME_DIR"), Some(folder.clone()));
        assert_eq!(get(&outside, "WAYLAND_DISPLAY").as_deref(), Some("wayland-1"));
        assert_eq!(get(&outside, "DBUS_SESSION_BUS_ADDRESS"), Some(format!("unix:path={folder}/bus")));
        assert_eq!(get(&outside, "WAYFIRE_SOCKET"), Some(format!("{folder}/wayfire-wayland-1-.socket")));
        assert!(get(&outside, "PATH").unwrap().ends_with("/.npm-global/bin:/usr/local/bin:/usr/bin:/bin"));
        assert_eq!(get(&outside, "LC_CTYPE").as_deref(), Some("C.UTF-8"));
        assert_eq!(get(&outside, "XDG_CURRENT_DESKTOP").as_deref(), Some("wayfire:GNOME"));
        // What is known stays as it is, unless it leads nowhere.
        let inside = desktop_settings(|name| Some(if name == "WAYFIRE_SOCKET" { "/gone" } else { "mine" }.into()), &place.0);
        assert_eq!((get(&inside, "WAYLAND_DISPLAY"), get(&inside, "DBUS_SESSION_BUS_ADDRESS"), get(&inside, "LC_CTYPE")), (None, None, None));
        assert_eq!(get(&inside, "WAYFIRE_SOCKET"), Some(format!("{folder}/wayfire-wayland-1-.socket")));
    }

    #[test]
    fn reads_the_size_of_the_screen() {
        let printed = "eDP-1 \"BOE\"\n  Physical size: 220x150 mm\n  Modes:\n    1920x1280 px, 60.0 Hz (preferred, current)\n    1024x768 px, 47.9 Hz\n  Transform: 90\n  Scale: 1.500000\n";
        assert_eq!(screen_size(printed), Some((853.0, 1280.0)));
        assert_eq!(screen_size(&printed.replace("90", "normal")), Some((1280.0, 853.0)));
        let two = format!("DP-1 \"off\"\n  Enabled: no\n{}HDMI-A-1 \"TV\"\n  Modes:\n    3840x2160 px, 60 Hz (current)\n  Scale: 2.0\n", printed.replace("90", "180"));
        assert_eq!((screen_size(&two), screen_size("")), (Some((1280.0, 853.0)), None));
    }

    #[test]
    fn presses_keys_together() {
        let keys = |text| keys(text).map(|words| words.join(" ")).unwrap_or_default();
        assert_eq!(keys("alt+F4"), "-M alt -k F4 -m alt");
        assert_eq!(keys("Ctrl+Shift+t"), "-M ctrl -M shift -k t -m shift -m ctrl");
        assert_eq!((keys("enter"), keys("super+left"), keys("f11")), ("-k Return".into(), "-M logo -k Left -m logo".into(), "-k F11".into()));
        assert_eq!((keys("ctrl++"), keys("f"), keys("XF86AudioPlay")), ("-M ctrl -k plus -m ctrl".into(), "-k f".into(), "-k XF86AudioPlay".into()));
        assert_eq!((keys("hyper+w"), keys("ctrl+ ")), (String::new(), String::new()));
    }

    #[test]
    fn reads_numbers_as_ais_write_them() {
        assert_eq!((number(Some(&"12.6"), "x"), number(Some(&"-3"), "x")), (Ok(13), Ok(-3)));
        assert!(number(Some(&"left"), "x").is_err() && number(None, "x").is_err() && number(Some(&"NaN"), "x").is_err());
        assert_eq!((percent("50"), percent("50%")), ("50%".into(), "50%".into()));
    }

    #[test]
    fn finds_windows_by_name() {
        let views = Json::parse(r#"[{"id":1,"app-id":"foot","title":"Notes"},{"id":2,"app-id":"Brave","title":"x"}]"#).unwrap();
        let id = |name| named(views.list(), name).and_then(|view| view.number("id"));
        assert_eq!((id("brave"), id("notes"), id("mpv")), (Some(2.0), Some(1.0), None));
    }

    #[test]
    fn reads_the_brightness() {
        assert_eq!(brightness_percent("intel_backlight,backlight,15,1%,1500\n"), Some("1"));
        assert_eq!((brightness_percent(""), brightness_percent("a,b,c")), (None, None));
    }

    #[test]
    fn the_brightness_moves_in_small_steps() {
        let walk = |mut now: u8, up: bool, steps: usize| (0..steps).map(|_| { now = next_brightness(now, up, 5); now }).collect::<Vec<_>>();
        assert_eq!(walk(22, false, 9), [17, 12, 10, 8, 6, 4, 2, 1, 1]);
        assert_eq!(walk(1, true, 7), [3, 5, 7, 9, 11, 16, 21]);
        assert_eq!(walk(92, true, 3), [97, 100, 100]);
        assert_eq!([next_brightness(30, false, 10), next_brightness(15, false, 10), next_brightness(12, true, 2)], [20, 10, 14]);
    }

    #[test]
    fn a_browser_is_no_mail_app() {
        assert_eq!(mail_app("org.mozilla.Thunderbird.desktop\n"), Some("org.mozilla.Thunderbird"));
        assert_eq!([mail_app("\n"), mail_app("ashlar-brave.desktop"), mail_app("firefox.desktop")], [None; 3]);
    }

    #[test]
    fn says_what_is_wrong() {
        for words in [&["pong"][..], &["power", "nap"], &["media"], &["media", "louder"], &["volume", "set"], &["volume", "louder"], &["microphone", "loud"], &["equalizer"], &["reload", "pong"], &["click", "5"], &["key", "hyper+w"], &["fullscreen"]] {
            assert!(command(words[0], &words[1..]).is_err(), "{words:?}");
        }
    }
}
