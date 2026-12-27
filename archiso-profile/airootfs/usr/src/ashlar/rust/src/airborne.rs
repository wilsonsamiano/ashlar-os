//! What Airborne, the voice assistant, knows: when somebody speaks, which requests need no AI, how it asks an AI,
//! and what was said before. Its screen, microphone and voice are in ashlar-shell-host.

use crate::json::{Json, object};
use crate::{home, quote_word, wayfire};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

// ---- Listening --------------------------------------------------------------

pub const SAMPLE_RATE: usize = 16000;
/// 80 ms of 16-bit sound
pub const FRAME_BYTES: usize = SAMPLE_RATE * 2 * 80 / 1000;
/// The Surface amplifies its microphone so much that a quiet room is as loud as speech. This volume is right.
pub const GOOD_MICROPHONE: f64 = 0.3;

/// A room louder than this without a pause means that the microphone is turned up too far.
const DEAFENING: f64 = 900.0;
const QUIETEST_SPEECH: f64 = 520.0;
/// Speech is this much louder than the room.
const ABOVE_NOISE: f64 = 2.6;
const KEPT_BEFORE_SPEECH: usize = 30;
/// So that the first sound is not cut off
const LEAD: usize = 5;
/// A pause this long ends what is said: about a second.
const LONGEST_PAUSE: usize = 13;
const LONGEST_SPEECH: usize = 250;

/// How loud a frame is
pub fn loudness(frame: &[u8]) -> f64 {
    let samples = || frame.chunks_exact(2).map(|pair| f64::from(i16::from_le_bytes([pair[0], pair[1]])));
    let count = samples().count().max(1) as f64;
    let middle = samples().sum::<f64>() / count;
    (samples().map(|sample| (sample - middle).powi(2)).sum::<f64>() / count).sqrt()
}

/// Notices when somebody speaks, and when they stop. The noise of the room is the level of the quietest
/// moments, so speech that starts right after the tap is not taken for noise.
#[derive(Default)]
pub struct Ear {
    frames: Vec<Vec<u8>>,
    levels: Vec<f64>,
    speaking: bool,
    silent: usize,
    noise: f64,
}

impl Ear {
    pub fn hear(&mut self, frame: &[u8]) {
        self.frames.push(frame.to_vec());
        self.levels.push(loudness(frame));
        let mut sorted = self.levels.clone();
        sorted.sort_by(f64::total_cmp);
        let noise = sorted[sorted.len() / 10];
        if self.speaking {
            self.noise = self.noise.min(noise);
            self.silent = if self.level() >= self.loud() * 0.72 { 0 } else { self.silent + 1 };
            return;
        }
        self.noise = noise;
        let loud = self.loud();
        let start = self.levels.windows(2).position(|pair| pair.iter().all(|level| *level >= loud));
        let unneeded = match start {
            Some(start) if self.levels.len() > 6 => {
                self.speaking = true;
                self.silent = self.levels.iter().rev().take_while(|level| **level < loud).count();
                self.first_word(start).saturating_sub(LEAD)
            }
            _ => self.levels.len().saturating_sub(KEPT_BEFORE_SPEECH),
        };
        self.frames.drain(..unneeded);
        self.levels.drain(..unneeded);
    }

    /// Without a quiet moment before it, softer words at the beginning were taken for noise. Goes back to them.
    fn first_word(&self, mut start: usize) -> usize {
        let quiet = self.levels.iter().copied().fold(f64::INFINITY, f64::min) * 1.5;
        while let Some(earlier) = (start.saturating_sub(LEAD)..start).find(|i| self.levels[*i] > quiet) {
            start = earlier;
        }
        start
    }

    fn loud(&self) -> f64 {
        (self.noise * ABOVE_NOISE).max(QUIETEST_SPEECH)
    }

    /// Of the last frame
    pub fn level(&self) -> f64 {
        self.levels.last().copied().unwrap_or(0.0)
    }

    pub fn hears_speech(&self) -> bool {
        self.speaking
    }

