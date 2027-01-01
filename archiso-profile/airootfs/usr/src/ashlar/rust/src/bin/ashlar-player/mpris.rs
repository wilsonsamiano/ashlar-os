//! Tells the desktop what plays, and listens to the keys of the keyboard and of headphones (MPRIS). `ashlar-ctl media` and
//! other programs find it under org.mpris.MediaPlayer2.AshlarPlayer.

use ashlar_native::json::quoted;
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::ptr::null_mut;

type Ptr = *mut c_void;

const NAME: &CStr = c"org.mpris.MediaPlayer2.AshlarPlayer";
const PLACE: &CStr = c"/org/mpris/MediaPlayer2";
const PLAYER: &CStr = c"org.mpris.MediaPlayer2.Player";
const WHAT: &CStr = c"<node><interface name='org.mpris.MediaPlayer2'>\
<method name='Raise'/><method name='Quit'/>\
<property name='CanQuit' type='b' access='read'/><property name='CanRaise' type='b' access='read'/>\
<property name='HasTrackList' type='b' access='read'/><property name='Identity' type='s' access='read'/>\
<property name='DesktopEntry' type='s' access='read'/>\
<property name='SupportedUriSchemes' type='as' access='read'/><property name='SupportedMimeTypes' type='as' access='read'/>\
</interface><interface name='org.mpris.MediaPlayer2.Player'>\
<method name='Next'/><method name='Previous'/><method name='Pause'/><method name='PlayPause'/><method name='Stop'/><method name='Play'/>\
<method name='Seek'><arg type='x' direction='in'/></method>\
<method name='SetPosition'><arg type='o' direction='in'/><arg type='x' direction='in'/></method>\
<method name='OpenUri'><arg type='s' direction='in'/></method>\
<property name='PlaybackStatus' type='s' access='read'/><property name='Rate' type='d' access='read'/>\
<property name='Metadata' type='a{sv}' access='read'/><property name='Volume' type='d' access='read'/>\
<property name='Position' type='x' access='read'/>\
<property name='MinimumRate' type='d' access='read'/><property name='MaximumRate' type='d' access='read'/>\
<property name='CanGoNext' type='b' access='read'/><property name='CanGoPrevious' type='b' access='read'/>\
<property name='CanPlay' type='b' access='read'/><property name='CanPause' type='b' access='read'/>\
<property name='CanSeek' type='b' access='read'/><property name='CanControl' type='b' access='read'/>\
</interface></node>";

#[derive(Clone, Debug, PartialEq)]
pub enum Press {
    Raise,
    Quit,
    Next,
    Previous,
    Pause,
    PlayPause,
    Stop,
    Play,
    /// So many seconds further, or back
    Skip(f64),
    SeekTo(f64),
}

/// What plays at the moment
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub playing: bool,
    /// Without it nothing is loaded.
    pub title: Option<String>,
    pub artist: String,
    pub album: String,
    pub length: f64,
    /// Goes up with each thing that is played
    pub number: u64,
}

impl State {
    fn status(&self) -> &'static str {
        match (&self.title, self.playing) {
            (None, _) => "'Stopped'",
            (_, true) => "'Playing'",
            _ => "'Paused'",
        }
    }

    /// In the words of GVariant
    fn metadata(&self) -> String {
        let Some(title) = &self.title else { return "@a{sv} {}".into() };
        let mut all = format!("{{'mpris:trackid': <objectpath '/com/ashlar/Player/{}'>, 'xesam:title': <{}>", self.number, quoted(title));
        if !self.artist.is_empty() {
            all += &format!(", 'xesam:artist': <[{}]>", quoted(&self.artist));
        }
        if !self.album.is_empty() {
            all += &format!(", 'xesam:album': <{}>", quoted(&self.album));
        }
        if self.length > 0.0 {
            all += &format!(", 'mpris:length': <int64 {}>", micro(self.length));
        }
        all + "}"
    }
}

fn micro(seconds: f64) -> i64 {
    (seconds * 1_000_000.0) as i64
}

type Listener = Box<dyn Fn(Press)>;

#[derive(Default)]
struct Told {
    state: State,
    line: Option<Ptr>,
}

