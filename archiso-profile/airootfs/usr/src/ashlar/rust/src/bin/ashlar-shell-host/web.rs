//! A view for web pages, only for `ashlar-webapp`. The web engine is a package that comes with the first web app, so
//! it is looked for when it is needed: AshlarOS is built and works without it.

use super::*;
use std::ffi::CStr;

#[link(name = "gio-2.0")]
unsafe extern "C" {
    fn g_memory_input_stream_new_from_bytes(bytes: Ptr) -> Ptr;
    fn g_io_error_quark() -> u32;
}

#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn g_object_new(kind: usize, property: *const c_char, ...) -> Ptr;
    fn g_value_get_string(value: *const Value) -> *const c_char;
    fn g_error_new_literal(kind: u32, code: c_int, text: *const c_char) -> Ptr;
}

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> Ptr;
    fn dlsym(library: Ptr, name: *const c_char) -> Ptr;
}

type OnRequest = unsafe extern "C" fn(Ptr, Ptr);

/// Makes a struct with a field for each function of the engine, and a function that finds them all.
macro_rules! engine {
    ($(fn $name:ident($($kind:ty),*) $(-> $answer:ty)?;)*) => {
        #[derive(Clone, Copy)]
        struct Engine { $($name: unsafe extern "C" fn($($kind),*) $(-> $answer)?,)* }

        impl Engine {
            fn load() -> Option<Engine> {
                // SAFETY: the types are those in the header files of WebKitGTK 6.0.
                unsafe {
                    let library = dlopen(c"libwebkitgtk-6.0.so.4".as_ptr(), 2);
                    if library.is_null() {
                        return None;
                    }
                    $(
                        let $name = dlsym(library, concat!("webkit_", stringify!($name), "\0").as_ptr().cast());
                        if $name.is_null() {
                            return None;
                        }
                    )*
                    Some(Engine { $($name: std::mem::transmute::<Ptr, unsafe extern "C" fn($($kind),*) $(-> $answer)?>($name),)* })
                }
            }
        }
    };
}

engine! {
    fn web_context_new() -> Ptr;
    fn web_context_get_security_manager(Ptr) -> Ptr;
    fn web_context_register_uri_scheme(Ptr, *const c_char, OnRequest, Ptr, Notify);
    fn security_manager_register_uri_scheme_as_secure(Ptr, *const c_char);
    fn security_manager_register_uri_scheme_as_cors_enabled(Ptr, *const c_char);
    fn uri_scheme_request_get_path(Ptr) -> *const c_char;
    fn uri_scheme_request_finish(Ptr, Ptr, i64, *const c_char);
    fn uri_scheme_request_finish_error(Ptr, Ptr);
    fn network_session_new(*const c_char, *const c_char) -> Ptr;
    fn website_policies_get_type() -> usize;
    fn web_view_get_type() -> usize;
    fn web_view_get_settings(Ptr) -> Ptr;
    fn web_view_load_uri(Ptr, *const c_char);
    fn web_view_try_close(Ptr);
    fn settings_set_enable_webrtc(Ptr, c_int);
    fn settings_set_enable_back_forward_navigation_gestures(Ptr, c_int);
    fn settings_set_javascript_can_access_clipboard(Ptr, c_int);
    fn navigation_policy_decision_get_navigation_action(Ptr) -> Ptr;
    fn navigation_action_get_request(Ptr) -> Ptr;
    fn navigation_action_is_user_gesture(Ptr) -> c_int;
    fn uri_request_get_uri(Ptr) -> *const c_char;
    fn policy_decision_ignore(Ptr);
    fn download_set_destination(Ptr, *const c_char);
    fn download_get_destination(Ptr) -> *const c_char;
}

/// The text there, "" for none
fn text(from: *const c_char) -> String {
    // SAFETY: the engine's texts end with a zero, and are copied at once.
    if from.is_null() { String::new() } else { unsafe { CStr::from_ptr(from) }.to_string_lossy().into_owned() }
}

