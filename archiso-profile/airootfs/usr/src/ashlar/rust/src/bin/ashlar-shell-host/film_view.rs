//! The room that films are shown in, only for `ashlar-player`. What plays is `engine.rs`: this takes its pictures when their
//! time has come, and the words on them.

use super::*;
use ashlar_native::engine::{Engine, News, Picture, Points};
use ashlar_native::png::from_library;
use ashlar_native::subtitles::Drawn;

unsafe extern "C" {
    fn setlocale(what: c_int, name: *const c_char) -> *const c_char;
}

#[link(name = "gtk-4")]
unsafe extern "C" {
    fn gtk_scale_add_mark(scale: Ptr, at: f64, side: c_int, text: *const c_char);
    fn gtk_scale_clear_marks(scale: Ptr);
    fn gtk_widget_set_cursor_from_name(widget: Ptr, name: *const c_char);
    fn gtk_widget_get_mapped(widget: Ptr) -> c_int;
    fn gtk_snapshot_new() -> Ptr;
    fn gtk_snapshot_append_texture(snapshot: Ptr, texture: Ptr, place: *const [f32; 4]);
    fn gtk_snapshot_translate(snapshot: Ptr, by: *const [f32; 2]);
    fn gtk_snapshot_rotate(snapshot: Ptr, degrees: f32);
    fn gtk_snapshot_save(snapshot: Ptr);
    fn gtk_snapshot_restore(snapshot: Ptr);
    fn gtk_snapshot_free_to_paintable(snapshot: Ptr, size: *const [f32; 2]) -> Ptr;
    fn g_bytes_new_with_free_func(data: *const c_void, size: usize, free: Notify, with: Ptr) -> Ptr;
}

// Newer than the oldest GTK that AshlarOS can be built with, so they are looked for when they are needed.
macro_rules! library {
    ($($name:ident: fn($($kind:ty),*) $(-> $answer:ty)?;)*) => {
        struct Library { $($name: unsafe extern "C" fn($($kind),*) $(-> $answer)?,)* }

        impl Library {
            fn open() -> Option<Self> {
                Some(Self {
                    $($name: {
                        let found = from_library(c"libgtk-4.so.1", &CString::new(stringify!($name)).ok()?)?;
                        // SAFETY: the types are those of GDK's headers.
                        unsafe { std::mem::transmute::<Ptr, unsafe extern "C" fn($($kind),*) $(-> $answer)?>(found) }
                    },)*
                })
            }
        }
    };
}

library! {
    gdk_cicp_params_new: fn() -> Ptr;
    gdk_cicp_params_set_color_primaries: fn(Ptr, c_uint);
    gdk_cicp_params_set_transfer_function: fn(Ptr, c_uint);
    gdk_cicp_params_set_matrix_coefficients: fn(Ptr, c_uint);
    gdk_cicp_params_set_range: fn(Ptr, c_int);
    gdk_cicp_params_build_color_state: fn(Ptr, *mut Ptr) -> Ptr;
    gdk_color_state_unref: fn(Ptr);
    gdk_dmabuf_texture_builder_new: fn() -> Ptr;
    gdk_dmabuf_texture_builder_set_display: fn(Ptr, Ptr);
    gdk_dmabuf_texture_builder_set_width: fn(Ptr, c_uint);
    gdk_dmabuf_texture_builder_set_height: fn(Ptr, c_uint);
    gdk_dmabuf_texture_builder_set_fourcc: fn(Ptr, u32);
    gdk_dmabuf_texture_builder_set_modifier: fn(Ptr, u64);
    gdk_dmabuf_texture_builder_set_n_planes: fn(Ptr, c_uint);
    gdk_dmabuf_texture_builder_set_fd: fn(Ptr, c_uint, c_int);
    gdk_dmabuf_texture_builder_set_stride: fn(Ptr, c_uint, c_uint);
    gdk_dmabuf_texture_builder_set_offset: fn(Ptr, c_uint, c_uint);
    gdk_dmabuf_texture_builder_set_color_state: fn(Ptr, Ptr);
    gdk_dmabuf_texture_builder_build: fn(Ptr, Notify, Ptr, *mut Ptr) -> Ptr;
    gdk_memory_texture_builder_new: fn() -> Ptr;
    gdk_memory_texture_builder_set_bytes: fn(Ptr, Ptr);
    gdk_memory_texture_builder_set_format: fn(Ptr, c_int);
    gdk_memory_texture_builder_set_width: fn(Ptr, c_int);
    gdk_memory_texture_builder_set_height: fn(Ptr, c_int);
    gdk_memory_texture_builder_set_stride_for_plane: fn(Ptr, c_uint, usize);
    gdk_memory_texture_builder_set_offset: fn(Ptr, c_uint, usize);
    gdk_memory_texture_builder_set_color_state: fn(Ptr, Ptr);
    gdk_memory_texture_builder_build: fn(Ptr) -> Ptr;
}

