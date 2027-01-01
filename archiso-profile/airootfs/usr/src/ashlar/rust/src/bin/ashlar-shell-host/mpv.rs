//! A player for films and music, and the room that films are shown in, only for `ashlar-player`. Reading the files is the work
//! of libmpv. It is looked for when the program starts: AshlarOS is built without it, as the package mpv can be removed in the
//! App Store.

use super::*;
use std::ffi::CStr;

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> Ptr;
    fn dlsym(library: Ptr, name: *const c_char) -> Ptr;
    fn setlocale(what: c_int, name: *const c_char) -> *const c_char;
}

#[link(name = "gtk-4")]
unsafe extern "C" {
    fn gtk_gl_area_new() -> Ptr;
    fn gtk_gl_area_set_auto_render(area: Ptr, on: c_int);
    fn gtk_gl_area_make_current(area: Ptr);
    fn gtk_gl_area_get_error(area: Ptr) -> Ptr;
    fn gtk_gl_area_queue_render(area: Ptr);
    fn gtk_scale_add_mark(scale: Ptr, at: f64, side: c_int, text: *const c_char);
    fn gtk_scale_clear_marks(scale: Ptr);
    fn gtk_widget_set_cursor_from_name(widget: Ptr, name: *const c_char);
    fn gdk_wayland_display_get_type() -> usize;
    fn gdk_wayland_display_get_wl_display(display: Ptr) -> Ptr;
}

#[link(name = "gio-2.0")]
unsafe extern "C" {
}

type GetAddress = unsafe extern "C" fn(*const c_char) -> Ptr;
type Called = unsafe extern "C" fn(Ptr);

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    asked: u64,
    data: Ptr,
}

#[repr(C)]
struct Property {
    name: *const c_char,
    format: c_int,
    data: Ptr,
}

#[repr(C)]
struct Param {
    kind: c_int,
    data: Ptr,
}

#[repr(C)]
struct GlStart {
    address: unsafe extern "C" fn(Ptr, *const c_char) -> Ptr,
    data: Ptr,
}

#[repr(C)]
struct GlTarget {
    buffer: c_int,
    width: c_int,
    height: c_int,
    format: c_int,
}

macro_rules! library {
    ($(fn $name:ident($($kind:ty),*) $(-> $answer:ty)?;)*) => {
        #[derive(Clone, Copy)]
        struct Library { $($name: unsafe extern "C" fn($($kind),*) $(-> $answer)?,)* get_address: GetAddress }

        impl Library {
            fn load() -> Option<Library> {
                // SAFETY: the types are those in the header files of libmpv 2 (client.h, render.h) and of EGL.
                unsafe {
                    let library = dlopen(c"libmpv.so.2".as_ptr(), 2);
                    let egl = dlopen(c"libEGL.so.1".as_ptr(), 2);
                    if library.is_null() || egl.is_null() {
                        return None;
                    }
                    let get_address = dlsym(egl, c"eglGetProcAddress".as_ptr());
                    if get_address.is_null() {
                        return None;
                    }
                    $(
                        let $name = dlsym(library, concat!("mpv_", stringify!($name), "\0").as_ptr().cast());
                        if $name.is_null() {
                            return None;
                        }
                    )*
                    Some(Library {
                        $($name: std::mem::transmute::<Ptr, unsafe extern "C" fn($($kind),*) $(-> $answer)?>($name),)*
                        get_address: std::mem::transmute::<Ptr, GetAddress>(get_address),
                    })
                }
            }
        }
    };
}

