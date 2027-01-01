//! Puts the edits made on this tablet into ~/ashlar-os, tests them, and publishes them on GitHub.
//!
//! Which files were edited, and which of them must stay on the tablet, is what `ashlar-changes` says.

use crate::home;
use crate::json::Json;
use crate::recipes::{Result, Workplace, delete, program, run};
use std::fs::{self, File, Permissions};
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const OVERLAY: &str = "archiso-profile/airootfs";
const BRANCH: &str = "claude/project-thread-x13hta";
const AUTHOR: [(&str, &str); 2] =
    [("user.name", "wilsonsamiano"), ("user.email", "163815440+wilsonsamiano@users.noreply.github.com")];
/// The theme and the rotation write into this one, too, and that is no edit.
const WAYFIRE: &str = "home/ashlar/.config/wayfire.ini";
/// Files of this tablet alone, like launchers the App Store made, and .bashrc, where every installer adds its lines. They are only in the saved list of changes.
const STAYS_HERE: [&str; 4] =
    ["home/ashlar/ashlar-changes.md", "home/ashlar/.bashrc", "home/ashlar/.local/share/applications/", "home/ashlar/.local/bin/"];
/// How often to try again when somebody else published in the meantime
const TRIES: usize = 3;

pub struct Sync {
    pub root: PathBuf,
    pub repo: PathBuf,
    /// AshlarOS as this tablet was last updated to
    pub base: PathBuf,
    /// What this tablet last put in the repository
    pub sent: PathBuf,
    pub changes: PathBuf,
    /// Where the repository comes from, and its branch
    pub source: (String, String),
}

/// How it ended when nothing went wrong
#[derive(Debug, PartialEq)]
pub enum End {
    Finished,
    /// The commits are only on the tablet.
    NotPushed,
    /// These clash with what others changed, so they are not on GitHub.
    LeftOut(Vec<String>),
}

/// The address and the branch of the repository that updates come from, as /etc/ashlar-update.conf says
pub fn source_of(settings: &str, branch: &str) -> (String, String) {
    let get = |key: &str, otherwise: &str| {
        let value = settings.lines().rev().find_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='));
        value.map_or(otherwise, |value| value.trim().trim_matches(['"', '\''])).to_string()
    };
    let repo = get("REPO", "wilsonsamiano/ashlar-os");
    (format!("https://github.com/{repo}.git"), get("BRANCH", branch))
}

impl Default for Sync {
    fn default() -> Self {
        Sync {
            root: "/".into(),
            repo: home("ashlar-os"),
            base: Path::new("/var/lib/ashlar/base").join(OVERLAY),
            sent: home(".local/state/ashlar-sync"),
            changes: "/usr/local/bin/ashlar-changes".into(),
            source: source_of(&fs::read_to_string("/etc/ashlar-update.conf").unwrap_or_default(), BRANCH),
        }
    }
}

fn at(path: &Path) -> impl Fn(io::Error) -> String {
    move |error| format!("{}: {error}", path.display())
}

/// What it prints, or why it failed
fn answer(command: &mut Command) -> Result<Vec<u8>> {
    let name = command.get_program().to_string_lossy().into_owned();
    let done = command.stdin(Stdio::null()).stderr(Stdio::inherit()).output().map_err(|error| format!("{name}: {error}"))?;
    if done.status.success() { Ok(done.stdout) } else { Err(format!("{name} failed")) }
}

/// Both sets of changes together, or None when they changed the same lines
fn combine(mine: &[u8], base: &[u8], theirs: &[u8]) -> Result<Option<Vec<u8>>> {
    if [mine, base, theirs].iter().any(|side| side.contains(&0)) {
        return Ok(None);
    }
    let place = Workplace::new(&std::env::temp_dir())?;
    for (name, content) in [("mine", mine), ("base", base), ("theirs", theirs)] {
        fs::write(place.0.join(name), content).map_err(at(&place.0))?;
    }
    let done = program(&["git", "merge-file", "-p", "-q", "mine", "base", "theirs"]).current_dir(&place.0).output();
    let done = done.map_err(|error| format!("git: {error}"))?;
    Ok(done.status.success().then_some(done.stdout))
}

impl Sync {
    fn git(&self, words: &[&str]) -> Command {
        let mut git = Command::new("git");
        git.arg("-C").arg(&self.repo).args(words).envs([("GIT_TERMINAL_PROMPT", "0"), ("LC_ALL", "C")]);
        git
    }

