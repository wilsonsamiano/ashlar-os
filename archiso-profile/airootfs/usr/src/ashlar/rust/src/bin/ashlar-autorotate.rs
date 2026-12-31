//! ashlar-autorotate — turns the screen the way the tablet is held, and the portrait mode for games.
//!
//! Without a command it follows the sensor, through iio-sensor-proxy. The commands are listed in USAGE.

use ashlar_native::device::Device;
use ashlar_native::json::Json;
use ashlar_native::rotation::{self, CALIBRATION, transform_for};
use ashlar_native::{home, runtime_dir, tablet, tell_shell};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::ptr::{null, null_mut};
use std::time::Duration;

const USAGE: &str = "Usage: ashlar-autorotate [lock|unlock|status|rotate|reapply|fit-screen|set <normal|90|180|270>|game-portrait-enter [90|270]|game-portrait-exit]";
const TASKBAR: &str = "/usr/local/bin/ashlar-prism-bar";

// ---- What is remembered, in ~/.local/state/autorotate

fn state(name: &str) -> PathBuf {
    let folder = std::env::var_os("XDG_STATE_HOME").filter(|folder| !folder.is_empty());
    folder.map_or(home(".local/state"), PathBuf::from).join("autorotate").join(name)
}

fn remembered(name: &str) -> Option<String> {
    let text = fs::read_to_string(state(name)).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn remember(name: &str, text: &str) {
    let _ = fs::write(state(name), format!("{text}\n"));
}

fn locked() -> bool {
    state("locked").exists()
}

fn lock(on: bool) {
    let _ = if on { fs::write(state("locked"), "") } else { fs::remove_file(state("locked")) };
    remember("status", if on { "locked" } else { "unlocked" });
}

fn game_mode() -> PathBuf {
    runtime_dir().join("ashlar-gamemode")
}

fn current() -> String {
    remembered("transform").unwrap_or("normal".into())
}

// ---- Turning

fn quiet(program: &str, words: &[&str]) -> bool {
    let done = Command::new(program).args(words).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    done.is_ok_and(|status| status.success())
}

fn notify(ms: u32, words: &[&str]) {
    quiet("notify-send", &[&["-t", &ms.to_string()], words].concat());
}

fn as_root(path: &str, text: &str) -> bool {
    let tee = Command::new("sudo").args(["-n", "tee", path]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn();
    tee.is_ok_and(|mut tee| {
        let written = tee.stdin.take().is_some_and(|mut input| input.write_all(text.as_bytes()).is_ok());
        tee.wait().is_ok_and(|status| status.success()) && written
    })
}

fn input_names() -> Vec<String> {
    let mut devices: Vec<_> = fs::read_dir("/sys/class/input").into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    devices.sort();
    devices.retain(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("event")));
    devices.iter().filter_map(|path| Some(fs::read_to_string(path.join("device/name")).ok()?.trim().to_string())).collect()
}

/// Wayfire applies the calibration of a touchscreen only when that is added, so it is taken off and put back
/// after an old calibration was cleared.
fn reattach_touchscreen() -> bool {
    let ours = |path: &PathBuf| {
        fs::read_to_string(path.join("uevent")).is_ok_and(|text| text.lines().any(|line| line == "HID_ID=0018:000004F3:00002A1C"))
    };
    let device = fs::read_dir("/sys/bus/hid/devices").into_iter().flatten().flatten().map(|entry| entry.path()).find(ours);
    let Some(id) = device.as_ref().and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned()) else {
        return false;
    };
    let driver = |action: &str| as_root(&format!("/sys/bus/hid/drivers/hid-multitouch/{action}"), &id);
    let pause = |ms| std::thread::sleep(Duration::from_millis(ms));
    if !driver("unbind") {
        return false;
    }
    pause(200);
    for _ in 0..5 {
        if driver("bind") {
            break;
        }
        pause(100);
    }
    for _ in 0..10 {
        if input_names().iter().any(|name| name.contains("ELAN9038:00 04F3:2A1C")) {
            pause(150);
            return true;
        }
        pause(50);
    }
    false
}

