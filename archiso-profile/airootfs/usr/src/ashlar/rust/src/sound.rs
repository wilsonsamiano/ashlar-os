//! The sound: where it is played, the microphone, how loud each app is, and the equalizer.
//!
//! The equalizer is a program of PipeWire that only runs while it is switched on (`ashlar-equalizer.service`, about 3 MB).
//! WirePlumber puts it in front of whatever device is chosen (`filter.smart`), so the volume keys and the choice of the
//! device stay as they are, and it is never a device of its own in a list. `ashlar-voice.service` does the same for the
//! microphone.

use crate::json::Json;
use crate::{output, settings};
use std::f64::consts::PI;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdout, Command, Stdio};

pub const SPEAKER: &str = "@DEFAULT_AUDIO_SINK@";
pub const MICROPHONE: &str = "@DEFAULT_AUDIO_SOURCE@";
/// Its name in PipeWire
const EQUALIZER: &str = "ashlar_equalizer";
/// The microphone without noise
const VOICE: &str = "ashlar_voice";
/// The output that is tuned for the speakers of the Surface Go 2
const TUNED: &str = "ashlar_surface_eq";
const SERVICE: &str = "ashlar-equalizer.service";
const VOICE_SERVICE: &str = "ashlar-voice.service";

// ---- Devices

/// What has to be done to use a device
#[derive(Clone, Debug, PartialEq)]
enum Way {
    /// It is there already, with this plug of it, if it has several
    Ready { name: String, port: Option<String> },
    /// The card first has to be switched to it, like a television on the HDMI plug
    Switch { card: String, profile: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub label: String,
    pub used: bool,
    way: Way,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Output,
    Input,
}

impl Kind {
    fn word(self) -> &'static str {
        if self == Kind::Output { "sink" } else { "source" }
    }
}

fn ask(what: &str) -> Json {
    // Without the language of the user, as some of the words are read.
    Json::parse(&output(3, &["env", "LC_ALL=C.UTF-8", "pactl", "-f", "json", "list", what]).1).unwrap_or(Json::Null)
}

/// Everything the sound can be played on, or recorded with
pub fn devices(kind: Kind) -> Vec<Device> {
    let word = kind.word();
    let chosen = output(3, &["pactl", &format!("get-default-{word}")]).1;
    let tuned = crate::device::Device::this().is_surface() && settings::load().flag("speaker_dsp", true);
    found(kind, &ask(&format!("{word}s")), &ask("cards"), &chosen, tuned)
}

fn there(port: &Json) -> bool {
    port.text("availability") != "not available"
}

fn label(port: &str, device: &str) -> String {
    let device = device.trim();
    match (port, device) {
        ("", _) => device.to_string(),
        (port, "" | "Built-in Audio") => port.to_string(),
        (port, device) if port.eq_ignore_ascii_case(device) => port.to_string(),
        (port, device) => format!("{port} – {device}"),
    }
}

fn found(kind: Kind, list: &Json, cards: &Json, chosen: &str, tuned: bool) -> Vec<Device> {
    let property = |of: &Json, key: &str| of.get("properties").map(|all| all.text(key).to_string()).unwrap_or_default();
    let mut devices = Vec::new();
    let mut ports_there = Vec::new();
    for device in list.list() {
        let name = device.text("name");
        if name.ends_with(".monitor") || name == EQUALIZER || name == VOICE || (name == TUNED && !tuned) {
            continue; // what is being played, the equalizer, and what is made for another device
        }
        let card = property(device, "device.name");
        let maker = if card.is_empty() { String::new() } else { property(device, "device.description") };
        let maker = if maker.is_empty() { device.text("description").to_string() } else { maker };
        let ports = device.get("ports").map(Json::list).unwrap_or_default();
        let active = device.text("active_port");
        ports_there.extend(ports.iter().map(|port| (card.clone(), port.text("name").to_string())));
        let usable: Vec<_> = ports.iter().filter(|port| there(port) || port.text("name") == active).collect();
        if name == TUNED {
            devices.push(Device { label: "Speakers".into(), used: name == chosen, way: Way::Ready { name: name.into(), port: None } });
        } else if usable.is_empty() {
            devices.push(Device { label: label("", &maker), used: name == chosen, way: Way::Ready { name: name.into(), port: None } });
        }
        for port in usable {
            let id = port.text("name");
            // The tuned output plays on these speakers. Twice in the list, nobody would know which is which.
            if tuned && kind == Kind::Output && port.text("type") == "Speaker" && maker == "Built-in Audio" {
                continue;
            }
            devices.push(Device {
                label: label(port.text("description"), &maker),
                used: name == chosen && (id == active || active.is_empty()),
                way: Way::Ready { name: name.into(), port: Some(id.into()) },
            });
        }
    }
    for card in cards.list() {
        let name = card.text("name");
        let Some(Json::Object(ports)) = card.get("ports") else { continue };
        for (id, port) in ports {
            // The names of the ports do not say which way they go, but the profiles do.
            let way = if kind == Kind::Output { "output" } else { "input" };
            let ours = id.contains(way) || id.contains(if kind == Kind::Output { "[Out]" } else { "[In]" });
            if !ours || !there(port) || ports_there.contains(&(name.to_string(), id.clone())) {
                continue;
            }
            let Some(profile) = profile_for(card, port) else { continue };
            devices.push(Device {
                label: label(port.text("description"), &property(card, "device.description")),
                used: false,
                way: Way::Switch { card: name.into(), profile },
            });
        }
    }
    devices
}

