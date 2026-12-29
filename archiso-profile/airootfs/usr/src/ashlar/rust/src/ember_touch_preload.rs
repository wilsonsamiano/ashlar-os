//! Loaded into Ember OS and its small games (`LD_PRELOAD`, set by `ashlar-games`), which have no touch on a computer.
//!
//! It takes the fingers out of what SDL reports, asks `ember_touch.rs` what they mean, and puts clicks, wheel steps
//! and keys in their place. It also draws the back arrow and the buttons of the games over the finished picture.
//! In any other program, such as RetroArch or Brightguard, everything passes straight through.

#[path = "ember_touch.rs"]
mod ember_touch;

use ember_touch::{ARROW, Action, Key, Mode, STICK_REACH, Touch, mode_of};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;

const RTLD_NEXT: *mut c_void = (-1isize) as *mut c_void;

const WINDOWEVENT: u32 = 0x200;
const KEYDOWN: u32 = 0x300;
const KEYUP: u32 = 0x301;
const MOUSEMOTION: u32 = 0x400;
const MOUSEBUTTONDOWN: u32 = 0x401;
const MOUSEBUTTONUP: u32 = 0x402;
const MOUSEWHEEL: u32 = 0x403;
const CONTROLLERBUTTONDOWN: u32 = 0x651;
const FINGERDOWN: u32 = 0x700;
const FINGERUP: u32 = 0x701;
const FINGERMOTION: u32 = 0x702;
const MULTIGESTURE: u32 = 0x802;
const FOCUS_GAINED: u8 = 12;
const FOCUS_LOST: u8 = 13;
const BLEND: c_int = 1;
/// In the unused field of our own key presses, to tell them from those of a real keyboard
const OURS: u32 = 0x4153_484c;

/// `SDL_Event`: 56 bytes. Its fields are written and read by where they are, the same in every SDL 2.
#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct Event([u8; 56]);

impl Event {
    fn new(kind: u32, window: u32) -> Self {
        let mut event = Self([0; 56]);
        event.set(0, kind.to_ne_bytes());
        event.set(4, ticks().to_ne_bytes());
        event.set(8, window.to_ne_bytes());
        event
    }
    fn set<const N: usize>(&mut self, at: usize, bytes: [u8; N]) {
        self.0[at..at + N].copy_from_slice(&bytes);
    }
    fn get<const N: usize>(&self, at: usize) -> [u8; N] {
        std::array::from_fn(|i| self.0[at + i])
    }
    fn kind(&self) -> u32 {
        u32::from_ne_bytes(self.get(0))
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect([c_int; 4]);

#[repr(C)]
#[derive(Clone, Copy)]
struct Vertex {
    at: [f32; 2],
    color: [u8; 4],
    texture: [f32; 2],
}

type Ptr = *mut c_void;
type Watch = unsafe extern "C" fn(Ptr, *mut Event) -> c_int;

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// SDL's own functions, each looked up once
macro_rules! sdl {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Sdl { $($name: Option<unsafe extern "C" fn($($arg),*) $(-> $ret)?>,)* }
        fn sdl() -> &'static Sdl {
            static SDL: OnceLock<Sdl> = OnceLock::new();
            // SAFETY: the signatures are those of SDL 2, and a missing function stays None.
            SDL.get_or_init(|| unsafe { Sdl { $($name: std::mem::transmute::<Ptr, Option<unsafe extern "C" fn($($arg),*) $(-> $ret)?>>(
                dlsym(RTLD_NEXT, concat!(stringify!($name), "\0").as_ptr().cast())),)* } })
        }
    };
}

