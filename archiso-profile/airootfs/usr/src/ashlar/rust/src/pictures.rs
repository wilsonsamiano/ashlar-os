//! What the picture viewer works out: where a picture is on the screen, and what fingers on it mean. The window is in
//! bin/ashlar-pictures.

use crate::files::{self, Entry, Sort};
use std::path::{Path, PathBuf};

pub type Point = (f64, f64);

/// Fingers that move less than this are a tap.
const TAP: f64 = 12.0;
/// Two taps within this time belong together.
pub const DOUBLE_MS: f64 = 280.0;
/// A finger that stays down for longer is no tap.
const LONG_MS: f64 = 450.0;

// ---- Where the picture is ----------------------------------------------------

/// A picture in the room for it. `zoom` is how many points of the screen a dot of the picture gets, `x` and `y` are its
/// corner at the top left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    pub area: Point,
    pub picture: Point,
    pub zoom: f64,
    pub x: f64,
    pub y: f64,
}

impl View {
    /// All of the picture, in the middle
    pub fn new(area: Point, picture: Point) -> View {
        let mut view = View { area, picture, ..View::default() };
        view.zoom = view.fit();
        view.settle();
        view
    }

    /// The zoom that shows all of it. A small picture is not made larger than it is.
    pub fn fit(&self) -> f64 {
        let whole = (self.area.0 / self.picture.0.max(1.0)).min(self.area.1 / self.picture.1.max(1.0));
        whole.clamp(0.0001, 1.0)
    }

    pub fn most(&self) -> f64 {
        (self.fit() * 5.0).max(4.0)
    }

    pub fn is_fitted(&self) -> bool {
        self.zoom <= self.fit() * 1.005
    }

    pub fn size(&self) -> Point {
        (self.picture.0 * self.zoom, self.picture.1 * self.zoom)
    }

    /// Nothing beside the picture is shown as long as it is larger than its room, and a smaller one is in the middle.
    fn settle(&mut self) {
        let (width, height) = self.size();
        let within = |at: f64, size: f64, room: f64| if size <= room { (room - size) / 2.0 } else { at.clamp(room - size, 0.0) };
        self.x = within(self.x, width, self.area.0);
        self.y = within(self.y, height, self.area.1);
    }

    /// Makes it larger or smaller. What is at this point stays there.
    pub fn zoom_at(&mut self, at: Point, by: f64) {
        let before = self.zoom;
        self.zoom = (before * by).clamp(self.fit(), self.most());
        let by = self.zoom / before;
        self.x = at.0 - (at.0 - self.x) * by;
        self.y = at.1 - (at.1 - self.y) * by;
        self.settle();
    }

    pub fn pull(&mut self, x: f64, y: f64) {
        self.x += x;
        self.y += y;
        self.settle();
    }

    /// Two taps: closer, or back to all of it
    pub fn toggled(&self, at: Point) -> View {
        let mut view = *self;
        if self.is_fitted() {
            // Its real size, but never so little that nothing seems to happen
            view.zoom_at(at, (1.0 / self.zoom).clamp(2.5, 4.0));
        } else {
            view = View::new(self.area, self.picture);
        }
        view
    }

    /// The window has another size. What was in the middle stays there.
    pub fn resized(&self, area: Point) -> View {
        if self.is_fitted() || self.zoom == 0.0 {
            return View::new(area, self.picture);
        }
        let mut view = View { area, ..*self };
        view.x += (area.0 - self.area.0) / 2.0;
        view.y += (area.1 - self.area.1) / 2.0;
        view.zoom = view.zoom.clamp(view.fit(), view.most());
        view.settle();
        view
    }

    /// On the way from one to another, for an animation. `part` is from 0 to 1.
    pub fn between(&self, to: &View, part: f64) -> View {
        let mix = |a: f64, b: f64| a + (b - a) * part;
        View { zoom: mix(self.zoom, to.zoom), x: mix(self.x, to.x), y: mix(self.y, to.y), ..*to }
    }
}

