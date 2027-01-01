//! ashlar-link — the user's own Ashlar computers reach each other. What it does is in ../link.rs and ../link_serve.rs,
//! and its window in ashlar-link-window.
//!
//!   on | off | status             Whether others can reach this computer
//!   list                          The paired computers, and which are there
//!   ask <computer> <request>      status, lock, restart, update, mute, volume 40, apps, open <app>, clipboard
//!   text <computer> <text>        Onto its clipboard. A link is opened.
//!   send <computer> <file>…       Into its Downloads
//!   use [computer]                This keyboard, mouse and touchpad work there. The same again brings them back.
//!   connect | disconnect | toggle The button in the taskbar: disconnected, every keyboard and pointer stays at its own
//!                                 computer. Files and chats are still kept the same.
//!   continue [computer]           Brings all files and chats that are kept the same there, now, to carry on there
//!   sync [computer] [--delete-too | --bring-back]
//!                                 The same without telling anybody. The last two decide about many deleted files.
//!   sync --clipboard              Only what was copied, to all of them (started by the shell)
//!   sync --background             Meets the computers it is time for (started by run)
//!   delay <computer>              How fast the line to it is
//!   start                         Starts the background program if it is on (after the desktop)
//!   run                           The background program: about 1 MB, and the SSH server
//!   edge                          Waits for the pointer at the edge chosen in the window: about 1 MB
//!   serve <id>                    For the SSH server: answers a paired computer

use ashlar_native::link::{self, Device};
use ashlar_native::link_sync::{self, Deleted, Failed, How, Outcome, Side};
use ashlar_native::{link_serve, share, spawn, lock, runtime_dir, settings, stop_on_signals, stopping, terminate};
use std::error::Error;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

/// Must be started by its whole path, as it starts itself again for every connection.
const SERVER: &str = "/usr/bin/sshd";

fn start_server(folder: &Path) -> io::Result<Child> {
    Command::new(SERVER).args(["-D", "-f"]).arg(folder.join("sshd_config")).stdin(Stdio::null()).spawn()
}

/// Looks every now and then whether something has to go to the other computers, with a program of its own: what that needs
/// is given back when it ends.
struct Keeper {
    works: Option<(Child, Instant)>,
    next: Instant,
}

impl Keeper {
    const EVERY: Duration = Duration::from_secs(20);
    const NOT_THERE: Duration = Duration::from_secs(60);