sdl! {
    SDL_Init: fn(u32) -> c_int;
    SDL_PollEvent: fn(*mut Event) -> c_int;
    SDL_PushEvent: fn(*mut Event) -> c_int;
    SDL_SetHint: fn(*const c_char, *const c_char) -> c_int;
    SDL_GetTicks: fn() -> u32;
    SDL_AddEventWatch: fn(Watch, Ptr);
    SDL_DelEventWatch: fn(Watch, Ptr);
    SDL_CreateRenderer: fn(Ptr, c_int, u32) -> Ptr;
    SDL_RenderPresent: fn(Ptr);
    SDL_RenderGetWindow: fn(Ptr) -> Ptr;
    SDL_GetWindowFromID: fn(u32) -> Ptr;
    SDL_GetWindowID: fn(Ptr) -> u32;
    SDL_GetWindowSize: fn(Ptr, *mut c_int, *mut c_int);
    SDL_GetRendererOutputSize: fn(Ptr, *mut c_int, *mut c_int) -> c_int;
    SDL_RenderGetLogicalSize: fn(Ptr, *mut c_int, *mut c_int);
    SDL_RenderSetLogicalSize: fn(Ptr, c_int, c_int) -> c_int;
    SDL_RenderGetScale: fn(Ptr, *mut f32, *mut f32);
    SDL_RenderSetScale: fn(Ptr, f32, f32) -> c_int;
    SDL_RenderGetViewport: fn(Ptr, *mut Rect);
    SDL_RenderSetViewport: fn(Ptr, *const Rect) -> c_int;
    SDL_RenderIsClipEnabled: fn(Ptr) -> c_int;
    SDL_RenderGetClipRect: fn(Ptr, *mut Rect);
    SDL_RenderSetClipRect: fn(Ptr, *const Rect) -> c_int;
    SDL_GetRenderDrawBlendMode: fn(Ptr, *mut c_int) -> c_int;
    SDL_SetRenderDrawBlendMode: fn(Ptr, c_int) -> c_int;
    SDL_RenderGeometry: fn(Ptr, Ptr, *const Vertex, c_int, *const c_int, c_int) -> c_int;
    SDL_StartTextInput: fn();
    SDL_StopTextInput: fn();
}

/// A finger as SDL first reports it: parts of the window, before the picture's black bars are taken off
struct Raw {
    kind: u32,
    id: i64,
    window: u32,
    x: f32,
    y: f32,
}

static RAW: Mutex<Vec<Raw>> = Mutex::new(Vec::new());
/// The window that was touched or used last
static WINDOW: Mutex<u32> = Mutex::new(0);
/// The buttons of the games are there until a keyboard or a controller is used.
static BY_TOUCH: AtomicBool = AtomicBool::new(true);
static LAST_TOUCH: AtomicU64 = AtomicU64::new(0);

/// `None` in every program that this is not for
fn touch() -> Option<MutexGuard<'static, Touch>> {
    static TOUCH: OnceLock<Option<Mutex<Touch>>> = OnceLock::new();
    let touch = TOUCH.get_or_init(|| {
        let program = std::fs::read_link("/proc/self/exe").ok()?;
        let (mode, keys) = mode_of(program.file_name()?.to_str()?)?;
        Some(Mutex::new(Touch::new(mode, keys)))
    });
    touch.as_ref().map(lock)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn ticks() -> u32 {
    // SAFETY: takes nothing.
    sdl().SDL_GetTicks.map_or(0, |ticks| unsafe { ticks() })
}

fn hint(name: &CStr, value: &CStr) {
    if let Some(set) = sdl().SDL_SetHint {
        // SAFETY: two C strings.
        unsafe { set(name.as_ptr(), value.as_ptr()) };
    }
}

/// Called for every event as it comes in. The renderer has a watch of its own that changes where fingers are, so this
/// one has to be there first (`SDL_CreateRenderer` below).
unsafe extern "C" fn watch(_: Ptr, event: *mut Event) -> c_int {
    // SAFETY: SDL hands over a valid event.
    let event = unsafe { *event };
    let kind = event.kind();
    if matches!(kind, FINGERDOWN | FINGERMOTION | FINGERUP) {
        lock(&RAW).push(Raw {
            kind,
            id: i64::from_ne_bytes(event.get(16)),
            x: f32::from_ne_bytes(event.get(24)),
            y: f32::from_ne_bytes(event.get(28)),
            window: u32::from_ne_bytes(event.get(44)),
        });
    }
    1
}

