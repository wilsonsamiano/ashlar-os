//! faceunlock — unlocks with the face, seen by the Surface Go 2's infrared camera. How is in ../face.rs.
//!
//!   faceunlock enroll [user]   look at the camera; saves the face (run as root)
//!   faceunlock verify [user]   ends with 0 when the face is the saved one, within a few seconds
//!   faceunlock test            saves what the camera sees as faceunlock-test.png, for checking the light
//!   faceunlock remove [user]   forgets the face (run as root)
//!
//! A photo on a screen does not work, as screens give off no infrared light. `verify` is what the PAM service
//! keyboardpop-face runs. Its user is then in PAM_USER.

use ashlar_native::face::{Camera, FACES, Faces, Gray, Light, MATCH, MODELS, log, save, saved, similarity};
use ashlar_native::png::{self, Picture};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "Usage: faceunlock enroll [user] | verify [user] | test | remove [user]";
/// Pictures in a row that must match
const IN_A_ROW: usize = 2;
const LOOK_FOR: Duration = Duration::from_secs(5);
/// Pictures of a face that are saved
const SAMPLES: usize = 8;
const ENROLL_FOR: Duration = Duration::from_secs(40);

type Result<T> = std::result::Result<T, String>;

unsafe extern "C" {
    safe fn geteuid() -> u32;
}

/// Shows pictures of the camera to `look` until that has an answer or the time is up.
fn watch<T>(time: Duration, at_once: usize, mut look: impl FnMut(&Gray) -> Result<Option<T>>) -> Result<Option<T>> {
    let mut camera = Camera::open()?;
    let mut light = Light::on();
    let start = Instant::now();
    while start.elapsed() < time {
        light.keep();
        for picture in camera.pictures(at_once)? {
            camera.adjust(&picture)?;
            if let Some(answer) = look(&picture)? {
                return Ok(Some(answer));
            }
        }
    }
    Ok(None)
}

fn enroll(file: &Path, user: &str) -> Result<()> {
    let mut faces = Faces::new(Path::new(MODELS))?;
    let mut samples = Vec::new();
    println!("Look at the camera…");
    let done = watch(ENROLL_FOR, 3, |picture| {
        if let Some(face) = faces.read(picture)? {
            samples.push(face);
            println!("  {}/{SAMPLES}", samples.len());
        }
        Ok((samples.len() == SAMPLES).then_some(()))
    })?;
    done.ok_or("could not see a face clearly. Try again, facing the camera")?;
    save(file, &samples)?;
    println!("Enrolled {user}.");
    Ok(())
}

fn verify(file: &Path) -> Result<ExitCode> {
    let Some(known) = saved(file)? else {
        log("no face was enrolled");
        return Ok(ExitCode::from(2));
    };
    let mut faces = Faces::new(Path::new(MODELS))?;
    let mut in_a_row = 0;
    let found = watch(LOOK_FOR, 2, |picture| {
        let Some(face) = faces.read(picture)? else {
            in_a_row = 0;
            return Ok(None);
        };
        let best = known.iter().map(|known| similarity(&face, known)).fold(-1.0, f32::max);
        log(&format!("similarity {best:.3}"));
        in_a_row = if best >= MATCH { in_a_row + 1 } else { 0 };
        Ok((in_a_row == IN_A_ROW).then_some(()))
    })?;
    Ok(if found.is_some() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

fn test() -> Result<()> {
    let mut seen = 0;
    let picture = watch(Duration::from_secs(20), 2, |picture| {
        seen += 1;
        Ok((seen == 9).then(|| picture.clone()))
    })?;
    let picture = picture.ok_or("the infrared camera is too slow")?;
    let face = Faces::new(Path::new(MODELS))?.read(&picture)?;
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
