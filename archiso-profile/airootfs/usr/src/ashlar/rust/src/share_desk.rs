//! What `share.rs` does with the desktop: covering the screens to get every key and movement, waiting at an edge, and
//! typing. The numbers are those of the requests and events in the Wayland protocols.

use crate::share::{Edge, Push, Said, Swipe};
use crate::wayland::{Connection, DISPLAY, REGISTRY, numbers, reader, text};
use crate::{PollFd, now_s, runtime_dir, wait_for};
use std::fs::{self, File};
use std::io::Write;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{FileExt, OpenOptionsExt};

/// What the desktop told
pub enum Heard {
    /// Something for the other computer
    Input(Said),
    /// Whether the keys come here
    Focus(bool),
    /// Somebody touched the screen.
    Finger,
    /// The pointer went over the edge, this far down in parts of the screen.
    Edge(f64),
    /// A screen came or went.
    Screens,
    /// The desktop took a surface away.
    Closed,
}

struct Surface {
    surface: u32,
    layer: u32,
    viewport: u32,
    height: f64,
    /// It has its color.
    shown: bool,
}

/// What of a scroll belongs together
#[derive(Default)]
struct Scroll {
    from_wheel: bool,
    ways: [f64; 2],
    notches: [i32; 2],
    stopped: bool,
}

pub struct Desk {
    desktop: Connection,
    globals: Vec<(u32, String, u32)>,
    outputs: Vec<u32>,
    surfaces: Vec<Surface>,
    /// How dark the surfaces are
    shade: u32,
    seat: u32,
    pointer: Option<u32>,
    keyboard: Option<u32>,
    touch: Option<u32>,
    relative: Option<u32>,
    swipe: Option<u32>,
    compositor: u32,
    layers: u32,
    viewporter: u32,
    pixels: u32,
    relatives: u32,
    /// Only while the screens are covered
    constraints: Option<u32>,
    gestures: Option<u32>,
    locked: Option<u32>,
    edge: Option<Edge>,
    push: Push,
    /// How high up the pointer is, in parts of the edge
    height: f64,
    scroll: Scroll,
    swiped: Option<(f64, f64)>,
}

/// How dark covered screens are at first, of 255
pub const DARK: u32 = 0x70;
const LEFT_SIDE: u32 = 4;
const RIGHT_SIDE: u32 = 8;
const ABOVE_AND_BELOW: u32 = 1 | 2;
/// The corners stay free: people throw the pointer into them.
const CORNER: u32 = 48;
/// So far three fingers have to go to change windows, in points of the pointer
const SWIPE: f64 = 70.0;

/// A number with 8 bits behind the point
fn fixed(number: u32) -> f64 {
    f64::from(number as i32) / 256.0
}