unsafe extern "C" fn drop_box<T>(what: Ptr) {
    // SAFETY: it is the box that was given away with this.
    drop(unsafe { Box::from_raw(what.cast::<T>()) });
}

impl Library {
    /// What its numbers for colors mean. None for what GDK does not know.
    unsafe fn colors(&self, [primaries, transfer, matrix, range]: [u32; 4]) -> Option<Ptr> {
        unsafe {
            let about = (self.gdk_cicp_params_new)();
            (self.gdk_cicp_params_set_color_primaries)(about, primaries);
            (self.gdk_cicp_params_set_transfer_function)(about, transfer);
            (self.gdk_cicp_params_set_matrix_coefficients)(about, matrix);
            (self.gdk_cicp_params_set_range)(about, range as c_int);
            let mut error = null_mut();
            let colors = (self.gdk_cicp_params_build_color_state)(about, &mut error);
            if !error.is_null() {
                g_error_free(error);
            }
            g_object_unref(about);
            (!colors.is_null()).then_some(colors)
        }
    }

    /// None when the graphics chip cannot show it.
    fn texture(&self, picture: Picture) -> Option<Object> {
        let (width, height) = picture.size;
        // SAFETY: GDK keeps what it needs, and gives the picture back when the texture is gone.
        unsafe {
            let [primaries, transfer, matrix, range] = picture.colors;
            let colors = self.colors([primaries, transfer, matrix, range]).or_else(|| self.colors([1, transfer, 1, range])).or_else(|| self.colors([1, 1, 1, range]))?;
            let texture = match picture.points {
                Points::Chip { frame, planes, kind } => {
                    let new = (self.gdk_dmabuf_texture_builder_new)();
                    (self.gdk_dmabuf_texture_builder_set_display)(new, gdk_display_get_default());
                    (self.gdk_dmabuf_texture_builder_set_width)(new, width as c_uint);
                    (self.gdk_dmabuf_texture_builder_set_height)(new, height as c_uint);
                    (self.gdk_dmabuf_texture_builder_set_fourcc)(new, u32::from_le_bytes(kind));
                    (self.gdk_dmabuf_texture_builder_set_modifier)(new, planes[0].modifier);
                    (self.gdk_dmabuf_texture_builder_set_n_planes)(new, 2);
                    for (number, plane) in (0..).zip(planes) {
                        (self.gdk_dmabuf_texture_builder_set_fd)(new, number, plane.file);
                        (self.gdk_dmabuf_texture_builder_set_stride)(new, number, plane.pitch);
                        (self.gdk_dmabuf_texture_builder_set_offset)(new, number, plane.offset);
                    }
                    (self.gdk_dmabuf_texture_builder_set_color_state)(new, colors);
                    let (mut error, frame) = (null_mut(), Box::into_raw(Box::new(frame)).cast());
                    let texture = (self.gdk_dmabuf_texture_builder_build)(new, drop_box::<ashlar_native::ffmpeg::Frame>, frame, &mut error);
                    if texture.is_null() {
                        drop_box::<ashlar_native::ffmpeg::Frame>(frame);
                    }
                    if !error.is_null() {
                        g_error_free(error);
                    }
                    g_object_unref(new);
                    texture
                }
                Points::Memory { format, planes, bytes } => {
                    let new = (self.gdk_memory_texture_builder_new)();
                    let (data, size) = (bytes.as_ptr().cast(), bytes.len());
                    let bytes = g_bytes_new_with_free_func(data, size, drop_box::<Vec<u8>>, Box::into_raw(Box::new(bytes)).cast());
                    (self.gdk_memory_texture_builder_set_format)(new, format);
                    (self.gdk_memory_texture_builder_set_width)(new, width as c_int);
                    (self.gdk_memory_texture_builder_set_height)(new, height as c_int);
                    (self.gdk_memory_texture_builder_set_bytes)(new, bytes);
                    for (number, (offset, stride)) in (0..).zip(planes) {
                        (self.gdk_memory_texture_builder_set_offset)(new, number, offset);
                        (self.gdk_memory_texture_builder_set_stride_for_plane)(new, number, stride);
                    }
                    (self.gdk_memory_texture_builder_set_color_state)(new, colors);
                    let texture = (self.gdk_memory_texture_builder_build)(new);
                    g_bytes_unref(bytes);
                    g_object_unref(new);
                    texture
                }
            };
            (self.gdk_color_state_unref)(colors);
            (!texture.is_null()).then_some(Object(texture))
        }
    }
}