library! {
    fn create() -> Ptr;
    fn initialize(Ptr) -> c_int;
    fn terminate_destroy(Ptr);
    fn free(Ptr);
    fn error_string(c_int) -> *const c_char;
    fn set_option_string(Ptr, *const c_char, *const c_char) -> c_int;
    fn set_property_string(Ptr, *const c_char, *const c_char) -> c_int;
    fn get_property_string(Ptr, *const c_char) -> *mut c_char;
    fn observe_property(Ptr, u64, *const c_char, c_int) -> c_int;
    fn command(Ptr, *const *const c_char) -> c_int;
    fn wait_event(Ptr, f64) -> *const Event;
    fn set_wakeup_callback(Ptr, Called, Ptr);
    fn render_context_create(*mut Ptr, Ptr, *const Param) -> c_int;
    fn render_context_set_update_callback(Ptr, Called, Ptr);
    fn render_context_update(Ptr) -> u64;
    fn render_context_render(Ptr, *const Param) -> c_int;
    fn render_context_free(Ptr);
}

const TEXT: c_int = 1;

/// What the player has to say
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// It begins with the next file of its list.
    Begins,
    Loaded,
    /// The file is over. With a text when it could not be played.
    Ended(Option<String>),
    /// Something that was asked for with `follow` is different now. None when there is no such thing at the moment.
    Is(String, Option<String>),
}

/// Rings a bell from any thread. What it points to stays for as long as the program runs.
unsafe extern "C" fn ring(bell: Ptr) {
    // SAFETY: `bell` is a stream that was leaked for this.
    let _ = unsafe { &*bell.cast::<UnixStream>() }.write(&[1]);
}

/// The function is called on this thread whenever somebody has rung.
fn bell(mut call: impl FnMut() + 'static) -> Option<Ptr> {
    let (bell, mut rung) = UnixStream::pair().ok()?;
    bell.set_nonblocking(true).ok()?;
    rung.set_nonblocking(true).ok()?;
    on_readable(rung.as_raw_fd(), move || {
        let _ = rung.read(&mut [0; 256]);
        call();
        true
    });
    Some(std::ptr::from_ref(Box::leak(Box::new(bell))).cast_mut().cast())
}

struct Inner {
    library: Library,
    player: Ptr,
    render: Cell<Ptr>,
    size: Cell<(c_int, c_int)>,
}

/// There is one, for as long as the program runs.
#[derive(Clone)]
pub struct Player(Rc<Inner>);

impl Player {
    /// None when mpv is not installed. Call it after `start`: GTK sets the language, in which numbers can have a comma.
    pub fn new(options: &[(&str, &str)], news: impl Fn(News) + 'static) -> Option<Player> {
        const NUMBERS: c_int = 1; // LC_NUMERIC
        let library = Library::load()?;
        // SAFETY: every text lives until the call is over.
        let player = unsafe {
            setlocale(NUMBERS, c"C".as_ptr());
            let player = (library.create)();
            if player.is_null() {
                return None;
            }
            for (name, value) in options {
                let wrong = (library.set_option_string)(player, c(name).as_ptr(), c(value).as_ptr());
                if wrong < 0 {
                    eprintln!("mpv does not know {name}={value}");
                }
            }
            if (library.initialize)(player) < 0 {
                (library.terminate_destroy)(player);
                return None;
            }
            player
        };
        let this = Player(Rc::new(Inner { library, player, render: Cell::new(null_mut()), size: Cell::new((0, 0)) }));
        let reads = this.clone();
        let bell = bell(move || {
            while let Some(one) = reads.next() {
                if let Some(one) = one {
                    guarded((), || news(one));
                }
            }
        })?;
        unsafe { (library.set_wakeup_callback)(player, ring, bell) };
        Some(this)
    }