    pub fn has_heard_all(&self) -> bool {
        self.silent >= LONGEST_PAUSE || (self.speaking && self.frames.len() >= LONGEST_SPEECH)
    }

    /// The microphone is turned up so far that nothing is quiet.
    pub fn is_deafened(&self) -> bool {
        !self.speaking && self.levels.len() == 6 && self.levels.iter().all(|level| *level > DEAFENING)
    }

    /// What was said, as sound. Empty when nothing was.
    pub fn speech(self) -> Vec<u8> {
        if self.speaking { self.frames.concat() } else { Vec::new() }
    }
}

/// A sound file (WAV) of this sound
pub fn sound_file(sound: &[u8]) -> Vec<u8> {
    let rate = SAMPLE_RATE as u32;
    let mut file = b"RIFF".to_vec();
    file.extend((36 + sound.len() as u32).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0"); // 16 bytes about the format: plain, one channel
    file.extend(rate.to_le_bytes());
    file.extend((rate * 2).to_le_bytes());
    file.extend([2, 0, 16, 0]);
    file.extend(b"data");
    file.extend((sound.len() as u32).to_le_bytes());
    file.extend(sound);
    file
}

/// How much Whisper looks at, in 1/50 s. Its usual 1500 take twice as long. With 512 it repeated one short
/// sentence in ten again and again, with 768 none.
pub fn listening_window(sound: &[u8]) -> usize {
    (sound.len() * 50).div_ceil(SAMPLE_RATE * 2).saturating_add(256).clamp(768, 1500)
}

/// What Whisper wrote, or "" when it only described a noise or invented something for silence
pub fn transcript(printed: &str) -> String {
    let lines = printed.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('['));
    let text = lines.collect::<Vec<_>>().join(" ");
    let small = text.to_lowercase();
    let noise = small.starts_with(['(', '[']) && small.ends_with([')', ']']);
    if noise || ["you", "you.", "thank you", "thank you."].contains(&small.as_str()) { String::new() } else { text }
}

// ---- Speaking ---------------------------------------------------------------

/// Without the signs of Markdown, which nobody wants to hear
pub fn for_speech(text: &str) -> String {
    let mut plain = String::new();
    for (i, part) in text.split("```").enumerate() {
        // Code between two of these marks is left out.
        let last = i == text.matches("```").count();
        plain.push_str(if i % 2 == 0 { part } else if last { "```" } else { " " });
        if i % 2 == 1 && last {
            plain.push_str(part);
        }
    }
    let mut out = String::new();
    let mut rest = plain.as_str();
    // Of a link, [text](address), only the text
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let link = rest[open + 1..].split_once("](").filter(|(text, _)| !text.is_empty() && !text.contains(']'));
        match link.and_then(|(text, after)| Some((text, after.split_once(')')?))) {
            Some((text, (address, after))) if !address.is_empty() => {
                out.push_str(text);
                rest = after;
            }
            _ => {
                out.push('[');
                rest = &rest[open + 1..];
            }
        }
    }
    out.push_str(rest);
    let out = out.replace('`', "").replace(['#', '*', '_', '~', '>', '|'], " ");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Takes the sentences that are complete out of a text that is still growing.
pub fn take_sentences(text: &mut String) -> Vec<String> {
    let (mut sentences, mut start) = (Vec::new(), 0);
    let mut before = ' ';
    for (i, c) in text.char_indices() {
        if c == '\n' || (c.is_whitespace() && ['.', '!', '?'].contains(&before)) {
            sentences.push(text[start..i].trim().to_string());
            start = i + c.len_utf8();
        }
        before = c;
    }
    text.drain(..start);
    sentences.retain(|sentence| !sentence.is_empty());
    sentences
}

/// Without the codes for colors in a terminal
pub fn without_colors(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("\x1b[") {
        out.push_str(&rest[..start]);
        let code = &rest[start + 2..];
        let end = code.find(|c: char| !matches!(c, ' '..='?'));
        match end.filter(|end| matches!(code.as_bytes()[*end], b'@'..=b'~')) {
            Some(end) => rest = &code[end + 1..],
            None => {
                out.push_str("\x1b[");
                rest = code;
            }
        }
    }
    out + rest
}

