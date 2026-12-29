//! Copies of AshlarOS's own files, to undo changes with: `ashlar-ctl snapshot` and `ashlar-ctl rollback`
//!
//! A memory card named "backup" with a folder `ashlar-snapshots` on it gets a copy of each. The tablet then keeps only
//! the newest ones itself.

use crate::home;
use crate::recipes::{Result, delete, files_in, program, run, write};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// Folders of the system. The effects in /usr/lib/wayfire are not among them: old ones do not fit a newer Wayfire, and
/// it would not start. `ashlar-ctl rebuild` makes them from their source.
const SYSTEM: [&str; 4] = ["usr/local/bin", "usr/local/lib/ashlar", "usr/src/ashlar", "usr/lib/ashlar"];
const WAYFIRE: &str = ".config/wayfire.ini";
/// How many stay on the tablet when they are on the card, too
const KEPT: usize = 10;
const LOOKS: [&str; 3] = [".config/gtk-3.0", ".config/gtk-4.0", ".config/ashlar"];
/// Is in no snapshot: whoever finds the memory card must not get the PIN, too.
const PIN: &str = ".config/ashlar/pin.sha256";

pub struct Snapshots {
    /// "/", but not in the tests
    root: PathBuf,
    home: PathBuf,
    /// The files of the system belong to root.
    sudo: bool,
    /// The folder on the memory card, when it is there
    card: Option<PathBuf>,
}

/// The folder for snapshots on a card or stick named "backup". Whoever wants it there makes the folder.
fn card(mounts: &str) -> Option<PathBuf> {
    let places = mounts.lines().filter_map(|line| line.split(' ').nth(1));
    let mut cards = places.filter(|place| place.starts_with("/run/media/") && place.ends_with("/backup"));
    cards.next().map(|place| Path::new(place).join("ashlar-snapshots"))
}

/// Nothing mounts the card after a restart, until somebody opens it in Files.
pub fn mount_card() {
    let device = "/dev/disk/by-label/backup";
    if card(&fs::read_to_string("/proc/mounts").unwrap_or_default()).is_none() && Path::new(device).exists() {
        let _ = crate::output(20, &["udisksctl", "mount", "--no-user-interaction", "-b", device]);
    }
}

/// The names of the snapshots in this folder, oldest first
fn names_in(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries.map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    names.retain(|name| name.starts_with("snap-"));
    names.sort();
    names
}

impl Default for Snapshots {
    fn default() -> Self {
        Snapshots { root: "/".into(), home: home(""), sudo: true, card: card(&fs::read_to_string("/proc/mounts").unwrap_or_default()).filter(|card| card.is_dir()) }
    }
}

/// What a rollback did
pub struct Undone {
    pub snapshot: PathBuf,
    /// Where the files are that it replaced or removed, if there were any
    pub replaced: Option<PathBuf>,
    /// The source of the window effects changed, so they have to be built again.
    pub rebuild: bool,
    /// The lock screen of back then could not have read the PIN.
    pub pin_removed: bool,
}

impl Snapshots {
    fn all(&self) -> PathBuf {
        self.home.join(".local/share/ashlar-snapshots")
    }

    /// The user's own folder, as a snapshot has it
    fn home_in(&self, snapshot: &Path) -> PathBuf {
        snapshot.join(self.home.strip_prefix(&self.root).unwrap_or(&self.home))
    }

    /// Copies everything into a new folder. `time` is its name.
    pub fn take(&self, time: &str, note: &str) -> Result<PathBuf> {
        let snapshot = self.all().join(format!("snap-{time}"));
        let system = SYSTEM.iter().map(|folder| (self.root.join(folder), snapshot.join(folder)));
        let own = self.home_in(&snapshot);
        let personal = LOOKS.iter().chain([&WAYFIRE]).map(|name| (self.home.join(name), own.join(name)));
        for (from, to) in system.chain(personal).filter(|(from, _)| from.exists()) {
            let folder = to.parent().unwrap_or(&snapshot);
            fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
            run(program(&["cp", "-a", "--"]).arg(&from).arg(folder))?;
        }
        let pin = own.join(PIN);
        if pin.exists() {
            fs::remove_file(&pin).map_err(|error| format!("{}: {error}", pin.display()))?;
        }
        if !note.is_empty() {
            write(&snapshot.join("NOTE.txt"), &format!("{note}\n"))?;
        }
        // Last, so that it never leads to half a snapshot
        write(&self.all().join("latest"), &snapshot.to_string_lossy())?;
        Ok(snapshot)
    }

