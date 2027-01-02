//! What Ashlar Terminal knows by itself: what it is asked for, its colors, and what runs in it. The window is in
//! bin/ashlar-terminal, and VTE in gtk's terminal.rs.

use crate::json::Json;
use crate::{home, runtime_dir, settings};
use std::fs;

/// How it looks everywhere
pub const ICON: &str = "/usr/share/ashlar/icons/app-terminal.svg";
/// Set for foot when Ashlar Terminal could not run itself
pub const SENT_BY_OURS: &str = "ASHLAR_TERMINAL_SENT";

/// What a word has to look like to be opened by a tap
pub const ADDRESS: &str = r#"(?:https?|ftp|file)://[^\s<>"'`{}|\\^]*[^\s<>"'`{}|\\^.,;:!?()\[\]]"#;
pub const LETTERS: std::ops::RangeInclusive<f64> = 7.0..=32.0;
pub const USUAL_LETTERS: f64 = 12.0;

/// What the program was started with. The words are those of foot, which every part of AshlarOS uses.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Asked {
    pub folder: String,
    pub title: String,
    /// The program to run, none for the shell
    pub program: Vec<String>,
}

impl Asked {
    pub fn read(words: &[String], folder: &str) -> Asked {
        let mut asked = Asked { folder: folder.into(), ..Asked::default() };
        let mut words = words.iter();
        while let Some(word) = words.next() {
            let (name, value) = word.split_once('=').map_or((word.as_str(), None), |(name, value)| (name, Some(value.to_string())));
            match name {
                "-e" | "--" => asked.program.extend(words.by_ref().cloned()),
                "-D" | "--working-directory" | "--dir" => asked.folder = value.or_else(|| words.next().cloned()).unwrap_or_default(),
                "-T" | "-t" | "--title" => asked.title = value.or_else(|| words.next().cloned()).unwrap_or_default(),
                // What only foot has, with a word of its own after it
                "-o" | "--override" | "-a" | "--app-id" | "-f" | "--font" | "-c" | "--config" | "-w" | "-W" => {
                    if value.is_none() {
                        words.next();
                    }
                }
                _ if name.starts_with('-') => {}
                // Without -e the rest is the program, too.
                _ => {
                    asked.program.push(word.clone());
                    asked.program.extend(words.by_ref().cloned());
                }
            }
        }
        if !std::path::Path::new(&asked.folder).is_dir() {
            asked.folder = home("").to_string_lossy().into_owned();
        }
        asked
    }
}

impl Asked {
    /// The same for the terminal that somebody chose in place of ours. `before_program` is what its launcher says has to
    /// come before the program; the folder is the one it is started in.
    pub fn for_another(&self, command: &str, before_program: Option<&str>) -> Vec<String> {
        let mut words = crate::split_words(command).unwrap_or_default();
        if !self.program.is_empty() {
            let usual = || {
                let is = |name: &str| command.to_lowercase().contains(name);
                match () {
                    _ if ["gnome-terminal", "ptyxis", "kgx", "org.gnome.console"].iter().any(|name| is(name)) => "--",
                    _ if ["xfce4-terminal", "terminator"].iter().any(|name| is(name)) => "-x",
                    _ => "-e",
                }
            };
            words.extend(Some(before_program.unwrap_or_else(usual)).filter(|word| !word.is_empty()).map(String::from));
            words.extend(self.program.iter().cloned());
        }
        words
    }
}

// ---- From foot to our own

/// A command that starts foot, by its name or after the switch to the desktop, starts ours instead. Others stay as they are.
pub fn in_ours(command: &str) -> String {
    replaced(command, "foot", "ashlar-terminal")
}

/// This command with one program in place of another
fn replaced(command: &str, old: &str, new: &str) -> String {
    const DESKTOP: [&str; 3] = ["/usr/local/bin/ashlar-desktop enter ", "/usr/local/bin/ashlar-desktop tile ", "ashlar-desktop enter "];
    let start = DESKTOP.iter().find(|start| command.starts_with(**start)).map_or(0, |start| start.len());
    let (before, rest) = command.split_at(start);
    let (program, words) = rest.split_once(' ').map_or((rest, None), |(program, words)| (program, Some(words)));
    if program.strip_prefix("/usr/local/bin/").unwrap_or(program) != old {
        return command.into();
    }
    format!("{before}{new}{}", words.map(|words| format!(" {words}")).unwrap_or_default())
}

