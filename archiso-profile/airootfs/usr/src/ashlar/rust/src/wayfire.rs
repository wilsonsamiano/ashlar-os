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
    if let Some(path) = std::env::var_os("WAYFIRE_SOCKET").filter(|p| !p.is_empty()) {
        return UnixStream::connect(path);
    }
    let path = std::fs::read_dir(crate::runtime_dir())?
        .flatten()
        .map(|entry| entry.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("wayfire-") && n.ends_with(".socket"))
        })
        .ok_or(ErrorKind::NotFound)?;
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

/// The open windows with the compositor's own numbers, oldest first. A window keeps this number for as long as it is there.
/// Those of `ashlar-toplevel` are only good until the next window closes: then the ones after it move up.
/// None when the compositor did not answer.
pub fn open_windows(wayfire: &mut Wayfire) -> Option<Vec<Window>> {
    Some(windows_among(&wayfire.call("window-rules/list-views", object([]))?))
}

fn windows_among(views: &Json) -> Vec<Window> {
    let window = |view: &Json| {
        Some(Window {
            id: view.number("id")? as u64,
            app_id: view.text("app-id").to_string(),
            title: view.text("title").to_string(),
            activated: view.flag("activated", false),
            minimized: view.flag("minimized", false),
        })
    };
    // One that is not mapped is gone, or was never seen. A minimized one still is.
    let open = views.list().iter().filter(|view| view.text("role") == "toplevel" && view.flag("mapped", true));
    let mut windows: Vec<Window> = open.filter_map(window).collect();
    windows.sort_by_key(|window| window.id);
    windows
}

/// Whether a window that a finger has let go stays there. `y` is the height, from 0 to 1. One that was carried closes only
/// on the taskbar; one that hangs from the top edge (Tile Mode) always closes or snaps.
pub fn stays_where_dropped(carried: bool, action: &str, y: f64) -> bool {
    carried && (action != "close" || y < 0.92)
}

/// Normalized `(left, top, right, bottom)` screen coordinates of a mapped KeyboardPOP surface.
pub fn keyboard_rect(views: &Json, outputs: &Json) -> Option<(f64, f64, f64, f64)> {
    view_rect(views, outputs, "keyboardpop")
}

/// The same for the mapped surface with any name
pub fn view_rect(views: &Json, outputs: &Json, app_id: &str) -> Option<(f64, f64, f64, f64)> {
    let kb = views
        .list()
        .iter()
        .find(|view| view.text("app-id") == app_id && view.flag("mapped", true))?;
    let geo = kb.get("geometry")?;
    let (gx, gy, gw, gh) = (geo.number("x")?, geo.number("y")?, geo.number("width")?, geo.number("height")?);
    if gw <= 0.0 || gh <= 0.0 {
        return None;
    }
    let out_id = kb.number("output-id");
    let output = outputs
        .list()
        .iter()
        .find(|o| out_id.is_some() && o.number("id") == out_id)
        .or_else(|| outputs.list().first())?;
    let ogeo = output.get("geometry")?;
    let (ox, oy, ow, oh) = (ogeo.number("x")?, ogeo.number("y")?, ogeo.number("width")?, ogeo.number("height")?);
    if ow <= 0.0 || oh <= 0.0 {
        return None;
    }
    Some(((gx - ox) / ow, (gy - oy) / oh, (gx - ox + gw) / ow, (gy - oy + gh) / oh))
}

/// Whether normalized point `(x, y)` lies inside `rect` expanded by `pad`.
pub fn rect_contains(rect: (f64, f64, f64, f64), point: (f64, f64), pad: f64) -> bool {
    point.0 >= rect.0 - pad && point.0 <= rect.2 + pad && point.1 >= rect.1 - pad && point.1 <= rect.3 + pad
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
    fn finds_normalized_keyboardpop_rect() {
        let portrait_views = Json::parse(r#"[{"app-id":"keyboardpop","mapped":true,"output-id":1,"geometry":{"x":0,"y":992,"width":853,"height":288}}]"#).unwrap();
        let portrait_outs = Json::parse(r#"[{"id":1,"geometry":{"x":0,"y":0,"width":853,"height":1280}}]"#).unwrap();
        let pr = keyboard_rect(&portrait_views, &portrait_outs).unwrap();
        assert!((pr.0 - 0.0).abs() < 1e-6 && (pr.1 - 992.0 / 1280.0).abs() < 1e-6 && (pr.2 - 1.0).abs() < 1e-6 && (pr.3 - 1.0).abs() < 1e-6);
        assert!(rect_contains(pr, (0.5, 0.77), 0.015));
        assert!(!rect_contains(pr, (0.5, 0.50), 0.015));

        let landscape_views = Json::parse(r#"[{"app-id":"keyboardpop","mapped":true,"output-id":2,"geometry":{"x":0,"y":609,"width":1280,"height":244}}]"#).unwrap();
        let landscape_outs = Json::parse(r#"[{"id":2,"geometry":{"x":0,"y":0,"width":1280,"height":853}}]"#).unwrap();
        let lr = keyboard_rect(&landscape_views, &landscape_outs).unwrap();
        assert!((lr.1 - 609.0 / 853.0).abs() < 1e-6 && (lr.3 - 1.0).abs() < 1e-6);

        let floating_views = Json::parse(r#"[{"app-id":"keyboardpop","mapped":true,"output-id":1,"geometry":{"x":200,"y":400,"width":400,"height":200}}]"#).unwrap();
        let fr = keyboard_rect(&floating_views, &portrait_outs).unwrap();
        assert!(rect_contains(fr, (0.5, 0.4), 0.0) && !rect_contains(fr, (0.05, 0.4), 0.0));

        let hidden_views = Json::parse(r#"[{"app-id":"keyboardpop","mapped":false,"output-id":1,"geometry":{"x":0,"y":992,"width":853,"height":288}}]"#).unwrap();
        assert_eq!(keyboard_rect(&hidden_views, &portrait_outs), None);
        assert_eq!(keyboard_rect(&Json::List(vec![]), &portrait_outs), None);
    }

    #[test]
    fn open_windows_are_those_that_can_be_seen_or_are_minimized() {
        let views = Json::parse(
            r#"[{"id":9,"role":"toplevel","app-id":"foot","title":"a","mapped":true,"activated":true},
                {"id":4,"role":"toplevel","app-id":"foot","title":"a","mapped":true,"minimized":true},
                {"id":2,"role":"desktop-environment","app-id":"ashlar-cascade","title":"a","mapped":true},
                {"id":5,"role":"toplevel","mapped":false,"app-id":"steam","title":"y"}]"#,
        );
        let windows = windows_among(&views.unwrap());
        assert_eq!(windows.iter().map(|window| (window.id, window.activated, window.minimized)).collect::<Vec<_>>(), [(4, false, true), (9, true, false)]);
    }

    #[test]
    fn a_message_starts_with_its_size() {
        let message = message("a/b", object([("x", 0.5.into())]));
        assert_eq!(&message[4..], br#"{"method":"a/b","data":{"x":0.5}}"#);
        assert_eq!(message[..4], (message.len() as u32 - 4).to_le_bytes());
    }
}