thread_local! {
    static TOLD: RefCell<Told> = RefCell::default();
    static LISTENER: RefCell<Option<std::rc::Rc<Listener>>> = const { RefCell::new(None) };
    static POSITION: RefCell<Option<Box<dyn Fn() -> f64>>> = const { RefCell::new(None) };
}

type Call = unsafe extern "C" fn(Ptr, *const c_char, *const c_char, *const c_char, *const c_char, Ptr, Ptr, Ptr);
type Get = unsafe extern "C" fn(Ptr, *const c_char, *const c_char, *const c_char, *const c_char, *mut Ptr, Ptr) -> Ptr;
type Named = unsafe extern "C" fn(Ptr, *const c_char, Ptr);

/// GDBusInterfaceVTable
#[repr(C)]
struct Calls {
    call: Call,
    get: Get,
    set: Ptr,
    room: [Ptr; 8],
}

// SAFETY: it has only functions and nothing else in it.
unsafe impl Sync for Calls {}

#[link(name = "gio-2.0")]
unsafe extern "C" {
    fn g_dbus_node_info_new_for_xml(xml: *const c_char, error: *mut Ptr) -> Ptr;
    fn g_dbus_node_info_lookup_interface(node: Ptr, name: *const c_char) -> Ptr;
    fn g_dbus_connection_register_object(line: Ptr, path: *const c_char, what: Ptr, calls: *const Calls, data: Ptr, free: Ptr, error: *mut Ptr) -> c_uint;
    fn g_dbus_connection_emit_signal(line: Ptr, to: *const c_char, path: *const c_char, interface: *const c_char, name: *const c_char, values: Ptr, error: *mut Ptr) -> c_int;
    fn g_dbus_method_invocation_return_value(asked: Ptr, answer: Ptr);
    fn g_bus_own_name(bus: c_int, name: *const c_char, flags: c_uint, line: Named, got: Option<Named>, lost: Option<Named>, data: Ptr, free: Ptr) -> c_uint;
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_variant_parse(kind: Ptr, text: *const c_char, end: *const c_char, after: *mut *const c_char, error: *mut Ptr) -> Ptr;
    fn g_variant_get_child_value(all: Ptr, i: usize) -> Ptr;
    fn g_variant_get_int64(value: Ptr) -> i64;
    fn g_variant_unref(value: Ptr);
}

/// A value that belongs to the caller. None when the text is wrong.
fn variant(text: &str) -> Option<Ptr> {
    let text = CString::new(text).ok()?;
    let value = unsafe { g_variant_parse(null_mut(), text.as_ptr(), null_mut(), null_mut(), null_mut()) };
    (!value.is_null()).then_some(value)
}

fn property(name: &str) -> String {
    let state = TOLD.with_borrow(|told| told.state.clone());
    let there = state.title.is_some();
    match name {
        "Identity" => "'Player'".into(),
        "DesktopEntry" => "'ashlar-player'".into(),
        "CanQuit" | "CanRaise" | "CanControl" => "true".into(),
        "HasTrackList" => "false".into(),
        "SupportedUriSchemes" | "SupportedMimeTypes" => "@as []".into(),
        "PlaybackStatus" => state.status().into(),
        "Metadata" => state.metadata(),
        "Position" => format!("int64 {}", micro(POSITION.with_borrow(|position| position.as_ref().map_or(0.0, |position| position())))),
        "CanSeek" => (there && state.length > 0.0).to_string(),
        "CanGoNext" | "CanGoPrevious" | "CanPlay" | "CanPause" => there.to_string(),
        _ => "1.0".into(), // Rate, MinimumRate, MaximumRate and Volume
    }
}

unsafe extern "C" fn on_get(_: Ptr, _: *const c_char, _: *const c_char, _: *const c_char, name: *const c_char, _: *mut Ptr, _: Ptr) -> Ptr {
    // SAFETY: GIO gives the name of a property that is in WHAT, and takes the value over.
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    variant(&property(&name)).unwrap_or(null_mut())
}

