//! Signed updates. A tablet installs only what was signed with the key of whoever makes AshlarOS, so somebody who gets
//! into the account on GitHub cannot send it anything.
//!
//! The branch `signed` on GitHub has one file for every branch that tablets are updated from. It is a list of all files
//! of one version with their SHA-256, followed by the signature (`ssh-keygen -Y`). Commits that nobody has signed are
//! simply not offered. The secret key belongs to root on the tablet where AshlarOS is made: /var/lib/ashlar/update-key.

use crate::lock::sha256;
use crate::recipes::{Result, Workplace, program, run};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

pub const KEY: &str = "/var/lib/ashlar/update-key";
/// Whose signature counts, for `ssh-keygen`. It comes with AshlarOS.
pub const SIGNERS: &str = "/usr/share/ashlar/update-signers";
const NAME: &str = "ashlar-update";
const BRANCH: &str = "signed";
const FIRST_LINE: &str = "AshlarOS update 1";
const SIGNATURE: &str = "-----BEGIN SSH SIGNATURE-----";

/// What was signed
#[derive(Debug, PartialEq)]
pub struct Version {
    pub branch: String,
    pub commit: String,
    /// When it was signed, in seconds since 1970. An older one than what is installed is refused.
    pub time: u64,
    /// The kind and the SHA-256 of every file
    files: BTreeMap<String, String>,
}

impl Version {
    fn text(&self) -> String {
        let files = self.files.iter().map(|(path, what)| format!("{what} {path}\n")).collect::<String>();
        format!("{FIRST_LINE}\nbranch {}\ncommit {}\ntime {}\n{files}", self.branch, self.commit, self.time)
    }

    pub fn read(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != FIRST_LINE {
            return None;
        }
        let branch = lines.next()?.strip_prefix("branch ")?.to_string();
        let commit = lines.next()?.strip_prefix("commit ")?.to_string();
        let time = lines.next()?.strip_prefix("time ")?.parse().ok()?;
        let mut files = BTreeMap::new();
        for line in lines {
            let (kind, rest) = line.split_once(' ')?;
            let (hash, path) = rest.split_once(' ')?;
            files.insert(path.to_string(), format!("{kind} {hash}"));
        }
        let version = Version { branch, commit, time, files };
        let is_commit = version.commit.len() == 40 && version.commit.bytes().all(|c| c.is_ascii_hexdigit());
        // Exactly what would be written: nothing double, nothing left over
        (is_commit && !version.files.is_empty() && version.text() == text).then_some(version)
    }

    /// Whether the folder has exactly these files
    pub fn fits(&self, folder: &Path) -> Result<()> {
        let there = files_in(folder)?;
        let wrong: Vec<_> = self.files.keys().chain(there.keys()).filter(|path| self.files.get(*path) != there.get(*path)).collect();
        match wrong.first() {
            None => Ok(()),
            Some(first) => Err(format!("{first} is not what was signed")),
        }
    }
}

/// The kind and the SHA-256 of every file in the folder. For a link it is that of where it leads.
fn files_in(folder: &Path) -> Result<BTreeMap<String, String>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        let failed = |error: std::io::Error| format!("{}: {error}", next.display());
        for entry in fs::read_dir(&next).map_err(failed)? {
            let path = entry.map_err(failed)?.path();
            let about = fs::symlink_metadata(&path).map_err(failed)?;
            let (kind, hash) = if about.is_dir() {
                folders.push(path);
                continue;
            } else if about.is_symlink() {
                ("link", sha256(fs::read_link(&path).map_err(failed)?.as_os_str().as_bytes()))
            } else if about.is_file() {
                let kind = if about.permissions().mode() & 0o100 != 0 { "program" } else { "file" };
                (kind, sha256(&fs::read(&path).map_err(failed)?))
            } else {
                return Err(format!("{} is no file", path.display()));
            };
            let name = path.strip_prefix(folder).ok().and_then(Path::to_str).filter(|name| !name.contains(char::is_control));
            let name = name.ok_or_else(|| format!("{} has a name that cannot be signed", path.display()))?;
            found.insert(name.to_string(), format!("{kind} {hash}"));
        }
    }
    Ok(found)
}

