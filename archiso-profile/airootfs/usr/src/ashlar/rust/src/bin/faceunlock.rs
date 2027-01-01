//! faceunlock — unlocks with the face, seen by the infrared camera (Surface Go 2, HP EliteBook x360 1030 G2). How is in ../face.rs.
//!
//!   faceunlock enroll [user]   look at the camera; saves the face (run as root)
//!   faceunlock verify [user]   ends with 0 when the face is the saved one, within a few seconds
//!   faceunlock test            saves what the camera sees as faceunlock-test.png, for checking the light
//!   faceunlock remove [user]   forgets the face (run as root)
//!
//! In a terminal `enroll` counts. For another program (Settings) it sends what the camera sees: a line
//! `picture <width> <height> <samples> <far> <x> <y> <face width>`, the face as parts of the picture's width or 0 0 0, and
//! then a byte for each point. The picture is turned so that the last face was upright. Other lines are for the user. It ends when nobody reads them anymore.
//!
//! A photo on a screen does not work, as screens give off no infrared light. `verify` is what the PAM service
//! keyboardpop-face runs. Its user is then in PAM_USER.

use ashlar_native::face::{Camera, FACES, Faces, Gray, Light, MATCH, MODELS, Newer, log, save, saved, similarity};
use ashlar_native::png::{self, Picture};
use std::io::{ErrorKind, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

const USAGE: &str = "Usage: faceunlock enroll [user] | verify [user] | test | remove [user]";
/// Pictures in a row that must match
const IN_A_ROW: usize = 2;
const LOOK_FOR: Duration = Duration::from_secs(5);
/// Pictures of a face that are saved
const SAMPLES: usize = 8;
/// Not all at once, so that they differ a little
const BETWEEN: Duration = Duration::from_millis(300);
const ENROLL_FOR: Duration = Duration::from_secs(60);

type Result<T> = std::result::Result<T, String>;

unsafe extern "C" {
    safe fn geteuid() -> u32;
}

/// What was found in a picture: how bright the face is, if there is one, and the answer, if that is all
type Looked<T> = (Option<f32>, Option<T>);

/// Shows pictures of the camera to `look` until that has an answer or the time is up. `begun` gets them all.
fn watch<T>(time: Duration, begun: impl FnOnce(Newer), mut look: impl FnMut(&Gray) -> Result<Looked<T>>) -> Result<Option<T>> {
    let mut camera = Camera::open()?;
    let mut light = Light::on();
    let mut stream = camera.start()?;
    begun(stream.newer());
    let start = Instant::now();
    while start.elapsed() < time {
        if light.keep() {
            stream.skip();
        }
        let picture = stream.next()?;
        let (face, answer) = look(&picture)?;
        if answer.is_some() {
            return Ok(answer);
        }
        if camera.adjust(face, &picture)? {
            stream.skip();
        }
    }
    Ok(None)
}

/// What Settings shows next to the picture
#[derive(Clone, Copy, Default)]
struct Shown {
    samples: usize,
    is_far: bool,
    /// How often the picture has to be turned by a quarter for the face to be upright
    turn: usize,
    face: [f32; 3],
}

/// Sends the pictures to the program that shows them, until `done`. Ends early when that is gone.
fn send(pictures: &Newer, shown: &Mutex<Shown>, done: &AtomicBool) {
    while !done.load(Relaxed) {
        if let Some(picture) = pictures.small() {
            let Shown { samples, is_far, turn, face: [x, y, width] } = shown.lock().map(|shown| *shown).unwrap_or_default();
            let picture = picture.turned(turn);
            let mut out = std::io::stdout().lock();
            let sent = writeln!(out, "picture {} {} {samples} {} {x:.3} {y:.3} {width:.3}", picture.width, picture.height, u8::from(is_far))
                .and_then(|()| out.write_all(&picture.points))
                .and_then(|()| out.flush());
            if sent.is_err() {
                done.store(true, Relaxed);
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

fn enroll(file: &Path, user: &str) -> Result<()> {
    let mut faces = Faces::new(Path::new(MODELS))?;
    let mut samples = Vec::new();
    let (mut last, mut turn) = (Instant::now(), 0);
    let is_shown = !std::io::stdout().is_terminal();
    if !is_shown {
        println!("Look at the camera…");
    }
    let (shown, done) = (Mutex::new(Shown::default()), AtomicBool::new(false));
    let found = std::thread::scope(|scope| {
        let begun = |pictures: Newer| {
            if is_shown {
                let (shown, done) = (&shown, &done);
                scope.spawn(move || send(&pictures, shown, done));
            }
        };
        let found = watch(ENROLL_FOR, begun, |picture| {
            if done.load(Relaxed) {
                return Err("stopped".into());
            }
            let seen = faces.read(picture)?;
            let mut now = Shown { samples: samples.len(), turn, ..Shown::default() };
            let light = seen.as_ref().map(|seen| seen.light);
            if let Some(seen) = seen {
                turn = seen.turn;
                now.turn = turn;
                now.face = [seen.x, seen.y, seen.width];
                now.is_far = seen.numbers.is_none();
                // One that is too bright or dark would be hard to compare later.
                if let Some(numbers) = seen.numbers.filter(|_| (60.0..235.0).contains(&seen.light) && last.elapsed() > BETWEEN) {
                    samples.push(numbers);
                    last = Instant::now();
                    now.samples = samples.len();
                    if !is_shown {
                        println!("  {}/{SAMPLES}", samples.len());
                    }
                }
            }
            if let Ok(mut shown) = shown.lock() {
                *shown = now;
            }
            Ok((light, (samples.len() == SAMPLES).then_some(())))
        });
        done.store(true, Relaxed);
        found
    })?;
    found.ok_or("could not see a face clearly. Try again, facing the camera")?;
    save(file, &samples)?;
    if !is_shown {
        println!("Enrolled {user}.");
    }
    Ok(())
}

fn verify(file: &Path) -> Result<ExitCode> {
    let Some(known) = saved(file)? else {
        log("no face was enrolled");
        return Ok(ExitCode::from(2));
    };
    let mut faces = Faces::new(Path::new(MODELS))?;
    let mut in_a_row = 0;
    let found = watch(LOOK_FOR, |_| (), |picture| {
        let seen = faces.read(picture)?;
        let light = seen.as_ref().map(|seen| seen.light);
        let Some(face) = seen.and_then(|seen| seen.numbers) else {
            in_a_row = 0;
            return Ok((light, None));
        };
        let best = known.iter().map(|known| similarity(&face, known)).fold(-1.0, f32::max);
        log(&format!("similarity {best:.3}"));
        in_a_row = if best >= MATCH { in_a_row + 1 } else { 0 };
        Ok((light, (in_a_row == IN_A_ROW).then_some(())))
    })?;
    Ok(if found.is_some() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

fn test() -> Result<()> {
    let mut faces = Faces::new(Path::new(MODELS))?;
    let mut count = 0;
    let picture = watch(Duration::from_secs(20), |_| (), |picture| {
        count += 1;
        let light = faces.read(picture)?.map(|seen| seen.light);
        Ok((light, (count == 9).then(|| (picture.clone(), light))))
    })?;
    let (picture, face) = picture.ok_or("the infrared camera is too slow")?;
    let file = std::env::current_dir().unwrap_or_default().join("faceunlock-test.png");
    let pixels = picture.points.iter().flat_map(|point| [*point; 3]).collect();
    png::write(&file, &Picture { width: picture.width, height: picture.height, pixels }).ok_or("could not save the picture")?;
    let found = if face.is_some() { "found" } else { "not found" };
    println!("mean brightness {:.0}, face {found}; saved {}", picture.mean(), file.display());
    Ok(())
}

fn name_of(id: u32) -> Option<String> {
    let users = std::fs::read_to_string("/etc/passwd").ok()?;
    let id = id.to_string();
    users.lines().map(|line| line.split(':').collect::<Vec<_>>()).find(|user| user.get(2) == Some(&id.as_str())).map(|user| user[0].into())
}

/// Whose face it is about, and where that is saved
fn user(word: Option<String>) -> Result<(String, PathBuf)> {
    let get = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let asked_by = || get("PKEXEC_UID").filter(|_| geteuid() == 0).and_then(|id| id.parse().ok());
    let user = word.or_else(|| get("PAM_USER")).or_else(|| name_of(asked_by().unwrap_or_else(|| geteuid())));
    let user = user.filter(|user| !user.is_empty() && !user.starts_with('.') && !user.contains('/')).ok_or("there is no such user")?;
    let file = Path::new(FACES).join(format!("{user}.npy"));
    Ok((user, file))
}

fn run(command: &str, word: Option<String>) -> Result<ExitCode> {
    let as_root = || if geteuid() == 0 { Ok(()) } else { Err(format!("run this as root: sudo faceunlock {command}")) };
    match command {
        "enroll" => {
            as_root()?;
            let (user, file) = user(word)?;
            enroll(&file, &user)?;
        }
        "verify" => return verify(&user(word)?.1),
        "test" => test()?,
        "remove" => {
            as_root()?;
            let (user, file) = user(word)?;
            match std::fs::remove_file(&file) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(format!("{}: {error}", file.display())),
                _ => println!("Removed {user}'s face."),
            }
        }
        _ => {
            println!("{USAGE}");
            return Ok(if ["-h", "--help"].contains(&command) { ExitCode::SUCCESS } else { ExitCode::FAILURE });
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let mut words = std::env::args().skip(1);
    let command = words.next().unwrap_or_default();
    run(&command, words.next()).unwrap_or_else(|error| {
        eprintln!("faceunlock {command}: {error}.");
        ExitCode::FAILURE
    })
}