unsafe extern "C" fn on_call(_: Ptr, _: *const c_char, _: *const c_char, _: *const c_char, method: *const c_char, words: Ptr, asked: Ptr, _: Ptr) {
    // SAFETY: GIO lets only calls through that are as in WHAT.
    let (method, number) = unsafe {
        let number = |at| {
            let value = g_variant_get_child_value(words, at);
            let number = g_variant_get_int64(value) as f64 / 1_000_000.0;
            g_variant_unref(value);
            number
        };
        let method = CStr::from_ptr(method).to_string_lossy().into_owned();
        let number = match method.as_str() {
            "Seek" => number(0),
            "SetPosition" => number(1),
            _ => 0.0,
        };
        (method, number)
    };
    let press = match method.as_str() {
        "Raise" => Some(Press::Raise),
        "Quit" => Some(Press::Quit),
        "Next" => Some(Press::Next),
        "Previous" => Some(Press::Previous),
        "Pause" => Some(Press::Pause),
        "PlayPause" => Some(Press::PlayPause),
        "Stop" => Some(Press::Stop),
        "Play" => Some(Press::Play),
        "Seek" => Some(Press::Skip(number)),
        "SetPosition" => Some(Press::SeekTo(number)),
        _ => None,
    };
    unsafe { g_dbus_method_invocation_return_value(asked, null_mut()) };
    let listener = LISTENER.with_borrow(Clone::clone);
    if let (Some(press), Some(listener)) = (press, listener) {
        // A mistake must not go on into GLib.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| listener(press)));
    }
}

unsafe extern "C" fn on_line(line: Ptr, _: *const c_char, _: Ptr) {
    static CALLS: Calls = Calls { call: on_call, get: on_get, set: null_mut(), room: [null_mut(); 8] };
    // SAFETY: both are kept for as long as the program runs.
    unsafe {
        let node = g_dbus_node_info_new_for_xml(WHAT.as_ptr(), null_mut());
        for name in [c"org.mpris.MediaPlayer2", PLAYER] {
            let what = g_dbus_node_info_lookup_interface(node, name.as_ptr());
            g_dbus_connection_register_object(line, PLACE.as_ptr(), what, &CALLS, null_mut(), null_mut(), null_mut());
        }
    }
    TOLD.with_borrow_mut(|told| told.line = Some(line));
}

/// `listener` is called for each key, and `position` tells how many seconds have been played.
pub fn start(listener: impl Fn(Press) + 'static, position: impl Fn() -> f64 + 'static) {
    const SESSION: c_int = 2;
    LISTENER.set(Some(std::rc::Rc::new(Box::new(listener))));
    POSITION.set(Some(Box::new(position)));
    unsafe { g_bus_own_name(SESSION, NAME.as_ptr(), 0, on_line, None, None, null_mut(), null_mut()) };
}

/// Tells the others when something is different.
pub fn tell(state: State) {
    let line = TOLD.with_borrow_mut(|told| {
        let other = told.state != state;
        told.state = state;
        told.line.filter(|_| other)
    });
    let Some(line) = line else { return };
    let parts = ["PlaybackStatus", "Metadata", "CanSeek", "CanGoNext", "CanGoPrevious", "CanPlay", "CanPause"].map(|name| format!("'{name}': <{}>", property(name)));
    let text = format!("('org.mpris.MediaPlayer2.Player', {{{}}}, @as [])", parts.join(", "));
    if let Some(values) = variant(&text) {
        // SAFETY: GIO keeps the line for as long as it owns the name, and only reads the values.
        unsafe {
            g_dbus_connection_emit_signal(line, null_mut(), PLACE.as_ptr(), c"org.freedesktop.DBus.Properties".as_ptr(), c"PropertiesChanged".as_ptr(), values, null_mut());
            g_variant_unref(values);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_value_can_be_read() {
        let state = State { playing: true, title: Some("It's \"5\"\n\\ é".into()), artist: "A".into(), album: "B".into(), length: 61.5, number: 3 };
        for text in [state.metadata(), State::default().metadata(), state.status().into()] {
            let value = variant(&text).unwrap_or_else(|| panic!("{text}"));
            unsafe { g_variant_unref(value) };
        }
        assert!(state.metadata().contains("<int64 61500000>"));
        for name in WHAT.to_str().unwrap().split("property name='").skip(1).filter_map(|part| part.split('\'').next()) {
            assert!(variant(&property(name)).is_some(), "{name}");
        }
    }
}