/// Gives a program this input. The answer is what it prints, or None when it failed.
fn feed(command: &mut Command, input: &str) -> Option<String> {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
    let mut to = child.stdin.take()?;
    let input = input.to_string();
    let writer = std::thread::spawn(move || to.write_all(input.as_bytes()));
    let done = child.wait_with_output().ok()?;
    let _ = writer.join();
    done.status.success().then(|| String::from_utf8_lossy(&done.stdout).into_owned())
}

/// Signs a version. Only root can read the key.
pub fn seal(text: &str, key: &Path) -> Result<String> {
    Version::read(text).ok_or("this is no version of AshlarOS")?;
    let place = Workplace::new(&std::env::temp_dir())?;
    let file = place.0.join("version");
    fs::write(&file, text).map_err(|error| format!("{}: {error}", file.display()))?;
    run(program(&["ssh-keygen", "-q", "-Y", "sign", "-n", NAME, "-f"]).arg(key).arg(&file).stderr(Stdio::null()))?;
    fs::read_to_string(place.0.join("version.sig")).map_err(|error| format!("the signature is missing: {error}"))
}

/// Reads a signed version, if the signature is right.
pub fn open(signed: &str, signers: &Path) -> Result<Version> {
    let at = signed.find(SIGNATURE).ok_or("it is not signed")?;
    let (text, signature) = signed.split_at(at);
    let place = Workplace::new(&std::env::temp_dir())?;
    let file = place.0.join("signature");
    fs::write(&file, signature).map_err(|error| format!("{}: {error}", file.display()))?;
    let mut check = program(&["ssh-keygen", "-Y", "verify", "-n", NAME, "-I", NAME, "-f"]);
    feed(check.arg(signers).arg("-s").arg(&file).stderr(Stdio::null()), text).ok_or("the signature is wrong")?;
    Version::read(text).ok_or_else(|| "it makes no sense".into())
}

/// The signed version, if it is one of this branch and not older than what is installed
pub fn newest(signed: &str, signers: &Path, branch: &str, installed: u64) -> Result<Version> {
    let version = open(signed, signers)?;
    if version.branch != branch {
        return Err(format!("it was signed for {}, not for {branch}", version.branch));
    }
    if version.time < installed {
        return Err("it is older than what is installed".into());
    }
    Ok(version)
}

/// The name of the file for a branch. `ashlar-self-update` makes the same one.
fn file_of(branch: &str) -> String {
    format!("{}.txt", branch.replace('/', "-"))
}

/// The repository from which versions are signed
pub struct Publisher {
    pub repo: PathBuf,
    pub branch: String,
    pub signers: PathBuf,
    /// Not in the tests: there this program can read the key itself.
    pub key: Option<PathBuf>,
}

/// How signing ended when nothing went wrong
#[derive(Debug, PartialEq)]
pub enum Signed {
    Now,
    Before,
    /// These commits were not made on this tablet, and nobody has looked at them yet.
    LookFirst(Vec<String>),
}

impl Publisher {
    fn git(&self, words: &[&str]) -> Command {
        let mut git = program(&["git", "-C"]);
        git.arg(&self.repo).args(words).envs([("GIT_TERMINAL_PROMPT", "0"), ("LC_ALL", "C")]);
        git
    }

    fn ask(&self, words: &[&str], input: &str) -> Result<String> {
        feed(&mut self.git(words), input).map(|text| text.trim().to_string()).ok_or_else(|| format!("git {} failed", words[0]))
    }

    /// The commits since the last signed one that came from GitHub. This tablet's git remembers which ones it made.
    fn by_others(&self, last: &str) -> Result<Vec<String>> {
        let log = self.ask(&["reflog", "show", "HEAD", "--format=%H %gs"], "")?;
        let own = log.lines().filter_map(|line| line.split_once(' ')).filter(|(_, what)| what.starts_with("commit") || what.contains("Merge made by"));
        let own: Vec<_> = own.map(|(commit, _)| commit).collect();
        let new = self.ask(&["log", "--format=%H %h %an: %s", &format!("{last}..HEAD")], "")?;
        Ok(new.lines().filter_map(|line| line.split_once(' ')).filter(|(commit, _)| !own.contains(commit)).map(|(_, about)| about.to_string()).collect())
    }