fn window_size(window: Ptr) -> Option<(f32, f32)> {
    let (mut w, mut h) = (0, 0);
    // SAFETY: a window of SDL and two places for numbers.
    unsafe { sdl().SDL_GetWindowSize?(window, &mut w, &mut h) };
    (w > 0 && h > 0).then_some((w as f32, h as f32))
}

fn push(mut event: Event) {
    if let Some(push) = sdl().SDL_PushEvent {
        // SAFETY: a complete event, which SDL copies.
        unsafe { push(&mut event) };
    }
}

fn send(action: Action) {
    let window = *lock(&WINDOW);
    match action {
        Action::Click { right, x, y } => {
            // Points of the window, as from a real mouse: the renderer turns them into places in the picture.
            let (x, y) = ((x as i32).to_ne_bytes(), (y as i32).to_ne_bytes());
            // From a finger (`SDL_TOUCH_MOUSEID`), for an Ember that wants to know
            let finger = u32::MAX.to_ne_bytes();
            let mut motion = Event::new(MOUSEMOTION, window);
            motion.set(12, finger);
            motion.set(20, x);
            motion.set(24, y);
            push(motion);
            for (kind, state) in [(MOUSEBUTTONDOWN, 1), (MOUSEBUTTONUP, 0)] {
                let mut button = Event::new(kind, window);
                button.set(12, finger);
                button.set(16, [if right { 3 } else { 1 }, state, 1, 0]);
                button.set(20, x);
                button.set(24, y);
                push(button);
            }
        }
        Action::Wheel { x, y } => {
            let mut wheel = Event::new(MOUSEWHEEL, window);
            wheel.set(16, x.to_ne_bytes());
            wheel.set(20, y.to_ne_bytes());
            wheel.set(28, (x as f32).to_ne_bytes());
            wheel.set(32, (y as f32).to_ne_bytes());
            push(wheel);
        }
        Action::Key { key, down } => {
            // The keys Ember and its games know (`key_action`, `eg_key_button`)
            let (code, symbol): (i32, i32) = match key {
                Key::Right => (79, 0x4000_004f),
                Key::Left => (80, 0x4000_0050),
                Key::Down => (81, 0x4000_0051),
                Key::Up => (82, 0x4000_0052),
                Key::A => (40, 13),
                Key::B => (41, 27),
                Key::X => (6, 'c' as i32),
                Key::Y => (25, 'v' as i32),
                Key::L => (20, 'q' as i32),
                Key::R => (26, 'w' as i32),
                Key::R2 => (31, '2' as i32),
                Key::Select => (43, 9),
                Key::Start => (19, 'p' as i32),
            };
            let mut event = Event::new(if down { KEYDOWN } else { KEYUP }, window);
            event.set(12, [u8::from(down)]);
            event.set(16, code.to_ne_bytes());
            event.set(20, symbol.to_ne_bytes());
            event.set(28, OURS.to_ne_bytes());
            push(event);
        }
    }
}

/// What the fingers did since the last frame
fn actions() -> Vec<Action> {
    let raw = std::mem::take(&mut *lock(&RAW));
    let now = now_ms();
    let Some(mut touch) = touch() else { return Vec::new() };
    let mut out = Vec::new();
    for finger in raw {
        // SAFETY: SDL gives a window or null.
        let window = sdl().SDL_GetWindowFromID.map_or(std::ptr::null_mut(), |find| unsafe { find(finger.window) });
        let Some((w, h)) = (!window.is_null()).then(|| window_size(window)).flatten() else { continue };
        *lock(&WINDOW) = finger.window;
        BY_TOUCH.store(true, Relaxed);
        LAST_TOUCH.store(now.max(1), Relaxed);
        let (x, y) = (finger.x * w, finger.y * h);
        out.extend(match finger.kind {
            FINGERDOWN => touch.down(finger.id, x, y, now),
            FINGERMOTION => touch.motion(finger.id, x, y, now),
            _ => touch.up(finger.id, now),
        });
    }
    out.extend(touch.tick(now));
    out
}