/// A file for a page, and what kind it is
type Files = Box<dyn Fn(&str) -> Option<(Vec<u8>, &'static str)>>;

struct Server {
    engine: Engine,
    files: Files,
}

unsafe extern "C" fn on_request(request: Ptr, data: Ptr) {
    // SAFETY: `data` is the server that `view` made and never frees.
    let Server { engine, files } = unsafe { &*data.cast::<Server>() };
    let found = guarded(None, || files(&text(unsafe { (engine.uri_scheme_request_get_path)(request) })));
    unsafe {
        let Some((file, kind)) = found else {
            let error = g_error_new_literal(g_io_error_quark(), 1, c"Not found".as_ptr());
            (engine.uri_scheme_request_finish_error)(request, error);
            return g_error_free(error);
        };
        let bytes = g_bytes_new(file.as_ptr().cast(), file.len());
        let stream = Object::owned(g_memory_input_stream_new_from_bytes(bytes));
        g_bytes_unref(bytes);
        (engine.uri_scheme_request_finish)(request, stream.0, file.len() as i64, c(kind).as_ptr());
    }
}

/// Where a page wants to go
pub struct Trip {
    pub address: String,
    pub new_window: bool,
    /// The user tapped something, and it is not the page by itself.
    pub by_user: bool,
}

/// What to do about it
pub enum Answer {
    Go,
    /// In this window, though the page asked for a new one
    GoHere,
    Stay,
}

/// A view for web pages
#[derive(Clone)]
pub struct View {
    engine: Engine,
    pub widget: Object,
    session: Object,
}

/// The view keeps what pages save in the first folder, and copies of what it downloads in the second. `files` are for
/// addresses that begin with `scheme`. None when there is no web engine.
pub fn view(scheme: &str, folders: [&Path; 2], files: impl Fn(&str) -> Option<(Vec<u8>, &'static str)> + 'static) -> Option<View> {
    let engine = Engine::load()?;
    let scheme = c(scheme);
    unsafe {
        let context = Object::owned((engine.web_context_new)());
        let security = (engine.web_context_get_security_manager)(context.0);
        (engine.security_manager_register_uri_scheme_as_secure)(security, scheme.as_ptr());
        (engine.security_manager_register_uri_scheme_as_cors_enabled)(security, scheme.as_ptr());
        let server = Box::into_raw(Box::new(Server { engine, files: Box::new(files) }));
        unsafe extern "C" fn keep(_: Ptr) {}
        (engine.web_context_register_uri_scheme)(context.0, scheme.as_ptr(), on_request, server.cast(), keep);
        let session = Object::owned((engine.network_session_new)(c_path(folders[0]).as_ptr(), c_path(folders[1]).as_ptr()));
        let nothing = null_mut::<c_void>();
        // Sound may start by itself.
        let policies = Object::owned(g_object_new((engine.website_policies_get_type)(), c"autoplay".as_ptr(), 0 as c_int, nothing));
        let widget = Object::new(g_object_new(
            (engine.web_view_get_type)(),
            c"web-context".as_ptr(),
            context.0,
            c"network-session".as_ptr(),
            session.0,
            c"website-policies".as_ptr(),
            policies.0,
            nothing,
        ));
        let settings = (engine.web_view_get_settings)(widget.0);
        (engine.settings_set_enable_webrtc)(settings, 1); // online play
        (engine.settings_set_enable_back_forward_navigation_gestures)(settings, 0); // a swipe belongs to the game
        (engine.settings_set_javascript_can_access_clipboard)(settings, 1);
        Some(View { engine, widget, session })
    }
}

impl View {
    pub fn load(&self, address: &str) {
        unsafe { (self.engine.web_view_load_uri)(self.widget.0, c(address).as_ptr()) }
    }

    /// Lets the page save its things. The view tells `close` when that is done.
    pub fn close(&self) {
        unsafe { (self.engine.web_view_try_close)(self.widget.0) }
    }

    /// Asks before the page goes somewhere else.
    pub fn on_trip(&self, decide: impl Fn(&Trip) -> Answer + 'static) {
        let view = self.clone();
        self.widget.on("decide-policy", move |values| {
            let (decision, engine) = (values[1].object(), &view.engine);
            let kind = values[2].enumeration();
            if kind == 2 {
                return false; // an answer that has arrived already
            }
            let trip = unsafe {
                let action = (engine.navigation_policy_decision_get_navigation_action)(decision.0);
                Trip {
                    address: text((engine.uri_request_get_uri)((engine.navigation_action_get_request)(action))),
                    new_window: kind == 1,
                    by_user: (engine.navigation_action_is_user_gesture)(action) != 0,
                }
            };
            match decide(&trip) {
                Answer::Go => return false,
                Answer::GoHere => view.load(&trip.address),
                Answer::Stay => {}
            }
            unsafe { (engine.policy_decision_ignore)(decision.0) };
            true
        });
    }

    /// `choose` gets the name that a download suggests, and says where the file goes. `done` gets that place, or None
    /// when it did not work.
    pub fn on_download(&self, choose: impl Fn(&str) -> std::path::PathBuf + 'static, done: impl Fn(Option<&Path>) + 'static) {
        let (choose, done, engine) = (Rc::new(choose), Rc::new(done), self.engine);
        self.session.on("download-started", move |values| {
            let download = values[1].object();
            let choose = choose.clone();
            download.on("decide-destination", move |values| {
                let file = choose(&text(unsafe { g_value_get_string(&values[1]) }));
                unsafe { (engine.download_set_destination)(values[0].object().0, c_path(&file).as_ptr()) };
                true
            });
            let failed = Rc::new(Cell::new(false));
            let (tell, has_failed) = (done.clone(), failed.clone());
            download.on("failed", move |_| {
                has_failed.set(true);
                tell(None);
                true
            });
            let tell = done.clone();
            // This comes after a failure, too.
            download.on("finished", move |values| {
                let file = text(unsafe { (engine.download_get_destination)(values[0].object().0) });
                if !failed.get() && !file.is_empty() {
                    tell(Some(Path::new(&file)));
                }
                true
            });
            true
        });
    }
}