    /// Signs what is on GitHub, which has to be the same as here.
    pub fn publish(&self, with_others: bool) -> Result<Signed> {
        let there = format!("refs/remotes/origin/{}", self.branch);
        self.ask(&["fetch", "-q", "origin", &format!("+refs/heads/{}:{there}", self.branch)], "")?;
        let commit = self.ask(&["rev-parse", "HEAD"], "")?;
        if commit != self.ask(&["rev-parse", &there], "")? {
            return Err(format!("{} is not the same as {} on GitHub", self.repo.display(), self.branch));
        }
        let (all, name) = (format!("refs/remotes/origin/{BRANCH}"), file_of(&self.branch));
        let has_some = !self.ask(&["ls-remote", "origin", &format!("refs/heads/{BRANCH}")], "")?.is_empty();
        let mut last = None;
        if has_some {
            self.ask(&["fetch", "-q", "origin", &format!("+refs/heads/{BRANCH}:{all}")], "")?;
            if !self.ask(&["ls-tree", &all, "--", &name], "")?.is_empty() {
                last = Some(open(&(self.ask(&["show", &format!("{all}:{name}")], "")? + "\n"), &self.signers)?);
            }
        }
        if let Some(last) = &last {
            if last.commit == commit {
                return Ok(Signed::Before);
            }
            let others = self.by_others(&last.commit)?;
            if !others.is_empty() && !with_others {
                return Ok(Signed::LookFirst(others));
            }
        }

        // What GitHub makes for the tablets, too: links and programs included
        let place = Workplace::new(&std::env::temp_dir())?;
        let (archive, tree) = (place.0.join("version.tar"), place.0.join("tree"));
        run(self.git(&["archive", "--format=tar", "-o"]).arg(&archive).arg(&commit))?;
        fs::create_dir(&tree).map_err(|error| format!("{}: {error}", tree.display()))?;
        run(program(&["tar", "-xf"]).arg(&archive).arg("-C").arg(&tree))?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
        let time = now.max(last.map_or(0, |last| last.time + 1));
        let text = Version { branch: self.branch.clone(), commit: commit.clone(), time, files: files_in(&tree)? }.text();
        let signature = match &self.key {
            Some(key) => seal(&text, key)?,
            None => feed(&mut program(&["sudo", "/usr/local/bin/ashlar-sign", "seal"]), &text).ok_or("it was not signed: that needs the PIN or the face")?,
        };
        let signed = text + &signature;
        open(&signed, &self.signers)?;

        // Into the branch `signed`, without touching the files that are checked out here
        let blob = self.ask(&["hash-object", "-w", "--stdin"], &signed)?;
        let others = if has_some { self.ask(&["ls-tree", &all], "")? } else { String::new() };
        let others = others.lines().filter(|line| line.split('\t').nth(1) != Some(&name)).map(|line| format!("{line}\n"));
        let tree = self.ask(&["mktree"], &(others.collect::<String>() + &format!("100644 blob {blob}\t{name}\n")))?;
        let message = format!("Sign {} of {}", &commit[..10], self.branch);
        let mut words = vec!["-c", "user.name=wilsonsamiano", "-c", "user.email=163815440+wilsonsamiano@users.noreply.github.com",
            "commit-tree", &tree, "-m", &message];
        if has_some {
            words.extend(["-p", &all]);
        }
        let new = self.ask(&words, "")?;
        self.ask(&["push", "-q", "origin", &format!("{new}:refs/heads/{BRANCH}")], "")?;
        Ok(Signed::Now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::write;

    fn key(folder: &Path, name: &str) -> (PathBuf, PathBuf) {
        let (key, signers) = (folder.join(name), folder.join(format!("{name}-signers")));
        run(program(&["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", NAME, "-f"]).arg(&key)).unwrap();
        fs::write(&signers, format!("{NAME} {}", fs::read_to_string(key.with_extension("pub")).unwrap())).unwrap();
        (key, signers)
    }

    #[test]
    fn only_signed_versions_reach_a_tablet() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let at = |name: &str| place.0.join(name);
        let (key, signers) = key(&place.0, "right");
        let github = at("github").to_string_lossy().into_owned();
        let git = |folder: &str, words: &[&str]| {
            run(program(&["git", "-c", "user.name=o", "-c", "user.email=o@example.com", "-C"]).arg(at(folder)).args(words)).unwrap();
        };
        let publisher = Publisher { repo: at("repo"), branch: "claude/x".into(), signers: signers.clone(), key: Some(key) };
        run(&mut program(&["git", "init", "-q", "--bare", "-b", "claude/x", &github])).unwrap();
        run(program(&["git", "init", "-q", "-b", "claude/x"]).arg(at("repo"))).unwrap();
        git("repo", &["remote", "add", "origin", &github]);
        let commit = |folder: &str, file: &str, text: &str| {
            write(&at(folder).join(file), text).unwrap();
            git(folder, &["add", "-A"]);
            git(folder, &["commit", "-q", "-m", file]);
            git(folder, &["push", "-q", "origin", "HEAD"]);
        };
        std::os::unix::fs::symlink("a b", at("repo/link")).unwrap();
        commit("repo", "a b", "one");
        assert_eq!(publisher.publish(false).unwrap(), Signed::Now);
        assert_eq!(publisher.publish(false).unwrap(), Signed::Before);
        let on_github = || {
            let done = program(&["git", "-C", &github, "show", "signed:claude-x.txt"]).output().unwrap();
            String::from_utf8(done.stdout).unwrap()
        };
        let first = on_github();
        commit("repo", "c", "two");
        assert_eq!(publisher.publish(false).unwrap(), Signed::Now);
        let second = on_github();
        let version = newest(&second, &signers, "claude/x", 5).unwrap();
        assert!(version.time > open(&first, &signers).unwrap().time);
        assert!(newest(&first, &signers, "claude/x", version.time).unwrap_err().contains("older"));
        assert!(newest(&second, &signers, "main", 5).unwrap_err().contains("not for main"));

        // Somebody else publishes: it is signed only after a look at it.
        run(program(&["git", "clone", "-q", &github]).arg(at("other"))).unwrap();
        commit("other", "bad", "x");
        git("repo", &["pull", "-q", "origin", "claude/x"]);
        commit("repo", "d", "mine");
        let Signed::LookFirst(others) = publisher.publish(false).unwrap() else { panic!("signed") };
        assert!(others.len() == 1 && others[0].ends_with("o: bad"), "{others:?}");
        assert_eq!(on_github(), second);
        assert_eq!(publisher.publish(true).unwrap(), Signed::Now);
        commit("other/../repo", "e", "not signed yet");
        assert!(on_github().contains(" d\n") && !on_github().contains(" e\n"));

        // What a tablet downloads has to be exactly that.
        let tree = at("tree");
        fs::create_dir(&tree).unwrap();
        let unpack = || run(program(&["bash", "-c", "git -C \"$0\" archive \"$1\" | tar -x -C \"$2\"", &github, &version.commit]).arg(&tree)).unwrap();
        unpack();
        version.fits(&tree).unwrap();
        for change in ["echo x >>c", "rm c", "touch new", "chmod +x c", "ln -sf c link", "rm c; ln -s 'a b' c", "mkdir s; touch s/x"] {
            run(program(&["bash", "-c", change]).current_dir(&tree)).unwrap();
            assert!(version.fits(&tree).is_err(), "{change}");
            fs::remove_dir_all(&tree).unwrap();
            fs::create_dir(&tree).unwrap();
            unpack();
        }
        version.fits(&tree).unwrap();
    }

    #[test]
    fn refuses_what_was_changed_or_signed_by_others() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let ((right, signers), (wrong, _)) = (key(&place.0, "right"), key(&place.0, "wrong"));
        let hash = sha256(b"x");
        let text = format!("{FIRST_LINE}\nbranch main\ncommit {}\ntime 7\nfile {hash} a\n", "a".repeat(40));
        let good = text.clone() + &seal(&text, &right).unwrap();
        assert_eq!(open(&good, &signers).unwrap().time, 7);
        for bad in [good.replace("time 7", "time 8"), text.clone(), text.clone() + &seal(&text, &wrong).unwrap(), good.replace(" a\n", " a\n\n"), "".into()] {
            assert!(open(&bad, &signers).is_err(), "{bad}");
        }
        for odd in [text.replace("time 7", "time 07"), text.replace("commit a", "commit z"), text.clone() + "x", format!("{text}file {hash} a\n")] {
            assert!(seal(&odd, &right).is_err(), "{odd}");
        }
    }
}