/// Whether this starts an AI in the terminal, such as Grok CLI
pub fn runs_ai(command: &str) -> bool {
    in_ours(command).starts_with("ashlar-terminal -e ashlar-ai run ")
}

/// Another program that one of ours took the place of
struct Change {
    old: &'static str,
    new: &'static str,
    old_icon: &'static str,
    icon: &'static str,
    /// The setting that says it was done
    done: &'static str,
}

/// Wilson, 2026-12-31: our terminal and our file manager are the default everywhere.
const CHANGES: [Change; 2] = [
    Change { old: "foot", new: "ashlar-terminal", old_icon: "foot", icon: ICON, done: "terminal_is_ours" },
    Change { old: "thunar", new: "ashlar-files", old_icon: "org.xfce.thunar", icon: "/usr/share/ashlar/icons/app-files.svg", done: "files_are_ours" },
];

/// A tile of Home or a button of the taskbar. None if it does not start the old program.
fn moved(entry: &Json, change: &Change) -> Option<Json> {
    let command = replaced(entry.text("cmd"), change.old, change.new);
    if command == entry.text("cmd") {
        return None;
    }
    let mut entry = entry.clone();
    entry.set("cmd", command.as_str().into());
    for key in ["icon", "icon_name"] {
        if entry.text(key) == change.old_icon {
            entry.set(key, change.icon.into());
        }
    }
    if entry.text("id") == change.old {
        entry.set("id", change.new.into());
    }
    Some(entry)
}

/// The same file with everything that started the old program, and None when nothing did
fn moved_file(text: &str, change: &Change) -> Option<String> {
    let mut all = Json::parse(text)?;
    let pins = all.get("pinned").is_some();
    let list = if pins { all.get("pinned")?.list().to_vec() } else { all.list().to_vec() };
    // Whoever has ours there already keeps both.
    let list_has_ours = pins && list.iter().any(|entry| entry.text("id") == change.new);
    if list_has_ours || !list.iter().any(|entry| moved(entry, change).is_some()) {
        return None;
    }
    let list = Json::List(list.iter().map(|entry| moved(entry, change).unwrap_or_else(|| entry.clone())).collect());
    if pins {
        all.set("pinned", list);
    } else {
        all = list;
    }
    Some(all.pretty())
}

/// Once for each of them: the tiles and buttons the user already has. Whoever wants the old one after that can pin it again.
pub fn move_over() {
    let settings = settings::load();
    CHANGES.iter().filter(|change| !settings.flag(change.done, false)).for_each(move_over_to);
}

fn move_over_to(change: &Change) {
    for file in ["tiles.json", "taskbar.json"] {
        let file = home(".config/ashlar").join(file);
        let Some(text) = fs::read_to_string(&file).ok().and_then(|text| moved_file(&text, change)) else { continue };
        let new = file.with_extension("json.new");
        if let Err(error) = fs::write(&new, text).and_then(|()| fs::rename(&new, &file)) {
            eprintln!("{}: {error}", file.display());
            return; // again at the next start
        }
    }
    settings::save(change.done, true);
}

/// Tells the on-screen keyboard which shell is in sight: all tabs are one program, and it corrects typos only for an AI chat.
pub fn show_front(shell: u32) {
    let _ = fs::write(runtime_dir().join("ashlar-terminal.front"), format!("{} {shell}\n", std::process::id()));
}

// ---- What it looks like

