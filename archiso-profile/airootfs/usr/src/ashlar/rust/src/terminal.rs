//! What Ashlar Terminal knows by itself: what it is asked for, its colors, and what runs in it. The window is in
//! bin/ashlar-terminal, and VTE in gtk's terminal.rs.

use std::fs;

/// What a word has to look like to be opened by a tap
pub const ADDRESS: &str = r#"(?:https?|ftp|file)://[^\s<>"'`{}|\\^]*[^\s<>"'`{}|\\^.,;:!?()\[\]]"#;
/// Solid enough to read on, and clear enough to see that it is glass
pub const SOLID: std::ops::RangeInclusive<f64> = 50.0..=100.0;
pub const USUAL_SOLID: f64 = 86.0;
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
                "-D" | "--working-directory" => asked.folder = value.or_else(|| words.next().cloned()).unwrap_or_default(),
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
            asked.folder = crate::home("").to_string_lossy().into_owned();
        }
        asked
    }
}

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
    text: "#1a1f26",
    ground: "#fbfcfe",
    chosen: "#b9d9f5",
    all: [
        "#1f2328", "#b3261e", "#1a7030", "#805500", "#0b57a8", "#8a2b9c", "#0e6a78", "#57606a",
        "#66707c", "#c62b22", "#1f7a37", "#8a5c00", "#1668c7", "#9c3bb0", "#117385", "#3a424d",
    ],
};

/// "#rrggbb" as red, green and blue from 0 to 1
pub fn parts(color: &str) -> [f32; 3] {
    crate::theme::bytes(color).map(|part| f32::from(part) / 255.0)
}

/// The number and name of the program that has the keyboard in the terminal of this shell
pub fn in_front(shell: u32) -> Option<(u32, String)> {
    let front = front_of(&fs::read_to_string(format!("/proc/{shell}/stat")).ok()?)?;
    Some((front, fs::read_to_string(format!("/proc/{front}/comm")).ok()?.trim().into()))
}

fn front_of(stat: &str) -> Option<u32> {
    // After the name: state, parent, group, session, terminal, and the group in front
    stat.rsplit_once(')')?.1.split_whitespace().nth(5)?.parse().ok()
}

/// Where the shell is, for a new tab
pub fn folder_of(shell: u32) -> Option<String> {
    fs::read_link(format!("/proc/{shell}/cwd")).ok().map(|folder| folder.to_string_lossy().into_owned())
}

/// AI chats, where Shift+Enter begins a new line. Terminals send the same for both, unless told otherwise.
pub fn is_chat(program: &str) -> bool {
    ["claude", "agy", "codex", "grok", "gemini", "opencode", "amp", "antigravity"].iter().any(|chat| program.starts_with(chat))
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
    fn finds_who_is_in_front() {
        assert_eq!(front_of("42 (a) b) S 1 42 42 34816 77 4194304 1 2"), Some(77));
        assert_eq!(front_of("nonsense"), None);
        assert!(is_chat("claude") && is_chat("agy") && !is_chat("bash") && !is_chat("vim"));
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
