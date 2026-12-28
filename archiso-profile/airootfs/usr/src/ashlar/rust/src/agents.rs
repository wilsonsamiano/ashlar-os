//! The AI assistants for the terminal: installing them, signing in, and letting them work in the background for a phone.
//! Also Airborne's voice engine, which understands speech and speaks.

use crate::airborne::{find_program, program_path};
use crate::ai_apps;
use crate::json::{Json, object};
use crate::recipes::{Result, Workplace, delete, has_checksum, is_program, program, run, say, there_is, write};
use crate::{home, output, runtime_dir};
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where an assistant is installed from
enum Source {
    /// A recipe in ../ai_apps.rs
    Recipe(&'static str),
    Arch(&'static str),
}

/// How an assistant works for a phone
enum Remote {
    No,
    /// It looks after its own service: what starts it and what ends it
    Own(&'static str, &'static str),
    /// It needs a terminal, so it gets one from tmux that nobody sees
    Terminal(&'static str),
}

/// The program is also the name that the shell and Settings use.
struct Agent {
    program: &'static str,
    name: &'static str,
    from: Source,
    sign_in: &'static [&'static str],
    remote: Remote,
}

const AGENTS: [Agent; 6] = [
    Agent {
        program: "agy",
        name: "Google Antigravity",
        from: Source::Recipe("agy"),
        sign_in: &[],
        remote: Remote::Own("start", "stop"),
    },
    Agent {
        program: "claude",
        name: "Claude Code",
        from: Source::Recipe("claude-code"),
        sign_in: &[],
        remote: Remote::Terminal("claude remote-control"),
    },
    Agent { program: "grok", name: "Grok Build CLI", from: Source::Recipe("grok"), sign_in: &["login"], remote: Remote::Terminal("grok") },
    Agent { program: "codex", name: "OpenAI Codex CLI", from: Source::Arch("openai-codex"), sign_in: &[], remote: Remote::No },
    Agent { program: "gemini", name: "Gemini CLI", from: Source::Recipe("gemini-cli"), sign_in: &[], remote: Remote::No },
    Agent { program: "opencode", name: "OpenCode", from: Source::Arch("opencode"), sign_in: &[], remote: Remote::No },
];

const UPDATER: &str = "/usr/local/sbin/ashlar-updater";

fn agent(program: &str) -> Result<&'static Agent> {
    AGENTS.iter().find(|agent| agent.program == program).ok_or_else(|| {
        let known: Vec<&str> = AGENTS.iter().map(|agent| agent.program).collect();
        format!("there is no assistant named {program}. The names are {}.", known.join(", "))
    })
}

pub fn install(name: &str) -> Result {
    let agent = agent(name)?;
    say(&format!("==> Installing {}...", agent.name));
    match agent.from {
        Source::Recipe(id) => ai_apps::install(id)?,
        Source::Arch(package) => run(&mut program(&["sudo", UPDATER, "install", package]))?,
    }
    find_program(agent.program).map(|_| ()).ok_or("the installer finished but the assistant is missing".into())
}

/// Opens the assistant in this terminal to sign in, and installs it first if it is missing. Only returns when that
/// fails.
pub fn sign_in(name: &str) -> Result {
    let agent = agent(name)?;
    if find_program(agent.program).is_none() {
        install(name)?;
    }
    let file = find_program(agent.program).ok_or("the assistant is missing")?;
    let error = Command::new(file).args(agent.sign_in).env("PATH", program_path()).current_dir(home("")).exec();
    Err(format!("{}: {error}", agent.name))
}

// ---- Services of the user --------------------------------------------------------

fn services() -> Command {
    let mut command = program(&["systemctl", "--user"]);
    command.env("XDG_RUNTIME_DIR", runtime_dir());
    command
}

fn unit_of(agent: &Agent) -> String {
    format!("ashlar-agent-{}.service", agent.program)
}

/// The service, in the words of systemd
fn service(about: &str, kind: &str, more: &str) -> String {
    format!(
        "[Unit]\nDescription={about}\nAfter=network-online.target\n\n[Service]\nType={kind}\n{more}\
         Restart=always\nRestartSec=10\n\n[Install]\nWantedBy=default.target\n"
    )
}

/// A terminal of its own, so that ending the service ends this assistant and no other window of tmux
fn in_unseen_terminal(agent: &Agent, command: &str) -> String {
    let tmux = format!("/usr/bin/tmux -L ashlar-{}", agent.program);
    // systemd reads % and " itself.
    let path = program_path().replace('%', "%%").replace('\\', "\\\\").replace('"', "\\\"");
    let more = format!(
        "WorkingDirectory=%h\nEnvironment=\"PATH={path}\"\nExecStart={tmux} new-session -d -s main \"{command}\"\nExecStop={tmux} kill-server\n"
    );
    service(&format!("Ashlar Remote Agent ({})", agent.name), "forking", &more)
}

fn begin(unit: &str, text: &str) -> Result {
    write(&home(".config/systemd/user").join(unit), text)?;
    run(services().arg("daemon-reload"))?;
    run(services().args(["enable", unit]))?;
    // Also when it runs already: what it is started with may have changed.
    run(services().args(["restart", unit]))
}

fn end(unit: &str) -> Result {
    let file = home(".config/systemd/user").join(unit);
    if !file.exists() {
        return Ok(());
    }
    run(services().args(["disable", "--now", unit]))?;
    delete(&file)?;
    run(services().arg("daemon-reload"))
}

/// Lets the assistant work in the background, also after a restart.
pub fn start(name: &str) -> Result {
    let agent = agent(name)?;
    let file = find_program(agent.program).ok_or_else(|| format!("{} is not installed yet", agent.name))?;
    match agent.remote {
        Remote::No => Err(format!("{} cannot work for a phone", agent.name)),
        Remote::Own(start, _) => {
            // Older versions of AshlarOS ran it in a service that would start a second one again and again.
            end(&unit_of(agent))?;
            run(Command::new(file).args(["remote-control", start]))
        }
        Remote::Terminal(command) => {
            begin(&unit_of(agent), &in_unseen_terminal(agent, command))?;
            say(&format!("==> {} runs. To see it: tmux -L ashlar-{} attach", agent.name, agent.program));
            Ok(())
        }
    }
}

pub fn stop(name: &str) -> Result {
    let agent = agent(name)?;
    match (&agent.remote, find_program(agent.program)) {
        (Remote::Own(_, stop), Some(file)) => run(Command::new(file).args(["remote-control", stop]))?,
        _ => {}
    }
    end(&unit_of(agent))
}

const WEB: &str = "airborne-web.service";

/// Airborne's page for the phone
pub fn start_web() -> Result {
    begin(WEB, &service("Airborne Phone Dashboard", "simple", "ExecStart=/usr/local/bin/airborne-web\n"))
}

pub fn stop_web() -> Result {
    end(WEB)
}

fn is_active(agent: &Agent) -> bool {
    match (&agent.remote, find_program(agent.program)) {
        (Remote::Terminal(_), _) => {
            services().args(["is-active", "--quiet", &unit_of(agent)]).status().is_ok_and(|status| status.success())
        }
        (Remote::Own(..), Some(file)) => {
            let (worked, printed) = output(10, &[&file.to_string_lossy(), "remote-control", "status"]);
            worked && says_running(&printed)
        }
        _ => false,
    }
}

fn says_running(printed: &str) -> bool {
    let state = printed.lines().find_map(|line| line.strip_prefix("Daemon status:"));
    state.is_some_and(|state| ["active", "running"].iter().any(|word| state.trim().starts_with(word)))
}

pub fn status() -> Json {
    let mut agents = object([]);
    for agent in &AGENTS {
        let path = find_program(agent.program).map(|file| file.to_string_lossy().into_owned()).unwrap_or_default();
        let about = object([
            ("name", agent.name.into()),
            ("installed", (!path.is_empty()).into()),
            ("path", path.as_str().into()),
            ("remote_supported", (!matches!(agent.remote, Remote::No)).into()),
            ("remote_active", is_active(agent).into()),
        ]);
        agents.set(agent.program, about);
    }
    let (worked, address) = output(10, &["tailscale", "ip", "-4"]);
    let address = address.lines().next().filter(|_| worked).unwrap_or_default();
    object([("agents", agents), ("tailscale_ip", address.into()), ("voice_ready", Voice::places().iter().any(Voice::is_ready).into())])
}

// ---- The voice engine --------------------------------------------------------------

/// A file to download, always the same version of it
struct Part {
    name: &'static str,
    about: &'static str,
    address: &'static str,
    checksum: &'static str,
}

/// q5_1 is smaller, and three times slower without AVX.
const HEARING: Part = Part {
    name: "ggml-tiny.en-q8_0.bin",
    about: "speech recognition (44 MB)",
    address: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-tiny.en-q8_0.bin",
    checksum: "5bc2b3860aa151a4c6e7bb095e1fcce7cf12c7b020ca08dcec0c6d018bb7dd94",
};
const VOICE: Part = Part {
    name: "en_US-lessac-medium.onnx",
    about: "the speaking voice (63 MB)",
    address: "https://huggingface.co/rhasspy/piper-voices/resolve/b35e8d70c72a6e090b48d2886a80bce91d8a9593/en/en_US/lessac/medium/en_US-lessac-medium.onnx",
    checksum: "5efe09e69902187827af646e1a6e9d269dee769f9877d17b16b1b46eeaaf019f",
};
const VOICE_SETTINGS: Part = Part {
    name: "en_US-lessac-medium.onnx.json",
    about: "voice settings",
    address: "https://huggingface.co/rhasspy/piper-voices/resolve/b35e8d70c72a6e090b48d2886a80bce91d8a9593/en/en_US/lessac/medium/en_US-lessac-medium.onnx.json",
    checksum: "efe19c417bed055f2d69908248c6ba650fa135bc868b0e6abb3da181dab690a0",
};
const PIPER: Part = Part {
    name: "piper-2023.11.14-2.tar.gz",
    about: "the speech engine (26 MB)",
    address: "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_x86_64.tar.gz",
    checksum: "a50cb45f355b7af1f6d758c1b360717877ba0a398cc8cbe6d2a7a3a26e225992",
};
/// GitHub packs it anew when it likes, so there is no checksum to rely on.
const WHISPER: Part = Part {
    name: "whisper-1.9.6.tar.gz",
    about: "the recognition engine",
    address: "https://codeload.github.com/ggml-org/whisper.cpp/tar.gz/refs/tags/v1.9.6",
    checksum: "",
};

impl Part {
    /// A download that was cut off goes on where it stopped.
    fn fetch(&self, folder: &Path) -> Result<PathBuf> {
        let (file, part) = (folder.join(self.name), folder.join(format!("{}.part", self.name)));
        if file.exists() {
            return Ok(file);
        }
        // It may have been stopped after the last byte. Asking for more would be an error then.
        if self.checksum.is_empty() || !has_checksum(&part, self.checksum) {
            say(&format!("==> Downloading {}...", self.about));
            let words = ["curl", "-fsSL", "--proto", "=https", "--retry", "5", "--retry-all-errors", "-C", "-", self.address, "-o"];
            run(program(&words).arg(&part))?;
            if !self.checksum.is_empty() && !has_checksum(&part, self.checksum) {
                delete(&part)?;
                return Err(format!("the download of {} is damaged. Try again.", self.about));
            }
        }
        fs::rename(&part, &file).map_err(|error| format!("{}: {error}", file.display()))?;
        Ok(file)
    }
}

/// A folder with the voice engine
struct Voice(PathBuf);

impl Voice {
    fn own() -> Voice {
        Voice(home(".local/share/airborne"))
    }