/// Text, background, what is selected, and the sixteen colors of programs
pub struct Colors {
    pub text: &'static str,
    pub ground: &'static str,
    pub chosen: &'static str,
    pub all: [&'static str; 16],
}

/// Soft ones, as in the rest of AshlarOS: nothing is quite black, white or loud.
pub const NIGHT: Colors = Colors {
    text: "#e2e8ef",
    ground: "#11171f",
    chosen: "#3d5a75",
    all: [
        "#28323e", "#e0796f", "#84c08f", "#d9b36c", "#77aede", "#c295d6", "#74c2c4", "#ccd5de",
        "#6b7a8a", "#f0958c", "#9fd6a8", "#ecca8a", "#96c5ee", "#d6b0e6", "#93d8d8", "#f2f5f8",
    ],
};

pub const DAY: Colors = Colors {
    text: "#000000",
    ground: "#fbfcfe",
    chosen: "#b9d9f5",
    all: [
        "#1f2328", "#b3261e", "#1a7030", "#805500", "#0b57a8", "#8a2b9c", "#0e6a78", "#30363d",
        "#434c56", "#c62b22", "#1f7a37", "#8a5c00", "#1668c7", "#9c3bb0", "#117385", "#1c2127",
    ],
};

/// "#rrggbb" as red, green and blue from 0 to 1
pub fn parts(color: &str) -> [f32; 3] {
    crate::theme::bytes(color).map(|part| f32::from(part) / 255.0)
}

/// The number and name of the program that has the keyboard in the terminal of this shell.
/// Follows foreground children in the same process group too, so wrappers like `bash -c "agy; exec bash"` find the app.
pub fn in_front(shell: u32) -> Option<(u32, String)> {
    let front = front_of(&fs::read_to_string(format!("/proc/{shell}/stat")).ok()?)?;
    let mut pid = front;
    for _ in 0..16 {
        match child_in_group(pid, front) {
            Some(child) if child != pid => pid = child,
            _ => break,
        }
    }
    let comm = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let cmdline = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    Some((pid, program_name(&comm, &cmdline)))
}

fn stat_groups(stat: &str) -> Option<(u32, u32)> {
    // After the name: state, parent, group, session, terminal, and the group in front
    let mut parts = stat.rsplit_once(')')?.1.split_whitespace();
    let pgrp = parts.nth(2)?.parse().ok()?;
    let tpgid = parts.nth(2)?.parse().ok()?;
    Some((pgrp, tpgid))
}

fn front_of(stat: &str) -> Option<u32> {
    stat_groups(stat).map(|(_, tpgid)| tpgid)
}

/// The newest direct child of `pid` that shares the foreground process group `group`
fn child_in_group(pid: u32, group: u32) -> Option<u32> {
    let tasks = fs::read_dir(format!("/proc/{pid}/task")).ok()?;
    let mut found = None;
    for task in tasks.flatten() {
        let Ok(children) = fs::read_to_string(task.path().join("children")) else { continue };
        for child in children.split_whitespace().filter_map(|word| word.parse::<u32>().ok()) {
            let Ok(stat) = fs::read_to_string(format!("/proc/{child}/stat")) else { continue };
            if stat_groups(&stat).is_some_and(|(pgrp, _)| pgrp == group) {
                found = Some(child);
            }
        }
    }
    found
}

/// The basename of a path from /proc/<pid>/cmdline
fn word_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// Recognizes AI chats even when /proc/<pid>/comm is an interpreter (`node`, `python3`, `bun`) or symlinked version.
fn program_name(comm: &str, cmdline: &[u8]) -> String {
    let comm = comm.trim();
    if is_chat(comm) {
        return comm.into();
    }
    let words: Vec<&str> = cmdline.split(|byte| *byte == 0).filter_map(|part| std::str::from_utf8(part).ok()).filter(|word| !word.is_empty()).collect();
    if let Some(first) = words.first().map(|word| word_name(word)).filter(|name| is_chat(name)) {
        return first.into();
    }
    if matches!(comm, "node" | "bun" | "deno" | "python" | "python3" | "env" | "MainThread")
        && let Some(script) = words.iter().skip(1).find(|word| !word.starts_with('-')).map(|word| word_name(word)).filter(|name| is_chat(name))
    {
        return script.into();
    }
    comm.into()
}

/// Where the shell is, for a new tab
pub fn folder_of(shell: u32) -> Option<String> {
    fs::read_link(format!("/proc/{shell}/cwd")).ok().map(|folder| folder.to_string_lossy().into_owned())
}

/// AI chats, where Shift+Enter begins a new line. Terminals send the same for both, unless told otherwise.
pub fn is_chat(program: &str) -> bool {
    [
        "claude", "agy", "antigravity", "codex", "grok", "gemini", "opencode", "amp", "cursor-agent", "agent", "copilot",
        "kiro-cli", "vibe", "aider", "goose", "crush", "cline", "cn", "pi", "kimi", "codebuddy", "iflow", "openclaw",
        "letta", "forge", "qodercli", "nanocoder", "jules", "abacusai", "tgpt", "ollama",
    ]
    .iter()
    .any(|chat| program.starts_with(chat))
}

/// What Shift+Enter sends to add a new line without running or sending what was typed.
pub fn shift_enter(shell: u32) -> Option<&'static str> {
    let (pid, program) = in_front(shell)?;
    let cmdline = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    shift_enter_for(&program, &cmdline)
}

