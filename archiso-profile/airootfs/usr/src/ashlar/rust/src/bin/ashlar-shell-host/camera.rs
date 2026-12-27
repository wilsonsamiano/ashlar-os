//! Takes pictures of windows, through the ashlar-glass-anim plugin of the compositor

use crate::gtk::{self, Object};
use ashlar_native::json::{Json, object};
use ashlar_native::runtime_dir;
use ashlar_native::wayfire::{self, Wayfire, Window};
use std::path::PathBuf;

pub struct Camera {
    wayfire: Wayfire,
    file: PathBuf,
    width: f64,
    height: f64,
}

impl Camera {
    /// The pictures are no bigger than this. The name is that of the screen that shows them.
    pub fn new(name: &str, width: f64, height: f64) -> Camera {
        let file = runtime_dir().join(format!("ashlar-window-picture-{}-{name}", std::process::id()));
        Camera { wayfire: Wayfire::default(), file, width: width.floor(), height: height.floor() }
    }

    /// The numbers that `picture` needs for these windows
    pub fn views(&mut self, windows: &[Window]) -> Vec<Option<u64>> {
        let views = self.wayfire.call("window-rules/list-views", object([])).unwrap_or(Json::Null);
        wayfire::match_views(windows, &views)
    }

    /// How the window looks right now, also when it is minimized
    pub fn picture(&mut self, view: u64) -> Option<Object> {
        self.small_picture(view, 1.0)
    }

    /// The same in a part of the size, which is quicker
    pub fn small_picture(&mut self, view: u64, part: f64) -> Option<Object> {
        let request = object([
            ("id", (view as f64).into()),
            ("path", self.file.to_string_lossy().as_ref().into()),
            ("width", (self.width * part).floor().into()),
            ("height", (self.height * part).floor().into()),
        ]);
        let answer = self.wayfire.call("ashlar/window-picture", request)?;
        let pixels = std::fs::read(&self.file).ok()?;
        gtk::texture_from_pixels(answer.number("width")? as usize, answer.number("height")? as usize, &pixels)
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}
