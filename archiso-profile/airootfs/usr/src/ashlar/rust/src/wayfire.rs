//! Talks to the compositor over its socket ($WAYFIRE_SOCKET).

use crate::json::{Json, object};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// The shell must never hang on the compositor.
const LIMIT: Duration = Duration::from_millis(400);

#[derive(Default)]
pub struct Wayfire(Option<UnixStream>);

/// One message: its size in 4 bytes, and then the text
pub fn message(method: &str, data: Json) -> Vec<u8> {
    let text = object([("method", method.into()), ("data", data)]).to_string();
    [&(text.len() as u32).to_le_bytes(), text.as_bytes()].concat()
}

pub fn connect() -> Result<UnixStream> {
    let path = std::env::var_os("WAYFIRE_SOCKET").ok_or(ErrorKind::NotFound)?;
    UnixStream::connect(path)
}

impl Wayfire {
    /// The answer to one call. None when it failed.
    pub fn call(&mut self, method: &str, data: Json) -> Option<Json> {
        let answer = self.ask(&message(method, data));
        if answer.is_err() {
            self.0 = None; // A late answer must not be taken for the next one.
        }
        answer.ok().filter(|answer| answer.get("error").is_none())
    }

    fn ask(&mut self, message: &[u8]) -> Result<Json> {
        let socket = match &mut self.0 {
            Some(socket) => socket,
            none => {
                let socket = connect()?;
                socket.set_read_timeout(Some(LIMIT))?;
                socket.set_write_timeout(Some(LIMIT))?;
                none.insert(socket)
            }
        };
        socket.write_all(message)?;
        let mut size = [0; 4];
        socket.read_exact(&mut size)?;
        let mut text = Vec::new();
        let size = u64::from(u32::from_le_bytes(size));
        socket.take(size).read_to_end(&mut text)?;
        Json::parse(&String::from_utf8_lossy(&text)).ok_or(Error::from(ErrorKind::InvalidData))
    }
}

/// A window, as `ashlar-toplevel list` tells it
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: u64,
    pub app_id: String,
    pub title: String,
    pub activated: bool,
    pub minimized: bool,
}

pub fn windows() -> Vec<Window> {
    let output = std::process::Command::new("/usr/local/bin/ashlar-toplevel").arg("list").output();
    let text = output.map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default();
    let list = Json::parse(&text).unwrap_or(Json::Null);
    let window = |window: &Json| {
        Some(Window {
            id: window.number("id")? as u64,
            app_id: window.text("app_id").to_string(),
            title: window.text("title").to_string(),
            activated: window.flag("activated", false),
            minimized: window.flag("minimized", false),
        })
    };
    list.list().iter().filter_map(window).collect()
}

/// The compositor's own number for each of these windows. The two lists number windows differently, so
/// they are paired by app and title. Windows that share both are paired in the order they were opened,
/// which both lists follow.
pub fn match_views(windows: &[Window], views: &Json) -> Vec<Option<u64>> {
    let mut pool: Vec<(u64, &str, &str)> = views
        .list()
        .iter()
        .filter(|view| view.text("role") == "toplevel" && view.flag("mapped", true))
        .filter_map(|view| Some((view.number("id")? as u64, view.text("app-id"), view.text("title"))))
        .collect();
    pool.sort();
    let mut take = |window: &Window| {
        let at = pool.iter().position(|(_, app, title)| *app == window.app_id && *title == window.title)?;
        Some(pool.remove(at).0)
    };
    windows.iter().map(&mut take).collect()
}

/// Whether a window that a finger has let go stays there. `y` is the height, from 0 to 1. One that was carried closes only
/// on the taskbar; one that hangs from the top edge (Tile Mode) always closes or snaps.
pub fn stays_where_dropped(carried: bool, action: &str, y: f64) -> bool {
    carried && (action != "close" || y < 0.92)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_carried_window_closes_only_on_the_taskbar() {
        let stays = stays_where_dropped;
        assert_eq!([stays(true, "close", 0.5), stays(true, "close", 0.95), stays(true, "left", 0.5), stays(false, "close", 0.5)], [true, false, true, false]);
    }

    #[test]
    fn pairs_windows_by_app_title_and_age() {
        let views = Json::parse(
            r#"[{"id":9,"role":"toplevel","app-id":"foot","title":"a"},{"id":4,"role":"toplevel","app-id":"foot","title":"a"},
                {"id":2,"role":"desktop-environment","app-id":"foot","title":"a"},
                {"id":5,"role":"toplevel","mapped":false,"app-id":"x","title":"y"}]"#,
        );
        let window = |id, app: &str, title: &str| Window { id, app_id: app.into(), title: title.into(), activated: false, minimized: false };
        let windows = [window(1, "foot", "a"), window(2, "x", "y"), window(3, "foot", "a"), window(4, "foot", "a")];
        assert_eq!(match_views(&windows, &views.unwrap()), [Some(4), None, Some(9), None]);
    }

    #[test]
    fn a_message_starts_with_its_size() {
        let message = message("a/b", object([("x", 0.5.into())]));
        assert_eq!(&message[4..], br#"{"method":"a/b","data":{"x":0.5}}"#);
        assert_eq!(message[..4], (message.len() as u32 - 4).to_le_bytes());
    }
}