fn shift_enter_for(program: &str, cmdline: &[u8]) -> Option<&'static str> {
    if program.starts_with("agy") || program.starts_with("antigravity") {
        // agy enables Kitty keyboard protocol (\x1b[>5u) and binds shift+enter to newline everywhere (prompt, vim, comments).
        Some("\x1b[13;2u")
    } else if is_chat(program) || program == "fish" {
        Some("\x1b\r")
    } else if matches!(program, "bash" | "zsh") {
        // Ctrl+V followed by LF inserts a literal newline in readline / zsh without executing the line.
        Some("\x16\n")
    } else if matches!(program, "python" | "python3" | "ipython") && is_interactive_python(cmdline) {
        Some("\x1b[200~\n\x1b[201~")
    } else {
        None
    }
}

/// Whether python is running an interactive REPL rather than a script file
fn is_interactive_python(cmdline: &[u8]) -> bool {
    let words: Vec<&str> = cmdline.split(|byte| *byte == 0).filter_map(|part| std::str::from_utf8(part).ok()).filter(|word| !word.is_empty()).collect();
    if words.len() <= 1 {
        return true;
    }
    let mut skip_next = false;
    for word in words.iter().skip(1) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if *word == "-i" {
            return true;
        }
        if matches!(*word, "-c" | "-m") {
            return false;
        }
        if matches!(*word, "-W" | "-X") {
            skip_next = true;
            continue;
        }
        if !word.starts_with('-') {
            return false;
        }
    }
    true
}

/// bash names the window "user@computer:folder", and only the folder is worth the room.
pub fn short_title(title: &str) -> String {
    let title = title.trim();
    match title.split_once(':') {
        Some((who, folder)) if who.contains('@') && !who.contains(' ') && !folder.trim().is_empty() => folder.trim().into(),
        _ => title.into(),
    }
}

/// The word around this column, from and to
pub fn word_at(line: &str, column: usize) -> (usize, usize) {
    let letters: Vec<char> = line.trim_end_matches('\n').chars().collect();
    let belongs = |at: &usize| letters.get(*at).is_some_and(|letter| !letter.is_whitespace() && !"\"'`()[]{}<>|,;│".contains(*letter));
    if !belongs(&column) {
        return (column, column + 1);
    }
    let from = (0..=column).rev().take_while(belongs).last().unwrap_or(column);
    (from, (column..letters.len()).take_while(belongs).last().unwrap_or(column) + 1)
}

