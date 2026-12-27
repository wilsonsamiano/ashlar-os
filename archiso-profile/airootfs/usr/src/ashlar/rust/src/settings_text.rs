//! Changing one setting in the settings file of another app, and leaving every other letter of it as it is.

use crate::json::{Json, quoted};
use std::ops::Range;

/// Where a value is in the text, or where it would go
enum Place {
    Found(Range<usize>),
    /// Right after the `{` of the last object there is; how many of the keys lead to it; and whether it is empty
    Missing(usize, usize, bool),
}

struct Scanner<'a> {
    text: &'a [u8],
    at: usize,
}

impl Scanner<'_> {
    fn space(&mut self) {
        while self.text.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }

    fn next_is(&mut self, wanted: u8) -> bool {
        self.space();
        let found = self.text.get(self.at) == Some(&wanted);
        self.at += usize::from(found);
        found
    }

    fn string(&mut self) -> Option<Range<usize>> {
        self.space();
        let start = self.at;
        if !self.next_is(b'"') {
            return None;
        }
        loop {
            match self.text.get(self.at)? {
                b'\\' => self.at += 2,
                b'"' => break,
                _ => self.at += 1,
            }
        }
        self.at += 1;
        Some(start..self.at)
    }

    /// Goes over a value. The text is known to be valid JSON.
    fn value(&mut self) -> Option<Range<usize>> {
        self.space();
        let start = self.at;
        let mut depth = 0;
        loop {
            self.space();
            match self.text.get(self.at)? {
                b'"' => {
                    self.string()?;
                }
                b'{' | b'[' => {
                    depth += 1;
                    self.at += 1;
                    continue;
                }
                b'}' | b']' => {
                    depth -= 1;
                    self.at += 1;
                }
                b',' | b':' => {
                    self.at += 1;
                    continue;
                }
                _ => {
                    while self.text.get(self.at).is_some_and(|c| !b",:]} \t\r\n".contains(c)) {
                        self.at += 1;
                    }
                }
            }
            if depth == 0 {
                return Some(start..self.at);
            }
        }
    }
}

fn find(text: &str, keys: &[&str]) -> Option<Place> {
    let mut scan = Scanner { text: text.as_bytes(), at: 0 };
    'level: for (level, key) in keys.iter().enumerate() {
        if !scan.next_is(b'{') {
            return None; // something else is where an object should be
        }
        let start = scan.at;
        if scan.next_is(b'}') {
            return Some(Place::Missing(start, level, true));
        }
        loop {
            let name = scan.string()?;
            if !scan.next_is(b':') {
                return None;
            }
            if Json::parse(text.get(name)?) == Some(Json::Text(key.to_string())) {
                scan.space();
                continue 'level;
            }
            scan.value()?;
            if !scan.next_is(b',') {
                return Some(Place::Missing(start, level, false));
            }
        }
    }
    Some(Place::Found(scan.value()?))
}

/// The text with this value at these keys. None when that is not possible: it is no JSON, or no object is there.
/// `replace` says whether a value that is there already may be changed.
pub fn set(text: &str, keys: &[&str], value: &Json, replace: bool) -> Option<String> {
    let text = if text.trim().is_empty() { "{}\n" } else { text };
    Json::parse(text)?;
    match find(text, keys)? {
        Place::Found(range) => replace.then(|| format!("{}{value}{}", &text[..range.start], &text[range.end..])),
        Place::Missing(at, level, empty) => {
            let (first, deeper) = keys[level..].split_first()?;
            let value = deeper.iter().rev().fold(value.to_string(), |inner, key| format!("{{{}:{inner}}}", quoted(key)));
            // Written the way the file is: one setting on each line, or everything on one line
            let rest = &text[at..];
            let indent = rest.strip_prefix('\n').map(|rest| &rest[..rest.len() - rest.trim_start_matches([' ', '\t']).len()]);
            let lead = indent.filter(|_| !empty).map(|indent| format!("\n{indent}")).unwrap_or_default();
            let comma = if empty { "" } else { "," };
            Some(format!("{}{lead}{}: {value}{comma}{rest}", &text[..at], quoted(first)))
        }
    }
}