    /// None when there is nothing more, and Some(None) for what nobody needs to know.
    fn next(&self) -> Option<Option<News>> {
        // SAFETY: the event and what is in it stay until the next call of wait_event.
        unsafe {
            let event = &*(self.0.library.wait_event)(self.0.player, 0.0);
            Some(match event.id {
                0 => return None,
                6 => Some(News::Begins),
                8 => Some(News::Loaded),
                7 => {
                    // mpv_event_end_file begins with the reason and the error.
                    let [reason, error] = *event.data.cast::<[c_int; 2]>();
                    match reason {
                        0 => Some(News::Ended(None)),
                        4 => Some(News::Ended(Some(CStr::from_ptr((self.0.library.error_string)(error)).to_string_lossy().into_owned()))),
                        _ => None, // It was stopped for something else.
                    }
                }
                22 => {
                    let property = &*event.data.cast::<Property>();
                    let name = CStr::from_ptr(property.name).to_string_lossy().into_owned();
                    let value = (property.format == TEXT && !property.data.is_null())
                        .then(|| CStr::from_ptr(*property.data.cast::<*const c_char>()).to_string_lossy().into_owned());
                    Some(News::Is(name, value))
                }
                _ => None,
            })
        }
    }

    /// Returns whether mpv took it.
    pub fn command(&self, words: &[&str]) -> bool {
        let words: Vec<CString> = words.iter().map(|word| c(word)).collect();
        self.command_with(&words)
    }

    /// The file can have any name, also one that is no text. `options` are only for this one: "start=61.5".
    pub fn load(&self, file: &Path, how: &str, options: &str) -> bool {
        self.command_with(&[c("loadfile"), c_path(file), c(how), c("-1"), c(options)])
    }

    fn command_with(&self, words: &[CString]) -> bool {
        let list: Vec<*const c_char> = words.iter().map(|word| word.as_ptr()).chain([std::ptr::null()]).collect();
        // SAFETY: the list ends with a null, and mpv copies the words.
        unsafe { (self.0.library.command)(self.0.player, list.as_ptr()) >= 0 }
    }

    pub fn set(&self, name: &str, value: &str) -> bool {
        unsafe { (self.0.library.set_property_string)(self.0.player, c(name).as_ptr(), c(value).as_ptr()) >= 0 }
    }

    pub fn get(&self, name: &str) -> Option<String> {
        unsafe {
            let text = (self.0.library.get_property_string)(self.0.player, c(name).as_ptr());
            (!text.is_null()).then(|| {
                let copy = CStr::from_ptr(text).to_string_lossy().into_owned();
                (self.0.library.free)(text.cast());
                copy
            })
        }
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.get(name)?.parse().ok()
    }

    /// Tells `News::Is` now, and whenever it changes.
    pub fn follow(&self, name: &str) {
        unsafe { (self.0.library.observe_property)(self.0.player, 0, c(name).as_ptr(), TEXT) };
    }

    /// Ends it, and with it whatever it still does. Nothing else may be called afterwards.
    pub fn end(&self) {
        unsafe {
            let render = self.0.render.replace(null_mut());
            if !render.is_null() {
                (self.0.library.render_context_free)(render);
            }
            (self.0.library.terminate_destroy)(self.0.player);
        }
    }

    /// The room for films. It tells `ready` once one can be shown there: before that, mpv would play only its sound.
    pub fn screen(&self, ready: impl Fn(bool) + 'static) -> Object {
        let area = Object::new(unsafe { gtk_gl_area_new() });
        unsafe { gtk_gl_area_set_auto_render(area.0, 0) };
        let inner = self.0.clone();
        area.on("realize", move |values| {
            let works = inner.begin(&values[0].object());
            ready(works);
            true
        });
        let inner = self.0.clone();
        area.on("unrealize", move |values| {
            let render = inner.render.replace(null_mut());
            if !render.is_null() {
                // SAFETY: what belongs to the graphics chip has to be freed where it was made.
                unsafe {
                    gtk_gl_area_make_current(values[0].object().0);
                    (inner.library.render_context_free)(render);
                }
            }
            true
        });
        let inner = self.0.clone();
        area.on("resize", move |values| {
            inner.size.set((values[1].int(), values[2].int()));
            true
        });
        let inner = self.0.clone();
        area.on("render", move |_| {
            inner.draw();
            true
        });
        area
    }
}

