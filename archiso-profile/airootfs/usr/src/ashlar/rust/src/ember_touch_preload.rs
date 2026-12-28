//! LD_PRELOAD shim adding touch controls and gestures to Ember OS Desktop.
//!
//! Only activates inside the `ember` binary (or when `ASHLAR_EMBER_TOUCH_FORCE=1`
//! is set for tests). Child processes such as RetroArch pass straight through.

#[path = "ember_touch.rs"]
mod ember_touch;

use ember_touch::{Action, TouchState};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::mem::size_of;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const RTLD_NEXT: *mut c_void = (-1isize) as *mut c_void;

const SDL_WINDOWEVENT: u32 = 0x200;
const SDL_KEYDOWN: u32 = 0x300;
const SDL_KEYUP: u32 = 0x301;
const SDL_MOUSEMOTION: u32 = 0x400;
const SDL_MOUSEBUTTONDOWN: u32 = 0x401;
const SDL_MOUSEBUTTONUP: u32 = 0x402;
const SDL_MOUSEWHEEL: u32 = 0x403;
const SDL_FINGERDOWN: u32 = 0x700;
const SDL_FINGERUP: u32 = 0x701;
const SDL_FINGERMOTION: u32 = 0x702;
const SDL_MULTIGESTURE: u32 = 0x802;

const SDL_SCANCODE_ESCAPE: i32 = 41;
const SDLK_ESCAPE: i32 = 27;

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct SdlEvent([u8; 56]);

impl SdlEvent {
    fn zeroed() -> Self {
        Self([0; 56])
    }

    fn event_type(&self) -> u32 {
        u32::from_ne_bytes([self.0[0], self.0[1], self.0[2], self.0[3]])
    }