fn turn(transform: &str) -> bool {
    let printed = Command::new("wlr-randr").stderr(Stdio::null()).output().map(|done| done.stdout).unwrap_or_default();
    let printed = String::from_utf8_lossy(&printed);
    let Some(output) = rotation::built_in(&printed) else { return false };
    let mut touchscreens: Vec<String> = Vec::new();
    for name in input_names() {
        if rotation::is_touchscreen(&name) && !touchscreens.contains(&name) {
            touchscreens.push(name);
        }
    }
    let ini = home(".config/wayfire.ini");
    let Ok(before) = fs::read_to_string(&ini) else { return false };
    let after = rotation::rotated(&before, output, transform, &touchscreens);
    if after != before {
        // Wayfire must never see half of it.
        let new = home(".config/wayfire.ini.rotate");
        if fs::write(&new, after).and_then(|()| fs::rename(&new, &ini)).is_err() {
            return false;
        }
    }
    remember("transform", transform);
    if remembered("calibration").is_some_and(|before| before != CALIBRATION) && !reattach_touchscreen() {
        eprintln!("ashlar-autorotate: touchscreen rebind failed");
        return false;
    }
    remember("calibration", CALIBRATION);
    true
}

/// Before Wayfire starts (`ashlar-session`): the scale in wayfire.ini is that for the Surface, and this fits it to the
/// screen that is there.
fn fit_screen() {
    let ini = home(".config/wayfire.ini");
    let Ok(before) = fs::read_to_string(&ini) else { return };
    for screen in fs::read_dir("/sys/class/drm").into_iter().flatten().flatten().map(|entry| entry.path()) {
        let name = screen.file_name().unwrap_or_default().to_string_lossy().into_owned();
        // Such as "card1-eDP-1", with the sizes it can show, the best one first: "1920x1080"
        let Some((_, output)) = name.split_once('-').filter(|(_, output)| output.starts_with("eDP-")) else { continue };
        let modes = fs::read_to_string(screen.join("modes")).unwrap_or_default();
        let size = modes.lines().next().and_then(|mode| mode.split_once('x'));
        let Some((Ok(width), Ok(height))) = size.map(|(width, height)| (width.parse(), height.parse())) else { continue };
        if let Some(after) = rotation::fitted(&before, output, (width, height)) {
            let new = home(".config/wayfire.ini.rotate");
            let _ = fs::write(&new, after).and_then(|()| fs::rename(&new, &ini));
            return;
        }
    }
}

/// Turns the screen the way the tablet was held last.
fn follow_again() {
    if let Some(transform) = remembered("orientation").as_deref().and_then(transform_for) {
        turn(transform);
    }
}

// ---- Games in portrait

fn portrait() -> &'static str {
    let settings = fs::read_to_string(home(".config/ashlar/settings.json")).ok().and_then(|text| Json::parse(&text));
    let wanted = settings.as_ref().and_then(|settings| settings.get("portrait_game_transform")).map(Json::to_string);
    if wanted.is_some_and(|wanted| wanted.trim_matches('"') == "270") { "270" } else { "90" }
}

/// Back to the rotation and lock from before the game
fn restore_before_game() {
    let _ = fs::remove_file(game_mode());
    let Some(before) = remembered("pre-game") else { return };
    let _ = fs::remove_file(state("pre-game"));
    let mut words = before.split_whitespace();
    let transform = words.next().unwrap_or("normal");
    if words.next() != Some("locked") {
        lock(false);
    }
    turn(transform);
}

fn enter_game(transform: &str) {
    if !game_mode().exists() {
        remember("pre-game", &format!("{} {}", current(), if locked() { "locked" } else { "unlocked" }));
    }
    let _ = fs::write(game_mode(), "");
    lock(true);
    quiet(TASKBAR, &["close"]);
    turn(transform);
    let text = format!("Rotation locked ({transform}°). 2-finger right-edge swipe for Side Rail.");
    notify(2000, &["Portrait Game Mode", &text]);
}