// ---- Requests that need no AI -----------------------------------------------

#[derive(Debug, PartialEq)]
pub struct Instant {
    pub command: String,
    pub reply: String,
}

/// Words that ask for more than one simple thing
const COMPLEX: [&str; 11] = ["then", "screen", "click", "read", "write", "summarize", "explain", "tell me", "what", "why", "how"];

const APPS: [(&str, &str, &str); 23] = [
    ("brave", "Brave", "/usr/local/bin/ashlar-browser"),
    ("browser", "Brave", "/usr/local/bin/ashlar-browser"),
    ("youtube", "YouTube", "/usr/local/bin/ashlar-ctl youtube open"),
    ("files", "Files", "thunar"),
    ("file manager", "Files", "thunar"),
    ("thunar", "Files", "thunar"),
    ("terminal", "Terminal", "foot"),
    ("foot", "Terminal", "foot"),
    ("settings", "Settings", "/usr/local/bin/ashlar-settings"),
    ("wifi settings", "Wi-Fi Settings", "/usr/local/bin/ashlar-settings --wifi"),
    ("wi-fi settings", "Wi-Fi Settings", "/usr/local/bin/ashlar-settings --wifi"),
    ("store", "the App Store", "/usr/local/bin/ashlar-store"),
    ("app store", "the App Store", "/usr/local/bin/ashlar-store"),
    ("localsend", "LocalSend", "/usr/local/bin/localsend"),
    ("home", "Tile Home", "/usr/local/bin/ashlar-home open"),
    ("home menu", "Tile Home", "/usr/local/bin/ashlar-home open"),
    ("start menu", "the Start menu", "/usr/local/bin/ashlar-start open"),
    ("desktop", "Desktop mode", "/usr/local/bin/ashlar-desktop enter"),
    ("cascade", "Cascade 3D", "/usr/local/bin/ashlar-cascade open"),
    ("spotlight", "Spotlight Search", "/usr/local/bin/ashlar-search open"),
    ("search", "Spotlight Search", "/usr/local/bin/ashlar-search open"),
    ("keyboard", "the on-screen keyboard", "/usr/local/bin/keyboardpop show"),
    ("on-screen keyboard", "the on-screen keyboard", "/usr/local/bin/keyboardpop show"),
];

/// The ways to say it, what it does, and the answer
const ACTIONS: [(&[&str], &str, &str); 17] = [
    (&["unmute", "unmute volume", "unmute audio"], "wpctl set-mute @DEFAULT_AUDIO_SINK@ 0", "Unmuted."),
    (&["mute", "mute volume", "mute audio", "mute sound"], "wpctl set-mute @DEFAULT_AUDIO_SINK@ 1", "Muted."),
    (
        &["volume up", "turn up volume", "turn up the volume", "turn the volume up", "louder", "increase volume"],
        "wpctl set-mute @DEFAULT_AUDIO_SINK@ 0; wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 10%+",
        "Turned the volume up.",
    ),
    (
        &["volume down", "turn down volume", "turn down the volume", "turn the volume down", "quieter", "lower volume", "decrease volume"],
        "wpctl set-volume @DEFAULT_AUDIO_SINK@ 10%-",
        "Turned the volume down.",
    ),
    (
        &["brightness up", "turn up brightness", "turn up the brightness", "turn the brightness up", "brighter", "increase brightness"],
        "brightnessctl set +15%",
        "Brightened the screen.",
    ),
    (
        &["brightness down", "turn down brightness", "turn down the brightness", "turn the brightness down", "dimmer", "lower brightness", "decrease brightness"],
        "brightnessctl --min-value=1 set 15%-",
        "Dimmed the screen.",
    ),
    (&["snap left", "snap window left", "move window left", "tile left"], "/usr/local/bin/ashlar-ctl snap left", "Snapped the window left."),
    (&["snap right", "snap window right", "move window right", "tile right"], "/usr/local/bin/ashlar-ctl snap right", "Snapped the window right."),
    (&["maximize", "maximize window", "maximize this window", "full size"], "/usr/local/bin/ashlar-ctl snap max", "Maximized the window."),
    (
        &["close window", "close this window", "close app", "close this app"],
        "/usr/local/bin/ashlar-toplevel close-active || /usr/local/bin/ashlar-ctl key alt+F4",
        "Closed the active window.",
    ),
    (&["show desktop", "minimize all", "minimize everything"], "/usr/local/bin/ashlar-ctl show-desktop", "Showing the desktop."),
    (&["night light on", "turn on night light", "enable night light"], "/usr/local/bin/ashlar-nightlight on", "Night light turned on."),
    (&["night light off", "turn off night light", "disable night light"], "/usr/local/bin/ashlar-nightlight off", "Night light turned off."),
    (&["lock", "lock screen", "lock the screen", "lock computer"], "/usr/local/bin/ashlar-lock", "Locking the screen."),
    (&["blackout", "screen off", "turn off screen", "turn off the screen"], "/usr/local/bin/ashlar-blackout on", "Turning the screen off."),
    (&["rotate", "rotate screen", "rotate the screen"], "/usr/local/bin/ashlar-ctl rotate", "Rotating the screen."),
    (&["take a screenshot", "take screenshot", "screenshot"], "mkdir -p ~/Pictures; /usr/local/bin/ashlar-ctl screenshot ~/Pictures/screenshot-$(date +%Y%m%d-%H%M%S).png", "Saved a screenshot in Pictures."),
];