    fn window_id(&self) -> u32 {
        u32::from_ne_bytes([self.0[8], self.0[9], self.0[10], self.0[11]])
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlTouchFingerEvent {
    event_type: u32,
    timestamp: u32,
    touch_id: i64,
    finger_id: i64,
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    pressure: f32,
    window_id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlMouseMotionEvent {
    event_type: u32,
    timestamp: u32,
    window_id: u32,
    which: u32,
    state: u32,
    x: i32,
    y: i32,
    xrel: i32,
    yrel: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlMouseButtonEvent {
    event_type: u32,
    timestamp: u32,
    window_id: u32,
    which: u32,
    button: u8,
    state: u8,
    clicks: u8,
    padding1: u8,
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlMouseWheelEvent {
    event_type: u32,
    timestamp: u32,
    window_id: u32,
    which: u32,
    x: i32,
    y: i32,
    direction: u32,
    precise_x: f32,
    precise_y: f32,
    mouse_x: i32,
    mouse_y: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlKeysym {
    scancode: i32,
    sym: i32,
    mod_: u16,
    unused: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlKeyboardEvent {
    event_type: u32,
    timestamp: u32,
    window_id: u32,
    state: u8,
    repeat: u8,
    padding2: u8,
    padding3: u8,
    keysym: SdlKeysym,
}

const _: () = {
    assert!(size_of::<SdlEvent>() == 56);
    assert!(size_of::<SdlTouchFingerEvent>() == 48);
    assert!(size_of::<SdlMouseMotionEvent>() == 36);
    assert!(size_of::<SdlMouseButtonEvent>() == 28);
    assert!(size_of::<SdlMouseWheelEvent>() == 44);
    assert!(size_of::<SdlKeyboardEvent>() == 32);
};

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

type FnInit = unsafe extern "C" fn(u32) -> c_int;
type FnPollEvent = unsafe extern "C" fn(*mut SdlEvent) -> c_int;
type FnPushEvent = unsafe extern "C" fn(*mut SdlEvent) -> c_int;
type FnSetHint = unsafe extern "C" fn(*const c_char, *const c_char) -> c_int;
type FnGetWindowFromID = unsafe extern "C" fn(u32) -> *mut c_void;
type FnGetWindowSize = unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int);
type FnGetTicks = unsafe extern "C" fn() -> u32;

struct RealSdl {
    init: Option<FnInit>,
    poll_event: Option<FnPollEvent>,
    push_event: Option<FnPushEvent>,
    set_hint: Option<FnSetHint>,
    get_window_from_id: Option<FnGetWindowFromID>,
    get_window_size: Option<FnGetWindowSize>,
    get_ticks: Option<FnGetTicks>,
}

unsafe fn lookup<T: Copy>(name: &CStr) -> Option<T> {
    // SAFETY: `name` is a valid NUL-terminated C string; transmuting a non-null function pointer from dlsym.
    unsafe {
        let ptr = dlsym(RTLD_NEXT, name.as_ptr());
        if ptr.is_null() {
            None
        } else {
            Some(std::mem::transmute_copy(&ptr))
        }
    }
}

fn real_sdl() -> &'static RealSdl {
    static SDL: OnceLock<RealSdl> = OnceLock::new();
    SDL.get_or_init(|| unsafe {
        RealSdl {
            init: lookup(c"SDL_Init"),
            poll_event: lookup(c"SDL_PollEvent"),
            push_event: lookup(c"SDL_PushEvent"),
            set_hint: lookup(c"SDL_SetHint"),
            get_window_from_id: lookup(c"SDL_GetWindowFromID"),
            get_window_size: lookup(c"SDL_GetWindowSize"),
            get_ticks: lookup(c"SDL_GetTicks"),
        }
    })
}

fn active() -> bool {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    *ACTIVE.get_or_init(|| {
        if std::env::var_os("ASHLAR_EMBER_TOUCH_FORCE").is_some_and(|v| v == "1") {
            return true;
        }
        std::fs::read_link("/proc/self/exe")
            .ok()
            .and_then(|p| Path::new(&p).file_name().map(|n| n == "ember"))
            .unwrap_or(false)
    })
}

static HINT_SET: AtomicBool = AtomicBool::new(false);
static LAST_WINDOW_ID: AtomicU32 = AtomicU32::new(0);

fn ensure_touch_hint() {
    if !HINT_SET.swap(true, Ordering::AcqRel) {
        if let Some(set_hint) = real_sdl().set_hint {
            // SAFETY: both strings are static NUL-terminated C strings.
            unsafe {
                let _ = set_hint(c"SDL_TOUCH_MOUSE_EVENTS".as_ptr(), c"0".as_ptr());
            }
        }
    }
}

fn monotonic_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn sdl_ticks() -> u32 {
    if let Some(get_ticks) = real_sdl().get_ticks {
        // SAFETY: SDL_GetTicks takes no arguments.
        unsafe { get_ticks() }
    } else {
        monotonic_ms() as u32
    }
}

fn touch_state() -> &'static Mutex<TouchState> {
    static STATE: OnceLock<Mutex<TouchState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(TouchState::new()))
}

fn pack_event<T: Copy>(value: T) -> SdlEvent {
    let mut ev = SdlEvent::zeroed();
    let len = size_of::<T>().min(ev.0.len());
    // SAFETY: T is a plain #[repr(C)] Copy struct smaller than 56 bytes.
    unsafe {
        std::ptr::copy_nonoverlapping((&value as *const T).cast::<u8>(), ev.0.as_mut_ptr(), len);
    }
    ev
}

fn push_event(mut ev: SdlEvent) {
    if let Some(push) = real_sdl().push_event {
        // SAFETY: ev is a valid 56-byte aligned SDL_Event buffer.
        unsafe {
            let _ = push(&mut ev);
        }
    }
}

fn window_size(window_id: u32) -> (i32, i32) {
    let sdl = real_sdl();
    if let (Some(get_win), Some(get_size)) = (sdl.get_window_from_id, sdl.get_window_size) {
        // SAFETY: SDL window lookup and size query with valid out pointers.
        unsafe {
            let win = get_win(window_id);
            if !win.is_null() {
                let (mut w, mut h) = (0_i32, 0_i32);
                get_size(win, &mut w, &mut h);
                if w > 0 && h > 0 {
                    return (w, h);
                }
            }
        }
    }
    (1280, 720)
}

fn push_action(action: Action) {
    let ts = sdl_ticks();
    match action {
        Action::Click { button, x, y, window_id } => {
            let (w, h) = window_size(window_id);
            let px = (x.clamp(0.0, 1.0) * w as f32) as i32;
            let py = (y.clamp(0.0, 1.0) * h as f32) as i32;
            push_event(pack_event(SdlMouseMotionEvent {
                event_type: SDL_MOUSEMOTION,
                timestamp: ts,
                window_id,
                which: 0,
                state: 0,
                x: px,
                y: py,
                xrel: 0,
                yrel: 0,
            }));
            push_event(pack_event(SdlMouseButtonEvent {
                event_type: SDL_MOUSEBUTTONDOWN,
                timestamp: ts,
                window_id,
                which: 0,
                button,
                state: 1,
                clicks: 1,
                padding1: 0,
                x: px,
                y: py,
            }));
            push_event(pack_event(SdlMouseButtonEvent {
                event_type: SDL_MOUSEBUTTONUP,
                timestamp: ts,
                window_id,
                which: 0,
                button,
                state: 0,
                clicks: 1,
                padding1: 0,
                x: px,
                y: py,
            }));
        }
        Action::Wheel { x, y, window_id } => {
            push_event(pack_event(SdlMouseWheelEvent {
                event_type: SDL_MOUSEWHEEL,
                timestamp: ts,
                window_id,
                which: 0,
                x,
                y,
                direction: 0,
                precise_x: x as f32,
                precise_y: y as f32,
                mouse_x: 0,
                mouse_y: 0,
            }));
        }
        Action::Back { window_id } => {
            let keysym = SdlKeysym {
                scancode: SDL_SCANCODE_ESCAPE,
                sym: SDLK_ESCAPE,
                mod_: 0,
                unused: 0,
            };
            push_event(pack_event(SdlKeyboardEvent {
                event_type: SDL_KEYDOWN,
                timestamp: ts,
                window_id,
                state: 1,
                repeat: 0,
                padding2: 0,
                padding3: 0,
                keysym,
            }));
            push_event(pack_event(SdlKeyboardEvent {
                event_type: SDL_KEYUP,
                timestamp: ts,
                window_id,
                state: 0,
                repeat: 0,
                padding2: 0,
                padding3: 0,
                keysym,
            }));
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn SDL_Init(flags: u32) -> c_int {
    let Some(real_init) = real_sdl().init else {
        return -1;
    };
    if active() {
        ensure_touch_hint();
    }
    // SAFETY: forwarding SDL_Init call to libSDL2.
    let rc = unsafe { real_init(flags) };
    if rc == 0 && active() {
        // Re-assert after SDL_Init in case anything reset the hint before subsystem init.
        HINT_SET.store(false, Ordering::Release);
        ensure_touch_hint();
    }
    rc
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn SDL_PollEvent(event: *mut SdlEvent) -> c_int {
    let Some(real_poll) = real_sdl().poll_event else {
        return 0;
    };
    if !active() || event.is_null() {
        // SAFETY: forwarding SDL_PollEvent call to libSDL2.
        return unsafe { real_poll(event) };
    }
    ensure_touch_hint();
    // SDL 2.26 places SDL_POLLSENTINEL at the tail of the queue; events pushed
    // during a poll sit behind it and only show up after popping the sentinel.
    let mut pushed = false;
    loop {
        // SAFETY: caller provided a valid writable SDL_Event pointer.
        let rc = unsafe { real_poll(event) };
        if rc == 0 {
            if pushed {
                pushed = false;
                continue;
            }
            let pending = touch_state()
                .lock()
                .ok()
                .and_then(|mut s| s.tick(monotonic_ms()));
            if let Some(action) = pending {
                push_action(action);
                pushed = true;
                continue;
            }
            return 0;
        }
        if rc < 0 {
            return rc;
        }
        // SAFETY: rc == 1, so libSDL2 populated *event.
        let ev = unsafe { *event };
        let kind = ev.event_type();
        match kind {
            SDL_WINDOWEVENT | SDL_MOUSEMOTION | SDL_MOUSEBUTTONDOWN | SDL_KEYDOWN => {
                let wid = ev.window_id();
                if wid != 0 {
                    LAST_WINDOW_ID.store(wid, Ordering::Relaxed);
                }
                return 1;
            }
            SDL_MULTIGESTURE => continue,
            SDL_FINGERDOWN | SDL_FINGERMOTION | SDL_FINGERUP => {
                let mut tf = SdlTouchFingerEvent {
                    event_type: 0,
                    timestamp: 0,
                    touch_id: 0,
                    finger_id: 0,
                    x: 0.0,
                    y: 0.0,
                    dx: 0.0,
                    dy: 0.0,
                    pressure: 0.0,
                    window_id: 0,
                };
                // SAFETY: SDL_TouchFingerEvent is 48 bytes <= 56 bytes in SdlEvent.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        ev.0.as_ptr(),
                        (&mut tf as *mut SdlTouchFingerEvent).cast::<u8>(),
                        size_of::<SdlTouchFingerEvent>(),
                    );
                }
                let wid = if tf.window_id != 0 {
                    LAST_WINDOW_ID.store(tf.window_id, Ordering::Relaxed);
                    tf.window_id
                } else {
                    LAST_WINDOW_ID.load(Ordering::Relaxed).max(1)
                };
                let now = monotonic_ms();
                let actions = if let Ok(mut s) = touch_state().lock() {
                    match kind {
                        SDL_FINGERDOWN => {
                            s.finger_down(tf.finger_id, tf.x, tf.y, now, wid);
                            Vec::new()
                        }
                        SDL_FINGERMOTION => s.finger_motion(tf.finger_id, tf.x, tf.y, now, wid),
                        SDL_FINGERUP => s.finger_up(tf.finger_id, tf.x, tf.y, now, wid),
                        _ => Vec::new(),
                    }
                } else {
                    Vec::new()
                };
                if !actions.is_empty() {
                    for action in actions {
                        push_action(action);
                    }
                    pushed = true;
                }
                continue;
            }
            _ => return 1,
        }
    }
}