/// While a game with a stick is in front, `ashlar-gestures` leaves swipes with one finger to it, as the thumb is where
/// windows are changed. The file names this program, so it means nothing once that ended.
fn stick_in_front(front: bool) {
    if touch().is_none_or(|touch| touch.mode != Mode::Stick) {
        return;
    }
    let Some(file) = std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join("ashlar-stick-game.pid")) else { return };
    let _ = if front { std::fs::write(file, std::process::id().to_string()) } else { std::fs::remove_file(file) };
}

/// With a keyboard attached, SDL turns text input on by itself. That tells the desktop that a text field is open, and
/// KeyboardPOP covers the game. Ember turns it on for its own text fields, and the games with touch from here have none.
/// Wayfire 0.11 only listens to this once the window has the focus, and only if text input was on until then.
fn no_text_field_at_start() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if touch().is_some()
        && !DONE.swap(true, Relaxed)
        && let Some(stop) = sdl().SDL_StopTextInput
    {
        // SAFETY: takes nothing.
        unsafe { stop() };
    }
}

/// Ember opened or closed a text field. Its own keyboard is for the buttons of a handheld and takes no taps.
fn keyboard(show: bool) {
    let last = LAST_TOUCH.load(Relaxed);
    if touch().is_none_or(|touch| touch.mode != Mode::Launcher) || last == 0 || (show && now_ms().saturating_sub(last) > 3000) {
        return;
    }
    std::thread::spawn(move || {
        let _ = std::process::Command::new("/usr/local/bin/keyboardpop")
            .arg(if show { "show" } else { "hide" })
            .env_remove("LD_PRELOAD")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

// ---- drawing ----

#[derive(Default)]
struct Shapes {
    points: Vec<Vertex>,
    order: Vec<c_int>,
    scale: f32,
}

type Color = [u8; 4];
const WHITE: [u8; 3] = [255, 255, 255];
const DARK: [u8; 3] = [24, 22, 30];
const EMBER: [u8; 3] = [255, 122, 43];

fn color(rgb: [u8; 3], opacity: f32) -> Color {
    [rgb[0], rgb[1], rgb[2], (opacity.clamp(0.0, 1.0) * 255.0) as u8]
}

impl Shapes {
    fn point(&mut self, x: f32, y: f32, color: Color) -> c_int {
        self.points.push(Vertex { at: [x * self.scale, y * self.scale], color, texture: [0.0; 2] });
        self.points.len() as c_int - 1
    }

    /// A ring from `inner` to `outer` with soft edges, or a disc when `inner` is 0
    fn ring(&mut self, x: f32, y: f32, inner: f32, outer: f32, color: Color) {
        const PARTS: c_int = 48;
        let clear = [color[0], color[1], color[2], 0];
        let soft = 0.6;
        let mut circles = vec![(inner, color), (outer - soft, color), (outer + soft, clear)];
        if inner > 0.0 {
            circles.insert(0, (inner - 2.0 * soft, clear));
        }
        let first = self.points.len() as c_int;
        for (r, color) in &circles {
            for i in 0..PARTS {
                let (sin, cos) = (i as f32 / PARTS as f32 * std::f32::consts::TAU).sin_cos();
                self.point(x + cos * r, y + sin * r, *color);
            }
        }
        for circle in 0..circles.len() as c_int - 1 {
            for i in 0..PARTS {
                let (a, b) = (first + circle * PARTS + i, first + circle * PARTS + (i + 1) % PARTS);
                self.order.extend([a, b, a + PARTS, b, b + PARTS, a + PARTS]);
            }
        }
    }

    /// Lines through these points, in a box of 2 by 2 around the middle that is `size` large to each side
    fn lines(&mut self, x: f32, y: f32, size: f32, strokes: &[&[(f32, f32)]], color: Color) {
        let half = (size * 0.13).max(1.1);
        for stroke in strokes {
            for pair in stroke.windows(2) {
                let [(ax, ay), (bx, by)] = [pair[0], pair[1]].map(|(px, py)| (x + px * size, y + py * size));
                let long = (bx - ax).hypot(by - ay).max(0.01);
                // Half a line longer at both ends, so corners are closed
                let (ux, uy) = ((bx - ax) / long * half, (by - ay) / long * half);
                let corners = [
                    self.point(ax - ux - uy, ay - uy + ux, color),
                    self.point(ax - ux + uy, ay - uy - ux, color),
                    self.point(bx + ux + uy, by + uy - ux, color),
                    self.point(bx + ux - uy, by + uy + ux, color),
                ];
                self.order.extend([0, 1, 2, 0, 2, 3].map(|i: usize| corners[i]));
            }
        }
    }
}

fn label(key: Key) -> &'static [&'static [(f32, f32)]] {
    match key {
        Key::A => &[&[(-0.65, 1.0), (0.0, -1.0), (0.65, 1.0)], &[(-0.4, 0.35), (0.4, 0.35)]],
        Key::B => &[
            &[(-0.55, 1.0), (-0.55, -1.0), (0.2, -1.0), (0.5, -0.75), (0.5, -0.3), (0.2, -0.05), (-0.55, -0.05)],
            &[(0.2, -0.05), (0.6, 0.25), (0.6, 0.7), (0.25, 1.0), (-0.55, 1.0)],
        ],
        Key::X => &[&[(-0.6, -1.0), (0.6, 1.0)], &[(0.6, -1.0), (-0.6, 1.0)]],
        Key::Y => &[&[(-0.65, -1.0), (0.0, 0.0), (0.65, -1.0)], &[(0.0, 0.0), (0.0, 1.0)]],
        Key::L => &[&[(-0.5, -1.0), (-0.5, 1.0), (0.55, 1.0)]],
        Key::R => &[
            &[(-0.55, 1.0), (-0.55, -1.0), (0.2, -1.0), (0.55, -0.7), (0.55, -0.3), (0.2, 0.0), (-0.55, 0.0)],
            &[(0.05, 0.0), (0.6, 1.0)],
        ],
        Key::R2 => &[&[(-0.8, -0.7), (-0.1, 0.0), (-0.8, 0.7)], &[(0.1, -0.7), (0.8, 0.0), (0.1, 0.7)]],
        Key::Select => &[&[(-0.5, -0.8), (0.75, 0.0), (-0.5, 0.8), (-0.5, -0.8)]],
        _ => &[&[(-0.8, -0.65), (0.8, -0.65)], &[(-0.8, 0.0), (0.8, 0.0)], &[(-0.8, 0.65), (0.8, 0.65)]],
    }
}

fn shapes(touch: &Touch, scale: f32) -> Shapes {
    let mut shapes = Shapes { scale, ..Shapes::default() };
    if touch.mode != Mode::Launcher && BY_TOUCH.load(Relaxed) {
        for (button, held) in touch.buttons() {
            let (rgb, fill, line) = if held { (EMBER, 0.8, 0.95) } else { (DARK, 0.42, 0.45) };
            shapes.ring(button.x, button.y, 0.0, button.r, color(rgb, fill));
            shapes.ring(button.x, button.y, button.r - 1.5, button.r, color(if held { rgb } else { WHITE }, line));
            shapes.lines(button.x, button.y, button.r * 0.34, label(button.key), color(WHITE, if held { 1.0 } else { 0.85 }));
        }
        if let Some(((x, y), thumb)) = touch.stick() {
            shapes.ring(x, y, 0.0, STICK_REACH, color(DARK, 0.25));
            shapes.ring(x, y, STICK_REACH - 1.5, STICK_REACH, color(WHITE, 0.5));
            let (tx, ty) = thumb.unwrap_or((x, y));
            shapes.ring(tx, ty, 0.0, 24.0, if thumb.is_some() { color(EMBER, 0.6) } else { color(WHITE, 0.2) });
        }
    }
    if let Some(arrow) = touch.arrow(now_ms()) {
        let (x, r) = (arrow.x + ARROW / 2.0, ARROW / 2.0);
        shapes.ring(x, arrow.y, 0.0, r, color(if arrow.ready { EMBER } else { DARK }, arrow.opacity * 0.96));
        shapes.ring(x, arrow.y, r - 1.2, r, color(WHITE, arrow.opacity * 0.3));
        let line: &[&[(f32, f32)]] = &[&[(1.0, 0.0), (-1.0, 0.0)], &[(-0.1, -0.85), (-1.0, 0.0), (-0.1, 0.85)]];
        shapes.lines(x, arrow.y, 9.0, line, color(WHITE, arrow.opacity));
    }
    shapes
}

/// Draws over the finished picture and its black bars, and leaves the renderer as it was.
fn draw(renderer: Ptr) -> Option<()> {
    let sdl = sdl();
    // SAFETY: a renderer of SDL on its own thread, and places for what it answers.
    unsafe {
        let window = sdl.SDL_RenderGetWindow?(renderer);
        let (w, h) = (!window.is_null()).then(|| window_size(window)).flatten()?;
        let (mut out_w, mut out_h, mut logical_w, mut logical_h) = (0, 0, 0, 0);
        if sdl.SDL_GetRendererOutputSize?(renderer, &mut out_w, &mut out_h) != 0 || out_w < 1 || out_h < 1 {
            return None;
        }
        sdl.SDL_RenderGetLogicalSize?(renderer, &mut logical_w, &mut logical_h);
        let picture_h = if logical_w > 0 && logical_h > 0 { h.min(w * logical_h as f32 / logical_w as f32) } else { h };
        *lock(&WINDOW) = sdl.SDL_GetWindowID?(window);
        let shapes = {
            let mut touch = touch()?;
            touch.resize(w, h, picture_h);
            shapes(&touch, out_w as f32 / w)
        };
        if shapes.order.is_empty() {
            return None;
        }

        let (mut scale_x, mut scale_y, mut blend) = (1.0, 1.0, 0);
        let (mut view, mut clip) = (Rect::default(), Rect::default());
        sdl.SDL_RenderGetScale?(renderer, &mut scale_x, &mut scale_y);
        sdl.SDL_RenderGetViewport?(renderer, &mut view);
        let clipped = sdl.SDL_RenderIsClipEnabled?(renderer) != 0;
        sdl.SDL_RenderGetClipRect?(renderer, &mut clip);
        sdl.SDL_GetRenderDrawBlendMode?(renderer, &mut blend);

        if logical_w > 0 {
            sdl.SDL_RenderSetLogicalSize?(renderer, 0, 0);
        }
        sdl.SDL_RenderSetScale?(renderer, 1.0, 1.0);
        sdl.SDL_RenderSetViewport?(renderer, std::ptr::null());
        sdl.SDL_RenderSetClipRect?(renderer, std::ptr::null());
        sdl.SDL_SetRenderDrawBlendMode?(renderer, BLEND);
        sdl.SDL_RenderGeometry?(
            renderer,
            std::ptr::null_mut(),
            shapes.points.as_ptr(),
            shapes.points.len() as c_int,
            shapes.order.as_ptr(),
            shapes.order.len() as c_int,
        );
        sdl.SDL_SetRenderDrawBlendMode?(renderer, blend);
        if logical_w > 0 {
            // This also puts the viewport back.
            sdl.SDL_RenderSetLogicalSize?(renderer, logical_w, logical_h);
            sdl.SDL_RenderSetScale?(renderer, scale_x, scale_y);
        } else {
            sdl.SDL_RenderSetScale?(renderer, scale_x, scale_y);
            sdl.SDL_RenderSetViewport?(renderer, &view);
        }
        if clipped {
            sdl.SDL_RenderSetClipRect?(renderer, &clip);
        }
    }
    Some(())
}

// ---- in place of SDL's own ----

/// # Safety
/// As SDL's own.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SDL_Init(flags: u32) -> c_int {
    let Some(init) = sdl().SDL_Init else { return -1 };
    if touch().is_some() {
        hint(c"SDL_TOUCH_MOUSE_EVENTS", c"0");
    }
    // SAFETY: passed on.
    unsafe { init(flags) }
}

/// # Safety
/// As SDL's own.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SDL_CreateRenderer(window: Ptr, index: c_int, flags: u32) -> Ptr {
    let sdl = sdl();
    let Some(create) = sdl.SDL_CreateRenderer else { return std::ptr::null_mut() };
    if touch().is_some()
        && let (Some(add), Some(remove)) = (sdl.SDL_AddEventWatch, sdl.SDL_DelEventWatch)
    {
        // SAFETY: `watch` stays for as long as the program runs. Taken out first, so it is there once.
        unsafe {
            remove(watch, std::ptr::null_mut());
            add(watch, std::ptr::null_mut());
        }
    }
    // SAFETY: passed on.
    unsafe { create(window, index, flags) }
}