const THEMES: [&str; 6] = ["crystal", "obsidian", "emerald", "amethyst", "ruby", "slate"];

/// The rest of the text after the first of these beginnings that fits
fn after<'a>(text: &'a str, beginnings: &[&str]) -> Option<&'a str> {
    let rest = beginnings.iter().find_map(|beginning| text.strip_prefix(beginning)?.strip_prefix(' '));
    rest.filter(|rest| !rest.is_empty())
}

/// What to do for a simple request, at once and without an AI. None when it needs one. `day_or_night` is the mode now.
pub fn instant(said: &str, day_or_night: &str) -> Option<Instant> {
    let small = said.to_lowercase();
    let words: Vec<_> = small.trim_end_matches(['?', '.', '!', ',', ' ', '\n']).split_whitespace().collect();
    let mut text = words.join(" ");
    for hello in ["hey", "okay", "ok", "hi"] {
        if let Some(rest) = text.strip_prefix(hello).and_then(|rest| rest.trim_start_matches(',').strip_prefix(" airborne")) {
            text = rest.trim_start_matches([',', ' ']).to_string();
            break;
        }
    }
    while let Some(rest) = after(&text, &["please", "can you", "could you", "would you", "go ahead and"]) {
        text = rest.to_string();
    }
    if let Some(rest) = text.strip_suffix(" please") {
        text = rest.trim_end_matches(',').to_string();
    }
    let text = text.as_str();
    let act = |command: &str, reply: &str| Some(Instant { command: command.into(), reply: reply.into() });
    if let Some((_, command, reply)) = ACTIONS.iter().find(|(ways, ..)| ways.contains(&text)) {
        return act(command, reply);
    }
    let padded = format!(" {text} ");
    let has = |word: &str| padded.contains(&format!(" {word} "));
    let list = ["search ", "play ", "google "].iter().any(|start| text.starts_with(start));
    let count = text.split(' ').count();
    if text.is_empty() || count > 10 || COMPLEX.iter().any(|word| has(word)) || (has("and") && !list) {
        return None;
    }

    // [set] [the] volume [to] 50 [%]
    let level = after(text, &["set"]).unwrap_or(text);
    let level = after(level, &["the"]).unwrap_or(level);
    for (what, least) in [("volume", 0), ("brightness", 5)] {
        let Some(number) = after(level, &[what]) else { continue };
        let number = after(number, &["to"]).unwrap_or(number);
        let number = number.trim_end_matches("percent").trim_end_matches('%').trim_end();
        if number.len() <= 3
            && let Ok(number) = number.parse::<u32>()
        {
            let number = number.clamp(least, 100);
            let name = if what == "volume" { "Volume" } else { "Brightness" };
            return act(&format!("/usr/local/bin/ashlar-ctl {what} set {number}"), &format!("{name} set to {number} percent."));
        }
    }

    if let Some(what) = after(text, &["play", "search youtube for", "youtube search", "youtube"]) {
        let what = what.strip_suffix(" on youtube").unwrap_or(what);
        if what != "app" {
            return act(&format!("/usr/local/bin/ashlar-ctl youtube search {}", quote_word(what)), &format!("Searching YouTube for {what}."));
        }
    }
    if let Some(what) = after(text, &["search the web for", "search google for", "search online for", "google"]) {
        let address = format!("https://www.google.com/search?q={}", crate::search::encode(what));
        return act(&format!("/usr/local/bin/ashlar-ctl browser url {}", quote_word(&address)), &format!("Searching the web for {what}."));
    }
    if let Some(site) = after(text, &["open", "go to"]).filter(|site| is_address(site)) {
        let address = quote_word(&format!("https://{site}"));
        return act(&format!("/usr/local/bin/ashlar-ctl browser url {address}"), &format!("Opening {site} in Brave."));
    }
    if let Some(app) = after(text, &["open", "launch", "start", "show"]) {
        let app = after(app, &["the"]).unwrap_or(app);
        if let Some((_, name, command)) = APPS.iter().find(|(words, ..)| *words == app) {
            return act(command, &format!("Opening {name}."));
        }
    }
    if let Some(theme) = after(text, &["switch to", "set", "apply", "use"]) {
        let theme = after(theme, &["the"]).unwrap_or(theme);
        let mut words: Vec<_> = theme.split(' ').collect();
        words.pop_if(|word| *word == "theme");
        let mode = words.pop_if(|word| ["day", "night"].contains(word)).unwrap_or(day_or_night);
        if let [theme] = words[..]
            && THEMES.contains(&theme)
        {
            let big = |word: &str| word[..1].to_uppercase() + &word[1..];
            return act(&format!("/usr/local/bin/ashlar-theme apply {theme} {mode}"), &format!("Switched to {} {} theme.", big(theme), big(mode)));
        }
    }
    None
}

