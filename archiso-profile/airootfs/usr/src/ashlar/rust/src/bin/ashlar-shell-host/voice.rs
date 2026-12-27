//! Airborne's ears, voice and mind: the programs that record, understand, speak and answer. Each piece of `Work`
//! runs on its own thread, tells the screen what happens, and ends with its programs when it is dropped.

use crate::gtk::Line;
use ashlar_native::airborne::{self as air, Ear};
use ashlar_native::{home, runtime_dir, terminate};
use std::fs;
use std::io::{BufRead, BufReader, Read, Result, Write};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

const LONGEST_UNDERSTANDING: Duration = Duration::from_secs(45);
/// For a program that was asked to end
const LONGEST_END: Duration = Duration::from_secs(2);
const PIPER_RATE: &str = "22050";

pub enum Event {
    /// How loud it is, from 0 to 1
    Level(f64),
    /// Somebody has begun to speak.
    Hearing,
    /// The microphone is off, and what was said is turned into text.
    Understanding,
    Heard(String),
    NothingHeard,
    /// There was speech or noise, but no words in it.
    NotUnderstood,
    Problem(String),
    /// A step of the setup
    Step(String),
    /// The answer, as far as it has come
    Answer(String),
    Answered(String),
    Speaking,
    Finished,
}

/// Events with the number of the work that they come from: some may still be on their way when it is over.
pub type Events = Line<(u32, Event)>;

#[derive(Clone, Default)]
struct Programs(Arc<Mutex<Running>>);

#[derive(Default)]
struct Running {
    stopped: bool,
    children: Vec<Child>,
}

impl Programs {
    fn lock(&self) -> MutexGuard<'_, Running> {
        self.0.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    fn stopped(&self) -> bool {
        self.lock().stopped
    }