    fn ask_git(&self, words: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&answer(&mut self.git(words))?).trim().to_string())
    }

    /// The settings that say who made a commit, for a tablet where nobody has set them
    fn author(&self) -> Vec<String> {
        let missing = AUTHOR.iter().filter(|(key, _)| self.ask_git(&["config", "--get", key]).unwrap_or_default().is_empty());
        missing.flat_map(|(key, value)| ["-c".to_string(), format!("{key}={value}")]).collect()
    }

    /// Runs git as somebody who can commit
    fn commit_git(&self, words: &[&str]) -> Command {
        let author = self.author();
        self.git(&author.iter().map(String::as_str).chain(words.iter().copied()).collect::<Vec<_>>())
    }

    /// Brings in what others published. False when that did not work, and then nothing has changed.
    fn pull(&self) -> Result<bool> {
        let (_, branch) = &self.source;
        if run(&mut self.commit_git(&["pull", "--no-rebase", "--no-edit", "origin", branch])).is_ok() {
            return Ok(true);
        }
        // Without this, the marks of a clash would be committed with everything else.
        if self.ask_git(&["rev-parse", "--git-path", "MERGE_HEAD"]).is_ok_and(|file| self.repo.join(file).exists()) {
            run(&mut self.git(&["merge", "--abort"]))?;
            return Err(format!("what others published clashes with commits in {}. Combine them by hand: git pull", self.repo.display()));
        }
        Ok(false)
    }

    /// Brings the repository up to date. Nobody else can sync until the answer is dropped.
    fn prepare(&self) -> Result<File> {
        let (address, branch) = &self.source;
        if !self.repo.join(".git").exists() {
            println!("==> Cloning {address} into {}…", self.repo.display());
            run(program(&["git", "clone", address]).arg(&self.repo))?;
        }
        // One at a time: another one would commit what this one has not tested yet.
        let lock = File::create(self.repo.join(".git/ashlar-sync.lock")).map_err(at(&self.repo))?;
        if lock.try_lock().is_err() {
            println!("==> Waiting for another ashlar-sync-repo to finish…");
            lock.lock().map_err(at(&self.repo))?;
        }
        if self.ask_git(&["rev-parse", "--abbrev-ref", "HEAD"])? != *branch {
            run(&mut self.git(&["checkout", branch]))?;
        }
        if !self.pull()? {
            eprintln!("WARNING: could not bring in the newest version of the repository.");
        }
        Ok(lock)
    }

    /// The tablet's file together with what the repository changed since, or None when they clash
    fn combined(&self, path: &str, mine: &[u8]) -> Result<Option<Vec<u8>>> {
        let target = self.repo.join(OVERLAY).join(path);
        let Ok(theirs) = fs::read(&target) else { return Ok(Some(mine.to_vec())) };
        // Both sides started from what was sent last, or else from the last update.
        let bases: Vec<_> = [&self.sent, &self.base].iter().filter_map(|folder| fs::read(folder.join(path)).ok()).collect();
        if theirs == mine || bases.contains(&theirs) {
            return Ok(Some(mine.to_vec()));
        }
        if bases.iter().any(|base| base == mine) {
            return Ok(Some(theirs));
        }
        for base in &bases {
            if let Some(both) = combine(mine, base, &theirs)? {
                return Ok(Some(both));
            }
        }
        Ok(None)
    }

    /// The file as it is to be sent
    fn read(&self, path: &str) -> Result<Vec<u8>> {
        let file = self.root.join(path);
        if path == WAYFIRE {
            return answer(Command::new(&self.changes).args(["--text", path]));
        }
        match fs::read(&file) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => answer(program(&["sudo", "cat", "--"]).arg(&file)),
            read => read.map_err(at(&file)),
        }
    }

    /// Puts one edit into the repository. False when it clashes.
    fn put(&self, path: &str, kind: &str) -> Result<bool> {
        let (from, to) = (self.root.join(path), self.repo.join(OVERLAY).join(path));
        if kind == "removed" {
            return delete(&to).map(|()| true);
        }
        let Ok(about) = fs::symlink_metadata(&from) else { return Ok(true) };
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder).map_err(at(folder))?;
        }
        if about.is_symlink() {
            delete(&to)?;
            fs::read_link(&from).and_then(|goal| symlink(goal, &to)).map_err(at(&to))?;
            return Ok(true);
        }
        let mine = self.read(path)?;
        let Some(both) = self.combined(path, &mine)? else { return Ok(false) };
        if to.is_symlink() {
            delete(&to)?; // or this would write to where it leads
        }
        fs::write(&to, &both).map_err(at(&to))?;
        if both == mine {
            let copy = self.sent.join(path);
            if let Some(folder) = copy.parent() {
                fs::create_dir_all(folder).map_err(at(folder))?;
            }
            fs::write(&copy, &mine).map_err(at(&copy))?;
        }
        let mode = if about.permissions().mode() & 0o100 != 0 { 0o755 } else { 0o644 };
        fs::set_permissions(&to, Permissions::from_mode(mode)).map_err(at(&to))?;
        Ok(true)
    }

    /// Puts the edits into the repository. The answer is what clashes.
    fn put_all(&self, changes: &Json) -> Result<Vec<String>> {
        let (mut done, mut left_out) = (0, Vec::new());
        for change in changes.get("changes").map_or(&[][..], |changes| changes.list()) {
            let (path, why) = (change.text("path").trim_start_matches('/'), change.text("skipped"));
            if change.flag("uploaded", false) || STAYS_HERE.iter().any(|here| path.starts_with(here)) {
                continue;
            }
            if !why.is_empty() {
                // Programs are compiled from what is sent.
                if why != "it is not a text file" {
                    println!("    Not sent: /{path}, as {why}.");
                }
            } else if self.put(path, change.text("kind"))? {
                done += 1;
            } else {
                eprintln!("    Left out /{path}: the repository changed the same lines. Combine it by hand.");
                left_out.push(path.to_string());
            }
        }
        println!("==> Synced {done} tracked OS file(s) into {} ({})", self.repo.display(), self.source.1);
        Ok(left_out)
    }

    /// Runs all tests at the same time, as none needs another. What they print is shown one after the other.
    fn test(&self) -> Result {
        let files = fs::read_dir(self.repo.join("tests")).into_iter().flatten().flatten();
        let mut names: Vec<_> = files.map(|file| file.file_name().to_string_lossy().into_owned()).collect();
        names.retain(|name| name.starts_with("test_") && name.ends_with(".py"));
        names.sort();
        println!("==> Running {}…", names.join(", "));
        let test = |name: &String| -> io::Result<Output> {
            let words = ["-c", "exec python3 \"$1\" 2>&1", "bash", &format!("tests/{name}")];
            Command::new("bash").args(words).current_dir(&self.repo).stdin(Stdio::null()).output()
        };
        let results: Vec<_> = std::thread::scope(|scope| {
            let running: Vec<_> = names.iter().map(|name| scope.spawn(|| test(name))).collect();
            running.into_iter().map(|one| one.join()).collect()
        });
        let mut failed = Vec::new();
        for (name, result) in names.iter().zip(results) {
            let worked = match result {
                Ok(Ok(done)) => {
                    println!("--- {name}\n{}", String::from_utf8_lossy(&done.stdout));
                    done.status.success()
                }
                _ => false,
            };
            if !worked {
                failed.push(name.as_str());
            }
        }
        if failed.is_empty() { Ok(()) } else { Err(format!("these tests failed: {}", failed.join(", "))) }
    }

    /// The commits that are not on GitHub yet
    fn ahead(&self) -> Result<String> {
        self.ask_git(&["rev-list", "--count", &format!("origin/{}..HEAD", self.source.1)])
    }

    /// False when the commits stay on the tablet.
    fn push(&self) -> Result<bool> {
        let branch = &self.source.1;
        for next in 1..=TRIES {
            let ahead = self.ahead()?;
            if ahead == "0" {
                return Ok(true);
            }
            let done = self.git(&["push", "origin", branch]).stdin(Stdio::null()).output().map_err(|error| format!("git: {error}"))?;
            if done.status.success() {
                println!("==> Pushed {ahead} commit(s) to origin/{branch}.");
                return Ok(true);
            }
            let why = String::from_utf8_lossy(&done.stderr).into_owned();
            if next < TRIES && why.contains("[rejected]") && self.pull()? {
                println!("==> Somebody else published in the meantime. Testing both together…");
                self.test().map_err(|error| format!("together with what others published, {error}. The commit is only local"))?;
                continue;
            }
            println!("==> NOT pushed. {ahead} commit(s) are only local, not on GitHub.");
            why.lines().filter(|line| !line.starts_with("hint:")).for_each(|line| println!("    {line}"));
            println!("    Publish those files to GitHub before finishing.");
            return Ok(false);
        }
        Ok(false)
    }

    pub fn run(&self, summary: &str, push: bool) -> Result<End> {
        println!("==> Saving change bundle to ~/Downloads…");
        let saved = answer(Command::new(&self.changes).arg("--save"))?;
        println!("    Saved ~/Downloads/{}", String::from_utf8_lossy(&saved).trim());
        let changes = answer(Command::new(&self.changes).arg("--json"))?;
        let changes = Json::parse(&String::from_utf8_lossy(&changes)).ok_or("ashlar-changes gave an answer that makes no sense")?;

        let _lock = self.prepare()?;
        let left_out = self.put_all(&changes)?;
        self.test().map_err(|error| format!("{error}. The changes are in {}, but not committed", self.repo.display()))?;
        if self.ask_git(&["status", "--porcelain"])?.is_empty() {
            println!("==> Repository is already up to date with all device edits.");
        } else {
            run(&mut self.git(&["add", "-A"]))?;
            run(&mut self.commit_git(&["commit", "-m", summary]))?;
            println!("==> Committed: {}", self.ask_git(&["log", "-n", "1", "--oneline"])?);
        }
        if push && !self.push()? {
            return Ok(End::NotPushed);
        }
        if left_out.is_empty() {
            return Ok(End::Finished);
        }
        println!("==> NOT finished. {} file(s) were left out and are not on GitHub:", left_out.len());
        left_out.iter().for_each(|path| println!("    /{path}"));
        println!("    Combine each with its copy in {}, then run this again.", self.repo.join(OVERLAY).display());
        Ok(End::LeftOut(left_out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::write;

    const RAIL: &str = "usr/local/bin/rail";

    fn text(change: &str) -> String {
        let lines = (0..20).map(|number| format!("echo {number}\n")).collect::<String>();
        change.split(';').filter(|part| !part.is_empty()).fold(lines, |lines, part| {
            let (old, new) = part.split_once('=').unwrap();
            lines.replace(&format!("echo {old}\n"), &format!("echo {new}\n"))
        })
    }

    /// A tablet, its repository, and what is on GitHub
    struct World {
        place: Workplace,
        sync: Sync,
    }

    impl World {
        fn new() -> World {
            let place = Workplace::new(&std::env::temp_dir()).unwrap();
            let at = |name: &str| place.0.join(name);
            let sync = Sync {
                root: at("root"),
                repo: at("repo"),
                base: at("base"),
                sent: at("sent"),
                changes: at("changes"),
                source: (at("github").to_string_lossy().into_owned(), "main".into()),
            };
            run(program(&["git", "init", "-q", "--bare", "-b", "main"]).arg(at("github"))).unwrap();
            let world = World { place, sync };
            write(&world.sync.base.join(RAIL), &text("")).unwrap();
            world.somebody(&[("tests/test_x.py", "import os, sys\nsys.exit(os.path.exists('broken'))\n"), (&world.rail(), &text(""))]);
            world.reports(&format!(r#"{{"path": "{RAIL}", "kind": "changed", "skipped": "", "uploaded": false}}"#));
            world
        }

        fn rail(&self) -> String {
            format!("{OVERLAY}/{RAIL}")
        }

        /// What `ashlar-changes` says
        fn reports(&self, changes: &str) {
            let script = format!("#!/bin/bash\n[[ $1 != --save ]] || exec echo saved.txt\ncat <<'EOF'\n{{\"changes\": [{changes}]}}\nEOF\n");
            write(&self.sync.changes, &script).unwrap();
            fs::set_permissions(&self.sync.changes, Permissions::from_mode(0o755)).unwrap();
        }

        /// Somebody else publishes these files.
        fn somebody(&self, files: &[(&str, &str)]) {
            let other = Workplace::new(&self.place.0).unwrap();
            let git = |words: &[&str]| run(program(&["git", "-c", "user.name=o", "-c", "user.email=o@example.com", "-C"]).arg(&other.0).args(words)).unwrap();
            git(&["clone", "-q", &self.sync.source.0, "."]);
            files.iter().for_each(|(file, text)| write(&other.0.join(file), text).unwrap());
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", "theirs"]);
            git(&["push", "-q", "origin", "HEAD:main"]);
        }

        fn edit(&self, change: &str) {
            write(&self.sync.root.join(RAIL), &text(change)).unwrap();
        }

        fn on_github(&self, file: &str) -> String {
            let done = program(&["git", "-C", &self.sync.source.0, "show", &format!("main:{file}")]).output().unwrap();
            String::from_utf8_lossy(&done.stdout).into_owned()
        }
    }

    #[test]
    fn edits_get_to_github_together_with_those_of_others() {
        let world = World::new();
        world.edit("2=mine");
        assert_eq!(world.sync.run("First", true).unwrap(), End::Finished);
        assert_eq!(world.on_github(&world.rail()), text("2=mine"));
        // The same line again, while somebody else changed another one: that is no clash with what was sent before.
        world.somebody(&[(&world.rail(), &text("2=mine;17=theirs"))]);
        world.edit("2=better");
        assert_eq!(world.sync.run("Second", true).unwrap(), End::Finished);
        assert_eq!(world.on_github(&world.rail()), text("2=better;17=theirs"));
        // A file deleted by hand in the repository keeps git from merging until that is committed.
        run(&mut world.sync.git(&["rm", "-q", "tests/test_x.py"])).unwrap();
        world.somebody(&[("README.md", "new")]);
        assert_eq!(world.sync.run("Deleted", true).unwrap(), End::Finished);
        assert_eq!((world.on_github("tests/test_x.py"), world.on_github("README.md")), (String::new(), "new".into()));
        // Nothing new here
        assert_eq!(world.sync.run("Third", true).unwrap(), End::Finished);
        assert_eq!(world.on_github(&world.rail()), text("2=better;17=theirs"));
    }

    #[test]
    fn a_clash_is_left_out_and_the_rest_is_published() {
        let world = World::new();
        world.somebody(&[(&world.rail(), &text("5=theirs"))]);
        world.edit("5=mine");
        write(&world.sync.root.join("etc/x"), "x").unwrap();
        symlink("x", world.sync.root.join("etc/link")).unwrap();
        let change = |path: &str, more: &str| format!(r#"{{"path": "{path}", "kind": "new"{more}}}"#);
        let changes = [change(RAIL, ""), change("etc/x", ""), change("etc/link", ""), change("etc/wifi", r#", "skipped": "it contains Wi-Fi details""#), change("home/ashlar/.local/bin/x", "")];
        world.reports(&changes.join(","));
        assert_eq!(world.sync.run("x", true).unwrap(), End::LeftOut(vec![RAIL.into()]));
        assert_eq!((world.on_github(&world.rail()), world.on_github(&format!("{OVERLAY}/etc/x"))), (text("5=theirs"), "x".into()));
        assert!(world.sync.repo.join(OVERLAY).join("etc/link").is_symlink());
        assert!(!world.sync.repo.join(OVERLAY).join("home").exists());
        world.reports(&format!(r#"{{"path": "etc/x", "kind": "removed"}}"#));
        assert_eq!(world.sync.run("x", true).unwrap(), End::Finished);
        assert_eq!(world.on_github(&format!("{OVERLAY}/etc/x")), "");
    }

    #[test]
    fn failing_tests_stop_it_before_the_commit() {
        let world = World::new();
        world.edit("2=mine");
        world.somebody(&[("broken", "")]);
        assert!(world.sync.run("x", true).unwrap_err().contains("test_x.py"));
        assert_eq!(world.on_github(&world.rail()), text(""));
        assert!(!world.sync.ask_git(&["status", "--porcelain"]).unwrap().is_empty());
    }

    #[test]
    fn publishes_also_when_somebody_else_was_faster() {
        let world = World::new();
        world.edit("2=mine");
        assert_eq!(world.sync.run("x", false).unwrap(), End::Finished);
        assert_eq!(world.sync.ahead().unwrap(), "1");
        world.somebody(&[("README.md", "new")]);
        assert!(world.sync.push().unwrap());
        assert_eq!((world.on_github(&world.rail()), world.on_github("README.md")), (text("2=mine"), "new".into()));

        // Commits that clash: nothing half combined stays behind.
        world.edit("2=again");
        world.sync.run("x", false).unwrap();
        world.somebody(&[(&world.rail(), &text("2=other"))]);
        assert!(world.sync.push().unwrap_err().contains("clashes"));
        assert_eq!(fs::read_to_string(world.sync.repo.join(world.rail())).unwrap(), text("2=again"));
        assert_eq!(world.sync.ask_git(&["status", "--porcelain"]).unwrap(), "");
        fs::remove_dir_all(&world.sync.source.0).unwrap(); // no network
        assert!(!world.sync.push().unwrap());
    }

    #[test]
    fn reads_where_updates_come_from() {
        assert_eq!(source_of("# x\nREPO=\"a/b\"\nBRANCH=c/d\n", BRANCH), ("https://github.com/a/b.git".into(), "c/d".into()));
        assert!(source_of("", BRANCH).0.ends_with("/ashlar-os.git"));
    }
}