/// The best profile of the card that has this port. One that keeps the microphone is better than a louder name.
fn profile_for(card: &Json, port: &Json) -> Option<String> {
    let all = card.get("profiles")?;
    let names = port.get("profiles")?.list().iter().filter_map(|name| if let Json::Text(name) = name { Some(name) } else { None });
    let rate = |name: &String| {
        let profile = all.get(name)?;
        profile.flag("available", true).then(|| (name.contains("output") && name.contains("input"), profile.number("priority").unwrap_or(0.0) as i64))
    };
    names.filter_map(|name| Some((rate(name)?, name))).max_by_key(|(rate, _)| *rate).map(|(_, name)| name.clone())
}

/// Plays or records with this device from now on. Not for the thread that draws: a card may need a moment.
pub fn choose(kind: Kind, device: &Device) -> bool {
    let word = kind.word();
    let set = |name: &str| output(3, &["pactl", &format!("set-default-{word}"), name]).0;
    match &device.way {
        Way::Ready { name, port } => {
            if let Some(port) = port {
                output(3, &["pactl", &format!("set-{word}-port"), name, port]);
            }
            set(name)
        }
        Way::Switch { card, profile } => {
            if !output(3, &["pactl", "set-card-profile", card, profile]).0 {
                return false;
            }
            for _ in 0..20 {
                let list = ask(&format!("{word}s"));
                let new = list.list().iter().find(|one| {
                    !one.text("name").ends_with(".monitor") && one.get("properties").is_some_and(|all| all.text("device.name") == card)
                });
                if let Some(new) = new {
                    return set(new.text("name"));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            false
        }
    }
}

// ---- How loud

/// How loud it is in percent, whether it is off, and how much more there is on the right: -100 (only left) to 100
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Level {
    pub percent: f64,
    pub muted: bool,
    pub balance: f64,
}

/// An app that is playing something
#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub index: String,
    pub name: String,
    pub level: Level,
}

fn level(of: &Json) -> Level {
    let percent = |channel: &Json| channel.text("value_percent").trim_end_matches('%').parse::<f64>().ok();
    let sides: Vec<f64> = match of.get("volume") {
        Some(Json::Object(channels)) => channels.iter().filter_map(|(_, channel)| percent(channel)).collect(),
        _ => Vec::new(),
    };
    let most = sides.iter().copied().fold(0.0, f64::max);
    let balance = match sides[..] {
        [left, right] if most > 0.0 => (right - left) / most * 100.0,
        _ => 0.0,
    };
    Level { percent: most.min(100.0), muted: of.flag("mute", false), balance: balance.round() }
}

/// Of the device that is used. None when there is none
pub fn level_of(kind: Kind) -> Option<Level> {
    let word = kind.word();
    let chosen = output(3, &["pactl", &format!("get-default-{word}")]).1;
    ask(&format!("{word}s")).list().iter().find(|one| one.text("name") == chosen).map(level)
}

/// The volume of the left and the right side, in percent
fn sides(percent: f64, balance: f64) -> (f64, f64) {
    let less = |by: f64| (percent * (1.0 - by.clamp(0.0, 100.0) / 100.0)).round();
    (less(balance), less(-balance))
}

/// Sets both sides at once, which also keeps the balance when the volume changes.
pub fn set_level(kind: Kind, percent: f64, balance: f64) {
    let word = kind.word();
    let (left, right) = sides(percent.clamp(0.0, 100.0), balance);
    let device = format!("@DEFAULT_{}@", word.to_uppercase());
    let what = format!("set-{word}-volume");
    // A device with one channel, like many microphones, takes one number.
    if balance == 0.0 || !output(3, &["pactl", &what, &device, &format!("{left}%"), &format!("{right}%")]).0 {
        output(3, &["pactl", &what, &device, &format!("{}%", percent.round())]);
    }
}

pub fn mute(kind: Kind, muted: bool) {
    let device = if kind == Kind::Output { SPEAKER } else { MICROPHONE };
    output(3, &["wpctl", "set-mute", device, if muted { "1" } else { "0" }]);
}

/// Changes only how loud it is, and switches the sound on. `wpctl set-volume` would put the balance back in the middle.
pub fn set_volume(percent: f64) {
    mute(Kind::Output, false);
    set_level(Kind::Output, percent, level_of(Kind::Output).unwrap_or_default().balance);
}

/// One press of a volume key
pub fn step(up: bool) {
    let Some(now) = level_of(Kind::Output) else { return };
    if up && now.muted {
        mute(Kind::Output, false);
    }
    set_level(Kind::Output, now.percent + if up { 5.0 } else { -5.0 }, now.balance);
}

/// The apps that are playing something
pub fn players() -> Vec<Player> {
    playing(&ask("sink-inputs"))
}

fn playing(list: &Json) -> Vec<Player> {
    let one = |stream: &Json| {
        let about = stream.get("properties")?;
        if about.text("node.name").starts_with("ashlar_") {
            return None; // the equalizer, and the tuned speakers of the Surface
        }
        let name = ["application.name", "media.name", "node.name"].iter().map(|key| about.text(key)).find(|name| !name.is_empty())?;
        Some(Player { index: format!("{}", stream.number("index")?), name: name.into(), level: level(stream) })
    };
    list.list().iter().filter_map(one).collect()
}

pub fn set_player(index: &str, percent: f64) {
    output(3, &["pactl", "set-sink-input-volume", index, &format!("{}%", percent.round())]);
}

pub fn mute_player(index: &str, muted: bool) {
    output(3, &["pactl", "set-sink-input-mute", index, if muted { "1" } else { "0" }]);
}

/// Whether the microphone is off, and the apps that listen
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Microphone {
    pub muted: bool,
    pub used_by: Vec<String>,
}

/// None when there is no microphone
pub fn microphone() -> Option<Microphone> {
    Some(Microphone { muted: level_of(Kind::Input)?.muted, used_by: listening(&ask("source-outputs"), &ask("sources")) })
}

/// Apps that record what is being played (a "monitor") do not hear the room.
fn listening(list: &Json, sources: &Json) -> Vec<String> {
    let is_monitor = |index: Option<f64>| {
        sources.list().iter().any(|source| source.number("index") == index && source.text("name").ends_with(".monitor"))
    };
    let mut names: Vec<String> = playing(list)
        .into_iter()
        .filter(|one| {
            let stream = list.list().iter().find(|stream| stream.number("index").is_some_and(|index| format!("{index}") == one.index));
            stream.is_some_and(|stream| !is_monitor(stream.number("source")) && !stream.flag("corked", false))
        })
        .map(|one| one.name)
        .collect();
    names.dedup();
    names
}

/// A fifteenth of a second at 16000 numbers of two bytes each. It has to be even, or every other part is read wrong.
const PART: usize = 16000 / 15 * 2;

/// How loud the microphone is right now, about 15 times a second, from 0 (nothing) to 1 (too loud), until the function
/// returns false. Nothing of it is kept.
pub fn measure(call: impl Fn(f64) -> bool) {
    let mut command = Command::new("parec");
    command.args(["--client-name=Ashlar OS Settings", "--raw", "--format=s16le", "--rate=16000", "--channels=1", "--latency-msec=60"]);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    ends_with_us(&mut command);
    let Ok(mut program) = command.spawn() else { return };
    if let Some(mut heard) = program.stdout.take() {
        let mut part = [0; PART];
        while io::Read::read_exact(&mut heard, &mut part).is_ok() && call(loudest(&part)) {}
    }
    let _ = program.kill();
    let _ = program.wait();
}

fn loudest(part: &[u8]) -> f64 {
    let most = part.chunks_exact(2).map(|two| i16::from_le_bytes([two[0], two[1]]).unsigned_abs()).max().unwrap_or(0);
    f64::from(most) / 32768.0
}

/// The program ends when the thread that started it does.
fn ends_with_us(command: &mut Command) {
    // SAFETY: this runs in the child, before the program. PR_SET_PDEATHSIG (1) is kept across exec.
    unsafe {
        command.pre_exec(|| {
            unsafe extern "C" {
                fn prctl(option: i32, signal: u64) -> i32;
            }
            prctl(1, 15);
            Ok(())
        });
    }
}

/// Lines from `pactl subscribe`, as they are printed. None when that cannot be started. It ends with this program.
pub fn subscribe() -> Option<(Child, ChildStdout)> {
    let mut command = Command::new("stdbuf");
    // A pipe would otherwise hold the lines back until a whole block was full.
    command.args(["-oL", "pactl", "subscribe"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    ends_with_us(&mut command);
    let mut program = command.spawn().ok()?;
    let output = program.stdout.take()?;
    Some((program, output))
}

// ---- Equalizer

pub const BANDS: [f64; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
/// The furthest a band goes up or down, in decibels
pub const MOST: f64 = 12.0;
const RATE: f64 = 48000.0;

/// How much each of the three simple controls moves each band
const TONES: [[f64; 10]; 3] = [
    [1.0, 1.0, 0.8, 0.4, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0, 0.4, 0.8, 1.0, 0.8, 0.3, 0.0, 0.0],
    [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.2, 0.7, 1.0, 1.0],
];

pub const PRESETS: [(&str, &str, [f64; 10]); 10] = [
    ("flat", "Flat", [0.0; 10]),
    ("bass", "More bass", [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("treble", "More treble", [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 4.0, 5.0, 6.0]),
    ("voices", "Voices", [-6.0, -5.0, -3.0, 0.0, 2.0, 4.0, 4.0, 3.0, 0.0, -2.0]),
    ("rock", "Rock", [4.0, 3.0, 2.0, 0.0, -1.0, -1.0, 1.0, 3.0, 4.0, 4.0]),
    ("pop", "Pop", [-1.0, 0.0, 1.0, 3.0, 4.0, 4.0, 2.0, 0.0, -1.0, -1.0]),
    ("electronic", "Electronic", [5.0, 4.0, 2.0, 0.0, -2.0, 1.0, 0.0, 2.0, 4.0, 5.0]),
    ("classical", "Classical", [3.0, 2.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0]),
    ("movies", "Movies", [4.0, 4.0, 2.0, 0.0, 1.0, 3.0, 3.0, 2.0, 2.0, 1.0]),
    ("quiet", "Quiet evening", [-8.0, -6.0, -4.0, -1.0, 0.0, 1.0, 1.0, 0.0, -2.0, -4.0]),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Equalizer {
    pub on: bool,
    /// Lows, mids and highs
    pub tones: [f64; 3],
    pub bands: [f64; 10],
}

impl Equalizer {
    pub fn load() -> Equalizer {
        Self::read(&settings::load())
    }

    fn read(settings: &Json) -> Equalizer {
        fn numbers<const N: usize>(list: Option<&Json>) -> [f64; N] {
            let mut all = [0.0; N];
            for (place, value) in all.iter_mut().zip(list.map(Json::list).unwrap_or_default()) {
                if let Json::Number(value) = value {
                    *place = value.clamp(-MOST, MOST);
                }
            }
            all
        }
        Equalizer {
            on: settings.flag("equalizer", false),
            tones: numbers(settings.get("equalizer_tones")),
            bands: numbers(settings.get("equalizer_bands")),
        }
    }

    pub fn save(&self) {
        let list = |values: &[f64]| Json::List(values.iter().map(|value| Json::Number(*value)).collect());
        settings::save("equalizer_tones", list(&self.tones));
        settings::save("equalizer_bands", list(&self.bands));
    }

    /// What the ten bands and the three simple controls come to together
    pub fn gains(&self) -> [f64; 10] {
        std::array::from_fn(|i| {
            let tones: f64 = self.tones.iter().zip(&TONES).map(|(tone, share)| tone * share[i]).sum();
            (self.bands[i] + tones).clamp(-MOST, MOST)
        })
    }

    /// The preset with exactly these bands
    pub fn preset(&self) -> Option<&'static str> {
        PRESETS.iter().find(|(_, _, bands)| *bands == self.bands).map(|(id, ..)| *id)
    }

    /// How much louder this tone gets, in decibels
    pub fn at(&self, frequency: f64) -> f64 {
        self.gains().iter().enumerate().map(|(i, gain)| filter(i, *gain).at(frequency)).sum()
    }

    /// What everything is turned down by, so that the loudest tone is not cut off. That would crackle.
    fn room(&self) -> f64 {
        let most = (0..=200).map(|step| self.at(20.0 * 1000f64.powf(f64::from(step) / 200.0))).fold(0.0, f64::max);
        10f64.powf(-most / 20.0)
    }

    /// The controls of the running equalizer, by name
    fn controls(&self) -> Vec<(String, f64)> {
        let bands = self.gains().into_iter().enumerate().map(|(i, gain)| (format!("b{i}:Gain"), gain));
        std::iter::once(("room:Mult".to_string(), self.room())).chain(bands).collect()
    }

    /// The settings of PipeWire for it
    fn config(&self) -> String {
        let mut nodes = format!("{{ type = builtin name = room label = linear control = {{ \"Mult\" = {:.5} \"Add\" = 0.0 }} }}\n", self.room());
        let mut links = String::new();
        let mut before = "room".to_string();
        for (i, gain) in self.gains().into_iter().enumerate() {
            let (label, q) = shape(i);
            nodes += &format!(
                "{{ type = builtin name = b{i} label = {label} control = {{ \"Freq\" = {:.1} \"Q\" = {q} \"Gain\" = {gain:.2} }} }}\n",
                BANDS[i]
            );
            links += &format!("{{ output = \"{before}:Out\" input = \"b{i}:In\" }}\n");
            before = format!("b{i}");
        }
        format!(
            r#"context.properties = {{ log.level = 1 }}
context.spa-libs = {{ audio.convert.* = audioconvert/libspa-audioconvert support.* = support/libspa-support }}
context.modules = [
{{ name = libpipewire-module-rt flags = [ ifexists nofail ] }}
{{ name = libpipewire-module-protocol-native }}
{{ name = libpipewire-module-client-node }}
{{ name = libpipewire-module-adapter }}
{{ name = libpipewire-module-filter-chain args = {{
node.description = "Equalizer"
filter.graph = {{ nodes = [
{nodes}] links = [
{links}] }}
audio.channels = 2 audio.position = [ FL FR ]
capture.props = {{ node.name = "{EQUALIZER}" media.class = Audio/Sink filter.smart = true filter.smart.name = "ashlar-equalizer" }}
playback.props = {{ node.name = "{EQUALIZER}_out" node.passive = true }}
}} }}
]
"#
        )
    }

    /// Changes the running equalizer, so that it can be heard at once. False when it does not run
    pub fn apply(&self) -> bool {
        let Some(id) = equalizer_node(&ask_pipewire()) else { return false };
        let controls: String = self.controls().iter().map(|(name, value)| format!("\"{name}\" {value:.5} ")).collect();
        output(3, &["pw-cli", "set-param", &id, "Props", &format!("{{ params = [ {controls}] }}")]).0
    }
}

fn ask_pipewire() -> String {
    output(3, &["pw-cli", "list-objects", "Node"]).1
}

fn equalizer_node(printed: &str) -> Option<String> {
    let mut id = "";
    for line in printed.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("id ") {
            id = rest.split(',').next().unwrap_or_default();
        } else if line.strip_prefix("node.name = ") == Some(&format!("\"{EQUALIZER}\"")) {
            return Some(id.to_string());
        }
    }
    None
}

/// Switches it on or off, also for the next start.
pub fn turn_equalizer(on: bool) -> bool {
    settings::save("equalizer", on);
    start_equalizer(on)
}

/// The same without saving it. This takes a moment.
pub fn start_equalizer(on: bool) -> bool {
    output(10, &["systemctl", "--user", if on { "enable" } else { "disable" }, "--now", SERVICE]).0
}

/// What the service runs: PipeWire with what is chosen. It only comes back when that did not work.
pub fn run_equalizer() -> io::Error {
    run("ashlar-equalizer.conf", &Equalizer::load().config())
}

fn run(name: &str, config: &str) -> io::Error {
    let file = crate::runtime_dir().join(name);
    if let Err(error) = std::fs::write(&file, config) {
        return error;
    }
    Command::new("pipewire").arg("-c").arg(&file).exec()
}

// ---- A clear voice

/// How much the clear voice takes at once (30 ms). It hears the speakers, so it also runs while they only play, and then
/// they go in its steps, too: with its own 10 ms they had 5 ms left for each, and crackled whenever the processor was busy.
const STEP: &str = "1440/48000";

/// What is done to the microphone before an app hears it
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Voice {
    /// Without noise, and without what the speakers play
    pub clear: bool,
    /// Quiet voices louder, loud ones quieter
    pub even: bool,
}

impl Voice {
    pub fn load() -> Voice {
        let settings = settings::load();
        Voice { clear: settings.flag("voice_clear", false), even: settings.flag("voice_even", false) }
    }

    pub fn save(self) {
        settings::save("voice_clear", self.clear);
        settings::save("voice_even", self.even);
    }

    /// Starts it with these settings, or ends it. This takes a moment.
    pub fn apply(self) -> bool {
        if self.clear || self.even {
            output(10, &["systemctl", "--user", "enable", VOICE_SERVICE]).0 && output(10, &["systemctl", "--user", "restart", VOICE_SERVICE]).0
        } else {
            output(10, &["systemctl", "--user", "disable", "--now", VOICE_SERVICE]).0
        }
    }

    fn config(self) -> String {
        let Voice { clear, even } = self;
        format!(
            r#"context.properties = {{ log.level = 1 }}
context.spa-libs = {{ audio.convert.* = audioconvert/libspa-audioconvert support.* = support/libspa-support }}
context.modules = [
{{ name = libpipewire-module-rt flags = [ ifexists nofail ] }}
{{ name = libpipewire-module-protocol-native }}
{{ name = libpipewire-module-client-node }}
{{ name = libpipewire-module-adapter }}
{{ name = libpipewire-module-echo-cancel args = {{
library.name = aec/libspa-aec-webrtc
monitor.mode = true
node.latency = {STEP}
audio.channels = 1 audio.position = [ MONO ]
aec.args = {{ webrtc.noise_suppression = {clear} webrtc.high_pass_filter = {clear} webrtc.gain_control = {even} }}
capture.props = {{ node.name = "{VOICE}_in" node.passive = true }}
source.props = {{ node.name = "{VOICE}" node.description = "Clear voice" media.class = Audio/Source filter.smart = true filter.smart.name = "ashlar-voice" }}
sink.props = {{ node.name = "{VOICE}_echo" node.passive = true }}
}} }}
]
"#
        )
    }
}

/// What its service runs
pub fn run_voice() -> io::Error {
    run("ashlar-voice.conf", &Voice::load().config())
}

/// The kind of filter for this band, and how wide it is. The outer two also move everything beyond them.
fn shape(band: usize) -> (&'static str, f64) {
    match band {
        0 => ("bq_lowshelf", 0.7),
        9 => ("bq_highshelf", 0.7),
        _ => ("bq_peaking", 1.41),
    }
}

/// The numbers of a filter, as PipeWire calculates them (the "Audio EQ Cookbook")
struct Filter {
    b: [f64; 3],
    a: [f64; 3],
}

fn filter(band: usize, gain: f64) -> Filter {
    let (kind, q) = shape(band);
    let a = 10f64.powf(gain / 40.0);
    let w = 2.0 * PI * BANDS[band] / RATE;
    let (sin, cos) = w.sin_cos();
    let alpha = sin / (2.0 * q);
    if kind == "bq_peaking" {
        return Filter { b: [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a], a: [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a] };
    }
    let root = 2.0 * a.sqrt() * alpha;
    let (up, down) = (a + 1.0, a - 1.0);
    // The two shelves are the same with the other sign.
    let c = if kind == "bq_lowshelf" { cos } else { -cos };
    let turn = if kind == "bq_lowshelf" { 1.0 } else { -1.0 };
    Filter {
        b: [a * (up - down * c + root), turn * 2.0 * a * (down - up * c), a * (up - down * c - root)],
        a: [up + down * c + root, turn * -2.0 * (down + up * c), up + down * c - root],
    }
}

impl Filter {
    fn at(&self, frequency: f64) -> f64 {
        let w = 2.0 * PI * frequency.min(RATE / 2.0) / RATE;
        let size = |[x, y, z]: [f64; 3]| {
            let real = x + y * w.cos() + z * (2.0 * w).cos();
            let other = y * w.sin() + z * (2.0 * w).sin();
            real.hypot(other)
        };
        20.0 * (size(self.b) / size(self.a)).max(1e-9).log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(text: &str) -> Json {
        Json::parse(text).unwrap()
    }

    const SINKS: &str = r#"[
        {"name":"ashlar_surface_eq","description":"Surface Go 2 Enhanced Speakers","mute":false,"ports":[],"active_port":null,"properties":{}},
        {"name":"ashlar_equalizer","description":"Equalizer","ports":[],"properties":{}},
        {"name":"built","description":"Built-in Audio Analog Stereo","mute":false,"active_port":"analog-output-speaker",
         "volume":{"front-left":{"value_percent":"40%"},"front-right":{"value_percent":"80%"}},
         "properties":{"device.name":"pci","device.description":"Built-in Audio"},
         "ports":[{"name":"analog-output-speaker","description":"Speakers","type":"Speaker","availability":"availability unknown"},
                  {"name":"analog-output-headphones","description":"Headphones","type":"Headphones","availability":"not available"}]},
        {"name":"bluez","description":"My Buds","properties":{"device.name":"bt","device.description":"My Buds"},"ports":[]}]"#;
    const CARDS: &str = r#"[{"name":"pci","properties":{"device.description":"Built-in Audio"},
        "profiles":{"off":{"priority":0},"output:hdmi":{"priority":5900,"available":true},"output:hdmi+input:mic":{"priority":5500,"available":true},"output:surround+input:mic":{"priority":9000,"available":false}},
        "ports":{"analog-output-speaker":{"description":"Speakers","availability":"availability unknown","profiles":["x"]},
                 "analog-input-mic":{"description":"Microphone","availability":"available","profiles":["output:hdmi+input:mic"]},
                 "hdmi-output-0":{"description":"HDMI / DisplayPort","availability":"available","profiles":["output:hdmi","output:hdmi+input:mic","output:surround+input:mic"]},
                 "hdmi-output-1":{"description":"HDMI / DisplayPort 2","availability":"not available","profiles":["output:hdmi"]}}}]"#;

    #[test]
    fn lists_what_the_sound_can_play_on() {
        let names = |tuned, chosen| {
            let all = found(Kind::Output, &json(SINKS), &json(CARDS), chosen, tuned);
            all.iter().map(|one| format!("{}{}", one.label, if one.used { "*" } else { "" })).collect::<Vec<_>>()
        };
        assert_eq!(names(false, "built"), ["Speakers*", "My Buds", "HDMI / DisplayPort"]);
        assert_eq!(names(true, "ashlar_surface_eq"), ["Speakers*", "My Buds", "HDMI / DisplayPort"]);
        let all = found(Kind::Output, &json(SINKS), &json(CARDS), "built", false);
        assert_eq!(all[2].way, Way::Switch { card: "pci".into(), profile: "output:hdmi+input:mic".into() });
        let plugged = SINKS.replace("not available", "available");
        let all = found(Kind::Output, &json(&plugged), &Json::Null, "built", false);
        assert_eq!(all.iter().map(|one| (&*one.label, one.used)).collect::<Vec<_>>(), [("Speakers", true), ("Headphones", false), ("My Buds", false)]);
        assert!(found(Kind::Input, &Json::Null, &Json::Null, "", false).is_empty());
    }

    #[test]
    fn a_microphone_is_no_speaker() {
        let sources = r#"[{"name":"built.monitor","properties":{}},{"name":"mic","description":"Built-in Audio","active_port":"analog-input-internal-mic",
            "properties":{"device.name":"pci","device.description":"Built-in Audio"},
            "ports":[{"name":"analog-input-internal-mic","description":"Internal Microphone","type":"Mic","availability":"availability unknown"}]}]"#;
        let all = found(Kind::Input, &json(sources), &json(CARDS), "mic", false);
        assert_eq!(all.iter().map(|one| &*one.label).collect::<Vec<_>>(), ["Internal Microphone", "Microphone"]);
    }

    #[test]
    fn knows_volume_and_balance() {
        let now = level(&json(SINKS).list()[2]);
        assert_eq!(now, Level { percent: 80.0, muted: false, balance: 50.0 });
        assert_eq!(sides(80.0, 50.0), (40.0, 80.0));
        assert_eq!(sides(80.0, -100.0), (80.0, 0.0));
        assert_eq!(sides(60.0, 0.0), (60.0, 60.0));
        assert_eq!(level(&Json::Null), Level::default());
    }

    #[test]
    fn lists_apps_without_our_own_parts() {
        let list = r#"[{"index":36,"mute":false,"volume":{"l":{"value_percent":"100%"}},"properties":{"node.name":"ashlar_surface_eq_out"}},
            {"index":70,"mute":true,"volume":{"l":{"value_percent":"50%"},"r":{"value_percent":"50%"}},"properties":{"application.name":"Brave","media.name":"Playback"}}]"#;
        let level = Level { percent: 50.0, muted: true, balance: 0.0 };
        assert_eq!(playing(&json(list)), [Player { index: "70".into(), name: "Brave".into(), level }]);
    }

    #[test]
    fn knows_who_listens() {
        let outputs = r#"[{"index":1,"source":64,"corked":false,"properties":{"application.name":"Recorder of the screen"}},
            {"index":2,"source":65,"corked":false,"properties":{"application.name":"Brave"}},
            {"index":3,"source":65,"corked":true,"properties":{"application.name":"Paused"}},
            {"index":4,"source":65,"corked":false,"properties":{"node.name":"ashlar_voice_in"}},
            {"index":5,"source":65,"corked":false,"properties":{"application.name":"Brave"}}]"#;
        let sources = r#"[{"index":64,"name":"built.monitor"},{"index":65,"name":"mic"}]"#;
        assert_eq!(listening(&json(outputs), &json(sources)), ["Brave"]);
        assert!(listening(&Json::Null, &Json::Null).is_empty());
        assert_eq!(PART % 2, 0);
        assert_eq!((loudest(&[0, 0, 0, 64]), loudest(&[0, 128]), loudest(&[])), (0.5, 1.0, 0.0));
        let config = Voice { clear: true, even: false }.config();
        assert!(config.contains("noise_suppression = true") && config.contains("gain_control = false"));
        assert!(config.contains("\nnode.latency = 1440/48000\n"));
        assert_eq!(config.matches('{').count(), config.matches('}').count());
    }

    #[test]
    fn the_filters_do_what_they_say() {
        for gain in [-12.0, -3.0, 6.0] {
            for band in 1..9 {
                assert!((filter(band, gain).at(BANDS[band]) - gain).abs() < 0.01, "{band}");
            }
            assert!((filter(0, gain).at(5.0) - gain).abs() < 0.2);
            assert!(filter(0, gain).at(5000.0).abs() < 0.05);
            assert!((filter(9, gain).at(23900.0) - gain).abs() < 0.3);
            assert!(filter(9, gain).at(500.0).abs() < 0.05);
        }
    }

    #[test]
    fn nothing_gets_louder_than_it_was() {
        for (_, _, bands) in PRESETS {
            let sound = Equalizer { on: true, tones: [6.0, 0.0, 6.0], bands };
            let room = 20.0 * sound.room().log10();
            for step in 0..400 {
                assert!(sound.at(20.0 * 1000f64.powf(f64::from(step) / 400.0)) + room < 0.1);
            }
        }
        assert_eq!(Equalizer::default().room(), 1.0);
        let quieter = Equalizer { bands: [-6.0; 10], ..Default::default() };
        assert!(quieter.room() > 0.99);
    }

    #[test]
    fn keeps_what_was_set() {
        let read = Equalizer::read(&json(r#"{"equalizer":true,"equalizer_tones":[3,0,-40],"equalizer_bands":[1,"x",2]}"#));
        assert_eq!((read.on, read.tones), (true, [3.0, 0.0, -12.0]));
        assert_eq!(read.bands[..3], [1.0, 0.0, 2.0]);
        assert_eq!(read.gains()[0], 4.0);
        assert_eq!(read.preset(), None);
        assert_eq!(Equalizer::read(&Json::Null).preset(), Some("flat"));
    }

    #[test]
    fn finds_the_equalizer_that_runs() {
        let printed = "\tid 63, type PipeWire:Interface:Node/3\n \t\tnode.name = \"ashlar_equalizer\"\n\tid 64, type X\n \t\tnode.name = \"ashlar_equalizer_out\"";
        assert_eq!(equalizer_node(printed).as_deref(), Some("63"));
        assert_eq!(equalizer_node("\tid 64, type X\n \t\tnode.name = \"ashlar_equalizer_out\""), None);
        let config = Equalizer { bands: [2.0; 10], ..Default::default() }.config();
        assert_eq!(config.matches("bq_").count(), 10);
        assert_eq!(config.matches('{').count(), config.matches('}').count());
    }
}