/// Where the corner of a picture goes that is turned by so many quarters to the right, so that it fills this place
pub fn corner(turns: u8, (x, y): Point, (width, height): Point) -> Point {
    match turns % 4 {
        1 => (x + width, y),
        2 => (x + width, y + height),
        3 => (x, y + height),
        _ => (x, y),
    }
}

/// Fast at first, and then slower and slower
pub fn eased(part: f64) -> f64 {
    1.0 - (1.0 - part.clamp(0.0, 1.0)).powi(3)
}

/// Whether a picture that was pulled aside by `slide` and let go with this speed (points in a millisecond) makes room for
/// the next one (1) or the one before (-1).
pub fn lands(slide: f64, speed: f64, width: f64) -> i32 {
    let quick = speed.abs() > 0.45 && speed * slide > 0.0;
    // Pulled back at the end: it stays.
    let back = speed.abs() > 0.45 && speed * slide < 0.0;
    if (quick && slide.abs() > TAP) || (slide.abs() > width * 0.3 && !back) { if slide < 0.0 { 1 } else { -1 } } else { 0 }
}

// ---- Fingers -----------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Nothing,
    /// One finger moved so far.
    Pull(f64, f64),
    /// Two fingers: around which point, how much closer, and how far they moved
    Pinch(Point, f64, Point),
    Tap,
    DoubleTap(Point),
    /// The last finger is gone. How fast it was, in points in a millisecond.
    Released(Point),
}

/// What the fingers on the picture do. The mouse is one, too.
#[derive(Default)]
pub struct Fingers {
    down: Vec<(usize, Point)>,
    /// Where the first one was put, and when
    start: (Point, f64),
    moved: bool,
    several: bool,
    /// The last few places of a single finger
    trail: Vec<(Point, f64)>,
    tapped: Option<(Point, f64)>,
}