/// What is on the screen now
struct Shown {
    texture: Object,
    /// As wide and high as it has to look, before it is turned, and how far it is turned
    looks: (f64, f64),
    turn: i32,
}

struct View {
    engine: Engine,
    library: Option<Library>,
    picture: Object,
    shown: RefCell<Option<Shown>>,
    words: RefCell<Vec<([f64; 4], Object)>>,
    /// It looks for a new picture whenever the screen is drawn.
    runs: Cell<bool>,
}

/// What plays, with the room for its films. There is one, for as long as the program runs.
#[derive(Clone)]
pub struct Player {
    pub engine: Engine,
    view: Rc<View>,
}

impl Player {
    /// None when ffmpeg is missing. Call it after `start`: GTK sets the language, in which numbers can have a comma.
    pub fn new(news: impl Fn(News) + 'static) -> Option<Player> {
        const NUMBERS: c_int = 1; // LC_NUMERIC
        unsafe { setlocale(NUMBERS, c"C".as_ptr()) };
        let view: Rc<RefCell<Weak<View>>> = Rc::default();
        let room = view.clone();
        let line = line(move |(one, number): (News, u64)| {
            let room = room.borrow().upgrade();
            // What was still on its way from the song before is not for this one.
            if room.as_ref().is_some_and(|room| room.engine.is_at(number)) {
                match (one, room) {
                    (News::Picture, Some(room)) => room.run(),
                    (one, _) => guarded((), || news(one)),
                }
            }
            true
        })
        .ok()?;
        let engine = Engine::new(move |news, number| line.send((news, number)))?;
        let picture = picture_empty(Fit::Contain);
        let all = Rc::new(View {
            engine: engine.clone(),
            library: Library::open(),
            picture,
            shown: RefCell::new(None),
            words: RefCell::default(),
            runs: Cell::new(false),
        });
        view.replace(Rc::downgrade(&all));
        Some(Player { engine, view: all })
    }

    /// The room for films
    pub fn screen(&self) -> Object {
        let again = Rc::downgrade(&self.view);
        self.view.picture.on("map", move |_| {
            if let Some(view) = again.upgrade() {
                view.run();
            }
            true
        });
        self.view.picture.clone()
    }

    pub fn load(&self, address: &Path, start: f64, film: bool, album: bool) {
        self.view.forget();
        self.engine.load(address, start, film, album);
    }

    pub fn stop(&self) {
        self.engine.stop();
        self.view.forget();
    }

    pub fn pause(&self, pause: bool) {
        self.engine.pause(pause);
        self.view.run();
    }
}