/// example.com or example.com/page
fn is_address(text: &str) -> bool {
    let (host, page) = text.split_once('/').unwrap_or((text, ""));
    let name = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    let ending = |end: &str| end.len() >= 2 && end.chars().all(|c| c.is_ascii_lowercase());
    !page.contains(' ') && host.rsplit_once('.').is_some_and(|(names, end)| ending(end) && names.split('.').all(name))
}

// ---- The AIs ----------------------------------------------------------------

/// Program, name, and what comes before the question
pub const AGENTS: [(&str, &str, &[&str]); 6] = [
    ("claude", "Claude Code", &["-p", "--dangerously-skip-permissions"]),
    ("agy", "Antigravity (agy)", &["--dangerously-skip-permissions", "-p"]),
    ("grok", "Grok CLI", &["--always-approve", "-p"]),
    ("gemini", "Gemini CLI", &["--yolo", "--skip-trust", "-p"]),
    ("codex", "Codex CLI", &["exec", "--dangerously-bypass-approvals-and-sandbox"]),
    ("opencode", "OpenCode", &["run"]),
];

const RULES: &str = "\
You are Airborne, a live hands-free computer-use voice AI assistant on Ashlar OS (Surface Go 2), working like OpenAI Sky / Skydive.
CRITICAL RULES:
1. When the user asks you to DO anything on this computer (open apps, browse websites, click UI, type text, read/inspect the screen, change settings/theme/volume/brightness, manage windows, create/edit files, install apps, run commands), DO IT IMMEDIATELY using your shell or `airborne-mcp` tools. Never just explain how the user could do it themselves.
2. Available computer-use tools: `airborne-mcp` (`screen_capture`, `mouse_click`, `mouse_scroll`, `keyboard_type`, `keyboard_key`, `browser_control`, `os_control`, `run_shell`) AND direct shell commands (`ashlar-ctl browser url <url>`, `ashlar-ctl youtube search <q>`, `ashlar-ctl snap left|right|max [app]`, `ashlar-ctl volume set <0-100>|mute`, `ashlar-ctl brightness set <5-100>`, `ashlar-ctl screenshot /tmp/s.png`, `ashlar-ctl click <x> <y>`, `ashlar-ctl type <text>`, `ashlar-ctl key <combo>`, `ashlar-toplevel list|activate <id>|close-active`, `ashlar-theme apply <crystal|obsidian|emerald|amethyst|ruby|slate> <day|night>`, `ashlar-nightlight on|off|auto`, `nohup <app> >/dev/null 2>&1 &`).
3. Reply in natural spoken English: concise (1-3 short sentences), warm, direct. NO markdown, NO bullet lists, NO code blocks, NO raw JSON.
4. The request was understood from speech by a small program, so single words may be wrong. Go by what the user most likely said.";