/// Two places in the order of the text
pub fn in_order(a: (i64, i64), b: (i64, i64)) -> ((i64, i64), (i64, i64)) {
    if b < a { (b, a) } else { (a, b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(words: &str) -> Asked {
        Asked::read(&words.split_whitespace().map(String::from).collect::<Vec<_>>(), "/")
    }

    #[test]
    fn is_started_like_foot() {
        let words = |list: &[&str]| list.iter().map(|word| word.to_string()).collect::<Vec<_>>();
        assert_eq!(asked(""), Asked { folder: "/".into(), ..Asked::default() });
        assert_eq!(asked("-e bash -lc x").program, words(&["bash", "-lc", "x"]));
        assert_eq!(asked("-o main.initial-color-theme=dark htop -d 5").program, words(&["htop", "-d", "5"]));
        assert_eq!(asked("--title=Notes -D /usr -e vim -e").title, "Notes");
        assert_eq!((asked("-D /usr").folder, asked("--working-directory=/usr").folder), ("/usr".into(), "/usr".into()));
        assert_eq!(asked("-e vim -e").program, words(&["vim", "-e"]));
        assert_ne!(asked("-D /does/not/exist").folder, "/does/not/exist");
    }

    #[test]
    fn foot_becomes_ours() {
        for (old, new) in [
            ("foot", "ashlar-terminal"),
            ("/usr/local/bin/ashlar-desktop enter foot", "/usr/local/bin/ashlar-desktop enter ashlar-terminal"),
            ("foot -e bash -lc 'foot; read'", "ashlar-terminal -e bash -lc 'foot; read'"),
            ("/usr/bin/foot", "/usr/bin/foot"),
            ("football", "football"),
            ("steam foot", "steam foot"),
            ("", ""),
        ] {
            assert_eq!(in_ours(old), new);
        }
        assert!(runs_ai("foot -e ashlar-ai run grok") && runs_ai("ashlar-terminal -e ashlar-ai run agy") && !runs_ai("foot -e htop"));
    }

    #[test]
    fn what_was_pinned_moves_and_nothing_else_changes() {
        let tiles = r#"[{"id":"terminal","icon_name":"foot","size":"small","cmd":"/usr/local/bin/ashlar-desktop enter foot"},{"id":"x","icon_name":"foot","cmd":"steam"}]"#;
        let moved = Json::parse(&moved_file(tiles, &CHANGES[0]).unwrap()).unwrap();
        let [terminal, other] = moved.list() else { panic!() };
        assert_eq!((terminal.text("id"), terminal.text("icon_name"), terminal.text("size")), ("terminal", ICON, "small"));
        assert_eq!(terminal.text("cmd"), "/usr/local/bin/ashlar-desktop enter ashlar-terminal");
        assert_eq!((other.text("icon_name"), other.text("cmd")), ("foot", "steam"));
        let bar = r#"{"pinned":[{"id":"foot","icon":"foot","cmd":"foot"}],"show_desktop":false}"#;
        let moved = Json::parse(&moved_file(bar, &CHANGES[0]).unwrap()).unwrap();
        assert!(!moved.flag("show_desktop", true));
        let pin = &moved.get("pinned").unwrap().list()[0];
        assert_eq!((pin.text("id"), pin.text("icon"), pin.text("cmd")), ("ashlar-terminal", ICON, "ashlar-terminal"));
        assert!(moved_file(r#"[{"cmd":"steam"}]"#, &CHANGES[0]).is_none() && moved_file("half a fi", &CHANGES[0]).is_none());

        let tiles = r#"[{"id":"files","icon_name":"org.xfce.thunar","cmd":"/usr/local/bin/ashlar-desktop enter thunar"},{"id":"t","icon_name":"foot","cmd":"foot"}]"#;
        let moved = Json::parse(&moved_file(tiles, &CHANGES[1]).unwrap()).unwrap();
        assert_eq!(moved.list()[0].text("cmd"), "/usr/local/bin/ashlar-desktop enter ashlar-files");
        assert_eq!((moved.list()[0].text("icon_name"), moved.list()[1].text("cmd")), (CHANGES[1].icon, "foot"));
        let both = r#"{"pinned":[{"id":"thunar","cmd":"thunar"},{"id":"ashlar-files","cmd":"ashlar-files"}]}"#;
        assert!(moved_file(both, &CHANGES[1]).is_none());
    }

    #[test]
    fn another_terminal_gets_words_it_knows() {
        let asked = |words: &[&str]| Asked::read(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>(), "/");
        let htop = asked(&["-D", "/usr", "-e", "htop", "-d", "1 2"]);
        assert_eq!(htop.for_another("kitty", None), ["kitty", "-e", "htop", "-d", "1 2"]);
        assert_eq!(htop.for_another("flatpak run org.gnome.Ptyxis", None), ["flatpak", "run", "org.gnome.Ptyxis", "--", "htop", "-d", "1 2"]);
        assert_eq!(htop.for_another("x", Some("--run")), ["x", "--run", "htop", "-d", "1 2"]);
        assert_eq!(htop.for_another("x", Some("")), ["x", "htop", "-d", "1 2"]);
        assert_eq!(asked(&["-D", "/usr"]).for_another("kitty", None), ["kitty"]);
        assert_eq!((asked(&["--dir=/usr"]).folder, asked(&["--dir", "/usr", "top"]).program), ("/usr".into(), vec!["top".to_string()]));
    }

    #[test]
    fn finds_who_is_in_front() {
        assert_eq!(front_of("42 (a) b) S 1 42 42 34816 77 4194304 1 2"), Some(77));
        assert_eq!(stat_groups("42 (a) b) S 1 42 42 34816 77 4194304 1 2"), Some((42, 77)));
        assert_eq!(front_of("nonsense"), None);
        assert!(is_chat("claude") && is_chat("agy") && is_chat("grok") && is_chat("aider") && !is_chat("bash") && !is_chat("vim"));
        assert_eq!(program_name("node", b"node\0/home/u/.npm-global/bin/codex\0"), "codex");
        assert_eq!(program_name("python3", b"python3\0/home/u/.local/bin/aider\0"), "aider");
        assert_eq!(program_name("2.1.358", b"/home/u/.local/bin/claude\0"), "claude");
        assert_eq!(program_name("bash", b"/bin/bash\0"), "bash");
        assert_eq!(shift_enter_for("agy", b"/home/u/.local/bin/agy\0"), Some("\x1b[13;2u"));
        assert_eq!(shift_enter_for("claude", b"claude\0"), Some("\x1b\r"));
        assert_eq!(shift_enter_for("grok", b"grok\0"), Some("\x1b\r"));
        assert_eq!(shift_enter_for("bash", b"bash\0"), Some("\x16\n"));
        assert_eq!(shift_enter_for("zsh", b"zsh\0"), Some("\x16\n"));
        assert_eq!(shift_enter_for("fish", b"fish\0"), Some("\x1b\r"));
        assert_eq!(shift_enter_for("python3", b"python3\0"), Some("\x1b[200~\n\x1b[201~"));
        assert_eq!(shift_enter_for("python3", b"python3\0app.py\0"), None);
        assert_eq!(shift_enter_for("vim", b"vim\0notes.txt\0"), None);
    }

    #[test]
    fn names_are_short() {
        assert_eq!(short_title("me@tablet:~/Documents"), "~/Documents");
        assert_eq!(short_title("me@tablet: ~"), "~");
        assert_eq!((short_title("mail me@x.org: now"), short_title("vim"), short_title("a@b:")), ("mail me@x.org: now".into(), "vim".into(), "a@b:".into()));
    }

    #[test]
    fn a_finger_takes_a_whole_word() {
        let line = "cp \"my-file.txt\" /tmp/x\n";
        assert_eq!(word_at(line, 6), (4, 15));
        assert_eq!(word_at(line, 0), (0, 2));
        assert_eq!(word_at(line, 22), (17, 23));
        assert_eq!((word_at(line, 2), word_at(line, 90)), ((2, 3), (90, 91)));
        assert_eq!(in_order((3, 1), (2, 9)), ((2, 9), (3, 1)));
    }

    /// How much lighter one is than the other, as the eye sees it (WCAG)
    fn contrast(a: &str, b: &str) -> f32 {
        let light = |color: &str| {
            let [r, g, b] = parts(color).map(|part| if part <= 0.03928 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        (light(a) / light(b)).max(light(b) / light(a))
    }

    #[test]
    fn every_color_can_be_read() {
        for (colors, dark) in [(NIGHT, [0, 8]), (DAY, [99, 99])] {
            assert!(contrast(colors.text, colors.ground) > 10.0 && contrast(colors.text, colors.chosen) > 4.5);
            // The first ones are for backgrounds at night.
            for (i, color) in colors.all.iter().enumerate().filter(|(i, _)| !dark.contains(i)) {
                assert!(contrast(color, colors.ground) > 4.5, "{i}: {}", contrast(color, colors.ground));
            }
        }
    }
}