impl Desk {
    pub fn open() -> Option<Desk> {
        let mut desktop = Connection::open()?;
        desktop.keep_files();
        let listed = desktop.new_id();
        desktop.send(DISPLAY, 0, &numbers(&[listed]));
        let mut globals = Vec::new();
        'all: loop {
            if !wait_for(&mut [PollFd::readable(desktop.as_raw_fd())], 2000) {
                return None;
            }
            for (object, event, content) in desktop.receive()? {
                if object == listed {
                    break 'all;
                }
                if object == REGISTRY && event == 0 {
                    let mut content = reader(&content);
                    globals.push((content.number()?, content.text()?, content.number()?));
                }
            }
        }
        let mut bind = |interface: &str, most: u32| {
            let (name, _, version) = globals.iter().find(|(_, other, _)| other == interface)?;
            Some(desktop.bind(*name, interface, most.min(*version)))
        };
        let (compositor, layers) = (bind("wl_compositor", 4)?, bind("zwlr_layer_shell_v1", 1)?);
        let (viewporter, pixels) = (bind("wp_viewporter", 1)?, bind("wp_single_pixel_buffer_manager_v1", 1)?);
        // Its capabilities come once the caller listens.
        let (relatives, seat) = (bind("zwp_relative_pointer_manager_v1", 1)?, bind("wl_seat", 5)?);
        let screens: Vec<u32> = globals.iter().filter(|(_, interface, _)| interface == "wl_output").map(|(name, ..)| *name).collect();
        let outputs = screens.into_iter().map(|name| desktop.bind(name, "wl_output", 1)).collect();
        Some(Desk {
            desktop,
            globals,
            outputs,
            surfaces: Vec::new(),
            shade: 0,
            seat,
            pointer: None,
            keyboard: None,
            touch: None,
            relative: None,
            swipe: None,
            compositor,
            layers,
            viewporter,
            pixels,
            relatives,
            constraints: None,
            gestures: None,
            locked: None,
            edge: None,
            push: Push::default(),
            height: 0.5,
            scroll: Scroll::default(),
            swiped: None,
        })
    }

    pub fn as_raw_fd(&self) -> RawFd {
        self.desktop.as_raw_fd()
    }

    fn bind(&mut self, interface: &str) -> Option<u32> {
        let name = self.globals.iter().find(|(_, other, _)| other == interface)?.0;
        Some(self.desktop.bind(name, interface, 1))
    }

    /// A surface above everything but the lock screen. Returns its number.
    fn surface(&mut self, output: u32, anchor: u32, width: u32, margin: u32, keys: bool) -> u32 {
        let desktop = &mut self.desktop;
        let (surface, layer, viewport) = (desktop.new_id(), desktop.new_id(), desktop.new_id());
        desktop.send(self.compositor, 0, &numbers(&[surface]));
        desktop.send(self.layers, 0, &[numbers(&[layer, surface, output, 3]), text("ashlar-share")].concat());
        desktop.send(self.viewporter, 1, &numbers(&[viewport, surface]));
        desktop.send(layer, 0, &numbers(&[width, 0]));
        desktop.send(layer, 1, &numbers(&[anchor]));
        desktop.send(layer, 2, &numbers(&[-1_i32 as u32])); // also over the taskbar
        desktop.send(layer, 3, &numbers(&[margin, 0, margin, 0]));
        desktop.send(layer, 4, &numbers(&[u32::from(keys)]));
        desktop.send(surface, 6, &[]); // commit
        self.surfaces.push(Surface { surface, layer, viewport, height: 1.0, shown: false });
        surface
    }

    /// Covers every screen, a little darker at first (`darken`). From now on all keys and movements come here, shortcuts as well.
    pub fn cover_screens(&mut self) -> Option<()> {
        // Without this plugin of the desktop, shortcuts work here and not there.
        let inhibitor = self.bind("zwp_keyboard_shortcuts_inhibit_manager_v1");
        self.constraints = Some(self.bind("zwp_pointer_constraints_v1")?);
        self.gestures = self.bind("zwp_pointer_gestures_v1");
        self.shade = DARK << 24;
        for output in self.outputs.clone() {
            let surface = self.surface(output, ABOVE_AND_BELOW | LEFT_SIDE | RIGHT_SIDE, 0, 0, true);
            if let Some(inhibitor) = inhibitor {
                let id = self.desktop.new_id();
                self.desktop.send(inhibitor, 1, &numbers(&[id, surface, self.seat]));
            }
        }
        Some(())
    }

    /// How dark the covered screens are, from 0 to `DARK`. Clear ones still get every key and movement.
    pub fn darken(&mut self, dark: u32) {
        if self.shade == dark << 24 {
            return;
        }
        self.shade = dark << 24;
        for at in 0..self.surfaces.len() {
            if self.surfaces[at].shown {
                self.paint(at);
                self.desktop.send(self.surfaces[at].surface, 6, &[]); // commit
            }
        }
    }

    /// Gives a surface its color, which is seen with the next commit.
    /// The buffer stays until this ends: without it before the commit, the surface would not be there at all.
    fn paint(&mut self, at: usize) {
        let (surface, buffer) = (self.surfaces[at].surface, self.desktop.new_id());
        self.desktop.send(self.pixels, 1, &numbers(&[buffer, 0, 0, 0, self.shade]));
        self.desktop.send(surface, 1, &numbers(&[buffer, 0, 0])); // attach
        self.desktop.send(surface, 2, &numbers(&[0, 0, i32::MAX as u32, i32::MAX as u32])); // damage
    }

    /// Puts a strip that nobody sees along this edge. It is on every screen: between two of them the pointer goes on,
    /// so that it cannot push there.
    pub fn watch_edge(&mut self, edge: Edge) -> Option<()> {
        self.edge = Some(edge);
        let side = if edge == Edge::Left { LEFT_SIDE } else { RIGHT_SIDE };
        for output in self.outputs.clone() {
            self.surface(output, ABOVE_AND_BELOW | side, 1, CORNER, false);
        }
        Some(())
    }

    /// Everything that has happened. None when the desktop has ended.
    pub fn hear(&mut self) -> Option<Vec<Heard>> {
        let mut all = Vec::new();
        for (object, event, content) in self.desktop.receive()? {
            // A message that is shorter than it should be is nothing.
            let _ = self.handle(object, event, &content, &mut all);
        }
        Some(all)
    }

    fn handle(&mut self, object: u32, event: u16, content: &[u8], all: &mut Vec<Heard>) -> Option<()> {
        let mut content = reader(content);
        let mut number = || content.number();
        let covers = self.constraints.is_some();
        if object == DISPLAY && event == 0 {
            let (object, code) = (number()?, number()?);
            eprintln!("ashlar-link: error {code} at {object}: {}", content.text()?);
        } else if object == REGISTRY {
            let screen = event == 1 || {
                number()?;
                content.text()? == "wl_output"
            };
            if screen {
                all.push(Heard::Screens);
            }
        } else if let Some(at) = self.surfaces.iter().position(|surface| surface.layer == object) {
            if event == 1 {
                all.push(Heard::Closed);
                return Some(());
            }
            let (serial, width, height) = (number()?, number()?, number()?);
            self.configure(at, serial, width.max(1), height.max(1));
        } else if object == self.seat && event == 0 {
            self.devices(number()?);
        } else if Some(object) == self.pointer {
            match event {
                0 => {
                    let (serial, surface, _, y) = (number()?, number()?, number()?, number()?);
                    self.enter(serial, surface, fixed(y));
                }
                1 => self.push.leave(),
                2 => {
                    number()?;
                    number()?;
                    self.at_height(fixed(number()?));
                }
                3 if covers => {
                    number()?;
                    number()?;
                    all.push(Heard::Input(Said::Button(number()?, number()? == 1)));
                }
                // The way first: in `ways[number()] += number()` the right side would be read first.
                4 => {
                    let (_, axis, way) = (number()?, number()? as usize, number()?);
                    *self.scroll.ways.get_mut(axis)? += fixed(way);
                }
                5 if covers => self.scrolled(all),
                6 => self.scroll.from_wheel = number()? == 0,
                7 => self.scroll.stopped = true,
                8 => {
                    let (axis, notches) = (number()? as usize, number()? as i32);
                    *self.scroll.notches.get_mut(axis)? += notches;
                }
                _ => (),
            }
        } else if Some(object) == self.relative {
            number()?;
            number()?;
            let (x, y) = (fixed(number()?), fixed(number()?));
            if covers {
                all.push(Heard::Input(Said::Move(x, y)));
            } else if let Some(edge) = self.edge
                && self.push.moved(if edge == Edge::Left { -x } else { x }, now_s())
            {
                all.push(Heard::Edge(self.height));
            }
        } else if Some(object) == self.keyboard {
            match event {
                0 => {
                    let (format, size) = (number()?, number()?);
                    let file = File::from(self.desktop.take_file()?);
                    // Format 1 is text for XKB.
                    if covers && format == 1 && (1..1 << 20).contains(&size) {
                        let mut map = vec![0; size as usize];
                        file.read_exact_at(&mut map, 0).ok()?;
                        all.push(Heard::Input(Said::Keymap(map)));
                    }
                }
                1 | 2 => all.push(Heard::Focus(event == 1)),
                3 => {
                    number()?;
                    number()?;
                    all.push(Heard::Input(Said::Key(number()?, number()? == 1)));
                }
                4 => {
                    number()?;
                    all.push(Heard::Input(Said::Modifiers([number()?, number()?, number()?, number()?])));
                }
                _ => (),
            }
        } else if Some(object) == self.touch && event == 0 {
            all.push(Heard::Finger);
        } else if Some(object) == self.swipe {
            match event {
                0 => {
                    let fingers = [number()?, number()?, number()?, number()?][3];
                    self.swiped = (fingers == 3).then_some((0.0, 0.0));
                }
                1 => {
                    number()?;
                    let (x, y) = (fixed(number()?), fixed(number()?));
                    self.swiped = self.swiped.map(|(far_x, far_y)| (far_x + x, far_y + y));
                }
                _ => {
                    let cancelled = [number()?, number()?, number()?][2] != 0;
                    let way = self.swiped.take().filter(|_| !cancelled).and_then(|(x, y)| way(x, y));
                    all.extend(way.map(|way| Heard::Input(Said::Swipe(way))));
                }
            }
        }
        Some(())
    }

    fn configure(&mut self, at: usize, serial: u32, width: u32, height: u32) {
        let Surface { surface, layer, viewport, shown, .. } = self.surfaces[at];
        self.desktop.send(layer, 6, &numbers(&[serial]));
        if !shown {
            self.paint(at);
        }
        self.desktop.send(viewport, 2, &numbers(&[width, height]));
        self.desktop.send(surface, 2, &numbers(&[0, 0, i32::MAX as u32, i32::MAX as u32])); // damage
        self.desktop.send(surface, 6, &[]);
        (self.surfaces[at].shown, self.surfaces[at].height) = (true, f64::from(height));
    }

    /// Keyboards and pointers come and go with the Type Cover.
    fn devices(&mut self, which: u32) {
        let covers = self.constraints.is_some();
        if which & 1 == 0 {
            (self.pointer, self.relative, self.swipe, self.locked) = (None, None, None, None);
        } else if self.pointer.is_none() {
            let (pointer, relative) = (self.desktop.new_id(), self.desktop.new_id());
            self.desktop.send(self.seat, 0, &numbers(&[pointer]));
            self.desktop.send(self.relatives, 1, &numbers(&[relative, pointer]));
            (self.pointer, self.relative) = (Some(pointer), Some(relative));
            if let Some(gestures) = self.gestures {
                let swipe = self.desktop.new_id();
                self.desktop.send(gestures, 0, &numbers(&[swipe, pointer]));
                self.swipe = Some(swipe);
            }
        }
        if which & 2 == 0 {
            self.keyboard = None;
        } else if covers && self.keyboard.is_none() {
            let keyboard = self.desktop.new_id();
            self.desktop.send(self.seat, 1, &numbers(&[keyboard]));
            self.keyboard = Some(keyboard);
        }
        if which & 4 == 0 {
            self.touch = None;
        } else if covers && self.touch.is_none() {
            let touch = self.desktop.new_id();
            self.desktop.send(self.seat, 2, &numbers(&[touch]));
            self.touch = Some(touch);
        }
    }

    fn enter(&mut self, serial: u32, surface: u32, y: f64) {
        self.push.touch(now_s());
        self.at_height(y);
        let (Some(pointer), Some(constraints)) = (self.pointer, self.constraints) else { return };
        self.desktop.send(pointer, 0, &numbers(&[serial, 0, 0, 0])); // nobody needs to see it here
        if let Some(before) = self.locked.take() {
            self.desktop.send(before, 0, &[]);
        }
        let lock = self.desktop.new_id();
        const AGAIN_AND_AGAIN: u32 = 2;
        self.desktop.send(constraints, 1, &numbers(&[lock, surface, pointer, 0, AGAIN_AND_AGAIN]));
        self.locked = Some(lock);
    }

    fn at_height(&mut self, y: f64) {
        let (height, corner) = (self.surfaces.first().map_or(1.0, |surface| surface.height), f64::from(CORNER));
        self.height = ((y + corner) / (height + 2.0 * corner)).clamp(0.0, 1.0);
    }

    fn scrolled(&mut self, all: &mut Vec<Heard>) {
        let Scroll { from_wheel, ways: [down, across], notches, stopped } = std::mem::take(&mut self.scroll);
        let mut say = |said| all.push(Heard::Input(said));
        if from_wheel {
            for (sideways, way, notches) in [(false, down, notches[0]), (true, across, notches[1])] {
                if way != 0.0 {
                    say(Said::Wheel { sideways, way, notches });
                }
            }
        } else if down != 0.0 || across != 0.0 {
            say(Said::Scroll(across, down));
        }
        if stopped {
            say(Said::ScrollEnd);
        }
    }
}