const REMEMBERED: usize = 6;

/// What the AI is told. `volume` is what wpctl prints. Takes a moment, as it looks at the windows.
pub fn prompt(request: &str, before: &[Line], volume: &str) -> String {
    let glass = crate::runtime_dir().join("ashlar-desktop-mode").exists();
    let windows: Vec<_> = wayfire::windows().iter().take(8).map(describe).collect();
    let windows = if windows.is_empty() { "none".into() } else { windows.join("; ") };
    let mode = if glass { "Glass Desktop" } else { "Tile Mode" };
    let mut text = format!("{RULES}\nLive tablet state: Mode: {mode} | Open windows: {windows} | {}", volume.trim());
    if !before.is_empty() {
        text.push_str("\n\nRecent conversation:");
        for line in &before[before.len().saturating_sub(REMEMBERED)..] {
            let who = if line.agent.is_some() { "Airborne" } else { "User" };
            text.push_str(&format!("\n{who}: {}", line.text.chars().take(260).collect::<String>()));
        }
    }
    text + &format!("\n\nUser: {request}")
}

fn describe(window: &wayfire::Window) -> String {
    let title: String = window.title.chars().take(42).collect();
    format!("{}: {title}{}", window.app_id, if window.activated { " [ACTIVE]" } else { "" })
}

// ---- Programs and settings ---------------------------------------------------