    /// The user's, and the one that comes with the ISO
    fn places() -> [Voice; 2] {
        [Voice::own(), Voice("/usr/share/ashlar/voice".into())]
    }

    /// Everything but the model for understanding speech, which may be an older one
    fn has_engine(&self) -> bool {
        is_program(&self.0.join("bin/whisper-cli")) && is_program(&self.0.join("piper/piper")) && self.has(&VOICE)
    }

    fn has(&self, part: &Part) -> bool {
        self.0.join("models").join(part.name).exists()
    }

    fn is_ready(&self) -> bool {
        self.has_engine() && Voice::places().iter().chain([self]).any(|place| place.has(&HEARING))
    }

    fn set_up(&self) -> Result {
        let models = self.0.join("models");
        for folder in [&models, &self.0.join("bin")] {
            fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        }
        for part in [&HEARING, &VOICE_SETTINGS, &VOICE] {
            part.fetch(&models)?;
        }
        if !is_program(&self.0.join("piper/piper")) {
            let packed = PIPER.fetch(&self.0)?;
            let place = Workplace::new(&self.0)?;
            run(program(&["tar", "-xzf"]).arg(&packed).arg("-C").arg(&place.0))?;
            delete(&self.0.join("piper"))?;
            fs::rename(place.0.join("piper"), self.0.join("piper")).map_err(|error| error.to_string())?;
            delete(&packed)?;
        }
        let link = self.0.join("bin/piper");
        delete(&link)?;
        std::os::unix::fs::symlink("../piper/piper", &link).map_err(|error| error.to_string())?;
        if !is_program(&self.0.join("bin/whisper-cli")) {
            build_whisper(&self.0.join("bin/whisper-cli"))?;
        }
        Ok(())
    }
}

fn build_whisper(to: &Path) -> Result {
    if !there_is("cmake") {
        say("==> Installing the build tool...");
        run(&mut program(&["sudo", UPDATER, "install", "cmake"]))?;
    }
    // /tmp is in memory, and too small for this on the tablet.
    let place = Workplace::new(Path::new("/var/tmp"))?;
    let (source, build) = (place.0.join("whisper"), place.0.join("build"));
    let packed = WHISPER.fetch(&place.0)?;
    fs::create_dir(&source).map_err(|error| error.to_string())?;
    run(program(&["tar", "--strip-components=1", "-xzf"]).arg(packed).arg("-C").arg(&source))?;
    say("==> Building the recognition engine for this tablet (a few minutes)...");
    let quietly = |command: &mut Command| run(command.stdout(std::process::Stdio::null()));
    let mut prepare = program(&["cmake", "-DCMAKE_BUILD_TYPE=Release", "-DBUILD_SHARED_LIBS=OFF", "-DWHISPER_BUILD_TESTS=OFF"]);
    // The Pentium Gold 4425Y has neither AVX nor BMI: code with them would crash on it.
    prepare.args(["NATIVE", "AVX", "AVX2", "FMA", "F16C", "BMI2", "OPENMP"].map(|name| format!("-DGGML_{name}=OFF")));
    quietly(prepare.arg("-S").arg(&source).arg("-B").arg(&build))?;
    let cores = std::thread::available_parallelism().map_or(2, |cores| cores.get());
    quietly(program(&["cmake", "--build"]).arg(&build).args(["--target", "whisper-cli", &format!("-j{cores}")]))?;
    let made = build.join("bin/whisper-cli");
    let _ = run(program(&["strip"]).arg(&made)); // only makes it smaller
    let new = to.with_extension("new");
    fs::copy(&made, &new).and_then(|_| fs::rename(&new, to)).map_err(|error| format!("{}: {error}", to.display()))
}

/// Puts the voice engine in this folder, as the ISO build does, or else in the user's own.
pub fn set_up_voice(folder: Option<&Path>) -> Result {
    match folder {
        Some(folder) => Voice(folder.into()).set_up()?,
        None if Voice::places().iter().any(Voice::is_ready) => {
            say("==> The voice engine is already installed.");
            return Ok(());
        }
        // It came with AshlarOS, before the faster model.
        None if Voice::places().iter().any(Voice::has_engine) => {
            let models = Voice::own().0.join("models");
            fs::create_dir_all(&models).map_err(|error| format!("{}: {error}", models.display()))?;
            HEARING.fetch(&models)?;
        }
        None => Voice::own().set_up()?,
    }
    say("==> The voice engine is ready.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_assistant_can_be_installed() {
        // The one that comes with AshlarOS: a computer that only runs the tests has none in its own home.
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../home/ashlar/.config/ashlar/store-catalog.json");
        let catalog = Json::parse(&fs::read_to_string(file).unwrap()).unwrap();
        for agent in &AGENTS {
            match agent.from {
                Source::Recipe(id) => assert_eq!(ai_apps::command_of(id), agent.program),
                Source::Arch(package) => {
                    assert!(catalog.list().iter().any(|app| app.text("pkg") == package), "{package} is not in the App Store");
                }
            }
        }
        assert!(agent("nobody").is_err());
    }

    #[test]
    fn a_service_has_a_terminal_of_its_own() {
        let text = in_unseen_terminal(agent("claude").unwrap(), "claude remote-control");
        assert!(text.contains("Type=forking\n"));
        assert!(text.contains("ExecStart=/usr/bin/tmux -L ashlar-claude new-session -d -s main \"claude remote-control\"\n"));
        assert!(text.contains(".local/bin") && text.contains("Restart=always\n") && text.ends_with("WantedBy=default.target\n"));
    }

    #[test]
    fn knows_whether_antigravity_runs() {
        assert!(says_running("Daemon status: active\nCheck logs"));
        assert!(!says_running("Daemon status: inactive\nCheck logs") && !says_running(""));
    }

    #[test]
    fn a_finished_download_is_not_asked_for_again() {
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        // The address leads nowhere, so that only what is there already can work.
        let part = Part { name: "x", about: "x", address: "https://x.invalid/x", checksum: "2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881" };
        fs::write(place.0.join("x.part"), "x").unwrap();
        assert_eq!(fs::read(part.fetch(&place.0).unwrap()).unwrap(), b"x");
        assert!(part.fetch(&place.0).is_ok() && !place.0.join("x.part").exists());
    }

    #[test]
    fn an_engine_needs_all_its_parts() {
        use std::os::unix::fs::PermissionsExt;
        let place = Workplace::new(&std::env::temp_dir()).unwrap();
        let voice = Voice(place.0.clone());
        write(&place.0.join("models").join(VOICE.name), "").unwrap();
        for file in ["bin/whisper-cli", "piper/piper"].map(|file| place.0.join(file)) {
            assert!(!voice.has_engine());
            write(&file, "").unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(voice.has_engine());
        write(&place.0.join("models").join(HEARING.name), "").unwrap();
        assert!(voice.is_ready());
    }
}
