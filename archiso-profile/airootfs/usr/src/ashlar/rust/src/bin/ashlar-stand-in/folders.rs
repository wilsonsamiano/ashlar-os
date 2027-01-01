//! "Show in Folder" of other programs, such as Brave. They ask the service org.freedesktop.FileManager1, which was Thunar's
//! alone; this one opens the file manager that was chosen in Settings. The system starts it when somebody asks, and it ends
//! after a few seconds.

use ashlar_native::{defaults, files};
use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::process::{Command, ExitCode, Stdio};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};

type Ptr = *mut c_void;

/// At most this many folders at once
const MOST: usize = 5;
const STAYS: c_uint = 10_000;

const WHAT: &CStr = c"<node><interface name='org.freedesktop.FileManager1'>\
<method name='ShowFolders'><arg type='as' direction='in'/><arg type='s' direction='in'/></method>\
<method name='ShowItems'><arg type='as' direction='in'/><arg type='s' direction='in'/></method>\
<method name='ShowItemProperties'><arg type='as' direction='in'/><arg type='s' direction='in'/></method>\
</interface></node>";

type Call = unsafe extern "C" fn(Ptr, *const c_char, *const c_char, *const c_char, *const c_char, Ptr, Ptr, Ptr);
type Named = unsafe extern "C" fn(Ptr, *const c_char, Ptr);

/// GDBusInterfaceVTable
#[repr(C)]
struct Calls {
    call: Call,
    get: Ptr,
    set: Ptr,
    room: [Ptr; 8],
}

#[link(name = "gio-2.0")]
unsafe extern "C" {
    fn g_dbus_node_info_new_for_xml(xml: *const c_char, error: *mut Ptr) -> Ptr;
    fn g_dbus_node_info_lookup_interface(node: Ptr, name: *const c_char) -> Ptr;
    fn g_dbus_connection_register_object(line: Ptr, path: *const c_char, what: Ptr, calls: *const Calls, data: Ptr, free: Ptr, error: *mut Ptr) -> c_uint;
    fn g_dbus_method_invocation_return_value(asked: Ptr, answer: Ptr);
    fn g_bus_own_name(bus: c_int, name: *const c_char, flags: c_uint, line: Named, got: Option<Named>, lost: Named, data: Ptr, free: Ptr) -> c_uint;
}
#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_main_loop_new(context: Ptr, running: c_int) -> Ptr;
    fn g_main_loop_run(main_loop: Ptr);
    fn g_main_loop_quit(main_loop: Ptr);
    fn g_timeout_add(ms: c_uint, call: unsafe extern "C" fn(Ptr) -> c_int, data: Ptr) -> c_uint;
    fn g_variant_get_child_value(all: Ptr, i: usize) -> Ptr;
    fn g_variant_n_children(all: Ptr) -> usize;
    fn g_variant_get_string(text: Ptr, length: *mut usize) -> *const c_char;
    fn g_variant_unref(value: Ptr);
}

fn start(words: &[&str]) {
    // In a group of its own: it stays when this ends.
    use std::os::unix::process::CommandExt;
    let started = Command::new(words[0]).args(&words[1..]).process_group(0).stdin(Stdio::null()).stdout(Stdio::null()).spawn();
    if let Err(error) = started {
        eprintln!("{}: {error}", words[0]);
    }
}

fn folder_of(address: &str) -> String {
    files::address(files::from_address(address).parent().unwrap_or("/".as_ref()))
}

/// What opens the folder of this file and chooses it there
fn way_to(launcher: &str, file: &str) -> Vec<String> {
    let words = |words: &[&str]| words.iter().map(|word| word.to_string()).collect();
    match launcher {
        "ashlar-files.desktop" => words(&["/usr/local/bin/ashlar-files", "--show", file]),
        // It has no option for that, only a service of its own.
        "thunar.desktop" => {
            let name = files::from_address(file).file_name().unwrap_or_default().to_string_lossy().into_owned();
            words(&["busctl", "--user", "call", "org.xfce.FileManager", "/org/xfce/FileManager", "org.xfce.FileManager", "DisplayFolderAndSelect", "ssss", &folder_of(file), &name, "", ""])
        }
        _ => words(&["gio", "open", &folder_of(file)]),
    }
}