fn apart(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

impl Fingers {
    pub fn down(&mut self, finger: usize, at: Point, ms: f64) {
        self.down.retain(|(other, _)| *other != finger);
        if self.down.is_empty() {
            (self.start, self.moved, self.several) = ((at, ms), false, false);
        }
        self.down.push((finger, at));
        self.several |= self.down.len() > 1;
        self.trail = vec![(at, ms)];
    }

    /// The middle of the first two, and how far they are apart
    fn pair(&self) -> Option<(Point, f64)> {
        let [(_, a), (_, b), ..] = self.down[..] else { return None };
        Some((((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0), apart(a, b).max(1.0)))
    }

    pub fn moved(&mut self, finger: usize, at: Point, ms: f64) -> Act {
        let before = self.pair();
        let Some(place) = self.down.iter_mut().find(|(other, _)| *other == finger) else { return Act::Nothing };
        let last = std::mem::replace(&mut place.1, at);
        if let (Some((old, wide)), Some((now, wider))) = (before, self.pair()) {
            self.moved = true;
            return Act::Pinch(now, wider / wide, (now.0 - old.0, now.1 - old.1));
        }
        self.trail.push((at, ms));
        self.trail.retain(|(_, then)| ms - then < 90.0);
        if !self.moved {
            if apart(at, self.start.0) < TAP {
                return Act::Nothing;
            }
            // From here on, so that it does not jump.
            self.moved = true;
            return Act::Nothing;
        }
        Act::Pull(at.0 - last.0, at.1 - last.1)
    }

    pub fn up(&mut self, finger: usize, ms: f64) -> Act {
        let Some(place) = self.down.iter().position(|(other, _)| *other == finger) else { return Act::Nothing };
        let (_, at) = self.down.remove(place);
        if !self.down.is_empty() {
            self.trail.clear();
            return Act::Nothing;
        }
        if self.moved || self.several || ms - self.start.1 > LONG_MS {
            self.tapped = None;
            // One that rested before it was lifted has no speed left.
            let speed = match (self.trail.first(), self.trail.last()) {
                (Some((from, start)), Some((to, end))) if ms - end < 60.0 && end - start > 5.0 => ((to.0 - from.0) / (end - start), (to.1 - from.1) / (end - start)),
                _ => (0.0, 0.0),
            };
            return Act::Released(speed);
        }
        match self.tapped.take() {
            Some((before, then)) if ms - then < DOUBLE_MS + LONG_MS && self.start.1 - then < DOUBLE_MS && apart(before, at) < 40.0 => Act::DoubleTap(at),
            _ => {
                self.tapped = Some((at, ms));
                Act::Tap
            }
        }
    }

    pub fn are_down(&self) -> bool {
        !self.down.is_empty()
    }
}

// ---- The pictures of a folder -------------------------------------------------

/// The pictures next to this one, as people sort them, and which of them it is
pub fn beside(file: &Path) -> (Vec<PathBuf>, usize) {
    let folder = file.parent().unwrap_or(Path::new("/"));
    let mut all: Vec<PathBuf> = files::list(folder, false, Sort::Name).unwrap_or_default().into_iter().filter(Entry::is_picture).map(|entry| entry.path).collect();
    if let Some(at) = all.iter().position(|path| path == file) {
        return (all, at);
    }
    // One with an unusual name, or a hidden one: it was asked for.
    let name = |path: &Path| path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let at = all.iter().position(|path| files::compare_names(&name(path), &name(file)).is_gt()).unwrap_or(all.len());
    all.insert(at, file.to_path_buf());
    (all, at)
}

/// The first picture to show for a folder: the newest
pub fn newest(folder: &Path) -> Option<PathBuf> {
    files::list(folder, false, Sort::Newest).ok()?.into_iter().find(Entry::is_picture).map(|entry| entry.path)
}

/// How large to read a picture whose longer side has `full` dots and is drawn with `shown` dots of the screen. `had` is
/// what there is already. None when that is enough.
pub fn sharper(full: f64, shown: f64, had: f64) -> Option<i32> {
    /// More would take 100 MB and more.
    const MOST: f64 = 4608.0;
    let best = full.min(MOST);
    (shown > had * 1.1 && had < best - 1.0).then_some(best.ceil() as i32)
}

// ---- Cropping ----------------------------------------------------------------

/// A part of an upright picture, with values from 0 to 1
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Default for Crop {
    fn default() -> Self {
        Self::FULL
    }
}

impl Crop {
    pub const FULL: Crop = Crop { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };

    /// The crop box in screen points for the given view
    pub fn on_screen(self, view: View) -> (f64, f64, f64, f64) {
        let (pw, ph) = view.size();
        (view.x + self.x * pw, view.y + self.y * ph, self.w * pw, self.h * ph)
    }

    /// Integer pixel rectangle `(x, y, width, height)` inside an upright picture of `full` size
    pub fn to_pixels(self, full: (i32, i32)) -> (i32, i32, i32, i32) {
        let (fw, fh) = (full.0.max(1), full.1.max(1));
        let x = (self.x * f64::from(fw)).round().clamp(0.0, f64::from(fw - 1)) as i32;
        let y = (self.y * f64::from(fh)).round().clamp(0.0, f64::from(fh - 1)) as i32;
        let w = (self.w * f64::from(fw)).round().clamp(1.0, f64::from(fw - x)) as i32;
        let h = (self.h * f64::from(fh)).round().clamp(1.0, f64::from(fh - y)) as i32;
        (x, y, w, h)
    }

    /// Whether this covers nearly the entire picture
    pub fn is_full(self) -> bool {
        self.x < 0.001 && self.y < 0.001 && self.w > 0.999 && self.h > 0.999
    }

    /// Fits the largest centered crop with pixel width/height ratio `ratio` inside the picture
    pub fn fitted(self, full: Point, ratio: f64) -> Crop {
        let (fw, fh) = (full.0.max(1.0), full.1.max(1.0));
        let norm = ratio * fh / fw;
        let (cx, cy) = (self.x + self.w / 2.0, self.y + self.h / 2.0);
        let (mut w, mut h) = if self.w / self.h > norm { (self.h * norm, self.h) } else { (self.w, self.w / norm) };
        if w > 1.0 {
            w = 1.0;
            h = (1.0 / norm).min(1.0);
        }
        if h > 1.0 {
            h = 1.0;
            w = norm.min(1.0);
        }
        let x = (cx - w / 2.0).clamp(0.0, 1.0 - w);
        let y = (cy - h / 2.0).clamp(0.0, 1.0 - h);
        Crop { x, y, w, h }
    }
}

/// Optional width-to-height ratio lock while cropping
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aspect {
    Free,
    Square,
    R4_3,
    R16_9,
    R3_2,
}

impl Aspect {
    pub const ALL: [Aspect; 5] = [Aspect::Free, Aspect::Square, Aspect::R4_3, Aspect::R16_9, Aspect::R3_2];

    pub fn label(self) -> &'static str {
        match self {
            Aspect::Free => "Free",
            Aspect::Square => "1:1",
            Aspect::R4_3 => "4:3",
            Aspect::R16_9 => "16:9",
            Aspect::R3_2 => "3:2",
        }
    }

    /// Pixel ratio (width / height), or `None` when free
    pub fn ratio(self) -> Option<f64> {
        match self {
            Aspect::Free => None,
            Aspect::Square => Some(1.0),
            Aspect::R4_3 => Some(4.0 / 3.0),
            Aspect::R16_9 => Some(16.0 / 9.0),
            Aspect::R3_2 => Some(3.0 / 2.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Move,
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

/// Which part of the crop box is at screen point `at`
pub fn hit_crop(crop: Crop, view: View, at: Point, touch: bool) -> Option<Handle> {
    let (x, y, w, h) = crop.on_screen(view);
    let (l, t, r, b) = (x, y, x + w, y + h);
    let (mx, my) = (x + w / 2.0, y + h / 2.0);
    let reach = if touch { 28.0 } else { 18.0 };
    let near = |px: f64, py: f64| (at.0 - px).hypot(at.1 - py) <= reach;
    if near(l, t) { return Some(Handle::TopLeft); }
    if near(r, t) { return Some(Handle::TopRight); }
    if near(r, b) { return Some(Handle::BottomRight); }
    if near(l, b) { return Some(Handle::BottomLeft); }
    let edge = if touch { 22.0 } else { 12.0 };
    let in_x = at.0 >= l - edge && at.0 <= r + edge;
    let in_y = at.1 >= t - edge && at.1 <= b + edge;
    if (at.1 - t).abs() <= edge && in_x && (at.0 - mx).abs() <= (w / 2.0).max(edge) { return Some(Handle::Top); }
    if (at.1 - b).abs() <= edge && in_x && (at.0 - mx).abs() <= (w / 2.0).max(edge) { return Some(Handle::Bottom); }
    if (at.0 - l).abs() <= edge && in_y && (at.1 - my).abs() <= (h / 2.0).max(edge) { return Some(Handle::Left); }
    if (at.0 - r).abs() <= edge && in_y && (at.1 - my).abs() <= (h / 2.0).max(edge) { return Some(Handle::Right); }
    if at.0 >= l && at.0 <= r && at.1 >= t && at.1 <= b { return Some(Handle::Move); }
    None
}

/// Applies a normalized drag `(dx, dy)` from `start` on `handle`, keeping inside `[0, 1]` and above `min`
pub fn drag_crop(start: Crop, handle: Handle, dx: f64, dy: f64, full: Point, ratio: Option<f64>) -> Crop {
    let min_w = (16.0 / full.0.max(1.0)).min(1.0);
    let min_h = (16.0 / full.1.max(1.0)).min(1.0);
    let (mut l, mut t, mut r, mut b) = (start.x, start.y, start.x + start.w, start.y + start.h);
    if handle == Handle::Move {
        let nx = (start.x + dx).clamp(0.0, 1.0 - start.w);
        let ny = (start.y + dy).clamp(0.0, 1.0 - start.h);
        return Crop { x: nx, y: ny, w: start.w, h: start.h };
    }
    if matches!(handle, Handle::TopLeft | Handle::Left | Handle::BottomLeft) {
        l = (l + dx).clamp(0.0, r - min_w);
    }
    if matches!(handle, Handle::TopRight | Handle::Right | Handle::BottomRight) {
        r = (r + dx).clamp(l + min_w, 1.0);
    }
    if matches!(handle, Handle::TopLeft | Handle::Top | Handle::TopRight) {
        t = (t + dy).clamp(0.0, b - min_h);
    }
    if matches!(handle, Handle::BottomLeft | Handle::Bottom | Handle::BottomRight) {
        b = (b + dy).clamp(t + min_h, 1.0);
    }
    let Some(pixel_ratio) = ratio else {
        return Crop { x: l, y: t, w: (r - l).max(min_w), h: (b - t).max(min_h) };
    };
    let norm = pixel_ratio * full.1.max(1.0) / full.0.max(1.0);
    let (mut w, mut h) = ((r - l).max(min_w), (b - t).max(min_h));
    match handle {
        Handle::Left | Handle::Right => {
            h = (w / norm).max(min_h);
            let cy = start.y + start.h / 2.0;
            let max_h = 1.0_f64.min((r - l) / norm);
            if h > max_h {
                h = max_h;
                w = h * norm;
            }
            let nt = (cy - h / 2.0).clamp(0.0, 1.0 - h);
            let (nl, nr) = if handle == Handle::Left { ((r - w).clamp(0.0, r - min_w), r) } else { (l, (l + w).clamp(l + min_w, 1.0)) };
            Crop { x: nl, y: nt, w: nr - nl, h }
        }
        Handle::Top | Handle::Bottom => {
            w = (h * norm).max(min_w);
            let cx = start.x + start.w / 2.0;
            let max_w = 1.0_f64.min((b - t) * norm);
            if w > max_w {
                w = max_w;
                h = w / norm;
            }
            let nl = (cx - w / 2.0).clamp(0.0, 1.0 - w);
            let (nt, nb) = if handle == Handle::Top { ((b - h).clamp(0.0, b - min_h), b) } else { (t, (t + h).clamp(t + min_h, 1.0)) };
            Crop { x: nl, y: nt, w, h: nb - nt }
        }
        Handle::TopLeft | Handle::TopRight | Handle::BottomLeft | Handle::BottomRight => {
            let (anchor_x, anchor_y) = match handle {
                Handle::TopLeft => (start.x + start.w, start.y + start.h),
                Handle::TopRight => (start.x, start.y + start.h),
                Handle::BottomLeft => (start.x + start.w, start.y),
                Handle::BottomRight => (start.x, start.y),
                _ => unreachable!(),
            };
            let max_w = if matches!(handle, Handle::TopLeft | Handle::BottomLeft) { anchor_x } else { 1.0 - anchor_x };
            let max_h = if matches!(handle, Handle::TopLeft | Handle::TopRight) { anchor_y } else { 1.0 - anchor_y };
            // Follow whichever axis changed more relative to the ratio
            if w / norm <= h {
                h = w / norm;
            } else {
                w = h * norm;
            }
            if w > max_w {
                w = max_w;
                h = w / norm;
            }
            if h > max_h {
                h = max_h;
                w = h * norm;
            }
            w = w.max(min_w);
            h = h.max(min_h);
            let nx = if matches!(handle, Handle::TopLeft | Handle::BottomLeft) { anchor_x - w } else { anchor_x };
            let ny = if matches!(handle, Handle::TopLeft | Handle::TopRight) { anchor_y - h } else { anchor_y };
            Crop { x: nx.clamp(0.0, 1.0 - w), y: ny.clamp(0.0, 1.0 - h), w, h }
        }
        Handle::Move => unreachable!(),
    }
}

/// Suggested filename when saving a cropped copy beside `original`
pub fn cropped_name(original: &Path) -> String {
    let stem = original.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "picture".into());
    let ext = original.extension().map(|e| e.to_string_lossy().to_lowercase()).filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "tif" | "tiff")).unwrap_or_else(|| "png".into());
    format!("{stem}-cropped.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Point = (1000.0, 600.0);

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.001
    }

    #[test]
    fn crop_handles_and_clamping_work() {
        let view = View::new(AREA, (1000.0, 600.0));
        let crop = Crop { x: 0.2, y: 0.2, w: 0.5, h: 0.5 };
        assert_eq!(hit_crop(crop, view, (200.0, 120.0), false), Some(Handle::TopLeft));
        assert_eq!(hit_crop(crop, view, (700.0, 420.0), false), Some(Handle::BottomRight));
        assert_eq!(hit_crop(crop, view, (450.0, 120.0), false), Some(Handle::Top));
        assert_eq!(hit_crop(crop, view, (450.0, 270.0), false), Some(Handle::Move));
        assert_eq!(hit_crop(crop, view, (50.0, 50.0), false), None);

        let moved = drag_crop(crop, Handle::Move, 0.9, 0.9, (1000.0, 600.0), None);
        assert!(near(moved.x, 0.5) && near(moved.y, 0.5));
        assert!(near(moved.w, 0.5) && near(moved.h, 0.5));

        let sq = Crop::FULL.fitted((1600.0, 800.0), 1.0);
        assert!(near(sq.w, 0.5) && near(sq.h, 1.0) && near(sq.x, 0.25));
        assert_eq!(sq.to_pixels((1600, 800)), (400, 0, 800, 800));

        let locked = drag_crop(sq, Handle::BottomRight, 0.1, 0.1, (1600.0, 800.0), Some(1.0));
        let (_, _, pw, ph) = locked.to_pixels((1600, 800));
        assert!((pw - ph).abs() <= 1, "expected square, got {pw}x{ph}");
        assert_eq!(cropped_name(Path::new("/tmp/photo.jpg")), "photo-cropped.jpg");
        assert_eq!(cropped_name(Path::new("/tmp/icon.webp")), "icon-cropped.png");
    }

    #[test]
    fn a_picture_is_shown_whole_and_in_the_middle() {
        let view = View::new(AREA, (4000.0, 3000.0));
        assert!(near(view.zoom, 0.2) && view.is_fitted());
        assert!(near(view.x, 100.0) && near(view.y, 0.0));
        // A small one stays as it is.
        let small = View::new(AREA, (100.0, 50.0));
        assert_eq!((small.zoom, small.x, small.y), (1.0, 450.0, 275.0));
        // No room yet, or nothing in it
        assert!(View::new((0.0, 0.0), (0.0, 0.0)).zoom > 0.0);
    }

    #[test]
    fn what_is_below_the_fingers_stays_there() {
        let mut view = View::new(AREA, (4000.0, 3000.0));
        let at = (400.0, 250.0);
        let dot = |view: &View| ((at.0 - view.x) / view.zoom, (at.1 - view.y) / view.zoom);
        let before = dot(&view);
        view.zoom_at(at, 3.0);
        let after = dot(&view);
        assert!(near(before.0, after.0) && near(before.1, after.1) && near(view.zoom, 0.6));
        // It ends at the largest and at the whole.
        view.zoom_at(at, 1000.0);
        assert!(near(view.zoom, view.most()));
        view.zoom_at(at, 0.00001);
        assert_eq!(view, View::new(AREA, (4000.0, 3000.0)));
    }

    #[test]
    fn it_cannot_be_pulled_out_of_sight() {
        let mut view = View::new(AREA, (4000.0, 3000.0));
        view.pull(300.0, 300.0);
        assert!(near(view.x, 100.0) && near(view.y, 0.0));
        view.zoom_at((500.0, 300.0), 4.0);
        view.pull(9999.0, -9999.0);
        assert!(near(view.x, 0.0) && near(view.y, 600.0 - 3000.0 * view.zoom));
    }

    #[test]
    fn two_taps_go_closer_and_back() {
        let whole = View::new(AREA, (4000.0, 3000.0));
        let close = whole.toggled((500.0, 300.0));
        assert!(near(close.zoom, 0.8));
        assert_eq!(close.toggled((10.0, 10.0)), whole);
        assert!(near(View::new(AREA, (100.0, 50.0)).toggled((500.0, 300.0)).zoom, 2.5));
    }

    #[test]
    fn another_window_size_keeps_the_middle() {
        let whole = View::new(AREA, (4000.0, 3000.0));
        assert_eq!(whole.resized((600.0, 1000.0)), View::new((600.0, 1000.0), (4000.0, 3000.0)));
        let close = whole.toggled((500.0, 300.0));
        let turned = close.resized((600.0, 1000.0));
        let middle = |view: &View| (view.area.0 / 2.0 - view.x) / view.zoom;
        assert!(near(middle(&close), middle(&turned)) && near(close.zoom, turned.zoom));
    }

    #[test]
    fn a_turned_picture_fills_the_same_place() {
        let (place, size) = ((10.0, 20.0), (300.0, 200.0));
        assert_eq!([0, 1, 2, 3, 4].map(|turns| corner(turns, place, size)), [(10.0, 20.0), (310.0, 20.0), (310.0, 220.0), (10.0, 220.0), (10.0, 20.0)]);
    }

    #[test]
    fn a_swipe_goes_on_or_back() {
        assert_eq!(lands(-400.0, 0.0, 1000.0), 1);
        assert_eq!(lands(400.0, 0.0, 1000.0), -1);
        assert_eq!(lands(-100.0, 0.0, 1000.0), 0);
        assert_eq!(lands(-60.0, -1.0, 1000.0), 1, "a short, quick one counts");
        assert_eq!(lands(-400.0, 1.0, 1000.0), 0, "pulled back at the end");
    }

    #[test]
    fn taps_are_told_from_moves() {
        let mut fingers = Fingers::default();
        fingers.down(7, (100.0, 100.0), 0.0);
        assert_eq!(fingers.moved(7, (104.0, 100.0), 20.0), Act::Nothing);
        assert_eq!(fingers.up(7, 60.0), Act::Tap);
        fingers.down(8, (110.0, 100.0), 200.0);
        assert_eq!(fingers.up(8, 260.0), Act::DoubleTap((110.0, 100.0)));
        // The third begins anew.
        fingers.down(9, (110.0, 100.0), 400.0);
        assert_eq!(fingers.up(9, 460.0), Act::Tap);
        fingers.down(9, (110.0, 100.0), 1500.0);
        assert_eq!(fingers.up(9, 1560.0), Act::Tap, "too late for two");

        fingers.down(1, (100.0, 100.0), 3000.0);
        fingers.moved(1, (120.0, 100.0), 3010.0);
        assert_eq!(fingers.moved(1, (140.0, 101.0), 3020.0), Act::Pull(20.0, 1.0));
        let Act::Released(speed) = fingers.up(1, 3025.0) else { panic!("it was moved") };
        assert!(near(speed.0, 2.0));
        assert!(!fingers.are_down());
    }

    #[test]
    fn two_fingers_pinch() {
        let mut fingers = Fingers::default();
        fingers.down(1, (400.0, 300.0), 0.0);
        fingers.down(2, (600.0, 300.0), 10.0);
        assert_eq!(fingers.moved(2, (800.0, 300.0), 20.0), Act::Pinch((600.0, 300.0), 2.0, (100.0, 0.0)));
        assert_eq!(fingers.up(1, 30.0), Act::Nothing);
        // The one that is left moves the picture on, without a jump.
        assert_eq!(fingers.moved(2, (810.0, 300.0), 40.0), Act::Pull(10.0, 0.0));
        assert!(matches!(fingers.up(2, 200.0), Act::Released((0.0, 0.0))), "no tap after two fingers");
    }

    #[test]
    fn the_folder_is_in_order() {
        let folder = std::env::temp_dir().join(format!("ashlar-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["10.jpg", "2.PNG", "notes.txt", "1.webp", "odd.bin"] {
            std::fs::write(folder.join(name), "x").unwrap();
        }
        let names = |all: Vec<PathBuf>| all.iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        let (all, at) = beside(&folder.join("10.jpg"));
        assert_eq!((names(all), at), (vec!["1.webp".into(), "2.PNG".into(), "10.jpg".into()], 2));
        let (all, at) = beside(&folder.join("odd.bin"));
        assert_eq!((all.len(), at), (4, 3));
        assert!(newest(&folder).is_some());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn more_is_read_only_when_it_can_be_seen() {
        assert_eq!(sharper(4000.0, 1500.0, 1920.0), None);
        assert_eq!(sharper(4000.0, 3000.0, 1920.0), Some(4000));
        assert_eq!(sharper(12000.0, 9000.0, 1920.0), Some(4608));
        assert_eq!(sharper(1200.0, 5000.0, 1200.0), None);
        assert_eq!(sharper(12000.0, 9000.0, 4608.0), None);
    }
}