fn exit_game() {
    restore_before_game();
    if runtime_dir().join("ashlar-desktop-mode").exists() {
        quiet(TASKBAR, &["open"]);
    }
    notify(1500, &["Game Mode ended", "Rotation & edge gestures restored."]);
}

// ---- The sensor

#[repr(C)]
struct Failure {
    name: *const c_char,
    message: *const c_char,
    needs_free: c_int,
}

#[link(name = "systemd")]
unsafe extern "C" {
    fn sd_bus_open_system(bus: *mut *mut c_void) -> c_int;
    fn sd_bus_flush_close_unref(bus: *mut c_void) -> *mut c_void;
    fn sd_bus_add_match(bus: *mut c_void, slot: *mut *mut c_void, rule: *const c_char, call: *const c_void, data: *mut c_void) -> c_int;
    fn sd_bus_call_method(
        bus: *mut c_void, name: *const c_char, path: *const c_char, interface: *const c_char, member: *const c_char,
        error: *mut Failure, reply: *mut *mut c_void, types: *const c_char, ...
    ) -> c_int;
    fn sd_bus_get_property_string(
        bus: *mut c_void, name: *const c_char, path: *const c_char, interface: *const c_char, member: *const c_char,
        error: *mut Failure, value: *mut *mut c_char,
    ) -> c_int;
    fn sd_bus_process(bus: *mut c_void, message: *mut *mut c_void) -> c_int;
    fn sd_bus_wait(bus: *mut c_void, timeout: u64) -> c_int;
}

unsafe extern "C" {
    fn free(memory: *mut c_void);
}

const NAME: &CStr = c"net.hadess.SensorProxy";
const PATH: &CStr = c"/net/hadess/SensorProxy";

/// The connection over which iio-sensor-proxy tells how the tablet is held
struct Sensor(*mut c_void);

impl Sensor {
    fn open() -> Option<Self> {
        let mut bus = null_mut();
        // SAFETY: it fills in `bus` when it succeeds.
        if unsafe { sd_bus_open_system(&mut bus) } < 0 {
            return None;
        }
        let sensor = Sensor(bus);
        // The second one tells when the service has started again, and forgotten that somebody listens.
        for rule in [
            c"type='signal',sender='net.hadess.SensorProxy',interface='org.freedesktop.DBus.Properties',path='/net/hadess/SensorProxy'",
            c"type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='net.hadess.SensorProxy'",
        ] {
            // SAFETY: without a function to call and a slot to fill in, the rule stays until the connection ends.
            if unsafe { sd_bus_add_match(bus, null_mut(), rule.as_ptr(), null(), null_mut()) } < 0 {
                return None;
            }
        }
        Some(sensor)
    }

    /// Asking for it twice does no harm.
    fn listen(&self) -> bool {
        // SAFETY: a call without arguments. Errors and the reply are not wanted, which NULL says.
        unsafe {
            sd_bus_call_method(self.0, NAME.as_ptr(), PATH.as_ptr(), NAME.as_ptr(), c"ClaimAccelerometer".as_ptr(), null_mut(), null_mut(), null()) >= 0
        }
    }

    fn orientation(&self) -> Option<String> {
        let mut text = null_mut();
        // SAFETY: on success `text` is a string that now belongs to this program.
        unsafe {
            let found = sd_bus_get_property_string(
                self.0, NAME.as_ptr(), PATH.as_ptr(), NAME.as_ptr(), c"AccelerometerOrientation".as_ptr(), null_mut(), &mut text,
            );
            if found < 0 || text.is_null() {
                return None;
            }
            let orientation = CStr::from_ptr(text).to_string_lossy().into_owned();
            free(text.cast());
            Some(orientation)
        }
    }

    /// Sleeps until there is news. False when the connection is gone.
    fn wait(&self) -> bool {
        // SAFETY: NULL says that the messages themselves are not wanted.
        unsafe {
            if sd_bus_wait(self.0, u64::MAX) < 0 {
                // Also when a signal interrupted it, which is no news. Then the next call reports a real error.
                std::thread::sleep(Duration::from_millis(100));
            }
            loop {
                match sd_bus_process(self.0, null_mut()) {
                    0 => return true,
                    1.. => {}
                    _ => return false,
                }
            }
        }
    }
}