    /// Starts a program. Nothing starts anymore once these are stopped.
    fn start(&self, command: &mut Command) -> Result<Started> {
        let mut running = self.lock();
        if running.stopped {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let mut child = command.env("PATH", air::program_path()).env("NPM_CONFIG_PREFIX", home(".npm-global")).spawn()?;
        let started = Started { id: child.id(), input: child.stdin.take(), output: child.stdout.take(), errors: child.stderr.take() };
        running.children.push(child);
        Ok(started)
    }

    /// Waits until a program has ended, but not longer than this. Whether it went well
    fn wait(&self, id: u32, longest: Option<Duration>) -> bool {
        let started = Instant::now();
        loop {
            let mut running = self.lock();
            let Some(place) = running.children.iter().position(|child| child.id() == id) else { return false };
            if !matches!(running.children[place].try_wait(), Ok(None)) {
                return running.children.remove(place).wait().is_ok_and(|status| status.success());
            }
            drop(running);
            if longest.is_some_and(|longest| started.elapsed() > longest) {
                self.end_one(id);
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn end_one(&self, id: u32) {
        let mut running = self.lock();
        if let Some(place) = running.children.iter().position(|child| child.id() == id) {
            end(vec![running.children.remove(place)]);
        }
    }

    fn stop(&self) {
        let mut running = self.lock();
        running.stopped = true;
        end(std::mem::take(&mut running.children));
    }
}

struct Started {
    id: u32,
    input: Option<ChildStdin>,
    output: Option<ChildStdout>,
    errors: Option<ChildStderr>,
}

/// Asks these programs to end, and makes them if they do not.
fn end(children: Vec<Child>) {
    if children.is_empty() {
        return;
    }
    children.iter().for_each(terminate);
    thread::spawn(move || {
        let asked = Instant::now();
        for mut child in children {
            while matches!(child.try_wait(), Ok(None)) && asked.elapsed() < LONGEST_END {
                thread::sleep(Duration::from_millis(20));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    });
}

pub struct Work {
    programs: Programs,
    send_now: Arc<AtomicBool>,
}

impl Drop for Work {
    fn drop(&mut self) {
        self.programs.stop();
    }
}

impl Work {
    fn begin(work: impl FnOnce(&Programs, &AtomicBool) + Send + 'static) -> Work {
        let new = Work { programs: Programs::default(), send_now: Arc::default() };
        let (programs, send_now) = (new.programs.clone(), new.send_now.clone());
        thread::spawn(move || work(&programs, &send_now));
        new
    }

    /// Does not wait for a pause in what is said.
    pub fn send_now(&self) {
        self.send_now.store(true, Ordering::Relaxed);
    }
}

// ---- Ears ---------------------------------------------------------------------

/// Listens until something was said, and turns it into text. `patient` when it may take as long as it likes.
pub fn listen(patient: bool, tell: impl Fn(Event) + Send + 'static) -> Work {
    Work::begin(move |programs, send_now| {
        let result = hear(patient, programs, send_now, &tell);
        if programs.stopped() {
            return;
        }
        tell(match result {
            Ok(Some(sound)) => {
                tell(Event::Understanding);
                understand(&sound, programs).unwrap_or_else(|error| Event::Problem(format!("Speech cannot be understood: {error}")))
            }
            Ok(None) => Event::NothingHeard,
            Err(error) => Event::Problem(error),
        });
    })
}

fn hear(patient: bool, programs: &Programs, send_now: &AtomicBool, tell: &impl Fn(Event)) -> std::result::Result<Option<Vec<u8>>, String> {
    const NO_SOUND: &str = "The microphone gives no sound. Check it in Settings, or type below.";
    let rate = air::SAMPLE_RATE.to_string();
    let mut command = Command::new("pw-record");
    command.args(["--raw", "--rate", &rate, "--channels", "1", "--format", "s16", "-"]);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let started = programs.start(&mut command).map_err(|error| format!("The microphone cannot be used: {error}"))?;
    let mut sound = started.output.ok_or(NO_SOUND)?;
    let (mut ear, mut frame, mut heard_anything) = (Ear::default(), vec![0; air::FRAME_BYTES], false);
    while sound.read_exact(&mut frame).is_ok() {
        heard_anything = true;
        let speaking = ear.hears_speech();
        ear.hear(&frame);
        tell(Event::Level((ear.level() / 3500.0).min(1.0)));
        if ear.hears_speech() && !speaking {
            tell(Event::Hearing);
        }
        if ear.is_deafened() && lower_microphone(programs) {
            ear = Ear::default();
        }
        let asked = send_now.load(Ordering::Relaxed);
        if ear.has_heard_all() || asked {
            let speech = ear.speech();
            // Less than a third of a second is a knock, not a word.
            if asked || !patient || speech.len() >= 4 * air::FRAME_BYTES {
                programs.end_one(started.id);
                return Ok(Some(speech).filter(|speech| speech.len() >= 4 * air::FRAME_BYTES));
            }
            ear = Ear::default();
        }
    }
    if heard_anything { Ok(None) } else { Err(NO_SOUND.into()) }
}

/// False if it is not turned up too far.
fn lower_microphone(programs: &Programs) -> bool {
    const MICROPHONE: &str = "@DEFAULT_AUDIO_SOURCE@";
    let volume = output_of(programs, "wpctl", &["get-volume", MICROPHONE]);
    let volume: Option<f64> = volume.split_whitespace().nth(1).and_then(|volume| volume.parse().ok());
    if volume.is_none_or(|volume| volume <= air::GOOD_MICROPHONE) {
        return false;
    }
    let mut command = Command::new("wpctl");
    command.args(["set-volume", MICROPHONE, &air::GOOD_MICROPHONE.to_string()]);
    programs.start(&mut command).is_ok_and(|started| programs.wait(started.id, Some(LONGEST_END)))
}

/// What a quick program prints
fn output_of(programs: &Programs, program: &str, words: &[&str]) -> String {
    let mut command = Command::new(program);
    command.args(words).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut text = String::new();
    if let Ok(started) = programs.start(&mut command) {
        programs.wait(started.id, Some(LONGEST_END));
        let _ = started.output.map(|mut output| output.read_to_string(&mut text));
    }
    text
}

fn understand(sound: &[u8], programs: &Programs) -> Result<Event> {
    let missing = |what: &str| std::io::Error::other(format!("{what} is missing"));
    let whisper = air::find_program("whisper-cli").ok_or_else(|| missing("Whisper"))?;
    let model = air::speech_model().ok_or_else(|| missing("its model"))?;
    // In memory, and only for this user
    let file = runtime_dir().join(format!("airborne-{}.wav", std::process::id()));
    fs::write(&file, air::sound_file(sound))?;
    let mut command = Command::new(whisper);
    command.arg("-m").arg(model).arg("-f").arg(&file);
    command.args(["-bs", "1", "-nf", "-nt", "-np", "-t", "4", "-ac", &air::listening_window(sound).to_string()]);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let started = programs.start(&mut command);
    let in_time = started.as_ref().is_ok_and(|started| programs.wait(started.id, Some(LONGEST_UNDERSTANDING)));
    let _ = fs::remove_file(&file);
    let mut printed = String::new();
    if let Some(mut output) = started?.output.filter(|_| in_time) {
        output.read_to_string(&mut printed)?;
    }
    let text = air::transcript(&printed);
    Ok(match in_time {
        false => Event::Problem("Understanding this did not work. Please try again, or type below.".into()),
        true if text.is_empty() => Event::NotUnderstood,
        true => Event::Heard(text),
    })
}

// ---- Voice --------------------------------------------------------------------

/// Speaks one answer, sentence by sentence.
struct Voice<'a> {
    programs: &'a Programs,
    tell: &'a dyn Fn(Event),
    /// Where Piper reads what it has to say, and the program that plays it
    piper: Option<(ChildStdin, u32)>,
    begun: bool,
}

impl<'a> Voice<'a> {
    fn new(programs: &'a Programs, tell: &'a dyn Fn(Event)) -> Self {
        Self { programs, tell, piper: None, begun: false }
    }

    fn say(&mut self, sentence: &str) {
        let sentence: String = air::for_speech(sentence).chars().take(450).collect();
        if sentence.is_empty() {
            return;
        }
        if !self.begun {
            self.begun = true;
            self.piper = self.start_piper().ok();
            (self.tell)(Event::Speaking);
        }
        match &mut self.piper {
            Some((piper, _)) => {
                let _ = writeln!(piper, "{sentence}");
            }
            None => {
                speak_simply(self.programs, &sentence);
            }
        }
    }

    fn start_piper(&self) -> Result<(ChildStdin, u32)> {
        let missing = || std::io::Error::from(std::io::ErrorKind::NotFound);
        let mut piper = Command::new(air::find_program("piper").ok_or_else(missing)?);
        piper.arg("--model").arg(air::voice_model().ok_or_else(missing)?).arg("--output-raw");
        piper.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let piper = self.programs.start(&mut piper)?;
        let mut player = Command::new("pw-play");
        player.args(["--raw", "--rate", PIPER_RATE, "--channels", "1", "--format", "s16", "-"]);
        player.stdin(piper.output.ok_or_else(missing)?).stdout(Stdio::null()).stderr(Stdio::null());
        let player = self.programs.start(&mut player)?;
        Ok((piper.input.ok_or_else(missing)?, player.id))
    }

    /// Returns when everything has been spoken, or the microphone would hear Airborne itself.
    fn finish(self) {
        if let Some((piper, player)) = self.piper {
            drop(piper);
            self.programs.wait(player, None);
        }
    }
}

/// The simple voice of espeak-ng, if there is one, when Piper is missing
fn speak_simply(programs: &Programs, sentence: &str) {
    let mut command = Command::new("espeak-ng");
    command.args(["-s", "175", "--", sentence]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(started) = programs.start(&mut command) {
        programs.wait(started.id, None);
    }
}

pub fn say(text: String, tell: impl Fn(Event) + Send + 'static) -> Work {
    Work::begin(move |programs, _| {
        let mut voice = Voice::new(programs, &tell);
        voice.say(&text);
        voice.finish();
        tell(Event::Finished);
    })
}

// ---- Mind ---------------------------------------------------------------------

/// Asks an AI, and speaks its answer while it comes.
pub fn ask(agent: &'static str, words: &'static [&'static str], request: String, before: Vec<air::Line>, aloud: bool, tell: impl Fn(Event) + Send + 'static) -> Work {
    Work::begin(move |programs, _| {
        if agent == "gemini" {
            air::register_tools_for_gemini();
        }
        let volume = output_of(programs, "wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]);
        let prompt = air::prompt(&request, &before, &volume);
        let mut voice = Voice::new(programs, &tell);
        let (mut answer, mut unspoken) = (String::new(), String::new());
        let result = answer_of(programs, agent, words, &prompt, |line| {
            answer.push_str(line);
            tell(Event::Answer(answer.trim().to_string()));
            if aloud {
                unspoken.push_str(line);
                air::take_sentences(&mut unspoken).iter().for_each(|sentence| voice.say(sentence));
            }
        });
        if programs.stopped() {
            return;
        }
        let mut answer = answer.trim().to_string();
        if answer.is_empty() {
            answer = match result {
                Ok(errors) => air::main_error(&errors),
                Err(error) => format!("{agent} cannot be started: {error}"),
            };
            unspoken = answer.clone();
        }
        tell(Event::Answered(answer));
        if aloud {
            voice.say(&unspoken);
        }
        voice.finish();
        tell(Event::Finished);
    })
}

/// Gives every line of the answer to `on_line`. Returns what the AI's program had to say about itself.
fn answer_of(programs: &Programs, agent: &str, words: &[&str], prompt: &str, mut on_line: impl FnMut(&str)) -> Result<String> {
    const ABOUT_ITSELF: [&str; 4] = ["YOLO mode", "Loaded cached", "[MCP]", "MCP server"];
    let program = air::find_program(agent).ok_or(std::io::ErrorKind::NotFound)?;
    let mut command = Command::new(program);
    command.args(words).arg(prompt).current_dir(home(""));
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let started = programs.start(&mut command)?;
    // Read at the same time, or the program would wait for somebody to read it.
    let errors = started.errors.map(|mut errors| {
        thread::spawn(move || {
            let mut text = Vec::new();
            let _ = errors.read_to_end(&mut text);
            text
        })
    });
    let (mut lines, mut line) = (BufReader::new(started.output.ok_or(std::io::ErrorKind::BrokenPipe)?), Vec::new());
    while lines.read_until(b'\n', &mut line)? > 0 {
        let text = air::without_colors(&String::from_utf8_lossy(&line));
        if !ABOUT_ITSELF.iter().any(|start| text.trim_start().starts_with(start)) {
            on_line(&text);
        }
        line.clear();
    }
    programs.wait(started.id, Some(LONGEST_END));
    let errors = errors.and_then(|errors| errors.join().ok()).unwrap_or_default();
    Ok(air::without_colors(&String::from_utf8_lossy(&errors)))
}

// ---- Setup --------------------------------------------------------------------

/// Downloads what is missing for understanding speech.
pub fn set_up(tell: impl Fn(Event) + Send + 'static) -> Work {
    Work::begin(move |programs, _| {
        let mut command = Command::new("/usr/local/bin/ashlar-agents");
        command.arg("setup-voice").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let worked = programs.start(&mut command).is_ok_and(|started| {
            for line in started.output.into_iter().flat_map(|output| BufReader::new(output).lines()).map_while(Result::ok) {
                if let Some(step) = line.strip_prefix("==> ") {
                    tell(Event::Step(step.trim().into()));
                }
            }
            programs.wait(started.id, None)
        });
        tell(if worked { Event::Finished } else { Event::Problem("Voice setup stopped. Check Wi-Fi and try again.".into()) });
    })
}