impl View {
    fn forget(&self) {
        self.shown.take();
        self.words.take();
        self.picture.no_picture();
    }

    /// Looks for pictures until there are no more for now, so that nothing is drawn in a pause.
    fn run(self: &Rc<Self>) {
        if self.runs.replace(true) {
            return;
        }
        let me = Rc::downgrade(self);
        self.picture.on_frame(move || {
            let Some(view) = me.upgrade() else { return false };
            view.step();
            let goes_on = view.engine.moves() && unsafe { gtk_widget_get_mapped(view.picture.0) } != 0;
            view.runs.set(goes_on);
            goes_on
        });
    }

    fn step(&self) {
        let mut new = false;
        if let Some(picture) = self.engine.picture() {
            let (looks, turn, on_chip) = (picture.looks, picture.turn, matches!(picture.points, Points::Chip { .. }));
            match self.library.as_ref().and_then(|library| library.texture(picture)) {
                Some(texture) => {
                    self.shown.replace(Some(Shown { texture, looks, turn }));
                    new = true;
                }
                None if on_chip => self.engine.without_chip(),
                None => {}
            }
        }
        let shown = self.shown.borrow();
        let Some(shown) = &*shown else { return };
        let (width, height) = if shown.turn % 180 == 0 { shown.looks } else { (shown.looks.1, shown.looks.0) };
        // The words are drawn as large as they are seen, so they are always sharp.
        let (room, dots) = ((f64::from(self.picture.width()), f64::from(self.picture.height())), dots_per_point(&self.picture));
        let fits = (room.0 / width).min(room.1 / height) * dots;
        if let Some(words) = self.engine.words(((width * fits) as i32, (height * fits) as i32)) {
            let texture = |one: Drawn| Some((one.place, texture_from_pixels(one.size.0, one.size.1, &one.pixels)?));
            self.words.replace(words.into_iter().filter_map(texture).collect());
            new = true;
        }
        if new {
            self.draw(shown, (width, height));
        }
    }

    fn draw(&self, shown: &Shown, (width, height): (f64, f64)) {
        let words = self.words.borrow();
        if words.is_empty() && shown.turn == 0 && shown.looks.0 == f64::from(shown.texture.texture_size().0) {
            return self.picture.set_picture(&shown.texture);
        }
        let part = |place: [f64; 4]| place.map(|number| number as f32);
        // SAFETY: the snapshot takes what it needs, and is freed with the last call.
        unsafe {
            let snapshot = gtk_snapshot_new();
            gtk_snapshot_save(snapshot);
            gtk_snapshot_translate(snapshot, &[width as f32 / 2.0, height as f32 / 2.0]);
            gtk_snapshot_rotate(snapshot, shown.turn as f32);
            let (w, h) = shown.looks;
            gtk_snapshot_append_texture(snapshot, shown.texture.0, &part([-w / 2.0, -h / 2.0, w, h]));
            gtk_snapshot_restore(snapshot);
            for ([x, y, w, h], texture) in words.iter() {
                gtk_snapshot_append_texture(snapshot, texture.0, &part([x * width, y * height, w * width, h * height]));
            }
            let all = gtk_snapshot_free_to_paintable(snapshot, &[width as f32, height as f32]);
            if !all.is_null() {
                self.picture.set_picture(&Object(all));
            }
        }
    }
}

/// 1.5 on the Surface. GTK 4.12 knows it.
fn dots_per_point(widget: &Object) -> f64 {
    unsafe extern "C" {
        fn gtk_widget_get_native(widget: Ptr) -> Ptr;
        fn gtk_native_get_surface(native: Ptr) -> Ptr;
        fn gdk_surface_get_scale(surface: Ptr) -> f64;
    }
    unsafe {
        let native = gtk_widget_get_native(widget.0);
        let surface = if native.is_null() { native } else { gtk_native_get_surface(native) };
        if surface.is_null() { 1.0 } else { gdk_surface_get_scale(surface) }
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