/// How mpv finds the functions of the graphics driver. `data` is eglGetProcAddress.
unsafe extern "C" fn address(data: Ptr, name: *const c_char) -> Ptr {
    // SAFETY: `begin` gives it.
    unsafe { std::mem::transmute::<Ptr, GetAddress>(data)(name) }
}

impl Inner {
    fn begin(self: &Rc<Self>, area: &Object) -> bool {
        // SAFETY: the numbers are those of render.h, the list ends with 0, and mpv copies what is in it.
        let render = unsafe {
            gtk_gl_area_make_current(area.0);
            if !gtk_gl_area_get_error(area.0).is_null() {
                return false;
            }
            let mut start = GlStart { address, data: self.library.get_address as Ptr };
            let display = gdk_display_get_default();
            let on_wayland = g_type_check_instance_is_a(display, gdk_wayland_display_get_type()) != 0;
            let mut params = vec![Param { kind: 1, data: c"opengl".as_ptr().cast_mut().cast() }, Param { kind: 2, data: (&raw mut start).cast() }];
            if on_wayland {
                // With it the graphics chip reads the films.
                params.push(Param { kind: 9, data: gdk_wayland_display_get_wl_display(display) });
            }
            params.push(Param { kind: 0, data: null_mut() });
            let mut render = null_mut();
            if (self.library.render_context_create)(&mut render, self.player, params.as_ptr()) < 0 {
                return false;
            }
            render
        };
        self.render.set(render);
        let (inner, area) = (Rc::downgrade(self), area.clone());
        let Some(bell) = bell(move || {
            let Some(inner) = inner.upgrade().filter(|inner| !inner.render.get().is_null()) else { return };
            // SAFETY: both are there. 1 means that there is a new picture.
            unsafe {
                if (inner.library.render_context_update)(inner.render.get()) & 1 != 0 {
                    gtk_gl_area_queue_render(area.0);
                }
            }
        }) else {
            return false;
        };
        unsafe { (self.library.render_context_set_update_callback)(render, ring, bell) };
        true
    }

    /// Draws the picture of this moment. GTK has made the place for it current.
    fn draw(&self) {
        const BOUND: c_uint = 0x8CA6; // GL_DRAW_FRAMEBUFFER_BINDING
        let (render, (width, height)) = (self.render.get(), self.size.get());
        if render.is_null() || width < 1 || height < 1 {
            return;
        }
        // SAFETY: every OpenGL has glGetIntegerv, and mpv only reads the parameters during the call.
        unsafe {
            let get = (self.library.get_address)(c"glGetIntegerv".as_ptr());
            if get.is_null() {
                return;
            }
            let get = std::mem::transmute::<Ptr, unsafe extern "C" fn(c_uint, *mut c_int)>(get);
            let mut target = GlTarget { buffer: 0, width, height, format: 0 };
            get(BOUND, &mut target.buffer);
            let (mut upside_down, mut wait) = (1 as c_int, 0 as c_int);
            let params = [
                Param { kind: 3, data: (&raw mut target).cast() },
                Param { kind: 4, data: (&raw mut upside_down).cast() },
                Param { kind: 12, data: (&raw mut wait).cast() }, // GTK must not wait for the moment of the picture.
                Param { kind: 0, data: null_mut() },
            ];
            (self.library.render_context_render)(render, params.as_ptr());
        }
    }
}

/// Small marks on a slider, in place of those from before
pub fn set_marks(slider: &Object, places: &[f64]) {
    unsafe {
        gtk_scale_clear_marks(slider.0);
        places.iter().for_each(|place| gtk_scale_add_mark(slider.0, *place, 2, std::ptr::null())); // on top
    }
}

/// Without the pointer in the way of a film
pub fn show_pointer(widget: &Object, show: bool) {
    unsafe { gtk_widget_set_cursor_from_name(widget.0, if show { std::ptr::null() } else { c"none".as_ptr() }) }
}