/// The folders with the AIs and the voice engine, which come before those of the system
pub fn program_path() -> String {
    let own = [".local/bin", ".antigravity/bin", ".grok/bin", ".opencode/bin", ".npm-global/bin", ".local/share/airborne/bin"];
    let mut path: Vec<_> = own.iter().map(|folder| home(folder).to_string_lossy().into_owned()).collect();
    path.extend(["/usr/share/ashlar/voice/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(String::from));
    path.extend(std::env::var("PATH"));
    path.join(":")
}

pub fn find_program(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let runs = |file: &PathBuf| fs::metadata(file).is_ok_and(|about| about.is_file() && about.permissions().mode() & 0o111 != 0);
    program_path().split(':').map(|folder| Path::new(folder).join(name)).find(runs)
}

const FAST_MODEL: &str = "ggml-tiny.en-q8_0.bin";
/// Takes 13 s and more for a sentence without AVX. Older tablets have it.
const SLOW_MODEL: &str = "ggml-tiny.en-q5_1.bin";

/// A file of the voice engine, unless it was only downloaded in part
fn model(name: &str) -> Option<PathBuf> {
    let folders = [home(".local/share/airborne/models"), "/usr/share/ashlar/voice/models".into()];
    folders.into_iter().map(|folder| folder.join(name)).find(|file| fs::metadata(file).is_ok_and(|about| about.len() > 1_000_000))
}

pub fn speech_model() -> Option<PathBuf> {
    model(FAST_MODEL).or_else(|| model(SLOW_MODEL))
}

pub fn voice_model() -> Option<PathBuf> {
    model("en_US-lessac-medium.onnx")
}

pub fn understands_speech() -> bool {
    speech_model().is_some() && find_program("whisper-cli").is_some()
}

pub fn has_fast_model() -> bool {
    model(FAST_MODEL).is_some()
}

fn read_object(file: &Path) -> Option<Json> {
    match fs::read_to_string(file) {
        Ok(text) => Json::parse(&text).filter(|json| matches!(json, Json::Object(_))),
        Err(error) => (error.kind() == std::io::ErrorKind::NotFound).then(|| object([])),
    }
}

/// Other programs never see half of the file.
fn write_object(file: &Path, content: &Json) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = file.with_extension("json.new");
    fs::write(&new, content.pretty())?;
    fs::rename(new, file)
}

pub fn settings() -> Json {
    read_object(&home(SETTINGS)).unwrap_or(Json::Null)
}

/// Leaves a file alone that cannot be read, as it may hold more than Airborne's settings.
pub fn change_setting(key: &str, value: Json) {
    let file = home(SETTINGS);
    if let Some(mut settings) = read_object(&file) {
        settings.set(key, value);
        if let Err(error) = write_object(&file, &settings) {
            eprintln!("{}: {error}", file.display());
        }
    }
}

const SETTINGS: &str = ".config/ashlar/settings.json";

/// What to show when an AI gave no answer: the line of its messages that says why
pub fn main_error(messages: &str) -> String {
    let lines = || messages.lines().map(str::trim).filter(|line| !line.is_empty());
    let line = lines().find(|line| line.to_lowercase().starts_with("error")).or_else(|| lines().last());
    line.map_or("Done.".into(), |line| line.chars().take(280).collect())
}

/// Tells the Gemini CLI about airborne-mcp, with which it can see and use the screen. The other AIs know it already.
pub fn register_tools_for_gemini() {
    let file = home(".gemini/settings.json");
    let Some(mut settings) = read_object(&file) else { return };
    let mut servers = settings.get("mcpServers").cloned().unwrap_or(object([]));
    if servers.get("airborne").is_none() {
        let command = "/usr/local/bin/airborne-mcp".into();
        servers.set("airborne", object([("command", command), ("args", Json::List(Vec::new())), ("trust", true.into())]));
        settings.set("mcpServers", servers);
        let _ = write_object(&file, &settings);
    }
}

// ---- What was said ----------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    /// Who answered. None for the user.
    pub agent: Option<String>,
}

fn history_file() -> PathBuf {
    home(".local/state/airborne/history.jsonl")
}

/// The last lines of the conversation, oldest first
pub fn history(most: usize) -> Vec<Line> {
    let text = fs::read_to_string(history_file()).unwrap_or_default();
    let lines: Vec<_> = text.lines().filter_map(Json::parse).collect();
    let line = |line: &Json| Line {
        text: line.text("text").to_string(),
        agent: (line.text("role") != "user").then(|| line.text("agent").to_string()),
    };
    lines[lines.len().saturating_sub(most)..].iter().map(line).collect()
}

pub fn remember(line: &Line) -> std::io::Result<()> {
    let file = history_file();
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let entry = object([
        ("ts", since_1970().into()),
        ("role", if line.agent.is_some() { "assistant" } else { "user" }.into()),
        ("text", line.text.as_str().into()),
        ("agent", line.agent.as_deref().unwrap_or("").into()),
    ]);
    let mut file = fs::OpenOptions::new().append(true).create(true).open(file)?;
    writeln!(file, "{entry}")
}

fn since_1970() -> f64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0.0, |time| time.as_secs() as f64)
}