/// Chooses these files, given as addresses, in their folders. One for each folder is enough.
pub fn show(addresses: &[String]) {
    let launcher = defaults::for_folders();
    let mut seen = Vec::new();
    for file in addresses.iter().filter(|file| file.starts_with("file:///")) {
        let folder = folder_of(file);
        if seen.len() < MOST && !seen.contains(&folder) {
            seen.push(folder);
            start(&way_to(&launcher, file).iter().map(String::as_str).collect::<Vec<_>>());
        }
    }
}

/// How often it was asked. It ends when that stays the same for a while.
static ASKED: AtomicUsize = AtomicUsize::new(0);

struct Waits {
    main_loop: Ptr,
    asked: usize,
}

unsafe extern "C" fn end(data: Ptr) -> c_int {
    // SAFETY: serve() keeps it until the loop has ended.
    let waits = unsafe { &mut *data.cast::<Waits>() };
    let asked = ASKED.load(Ordering::Relaxed);
    if asked == waits.asked {
        unsafe { g_main_loop_quit(waits.main_loop) };
        return 0;
    }
    waits.asked = asked;
    1
}

unsafe extern "C" fn on_call(_: Ptr, _: *const c_char, _: *const c_char, _: *const c_char, method: *const c_char, words: Ptr, asked: Ptr, _: Ptr) {
    ASKED.fetch_add(1, Ordering::Relaxed);
    // SAFETY: GIO lets only calls through that are as in WHAT: a list of texts, and a text.
    let (folders, addresses) = unsafe {
        let list = g_variant_get_child_value(words, 0);
        let all = (0..g_variant_n_children(list).min(1000)).map(|i| {
            let one = g_variant_get_child_value(list, i);
            let text = CStr::from_ptr(g_variant_get_string(one, null_mut())).to_string_lossy().into_owned();
            g_variant_unref(one);
            text
        });
        let all: Vec<String> = all.collect();
        g_variant_unref(list);
        (CStr::from_ptr(method) == c"ShowFolders", all)
    };
    if folders {
        addresses.iter().filter(|folder| folder.starts_with("file:///")).take(MOST).for_each(|folder| start(&["gio", "open", folder]));
    } else {
        show(&addresses);
    }
    unsafe { g_dbus_method_invocation_return_value(asked, null_mut()) };
}

unsafe extern "C" fn on_line(line: Ptr, _: *const c_char, _: Ptr) {
    static CALLS: Calls = Calls { call: on_call, get: null_mut(), set: null_mut(), room: [null_mut(); 8] };
    // SAFETY: both are kept for as long as the program runs.
    unsafe {
        let node = g_dbus_node_info_new_for_xml(WHAT.as_ptr(), null_mut());
        let what = g_dbus_node_info_lookup_interface(node, c"org.freedesktop.FileManager1".as_ptr());
        g_dbus_connection_register_object(line, c"/org/freedesktop/FileManager1".as_ptr(), what, &CALLS, null_mut(), null_mut(), null_mut());
    }
}

/// Another one has the name already, or there is no line to the others.
unsafe extern "C" fn on_lost(_: Ptr, _: *const c_char, main_loop: Ptr) {
    unsafe { g_main_loop_quit(main_loop) };
}

// SAFETY: it has only functions and nothing else in it.
unsafe impl Sync for Calls {}

pub fn serve() -> ExitCode {
    // SAFETY: `waits` stays here until the loop has ended.
    unsafe {
        let main_loop = g_main_loop_new(null_mut(), 0);
        let mut waits = Waits { main_loop, asked: 0 };
        const SESSION: c_int = 2;
        g_bus_own_name(SESSION, c"org.freedesktop.FileManager1".as_ptr(), 0, on_line, None, on_lost, main_loop, null::<c_void>().cast_mut());
        g_timeout_add(STAYS, end, (&raw mut waits).cast());
        g_main_loop_run(main_loop);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_manager_is_asked_in_its_way() {
        let file = "file:///home/me/My%20Files/a.pdf";
        assert_eq!(way_to("ashlar-files.desktop", file), ["/usr/local/bin/ashlar-files", "--show", file]);
        assert_eq!(way_to("org.kde.dolphin.desktop", file), ["gio", "open", "file:///home/me/My%20Files"]);
        assert_eq!(way_to("thunar.desktop", file)[7..], ["ssss", "file:///home/me/My%20Files", "a.pdf", "", ""]);
        assert_eq!(folder_of("file:///"), "file:///");
    }
}