/// As on this computer itself: to the left is the next window, and up opens Cascade.
fn way(x: f64, y: f64) -> Option<Swipe> {
    if x.abs() >= SWIPE && x.abs() > y.abs() * 1.5 {
        Some(if x < 0.0 { Swipe::Next } else { Swipe::Previous })
    } else {
        (-y >= SWIPE && y.abs() > x.abs() * 1.5).then_some(Swipe::Up)
    }
}

/// A keyboard of our own (zwp_virtual_keyboard_v1). It is gone when this is dropped.
pub struct Keys {
    desktop: Connection,
    keyboard: u32,
    /// Without a layout the desktop does not take any keys.
    has_layout: bool,
}

impl Keys {
    pub fn connect() -> Option<Keys> {
        const MANAGER: &str = "zwp_virtual_keyboard_manager_v1";
        let mut desk = Desk::open()?;
        let manager = desk.bind(MANAGER)?;
        let keyboard = desk.desktop.new_id();
        desk.desktop.send(manager, 0, &numbers(&[desk.seat, keyboard]));
        Some(Keys { desktop: desk.desktop, keyboard, has_layout: false })
    }

    pub fn layout(&mut self, map: &[u8]) {
        let path = runtime_dir().join(format!("ashlar-link-keys-{}", std::process::id()));
        let mut make = fs::OpenOptions::new();
        let Ok(mut file) = make.read(true).write(true).create_new(true).mode(0o600).open(&path) else { return };
        let _ = fs::remove_file(&path); // only the desktop needs it, through the open file
        if file.write_all(map).is_ok() && self.desktop.send_file(self.keyboard, 0, &numbers(&[1, map.len() as u32]), file.as_raw_fd()) {
            self.has_layout = true;
        }
    }

