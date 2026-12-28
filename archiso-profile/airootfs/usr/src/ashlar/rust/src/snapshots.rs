//! Copies of AshlarOS's own files, to undo changes with: `ashlar-ctl snapshot` and `ashlar-ctl rollback`

use crate::home;
use crate::recipes::{Result, delete, files_in, program, run, write};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// Folders of the system. The effects in /usr/lib/wayfire are not among them: old ones do not fit a newer Wayfire, and
/// it would not start. `ashlar-ctl rebuild` makes them from their source.
const SYSTEM: [&str; 4] = ["usr/local/bin", "usr/local/lib/ashlar", "usr/src/ashlar", "usr/lib/ashlar"];
const WAYFIRE: &str = ".config/wayfire.ini";
const LOOKS: [&str; 3] = [".config/gtk-3.0", ".config/gtk-4.0", ".config/ashlar"];

pub struct Snapshots {
    /// "/", but not in the tests
    root: PathBuf,
    home: PathBuf,
    /// The files of the system belong to root.
    sudo: bool,
}

impl Default for Snapshots {
    fn default() -> Self {
        Snapshots { root: "/".into(), home: home(""), sudo: true }
    }
}

/// What a rollback did
pub struct Undone {
    pub snapshot: PathBuf,
    /// Where the files are that it replaced or removed, if there were any
    pub replaced: Option<PathBuf>,
    /// The source of the window effects changed, so they have to be built again.
    pub rebuild: bool,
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
        if !note.is_empty() {
            write(&snapshot.join("NOTE.txt"), &format!("{note}\n"))?;
        }
        // Last, so that it never leads to half a snapshot
        write(&self.all().join("latest"), &snapshot.to_string_lossy())?;
        Ok(snapshot)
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
                copy(inside(own.join(name)), inside(self.home.join(name)), &own_name.join(name), &[], false)?;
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
        let kept = files_in(&replaced);
        if kept.is_empty() {
            delete(&replaced)?;
        }
        let effect = |file: &PathBuf| file.extension().is_some_and(|kind| kind == "cpp" || kind == "hpp");
        Ok(Undone { snapshot, rebuild: kept.iter().any(effect), replaced: (!kept.is_empty()).then_some(replaced) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::Workplace;
    use std::process::{Command, Stdio};

    #[test]
    fn a_rollback_brings_everything_back() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let root = place.0.clone();
        let snapshots = Snapshots { root: root.clone(), home: root.join("home/me"), sudo: false };
        assert!(snapshots.roll_back("0").is_err());
        let put = |name: &str, text: &str| write(&root.join(name), text).unwrap();
        let get = |name: &str| fs::read_to_string(root.join(name)).ok();
        put("usr/src/ashlar/a.rs", "old");
        put("usr/src/ashlar/effect.cpp", "old");
        put("home/me/.config/wayfire.ini", "old");
        put("home/me/.config/ashlar/tiles.json", "old");
        // A program that is running. Not `cat`: on some systems that is one program with many names.
        let start = || Command::new(root.join("usr/local/bin/tool")).args(["-c", "read; exit 0"]).stdin(Stdio::piped()).spawn().unwrap();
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