    /// Copies what is new to the card, and takes the old ones that are there off the tablet. False without a card.
    pub fn copy_to_card(&self) -> Result<bool> {
        let Some(card) = &self.card else { return Ok(false) };
        for name in names_in(&self.all()) {
            let place = card.join(&name);
            if place.exists() {
                continue;
            }
            // It gets its name when it is complete. A copy that was stopped goes on from where it was.
            let part = card.join(format!("part-{name}"));
            let mut words = program(&["rsync", "-a", "--checksum", "--delete"]);
            // Files that did not change take no room on the card.
            if let Some(last) = names_in(card).last() {
                let mut same = OsString::from("--link-dest=");
                same.push(card.join(last));
                words.arg(same);
            }
            run(words.arg("--").arg(self.all().join(&name).join("")).arg(part.join("")))?;
            // Everything has to be on the card itself before a copy counts.
            run(program(&["sync", "-f"]).arg(card))?;
            fs::rename(&part, &place).map_err(|error| format!("{}: {error}", place.display()))?;
        }
        let names = names_in(&self.all());
        for name in &names[..names.len().saturating_sub(KEPT)] {
            delete(&self.all().join(name))?;
        }
        Ok(true)
    }

    /// Puts the files of the newest snapshot back.
    pub fn roll_back(&self, time: &str) -> Result<Undone> {
        let latest = fs::read_to_string(self.all().join("latest")).map_err(|_| "there is no snapshot yet")?;
        let snapshot = PathBuf::from(latest.trim());
        if !snapshot.is_dir() {
            return Err(format!("the snapshot is gone: {}", snapshot.display()));
        }
        let replaced = self.all().join(format!("undone-{time}"));
        // rsync puts a new file in the place of the old one, so it can also replace a program that is running.
        let copy = |from: PathBuf, to: PathBuf, name: &Path, options: &[&str], sudo: bool| {
            let mut words: Vec<&str> = if sudo { vec!["sudo", "rsync", "--chown=root:root"] } else { vec!["rsync"] };
            words.extend(["-a", "--checksum", "--backup"]);
            words.extend(options);
            let mut kept = OsString::from("--backup-dir=");
            kept.push(replaced.join(name));
            run(program(&words).arg(kept).arg("--").arg(from).arg(to))
        };
        let inside = |folder: PathBuf| folder.join(""); // with a / at the end: what is in it
        // The personal files first: a folder for the replaced ones that root made would be closed to the user.
        let own = self.home_in(&snapshot);
        let own_name = own.strip_prefix(&snapshot).unwrap_or(&own).to_path_buf();
        for name in LOOKS {
            if own.join(name).is_dir() {
                copy(inside(own.join(name)), inside(self.home.join(name)), &own_name.join(name), &["--exclude=/pin.sha256"], false)?;
            }
        }
        if own.join(WAYFIRE).is_file() {
            copy(own.join(WAYFIRE), self.home.join(WAYFIRE), &own_name.join(".config"), &[], false)?;
        }
        for name in SYSTEM {
            let from = snapshot.join(name);
            if from.is_dir() {
                // A source file that came later would stop the older ones from being compiled.
                let options: &[&str] = if name == "usr/src/ashlar" { &["--delete"] } else { &[] };
                copy(inside(from), inside(self.root.join(name)), Path::new(name), options, self.sudo)?;
            }
        }
        if self.sudo && replaced.exists() {
            let owner = format!("--reference={}", self.all().display());
            run(program(&["sudo", "chown", "-R", &owner, "--"]).arg(&replaced))?;
        }
        // The older lock screen would find no PIN, and the older programs do not expect a question.
        if self.sudo && !self.root.join("usr/src/ashlar/rust/src/approve.rs").exists() && Path::new(crate::approve::PROGRAM).exists() {
            run(&mut program(&["sudo", crate::approve::PROGRAM, "step-back"]))?;
        }
        // The tablet would stay locked with a PIN that its lock screen cannot read.
        let has = |file: PathBuf, text: &str| fs::read_to_string(file).is_ok_and(|content| content.contains(text));
        let pin = self.home.join(PIN);
        let pin_removed = has(pin.clone(), "pbkdf2") && !has(self.root.join("usr/src/ashlar/rust/src/lock.rs"), "pbkdf2");
        if pin_removed {
            fs::remove_file(&pin).map_err(|error| format!("{}: {error}", pin.display()))?;
        }
        let kept = files_in(&replaced);
        if kept.is_empty() {
            delete(&replaced)?;
        }
        let effect = |file: &PathBuf| file.extension().is_some_and(|kind| kind == "cpp" || kind == "hpp");
        Ok(Undone { snapshot, rebuild: kept.iter().any(effect), pin_removed, replaced: (!kept.is_empty()).then_some(replaced) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::Workplace;
    use std::os::unix::fs::MetadataExt;
    use std::process::{Command, Stdio};

    #[test]
    fn old_snapshots_move_to_the_card() {
        let mounts = "/dev/a / ext4 rw 0 0\n/dev/b /run/media/me/other ext4 rw 0 0\n/dev/c /run/media/me/backup ext4 rw 0 0\n";
        assert_eq!(card(mounts), Some("/run/media/me/backup/ashlar-snapshots".into()));
        assert_eq!(card("/dev/a / ext4 rw 0 0\n/dev/c /home/backup ext4 rw 0 0"), None);

        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let (root, on_card) = (place.0.clone(), place.0.join("card"));
        fs::create_dir(&on_card).unwrap();
        let mut snapshots = Snapshots { root: root.clone(), home: root.join("me"), sudo: false, card: None };
        write(&root.join("usr/src/ashlar/same.rs"), "same").unwrap();
        for number in 10..22 {
            write(&root.join("usr/src/ashlar/new.rs"), &number.to_string()).unwrap();
            snapshots.take(&number.to_string(), "").unwrap();
        }
        assert!(!snapshots.copy_to_card().unwrap());
        assert_eq!(names_in(&snapshots.all()).len(), 12); // without a card nothing goes away
        write(&on_card.join("part-snap-10/left-over"), "").unwrap();
        snapshots.card = Some(on_card.clone());
        assert!(snapshots.copy_to_card().unwrap());
        assert_eq!((names_in(&on_card).len(), names_in(&snapshots.all()).len()), (12, KEPT));
        assert_eq!(names_in(&snapshots.all())[0], "snap-12");
        assert_eq!(fs::read_dir(&on_card).unwrap().count(), 12);
        let file = |number: u32, name: &str| on_card.join(format!("snap-{number}/usr/src/ashlar/{name}"));
        assert!(!on_card.join("snap-10/left-over").exists());
        assert_eq!((fs::read_to_string(file(10, "new.rs")).unwrap(), fs::read_to_string(file(21, "new.rs")).unwrap()), ("10".into(), "21".into()));
        assert_eq!(fs::metadata(file(10, "same.rs")).unwrap().nlink(), 12);
        snapshots.roll_back("99").unwrap(); // the newest is still on the tablet
        // A card that is full or was pulled out: everything stays on the tablet.
        snapshots.take("30", "").unwrap();
        snapshots.card = Some(root.join("usr/src/ashlar/same.rs"));
        assert!(snapshots.copy_to_card().is_err());
        assert_eq!(names_in(&snapshots.all()).len(), KEPT + 1);
    }

    #[test]
    fn the_pin_is_in_no_snapshot_and_locks_nobody_out() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let root = place.0.clone();
        let snapshots = Snapshots { root: root.clone(), home: root.join("home/me"), sudo: false, card: None };
        let (pin, lock) = (root.join("home/me").join(PIN), root.join("usr/src/ashlar/rust/src/lock.rs"));
        let put = |file: &Path, text: &str| write(file, text).unwrap();
        put(&pin, "pbkdf2-sha256$1");
        put(&lock, "reads pbkdf2");
        let snapshot = snapshots.take("1", "").unwrap();
        assert!(snapshot.join("home/me/.config/ashlar").is_dir() && !snapshot.join("home/me").join(PIN).exists());
        // One from before still has the PIN of back then. It must not come back.
        put(&snapshot.join("home/me").join(PIN), "older");
        assert!(!snapshots.roll_back("2").unwrap().pin_removed);
        assert_eq!(fs::read_to_string(&pin).unwrap(), "pbkdf2-sha256$1");
        put(&snapshot.join("usr/src/ashlar/rust/src/lock.rs"), "knows only the old way");
        assert!(snapshots.roll_back("3").unwrap().pin_removed && !pin.exists());
    }

    #[test]
    fn a_rollback_brings_everything_back() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let root = place.0.clone();
        let snapshots = Snapshots { root: root.clone(), home: root.join("home/me"), sudo: false, card: None };
        assert!(snapshots.roll_back("0").is_err());
        let put = |name: &str, text: &str| write(&root.join(name), text).unwrap();
        let get = |name: &str| fs::read_to_string(root.join(name)).ok();
        put("usr/src/ashlar/a.rs", "old");
        put("usr/src/ashlar/effect.cpp", "old");
        put("home/me/.config/wayfire.ini", "old");
        put("home/me/.config/ashlar/tiles.json", "old");
        // A program that is running. Not `cat`: on some systems that is one program with many names.
        // Another test that starts a program at the same moment holds the new file open for an instant.
        let start = || loop {
            match Command::new(root.join("usr/local/bin/tool")).args(["-c", "read; exit 0"]).stdin(Stdio::piped()).spawn() {
                Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => std::thread::sleep(std::time::Duration::from_millis(20)),
                started => break started.unwrap(),
            }
        };
        fs::create_dir_all(root.join("usr/local/bin")).unwrap();
        fs::copy("/usr/bin/bash", root.join("usr/local/bin/tool")).unwrap();
        std::os::unix::fs::symlink("tool", root.join("usr/local/bin/other-name")).unwrap();
        let mut running = start();

        let snapshot = snapshots.take("1", "a note").unwrap();
        assert_eq!(fs::read_to_string(snapshot.join("NOTE.txt")).unwrap(), "a note\n");
        let nothing = snapshots.roll_back("2").unwrap();
        assert!(nothing.replaced.is_none() && !nothing.rebuild);

        put("usr/src/ashlar/a.rs", "new");
        put("usr/src/ashlar/bin/added.rs", "new");
        put("usr/local/bin/added-tool", "new");
        put("home/me/.config/wayfire.ini", "new");
        put("home/me/.config/ashlar/tiles.json", "new");
        let undone = snapshots.roll_back("3").unwrap();
        assert!(!undone.rebuild && undone.snapshot == snapshot);
        for name in ["usr/src/ashlar/a.rs", "home/me/.config/wayfire.ini", "home/me/.config/ashlar/tiles.json"] {
            assert_eq!(get(name).as_deref(), Some("old"), "{name}");
            assert_eq!(fs::read_to_string(undone.replaced.as_ref().unwrap().join(name)).unwrap(), "new", "{name}");
        }
        assert_eq!(get("usr/src/ashlar/bin/added.rs"), None);
        assert!(undone.replaced.unwrap().join("usr/src/ashlar/bin/added.rs").exists());
        assert!(root.join("usr/local/bin/added-tool").exists()); // it does not harm, and may be the user's

        put("usr/src/ashlar/effect.cpp", "new");
        fs::remove_file(root.join("usr/local/bin/tool")).unwrap();
        fs::copy("/usr/bin/true", root.join("usr/local/bin/tool")).unwrap();
        assert!(snapshots.roll_back("4").unwrap().rebuild);
        assert_eq!(fs::read(root.join("usr/local/bin/tool")).unwrap(), fs::read("/usr/bin/bash").unwrap());
        assert_eq!(fs::read_link(root.join("usr/local/bin/other-name")).unwrap(), Path::new("tool"));
        // And once more while the very file in question runs
        put("usr/src/ashlar/a.rs", "newer");
        fs::write(snapshot.join("usr/local/bin/tool"), "older").unwrap();
        let mut second = start();
        snapshots.roll_back("5").unwrap();
        assert_eq!(get("usr/local/bin/tool").as_deref(), Some("older"));
        for program in [&mut running, &mut second] {
            drop(program.stdin.take());
            assert!(program.wait().unwrap().success());
        }
    }
}