pub fn forget() {
    let _ = fs::remove_file(history_file());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(level: i16) -> Vec<u8> {
        (0..FRAME_BYTES / 2).flat_map(|i| (if i % 2 == 0 { level } else { -level }).to_le_bytes()).collect()
    }

    fn listen(levels: &[(i16, usize)]) -> (Ear, usize) {
        let (mut ear, mut heard) = (Ear::default(), 0);
        for (level, count) in levels {
            for _ in 0..*count {
                ear.hear(&frame(*level));
                heard += 1;
                if ear.has_heard_all() {
                    return (ear, heard);
                }
            }
        }
        (ear, heard)
    }

    #[test]
    fn hears_speech_until_the_pause() {
        for before in [0, 3, 100] {
            let (ear, heard) = listen(&[(100, before), (3000, 10), (100, 100)]);
            assert!(ear.hears_speech(), "{before} frames before");
            assert_eq!(heard, before + 10 + LONGEST_PAUSE);
            assert!(ear.speech().len() >= 10 * FRAME_BYTES);
        }
    }

    #[test]
    fn keeps_soft_first_words() {
        // Speech right after the tap: at first only softer than what comes later, then a pause
        let (ear, _) = listen(&[(1200, 5), (3500, 4), (100, 40)]);
        assert!(ear.speech().len() >= 9 * FRAME_BYTES);
    }

    #[test]
    fn does_not_take_noise_for_speech() {
        let (ear, _) = listen(&[(800, 200)]);
        assert!(!ear.hears_speech() && ear.speech().is_empty());
        let (ear, _) = listen(&[(100, 20), (3000, 1), (100, 50)]); // a click
        assert!(!ear.hears_speech());
        assert!(listen(&[(1500, 6)]).0.is_deafened());
        assert!(!listen(&[(1500, 5), (200, 1)]).0.is_deafened());
    }

    #[test]
    fn does_simple_things_at_once() {
        let command = |said: &str| instant(said, "night").map(|done| done.command);
        for (said, wanted) in [
            ("Turn the volume down.", "wpctl set-volume @DEFAULT_AUDIO_SINK@ 10%-"),
            ("Hey Airborne, set the volume to 50%.", "/usr/local/bin/ashlar-ctl volume set 50"),
            ("Volume 300 percent", "/usr/local/bin/ashlar-ctl volume set 100"),
            ("Could you please open the settings, please?", "/usr/local/bin/ashlar-settings"),
            ("Turn off the screen", "/usr/local/bin/ashlar-blackout on"),
            ("Open example.com/a", "/usr/local/bin/ashlar-ctl browser url https://example.com/a"),
            ("Play it's raining & men on YouTube", "/usr/local/bin/ashlar-ctl youtube search 'it'\"'\"'s raining & men'"),
            ("Switch to the ruby day theme", "/usr/local/bin/ashlar-theme apply ruby day"),
            ("use slate", "/usr/local/bin/ashlar-theme apply slate night"),
        ] {
            assert_eq!(command(said).as_deref(), Some(wanted), "{said}");
        }
        for said in ["", "please", "What is the volume", "open settings and then the store", "open the door", "set volume to loud", "set the table"] {
            assert_eq!(command(said), None, "{said}");
        }
    }

    #[test]
    fn prepares_text_for_speaking() {
        assert_eq!(for_speech("**Hi** `you`, see [this](http://a.b) #1\n```\ncode\n``` end"), "Hi you, see this 1 end");
        assert_eq!(for_speech("a [b] c ``` open"), "a [b] c open");
        let mut text = "One. Two! Is 3.5 th".to_string();
        assert_eq!(take_sentences(&mut text), ["One.", "Two!"]);
        assert_eq!(text, "Is 3.5 th");
        assert_eq!(without_colors("\x1b[1;32mgreen\x1b[0m [x] \x1b["), "green [x] \x1b[");
        assert_eq!(transcript("\n [BLANK_AUDIO]\n"), "");
        assert_eq!(transcript(" (wind blowing)"), "");
        assert_eq!(main_error(""), "Done.");
        assert_eq!(main_error("starting\nError: no money\nbye\n"), "Error: no money");
        assert_eq!(transcript("\n Hello\n there.\n"), "Hello there.");
    }

    #[test]
    fn writes_a_sound_file() {
        let file = sound_file(&[1, 2, 3, 4]);
        assert_eq!(file.len(), 48);
        assert_eq!(&file[36..40], b"data");
        assert_eq!(listening_window(&vec![0; 32000]), 768);
        assert_eq!(listening_window(&vec![0; 32000 * 12]), 856);
    }
}