impl Drop for Sensor {
    fn drop(&mut self) {
        // SAFETY: nothing uses the connection after this.
        unsafe { sd_bus_flush_close_unref(self.0) };
    }
}

fn follow(orientation: &str) {
    // A laptop stands on its keyboard, however far its screen is tilted. It turns only when that is folded back.
    let is_laptop = !Device::this().is_surface() && tablet::cover_is_away() == Some(false);
    let orientation = if is_laptop { "normal" } else { orientation };
    let Some(transform) = transform_for(orientation) else { return };
    if remembered("orientation").as_deref() != Some(orientation) {
        remember("orientation", orientation);
    }
    if !locked() && !game_mode().exists() && current() != transform {
        turn(transform);
    }
    offer(false);
}

/// Shows or hides the button under the camera. While following the sensor, it is only sent when the answer changes.
fn offer(always: bool) {
    let held = remembered("orientation").unwrap_or_default();
    let next = rotation::rotate_offer(locked(), game_mode().exists(), &current(), &held);
    let text = next.unwrap_or("hide");
    if !always && remembered("offer").as_deref() == Some(text) {
        return;
    }
    remember("offer", text);
    let _ = tell_shell("rotate", text);
}

fn watch() -> std::io::Result<()> {
    // Held for as long as this runs. After a reload the one before may need a moment to end.
    let only_one = fs::File::create(state("run.lock"))?;
    let mut tries = 0;
    while only_one.try_lock().is_err() {
        tries += 1;
        if tries > 40 {
            eprintln!("ashlar-autorotate: already running");
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Switched off or crashed during a game: the rotation of the game must not stay.
    if !game_mode().exists() {
        restore_before_game();
    }
    // Keep a rotation that the user locked. Otherwise start upright until the sensor reports.
    if !locked() || remembered("transform").is_none() {
        turn("normal");
    }
    remember("status", if locked() { "locked" } else { "unlocked" });
    offer(true);
    loop {
        if let Some(sensor) = Sensor::open() {
            loop {
                sensor.listen();
                if let Some(orientation) = sensor.orientation() {
                    follow(&orientation);
                }
                if !sensor.wait() {
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    if let Err(error) = fs::create_dir_all(state("")) {
        eprintln!("ashlar-autorotate: {error}");
    }
    match words[..] {
        [] => {
            if let Err(error) = watch() {
                eprintln!("ashlar-autorotate: {error}");
                return ExitCode::FAILURE;
            }
        }
        ["status"] => println!("{}", if locked() { "locked" } else { "unlocked" }),
        ["fit-screen"] => fit_screen(),
        ["lock"] if locked() => {
            lock(false);
            notify(1500, &["Rotation unlocked"]);
            follow_again();
        }
        ["lock"] => {
            lock(true);
            notify(1500, &["Rotation locked"]);
        }
        ["unlock"] => {
            lock(false);
            follow_again();
        }
        ["rotate"] => {
            lock(true);
            turn(rotation::next(&current()));
        }
        // After wayfire.ini was replaced (an update, a rollback): it comes without the rotation of this tablet, and
        // everything that reads touches goes by the remembered one.
        ["reapply"] => {
            if !turn(&current()) {
                return ExitCode::FAILURE;
            }
        }
        ["set"] => {
            lock(true);
            turn("normal");
        }
        ["set", transform @ ("normal" | "90" | "180" | "270")] => {
            lock(true);
            turn(transform);
        }
        ["game-portrait-enter"] => enter_game(portrait()),
        ["game-portrait-enter", transform @ ("90" | "270")] => enter_game(transform),
        ["game-portrait-exit"] => exit_game(),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    }
    // The shell may have started again since, and show something else.
    offer(true);
    ExitCode::SUCCESS
}