/// Adds a text setting at the top of a TOML file. None when it is there already, or the file is not clear enough.
pub fn set_toml(text: &str, key: &str, value: &str) -> Option<String> {
    let name = |line: &str| line.split_once('=').map(|(name, _)| name.trim().trim_matches(['"', '\'']).to_string());
    if text.contains("\"\"\"") || text.contains("'''") {
        return None;
    }
    let mut in_table = false;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        in_table |= line.starts_with('[');
        if in_table {
            break;
        }
        let name = name(line)?;
        if name == key || line.trim_end().ends_with('=') {
            return None;
        }
    }
    Some(format!("{key} = {}\n{text}", quoted(value)))
}

/// Grok's settings with `theme = "auto"`, unless a theme was picked
pub fn grok_follows(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    if text.contains("\"\"\"") || text.contains("'''") {
        return None;
    }
    let Some(start) = lines.iter().position(|line| *line == "[ui]") else {
        // Written another way, such as `ui = {…}`, `[ ui ]` or `[ui.colors]`: it is not touched then.
        let other = lines.iter().any(|line| line.trim_start_matches(['[', ' ', '\t', '"', '\'']).starts_with("ui"));
        return (!other).then(|| format!("{}\n\n[ui]\ntheme = \"auto\"\n", text.trim_end_matches('\n')));
    };
    let mut settings = lines[start + 1..].iter().take_while(|line| !line.starts_with('['));
    if settings.any(|line| line.split_once('=').is_some_and(|(name, _)| name.trim().trim_matches('"') == "theme")) {
        return None;
    }
    let mut out: Vec<&str> = text.lines().collect();
    out.insert(start + 1, "theme = \"auto\"");
    Some(out.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_nothing_else() {
        let add = |text, keys: &[&str]| set(text, keys, &Json::Bool(false), false);
        assert_eq!(add("", &["a"]).unwrap(), "{\"a\": false}\n");
        let saved = r#"{"big":12345678901234567890,"one":1.0,"s":"} \" {","browser":{"x":[1,{"y":2}]}}"#;
        let expected = r#"{"big":12345678901234567890,"one":1.0,"s":"} \" {","browser":{"frame": false,"x":[1,{"y":2}]}}"#;
        assert_eq!(add(saved, &["browser", "frame"]).unwrap(), expected);
        assert_eq!(add(expected, &["browser", "frame"]), None);
        assert_eq!(add("{\n    \"b\": 1\n}\n", &["a"]).unwrap(), "{\n    \"a\": false,\n    \"b\": 1\n}\n");
        assert_eq!(add("{ }", &["a", "b", "c"]).unwrap(), "{\"a\": {\"b\":{\"c\":false}} }");
        assert_eq!((add("not json", &["a"]), add("[1]", &["a"]), add(r#"{"a": 1}"#, &["a", "b"])), (None, None, None));
        // Editors allow notes in these files, which other programs do not understand. They are left alone.
        assert_eq!(add("{\n  // my note\n  \"b\": 1\n}", &["a"]), None);
    }

    #[test]
    fn replaces_when_asked() {
        let done = set(r#"{"a": {"b": ["x", "y"], "c": 1}}"#, &["a", "b"], &"new".into(), true).unwrap();
        assert_eq!(done, r#"{"a": {"b": "new", "c": 1}}"#);
        assert_eq!(set(r#"{"th\u0065me":"dark"}"#, &["theme"], &"light".into(), true).unwrap(), r#"{"th\u0065me":"light"}"#);
    }

    #[test]
    fn adds_to_toml() {
        let set = |text| set_toml(text, "window_frame", "system");
        assert_eq!(set("").unwrap(), "window_frame = \"system\"\n");
        assert_eq!(set("recent = \"a\"\n[more]\nwindow_frame = 1\n").unwrap(), "window_frame = \"system\"\nrecent = \"a\"\n[more]\nwindow_frame = 1\n");
        assert_eq!((set("window_frame = \"own\"\n"), set("not toml =")), (None, None));
        assert_eq!(grok_follows("a = 1\n").unwrap(), "a = 1\n\n[ui]\ntheme = \"auto\"\n");
        assert_eq!(grok_follows("[ui]\nx = 1\n[b]\ntheme = 2\n").unwrap(), "[ui]\ntheme = \"auto\"\nx = 1\n[b]\ntheme = 2\n");
        assert_eq!((grok_follows("[ui]\ntheme = \"dark\"\n"), grok_follows("[ui.colors]\n")), (None, None));
        for other in ["[ ui ]\nx = 1\n", "[[ui]]\n", "['ui']\n", "ui.x = 1\n"] {
            assert_eq!(grok_follows(other), None);
        }
    }
}