    pub fn press(&mut self, key: u32, down: bool, ms: f64) {
        if self.has_layout {
            self.desktop.send(self.keyboard, 1, &numbers(&[ms as u64 as u32, key, u32::from(down)]));
        }
    }

    pub fn modifiers(&mut self, which: [u32; 4]) {
        if self.has_layout {
            self.desktop.send(self.keyboard, 2, &numbers(&which));
        }
    }

    /// Waits until the desktop has taken everything, or it would forget the last keys.
    pub fn finish(&mut self) {
        let done = self.desktop.new_id();
        self.desktop.send(DISPLAY, 0, &numbers(&[done]));
        while wait_for(&mut [PollFd::readable(self.desktop.as_raw_fd())], 500) {
            match self.desktop.receive() {
                Some(all) if all.iter().all(|(object, ..)| *object != done) => (),
                _ => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_fingers_do_what_they_do_here() {
        assert_eq!(way(-100.0, 10.0), Some(Swipe::Next));
        assert_eq!(way(100.0, -10.0), Some(Swipe::Previous));
        assert_eq!(way(5.0, -90.0), Some(Swipe::Up));
        assert_eq!((way(20.0, 0.0), way(0.0, 90.0), way(80.0, -80.0)), (None, None, None));
    }

    #[test]
    fn numbers_behind_the_point() {
        assert_eq!((fixed(384), fixed(-128_i32 as u32)), (1.5, -0.5));
    }
}