/// # Safety
/// As SDL's own.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SDL_RenderPresent(renderer: Ptr) {
    if !renderer.is_null() && touch().is_some() {
        draw(renderer);
    }
    if let Some(present) = sdl().SDL_RenderPresent {
        // SAFETY: passed on.
        unsafe { present(renderer) };
    }
}

/// # Safety
/// As SDL's own.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SDL_StartTextInput() {
    if let Some(start) = sdl().SDL_StartTextInput {
        // SAFETY: takes nothing.
        unsafe { start() };
    }
    keyboard(true);
}

/// # Safety
/// As SDL's own.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SDL_StopTextInput() {
    if let Some(stop) = sdl().SDL_StopTextInput {
        // SAFETY: takes nothing.
        unsafe { stop() };
    }
    keyboard(false);
}

/// # Safety
/// As SDL's own.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SDL_PollEvent(event: *mut Event) -> c_int {
    let Some(poll) = sdl().SDL_PollEvent else { return 0 };
    if event.is_null() || touch().is_none() {
        // SAFETY: passed on.
        return unsafe { poll(event) };
    }
    loop {
        // SAFETY: the caller's event.
        if unsafe { poll(event) } == 0 {
            // Nothing is left, so what the fingers did comes next. Without that the frame is complete.
            let actions = actions();
            if actions.is_empty() {
                return 0;
            }
            actions.into_iter().for_each(send);
            continue;
        }
        // SAFETY: SDL filled it in.
        let got = unsafe { *event };
        match got.kind() {
            FINGERDOWN | FINGERMOTION | FINGERUP | MULTIGESTURE => continue,
            WINDOWEVENT => match got.0[12] {
                FOCUS_GAINED => {
                    no_text_field_at_start();
                    stick_in_front(true);
                }
                FOCUS_LOST => stick_in_front(false),
                _ => {}
            },
            KEYDOWN if u32::from_ne_bytes(got.get(28)) != OURS => BY_TOUCH.store(false, Relaxed),
            CONTROLLERBUTTONDOWN => BY_TOUCH.store(false, Relaxed),
            _ => {}
        }
        return 1;
    }
}