    fn look(&mut self) {
        if let Some((child, started)) = &mut self.works {
            if let Ok(Some(status)) = child.try_wait() {
                // With very many files looking takes longer, and is done less often.
                let pause = if status.success() { Self::EVERY } else { Self::NOT_THERE };
                self.next = Instant::now() + pause.max((started.elapsed() * 5).min(Self::NOT_THERE));
                self.works = None;
            }
        } else if Instant::now() >= self.next {
            self.next = Instant::now() + Self::EVERY;
            if Side::own().is_on() {
                let mut work = Command::new("nice");
                work.args(["-n", "10", link::PROGRAM, "sync", "--background"]);
                self.works = work.stdin(Stdio::null()).spawn().ok().map(|child| (child, Instant::now()));
            }
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    if link::is_running() {
        return Ok(());
    }
    stop_on_signals();
    let own = link::Card::own()?;
    let folder = link::folder();
    let runtime = runtime_dir();
    let mut desktop: Vec<(&str, String)> = ["PATH", "WAYLAND_DISPLAY", "DISPLAY", "WAYFIRE_SOCKET", "XDG_CURRENT_DESKTOP", "LANG", "GDK_BACKEND", "QT_QPA_PLATFORM"]
        .into_iter()
        .filter_map(|name| Some((name, std::env::var(name).ok()?)))
        .collect();
    desktop.push(("XDG_RUNTIME_DIR", runtime.display().to_string()));
    desktop.push(("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}/bus", runtime.display())));
    lock::write_whole(&folder.join("sshd_config"), &link::server_config(&folder, &desktop))?;
    if !folder.join("authorized_keys").exists() {
        lock::write_whole(&folder.join("authorized_keys"), "")?;
    }
    let socket = link::answering_socket()?;
    fs::write(runtime.join(link::PID), std::process::id().to_string())?;
    let (mut server, mut started) = (start_server(&folder)?, Instant::now());
    let mut keeper = Keeper { works: None, next: Instant::now() + Duration::from_secs(10) };
    while !stopping() {
        link::answer(&socket, &own.id()); // waits up to 5 s
        keeper.look();
        if server.try_wait()?.is_some() && started.elapsed() > Duration::from_secs(5) {
            (server, started) = (start_server(&folder)?, Instant::now());
        }
    }
    if let Some((mut child, _)) = keeper.works {
        terminate(&child);
        let _ = child.wait();
    }
    terminate(&server);
    let _ = server.wait();
    let _ = fs::remove_file(runtime.join(link::PID));
    Ok(())
}

fn serve(id: &str) -> Result<String, String> {
    let device = link::devices().into_iter().find(|device| device.id() == id).ok_or("These computers are not paired anymore.")?;
    let request = std::env::var("SSH_ORIGINAL_COMMAND").unwrap_or_default();
    // Not locked: what goes on for long reads by itself.
    link_serve::serve(&device, &request, io::stdin())
}

/// The computer with this name or id
fn named(name: &str) -> Result<Device, String> {
    let all = link::devices();
    let is = |device: &&Device| device.id() == name || device.card.name.eq_ignore_ascii_case(name);
    all.iter().find(is).cloned().ok_or_else(|| format!("There is no paired computer called {name}."))
}

fn list() -> Result<String, String> {
    let there = link::find(Duration::from_millis(1200)).map_err(|error| error.to_string())?;
    let line = |device: Device| {
        let is_there = there.iter().any(|found| found.id == device.id());
        format!("{}  {}  {}\n", device.id(), if is_there { "there" } else { "away " }, device.card.name)
    };
    let all: String = link::devices().into_iter().map(line).collect();
    Ok(if all.is_empty() { "No computer is paired yet. Open Ashlar Link to add one.".into() } else { all.trim_end().into() })
}

fn meet(device: &Device, carry_on: bool, deleted: Deleted) -> Result<Outcome, String> {
    link_sync::meet(device, &How { carry_on, wait: true, only_clipboard: false, deleted }, &|_| ()).map_err(|(Failed::Away(why) | Failed::Busy(why) | Failed::Other(why))| why)
}

/// For the button: nobody sees an answer, so it is a notification.
fn carry_on(name: Option<&&str>) -> Result<String, String> {
    let tell = |title: &str, text: &str| spawn(&["notify-send", "-a", "Ashlar Link", "-t", "10000", title, text]);
    let device = name.map_or_else(share::usual, |name| named(name));
    let done = device.and_then(|device| {
        tell(&format!("Getting {} ready…", device.card.name), "Files and AI chats go there. Leave this computer on until it is done.");
        meet(&device, true, Deleted::Ask).map(|outcome| (device, outcome))
    });
    match &done {
        Ok((device, outcome)) => {
            let problems: String = outcome.problems().chars().take(400).collect();
            tell(&format!("Carry on at {}", device.card.name), format!("{}\n{problems}", outcome.text()).trim_end());
        }
        Err(why) => tell("Not everything is there", why),
    }
    done.map(|(_, outcome)| outcome.text())
}

fn sync(words: &[&str]) -> Result<String, String> {
    let (options, names): (Vec<&str>, Vec<&str>) = words.iter().partition(|word| word.starts_with("--"));
    let deleted = match options[..] {
        [] => Deleted::Ask,
        ["--delete-too"] => Deleted::Agree,
        ["--bring-back"] => Deleted::Undo,
        _ => return Err("ashlar-link sync [computer] [--delete-too | --bring-back]".into()),
    };
    let device = names.first().map_or_else(share::usual, |name| named(name))?;
    let outcome = meet(&device, false, deleted)?;
    Ok(format!("{}\n{}", outcome.text(), outcome.problems()).trim_end().into())
}

fn switch(on: bool) -> Result<String, String> {
    settings::save(link::ON, on);
    link::apply();
    Ok(if on { "On" } else { "Off" }.into())
}

/// The button in the taskbar. Nobody sees an answer there, so it is a notification.
fn together(on: bool) -> Result<String, String> {
    share::set_apart(!on);
    let (title, text) = if on {
        ("Connected", "Your pointer and keyboard can go to your other computers again.")
    } else {
        ("Disconnected", "Your pointer and keyboard stay on this computer.")
    };
    spawn(&["notify-send", "-a", "Ashlar Link", "-t", "2500", title, text]);
    Ok(text.into())
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let answer = match words[..] {
        ["run"] => run().map(|()| String::new()).map_err(|error| error.to_string()),
        ["serve", id] => serve(id),
        ["start"] => {
            link::apply();
            share::apply();
            Ok(String::new())
        }
        ["use"] | ["use", _] if share::stop() => Ok(String::new()),
        ["use", ref name @ ..] if name.len() < 2 => {
            stop_on_signals();
            // Whoever asks for it wants them connected.
            if share::is_apart() {
                share::set_apart(false);
            }
            let device = name.first().map_or_else(share::usual, |name| named(name));
            // It is started by a button or a key, so nobody would see an answer.
            device.and_then(|device| share::take_over(&device, None)).map(|()| String::new()).inspect_err(|why| {
                spawn(&["notify-send", "-a", "Ashlar Link", "-t", "5000", "Keyboard and pointer stay here", why]);
            })
        }
        ["connect"] => together(true),
        ["disconnect"] => together(false),
        ["toggle"] => together(share::is_apart()),
        ["edge"] => {
            stop_on_signals();
            share::wait_at_edge().map(|()| String::new())
        }
        ["continue", ref name @ ..] if name.len() < 2 => carry_on(name.first()),
        ["sync", "--background"] => if link_sync::in_background() { Ok(String::new()) } else { Err(String::new()) },
        ["sync", "--clipboard"] => {
            link_sync::clipboard_only();
            Ok(String::new())
        }
        ["sync", ref words @ ..] => sync(words),
        ["delay", name] => named(name).and_then(|device| share::measure(&device)),
        ["on"] => switch(true),
        ["off"] => switch(false),
        ["status"] => Ok(if link::is_running() { "On" } else { "Off" }.into()),
        ["list"] => list(),
        ["ask", name, ref request @ ..] if !request.is_empty() => named(name).and_then(|device| link::ask_simply(&device, &request.join(" "))),
        ["text", name, ref text @ ..] if !text.is_empty() => named(name).and_then(|device| link::send_text(&device, &text.join(" "))),
        ["send", name, ref files @ ..] if !files.is_empty() => named(name).and_then(|device| {
            let sent: Result<Vec<String>, String> = files.iter().map(|file| link::send_file(&device, Path::new(file), |_| ())).collect();
            Ok(sent?.join("\n"))
        }),
        _ => Err("Usage: ashlar-link <on | off | status | list | connect | disconnect | toggle | continue [computer] | sync [computer] | use [computer] | delay <computer> | ask <computer> <request> | text <computer> <text> | send <computer> <file>…>".into()),
    };
    // For another computer both are the answer, and only the exit code tells them apart.
    let (text, worked) = match answer {
        Ok(text) => (text, true),
        Err(text) => (text, false),
    };
    if worked || words.first() == Some(&"serve") {
        let _ = io::stdout().write_all(if text.is_empty() { String::new() } else { format!("{text}\n") }.as_bytes());
    } else if !text.is_empty() {
        eprintln!("{text}");
    }
    if worked { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
