//! Finds the terminal, file manager or browser to open when the one AshlarOS came with was removed

use crate::apps::launcher_folders;
use crate::output;
use std::fs;
use std::path::PathBuf;

/// These start a program the same way as foot does: `-e program`
pub const TERMINALS: [&str; 7] = ["ghostty", "kitty", "alacritty", "wezterm", "konsole", "ptyxis", "xterm"];

pub struct Kind {
    pub title: &'static str,
    /// What such an app opens
    opens: &'static str,
    /// Its category. Others open the same: the disk usage analyzer opens folders, too, and ChatGPT opens addresses.
    category: &'static str,
    /// AshlarOS's own, which leads here
    own: &'static str,
}

pub const FILES: Kind = Kind { title: "file manager", opens: "inode/directory", category: "FileManager", own: "thunar.desktop" };
pub const BROWSER: Kind =
    Kind { title: "web browser", opens: "x-scheme-handler/https", category: "WebBrowser", own: "ashlar-brave.desktop" };

/// The launchers in what `gio mime` prints: the chosen app first, each only once
fn launchers(printed: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for name in printed.lines().filter_map(|line| line.split_whitespace().last()) {
        if name.ends_with(".desktop") && !found.contains(&name) {
            found.push(name);
        }
    }
    found
}

fn fits(launcher: &str, category: &str) -> bool {
    let entry = launcher.lines().map(str::trim).skip_while(|line| *line != "[Desktop Entry]").skip(1);
    let entry: Vec<_> = entry.take_while(|line| !line.starts_with('[')).filter_map(|line| line.split_once('=')).collect();
    let get = |key: &str| entry.iter().find(|(name, _)| name.trim() == key).map_or("", |(_, value)| value.trim());
    let hidden = ["NoDisplay", "Hidden"].iter().any(|key| get(key).eq_ignore_ascii_case("true"));
    !hidden && get("Categories").split(';').any(|one| one == category)
}

impl Kind {
    /// The launcher of the installed app of this kind, the one the user chose if there are several
    pub fn find(&self) -> Option<PathBuf> {
        let (_, printed) = output(10, &["env", "LC_ALL=C.UTF-8", "gio", "mime", self.opens]);
        launchers(&printed).into_iter().filter(|name| *name != self.own).find_map(|name| {
            // The user's own launcher replaces the system's with the same name.
            let file = launcher_folders().into_iter().rev().map(|folder| folder.join(name)).find(|file| file.exists())?;
            let text = fs::read(&file).ok()?;
            fits(&String::from_utf8_lossy(&text), self.category).then_some(file)
        })
    }
}

/// The files, folders and addresses among the words for Thunar or Brave. Other apps know none of their options.
pub fn places(words: &[String]) -> Vec<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let place = |word: &String| {
        let place = word.strip_prefix("--app=").or((!word.starts_with("--")).then_some(word))?;
        let inside = place.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with('/'));
        Some(inside.map_or(place.to_string(), |rest| format!("{home}{rest}")))
    };
    words.iter().filter_map(place).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_launchers_in_the_right_order() {
        let printed = "Default application for “x”: b.desktop\nRegistered applications:\n\ta.desktop\n\tb.desktop\nRecommended applications:\n\ta.desktop\n";
        assert_eq!(launchers(printed), ["b.desktop", "a.desktop"]);
        assert!(launchers("No default applications for “x”\nNo registered applications\n").is_empty());
    }

    #[test]
    fn only_apps_of_the_kind_fit() {
        let app = |more: &str| format!("# x\n[Desktop Entry]\nName=x\n{more}\n[Desktop Action a]\nCategories=WebBrowser;\nNoDisplay=true\n");
        assert!(fits(&app("Categories=Network;WebBrowser;"), "WebBrowser"));
        assert!(!fits(&app("Categories=Utility;"), "WebBrowser"));
        assert!(!fits(&app("Categories=WebBrowser\nNoDisplay=true"), "WebBrowser"));
        assert!(!fits(&app(""), "WebBrowser"));
    }

    #[test]
    fn options_are_left_out() {
        let words = ["--app=https://a.b/?c=d", "--incognito", "~/Pictures", "~x", "/a b"].map(String::from);
        let home = std::env::var("HOME").unwrap_or_default();
        assert_eq!(places(&words), ["https://a.b/?c=d", &format!("{home}/Pictures"), "~x", "/a b"]);
    }
}
