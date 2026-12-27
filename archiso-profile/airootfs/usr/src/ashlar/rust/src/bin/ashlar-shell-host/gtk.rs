//! The part of GTK that the shell uses, called directly. Bindings for all of GTK exist, but every
//! tablet would have to download and compile 60 packages for them during an update.
//!
//! All `unsafe` code of the shell is in this file. What keeps it sound:
//!   - `Object` owns one reference, so what it points to exists for as long as it does.
//!   - GTK checks the type of the objects it is given, and only complains when one is wrong.
//!   - Pointers cannot go to another thread, so neither can an `Object`.
//!   - Functions given to GTK are kept until GTK says that it is done with them.
//!
//! A screen's functions must not own the screen, or it can never go away: give them a `Weak`.

use std::cell::{Cell, RefCell};
use std::ffi::{CString, c_char, c_int, c_uint, c_void};
use std::os::fd::RawFd;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::ptr::null_mut;

type Ptr = *mut c_void;
type Notify = unsafe extern "C" fn(Ptr);
type SourceFn = unsafe extern "C" fn(Ptr) -> c_int;

#[repr(C)]
struct Closure {
    flags: u64,
    marshal: Ptr,
    data: Ptr,
    notifiers: Ptr,
}

/// A value that a signal carries
#[repr(C)]
pub struct Value {
    kind: usize,
    data: [u64; 2],
}

#[repr(C)]
struct Point {
    x: f32,
    y: f32,
}

// Before GTK, as it has to be loaded before libwayland-client
#[link(name = "gtk4-layer-shell")]
unsafe extern "C" {
    fn gtk_layer_init_for_window(window: Ptr);
    fn gtk_layer_set_namespace(window: Ptr, name: *const c_char);
    fn gtk_layer_set_layer(window: Ptr, layer: c_int);
    fn gtk_layer_set_anchor(window: Ptr, edge: c_int, on: c_int);
    fn gtk_layer_set_exclusive_zone(window: Ptr, zone: c_int);
    fn gtk_layer_set_keyboard_mode(window: Ptr, mode: c_int);
}

#[link(name = "adwaita-1")]
unsafe extern "C" {
    fn adw_init();
}

#[link(name = "gtk-4")]
unsafe extern "C" {
    fn gtk_init_check() -> c_int;
    fn gdk_display_get_default() -> Ptr;
    fn gdk_display_get_default_seat(display: Ptr) -> Ptr;
    fn gdk_seat_get_keyboard(seat: Ptr) -> Ptr;
    fn gdk_device_get_modifier_state(device: Ptr) -> c_uint;
    fn gdk_frame_clock_get_frame_time(clock: Ptr) -> i64;
    fn gdk_memory_texture_new(width: c_int, height: c_int, format: c_int, bytes: Ptr, stride: usize) -> Ptr;
    fn gdk_texture_new_from_filename(path: *const c_char, error: *mut Ptr) -> Ptr;
    fn gdk_texture_get_width(texture: Ptr) -> c_int;
    fn gdk_texture_get_height(texture: Ptr) -> c_int;
    fn gsk_transform_new() -> Ptr;
    fn gsk_transform_translate(transform: Ptr, point: *const Point) -> Ptr;
    fn gsk_transform_scale(transform: Ptr, x: f32, y: f32) -> Ptr;
    fn gsk_transform_unref(transform: Ptr);

    fn gtk_css_provider_new() -> Ptr;
    fn gtk_css_provider_load_from_string(provider: Ptr, css: *const c_char);
    fn gtk_style_context_add_provider_for_display(display: Ptr, provider: Ptr, priority: c_uint);
    fn gtk_icon_theme_get_for_display(display: Ptr) -> Ptr;
    fn gtk_icon_theme_has_icon(theme: Ptr, name: *const c_char) -> c_int;

    fn gtk_window_new() -> Ptr;
    fn gtk_window_set_title(window: Ptr, title: *const c_char);
    fn gtk_window_set_child(window: Ptr, child: Ptr);
    fn gtk_window_present(window: Ptr);
    fn gtk_window_destroy(window: Ptr);
    fn gtk_window_is_active(window: Ptr) -> c_int;

    fn gtk_widget_add_css_class(widget: Ptr, class: *const c_char);
    fn gtk_widget_remove_css_class(widget: Ptr, class: *const c_char);
    fn gtk_widget_add_controller(widget: Ptr, controller: Ptr);
    fn gtk_widget_add_tick_callback(widget: Ptr, call: unsafe extern "C" fn(Ptr, Ptr, Ptr) -> c_int, data: Ptr, done: Notify) -> c_uint;
    fn gtk_widget_set_margin_top(widget: Ptr, margin: c_int);
    fn gtk_widget_set_margin_bottom(widget: Ptr, margin: c_int);
    fn gtk_widget_set_margin_start(widget: Ptr, margin: c_int);
    fn gtk_widget_set_margin_end(widget: Ptr, margin: c_int);
    fn gtk_widget_set_halign(widget: Ptr, align: c_int);
    fn gtk_widget_set_valign(widget: Ptr, align: c_int);
    fn gtk_widget_set_hexpand(widget: Ptr, expand: c_int);
    fn gtk_widget_set_vexpand(widget: Ptr, expand: c_int);
    fn gtk_widget_set_size_request(widget: Ptr, width: c_int, height: c_int);
    fn gtk_widget_set_overflow(widget: Ptr, overflow: c_int);
    fn gtk_widget_set_visible(widget: Ptr, visible: c_int);
    fn gtk_widget_set_can_target(widget: Ptr, can: c_int);
    fn gtk_widget_set_opacity(widget: Ptr, opacity: f64);
    fn gtk_widget_insert_before(widget: Ptr, parent: Ptr, next: Ptr);

    fn gtk_box_new(orientation: c_int, spacing: c_int) -> Ptr;
    fn gtk_box_append(parent: Ptr, child: Ptr);
    fn gtk_overlay_new() -> Ptr;
    fn gtk_overlay_set_child(overlay: Ptr, child: Ptr);
    fn gtk_overlay_add_overlay(overlay: Ptr, child: Ptr);
    fn gtk_fixed_new() -> Ptr;
    fn gtk_fixed_put(fixed: Ptr, child: Ptr, x: f64, y: f64);
    fn gtk_fixed_set_child_transform(fixed: Ptr, child: Ptr, transform: Ptr);
    fn gtk_label_new(text: *const c_char) -> Ptr;
    fn gtk_label_set_text(label: Ptr, text: *const c_char);
    fn gtk_label_set_xalign(label: Ptr, align: f32);
    fn gtk_label_set_ellipsize(label: Ptr, mode: c_int);
    fn gtk_button_new_with_label(text: *const c_char) -> Ptr;
    fn gtk_picture_new_for_paintable(paintable: Ptr) -> Ptr;
    fn gtk_picture_set_paintable(picture: Ptr, paintable: Ptr);
    fn gtk_picture_set_content_fit(picture: Ptr, fit: c_int);
    fn gtk_image_new_from_file(path: *const c_char) -> Ptr;
    fn gtk_image_new_from_icon_name(name: *const c_char) -> Ptr;
    fn gtk_image_set_pixel_size(image: Ptr, size: c_int);

    fn gtk_event_controller_key_new() -> Ptr;
    fn gtk_event_controller_scroll_new(flags: c_int) -> Ptr;
    fn gtk_event_controller_set_propagation_phase(controller: Ptr, phase: c_int);
    fn gtk_gesture_drag_new() -> Ptr;
    fn gtk_gesture_click_new() -> Ptr;
}

#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn g_object_ref(object: Ptr) -> Ptr;
    fn g_object_ref_sink(object: Ptr) -> Ptr;
    fn g_object_unref(object: Ptr);
    fn g_closure_new_simple(size: c_uint, data: Ptr) -> *mut Closure;
    fn g_closure_set_marshal(closure: *mut Closure, marshal: unsafe extern "C" fn(*mut Closure, *mut Value, c_uint, *const Value, Ptr, Ptr));
    fn g_closure_add_finalize_notifier(closure: *mut Closure, data: Ptr, done: unsafe extern "C" fn(Ptr, *mut Closure));
    fn g_signal_connect_closure(object: Ptr, signal: *const c_char, closure: *mut Closure, after: c_int) -> usize;
    fn g_value_get_double(value: *const Value) -> f64;
    fn g_value_get_uint(value: *const Value) -> c_uint;
    fn g_value_get_flags(value: *const Value) -> c_uint;
    fn g_value_set_boolean(value: *mut Value, to: c_int);
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_main_loop_new(context: Ptr, running: c_int) -> Ptr;
    fn g_main_loop_run(main_loop: Ptr);
    fn g_main_loop_quit(main_loop: Ptr);
    fn g_timeout_add_full(priority: c_int, ms: c_uint, call: SourceFn, data: Ptr, done: Notify) -> c_uint;
    fn g_unix_fd_add_full(priority: c_int, fd: c_int, on: c_uint, call: unsafe extern "C" fn(c_int, c_uint, Ptr) -> c_int, data: Ptr, done: Notify) -> c_uint;
    fn g_unix_signal_add_full(priority: c_int, signal: c_int, call: SourceFn, data: Ptr, done: Notify) -> c_uint;
    fn g_bytes_new(data: *const c_void, size: usize) -> Ptr;
    fn g_bytes_unref(bytes: Ptr);
    fn g_error_free(error: Ptr);
}

unsafe extern "C" {
    fn malloc_trim(keep: usize) -> c_int;
}

/// Text for C, which cannot have a zero in it
fn c(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

fn c_path(path: &Path) -> CString {
    use std::os::unix::ffi::OsStrExt;
    CString::new(path.as_os_str().as_bytes()).unwrap_or_default()
}

/// A mistake in one screen must not end the shell. The message is already in the log.
fn guarded<T>(otherwise: T, run: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(run)).unwrap_or(otherwise)
}

// ---- The main loop ----------------------------------------------------------

type Repeat = RefCell<Box<dyn FnMut() -> bool>>;

fn boxed(call: impl FnMut() -> bool + 'static) -> Ptr {
    let call: Repeat = RefCell::new(Box::new(call));
    Box::into_raw(Box::new(call)).cast()
}

unsafe fn repeat(data: Ptr) -> c_int {
    // SAFETY: `data` comes from boxed(), and drop_repeat has not run yet.
    let call = unsafe { &*data.cast::<Repeat>() };
    c_int::from(guarded(false, || call.borrow_mut()()))
}

unsafe extern "C" fn on_source(data: Ptr) -> c_int {
    unsafe { repeat(data) }
}

unsafe extern "C" fn on_fd(_fd: c_int, _on: c_uint, data: Ptr) -> c_int {
    unsafe { repeat(data) }
}

unsafe extern "C" fn on_tick(_widget: Ptr, clock: Ptr, data: Ptr) -> c_int {
    // SAFETY: GTK gives the clock of the widget.
    FRAME_MS.set(unsafe { gdk_frame_clock_get_frame_time(clock) } as f64 / 1000.0);
    unsafe { repeat(data) }
}

unsafe extern "C" fn drop_repeat(data: Ptr) {
    // SAFETY: GLib calls this once, after the last use.
    drop(unsafe { Box::from_raw(data.cast::<Repeat>()) });
}

thread_local! {
    static FRAME_MS: Cell<f64> = const { Cell::new(0.0) };
}

/// The time of the frame that is being drawn, inside of on_frame
pub fn frame_ms() -> f64 {
    FRAME_MS.get()
}

/// Calls the function every `ms` for as long as it returns true.
pub fn every(ms: u32, call: impl FnMut() -> bool + 'static) {
    unsafe { g_timeout_add_full(0, ms, on_source, boxed(call), drop_repeat) };
}

pub fn once_after(ms: u32, mut call: impl FnMut() + 'static) {
    every(ms, move || {
        call();
        false
    });
}

/// Calls the function whenever there is something to read, for as long as it returns true.
pub fn on_readable(fd: RawFd, call: impl FnMut() -> bool + 'static) {
    unsafe { g_unix_fd_add_full(0, fd, 1 | 8 | 16, on_fd, boxed(call), drop_repeat) };
}

/// Runs until the program is told to stop (SIGTERM, SIGINT).
pub fn run_main_loop() {
    unsafe {
        let main_loop = g_main_loop_new(null_mut(), 0);
        for signal in [2, 15] {
            let quit = move || {
                g_main_loop_quit(main_loop);
                true
            };
            g_unix_signal_add_full(0, signal, on_source, boxed(quit), drop_repeat);
        }
        g_main_loop_run(main_loop);
    }
}

/// Gives freed memory back to the system.
pub fn tidy_memory() {
    unsafe { malloc_trim(0) };
}

/// Starts GTK, the first time. False when there is no screen to draw on.
pub fn start() -> bool {
    thread_local!(static STARTED: Cell<bool> = const { Cell::new(false) });
    if !STARTED.get() && unsafe { gtk_init_check() } != 0 {
        unsafe { adw_init() };
        STARTED.set(true);
    }
    STARTED.get()
}

// ---- Objects ----------------------------------------------------------------

pub struct Object(Ptr);

impl Clone for Object {
    fn clone(&self) -> Self {
        Self(unsafe { g_object_ref(self.0) })
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        unsafe { g_object_unref(self.0) }
    }
}

type Handler = Box<dyn Fn(&[Value]) -> bool>;

unsafe extern "C" fn on_signal(closure: *mut Closure, answer: *mut Value, count: c_uint, values: *const Value, _: Ptr, _: Ptr) {
    const BOOLEAN: usize = 5 << 2; // G_TYPE_BOOLEAN
    // SAFETY: `data` is the handler that Object::on made, and GObject gives `count` values.
    let handled = unsafe {
        let handler = &*(*closure).data.cast::<Handler>();
        let values = std::slice::from_raw_parts(values, count as usize);
        guarded(false, || handler(values))
    };
    if !answer.is_null() && unsafe { (*answer).kind } == BOOLEAN {
        unsafe { g_value_set_boolean(answer, c_int::from(handled)) };
    }
}

unsafe extern "C" fn drop_handler(data: Ptr, _: *mut Closure) {
    // SAFETY: GObject calls this once, when the signal is disconnected.
    drop(unsafe { Box::from_raw(data.cast::<Handler>()) });
}

impl Value {
    pub fn double(&self) -> f64 {
        unsafe { g_value_get_double(self) }
    }
    pub fn uint(&self) -> u32 {
        unsafe { g_value_get_uint(self) }
    }
    pub fn flags(&self) -> u32 {
        unsafe { g_value_get_flags(self) }
    }
}

#[derive(Clone, Copy)]
pub enum Align {
    Start = 1,
    Center = 3,
}

#[derive(Clone, Copy)]
pub enum Fit {
    Fill = 0,
    Cover = 2,
}

impl Object {
    /// A new widget, which belongs to nobody yet
    fn new(widget: Ptr) -> Self {
        assert!(!widget.is_null(), "GTK could not make this");
        Self(unsafe { g_object_ref_sink(widget) })
    }

    /// A new object that already belongs to the caller: everything that is not a widget
    fn owned(object: Ptr) -> Self {
        assert!(!object.is_null(), "GTK could not make this");
        Self(object)
    }

    /// The function gets the values the signal carries, the sender first, and returns whether it
    /// has dealt with it (which matters only for keys and scrolling).
    pub fn on(&self, signal: &str, call: impl Fn(&[Value]) -> bool + 'static) {
        let handler: Handler = Box::new(call);
        let data = Box::into_raw(Box::new(handler)).cast();
        unsafe {
            let closure = g_closure_new_simple(size_of::<Closure>() as c_uint, data);
            g_closure_set_marshal(closure, on_signal);
            g_closure_add_finalize_notifier(closure, data, drop_handler);
            g_signal_connect_closure(self.0, c(signal).as_ptr(), closure, 0);
        }
    }

    // ---- Any widget
    pub fn class(self, class: &str) -> Self {
        self.set_class(class, true);
        self
    }
    pub fn set_class(&self, class: &str, on: bool) {
        let set = if on { gtk_widget_add_css_class } else { gtk_widget_remove_css_class };
        unsafe { set(self.0, c(class).as_ptr()) }
    }
    pub fn margins(self, top: i32, sides: i32, bottom: i32) -> Self {
        unsafe {
            gtk_widget_set_margin_top(self.0, top);
            gtk_widget_set_margin_start(self.0, sides);
            gtk_widget_set_margin_end(self.0, sides);
            gtk_widget_set_margin_bottom(self.0, bottom);
        }
        self
    }
    pub fn halign(self, align: Align) -> Self {
        unsafe { gtk_widget_set_halign(self.0, align as c_int) };
        self
    }
    pub fn valign(self, align: Align) -> Self {
        unsafe { gtk_widget_set_valign(self.0, align as c_int) };
        self
    }
    pub fn centered(self) -> Self {
        self.halign(Align::Center).valign(Align::Center)
    }
    pub fn hexpand(self) -> Self {
        unsafe { gtk_widget_set_hexpand(self.0, 1) };
        self
    }
    pub fn vexpand(self) -> Self {
        unsafe { gtk_widget_set_vexpand(self.0, 1) };
        self
    }
    pub fn size(self, width: i32, height: i32) -> Self {
        unsafe { gtk_widget_set_size_request(self.0, width, height) };
        self
    }
    /// Nothing is drawn outside of the widget.
    pub fn clipped(self) -> Self {
        unsafe { gtk_widget_set_overflow(self.0, 1) };
        self
    }
    /// Shadows and moving children may be drawn outside of the widget. A `fixed` does not allow it by itself.
    pub fn unclipped(self) -> Self {
        unsafe { gtk_widget_set_overflow(self.0, 0) };
        self
    }
    pub fn show(&self, visible: bool) {
        unsafe {
            gtk_widget_set_visible(self.0, c_int::from(visible));
            gtk_widget_set_can_target(self.0, c_int::from(visible));
        }
    }
    pub fn set_opacity(&self, opacity: f64) {
        unsafe { gtk_widget_set_opacity(self.0, opacity) }
    }
    pub fn add_controller(&self, controller: Object) {
        // The widget takes over the caller's reference.
        unsafe { gtk_widget_add_controller(self.0, g_object_ref(controller.0)) }
    }
    /// Calls the function before every frame for as long as it returns true.
    pub fn on_frame(&self, call: impl FnMut() -> bool + 'static) {
        unsafe { gtk_widget_add_tick_callback(self.0, on_tick, boxed(call), drop_repeat) };
    }

    // ---- Boxes and other containers
    pub fn with(self, child: &Object) -> Self {
        unsafe { gtk_box_append(self.0, child.0) };
        self
    }
    pub fn add_overlay(&self, child: &Object) {
        unsafe { gtk_overlay_add_overlay(self.0, child.0) }
    }
    pub fn put(&self, child: &Object) {
        unsafe { gtk_fixed_put(self.0, child.0, 0.0, 0.0) }
    }
    /// Draws the child of a `fixed` after, and so on top of, all others.
    pub fn raise(&self, child: &Object) {
        unsafe { gtk_widget_insert_before(child.0, self.0, null_mut()) }
    }
    pub fn place(&self, child: &Object, x: f64, y: f64, scale_x: f64, scale_y: f64) {
        let point = Point { x: x as f32, y: y as f32 };
        unsafe {
            let moved = gsk_transform_translate(gsk_transform_new(), &point);
            let transform = gsk_transform_scale(moved, scale_x as f32, scale_y as f32);
            gtk_fixed_set_child_transform(self.0, child.0, transform);
            gsk_transform_unref(transform);
        }
    }

    // ---- Labels and pictures
    pub fn set_text(&self, text: &str) {
        unsafe { gtk_label_set_text(self.0, c(text).as_ptr()) }
    }
    /// A label that starts on the left and ends with … when there is no room
    pub fn cut_off(self) -> Self {
        unsafe {
            gtk_label_set_xalign(self.0, 0.0);
            gtk_label_set_ellipsize(self.0, 3);
        }
        self
    }
    pub fn set_picture(&self, texture: &Object) {
        unsafe { gtk_picture_set_paintable(self.0, texture.0) }
    }
    pub fn texture_size(&self) -> (i32, i32) {
        unsafe { (gdk_texture_get_width(self.0), gdk_texture_get_height(self.0)) }
    }

    // ---- Windows
    pub fn set_child(&self, child: &Object) {
        unsafe { gtk_window_set_child(self.0, child.0) }
    }
    pub fn present(&self) {
        unsafe { gtk_window_present(self.0) }
    }
    pub fn is_active(&self) -> bool {
        unsafe { gtk_window_is_active(self.0) != 0 }
    }
    pub fn destroy(&self) {
        unsafe { gtk_window_destroy(self.0) }
    }
}

/// A window over the whole screen, on top of everything, that gets all keys
pub fn screen_window(title: &str, namespace: &str) -> Object {
    unsafe {
        let window = Object::new(gtk_window_new());
        gtk_window_set_title(window.0, c(title).as_ptr());
        gtk_layer_init_for_window(window.0);
        gtk_layer_set_namespace(window.0, c(namespace).as_ptr());
        gtk_layer_set_layer(window.0, 3); // overlay
        for edge in 0..4 {
            gtk_layer_set_anchor(window.0, edge, 1);
        }
        gtk_layer_set_exclusive_zone(window.0, -1);
        gtk_layer_set_keyboard_mode(window.0, 1); // exclusive
        window
    }
}

pub fn row(spacing: i32) -> Object {
    Object::new(unsafe { gtk_box_new(0, spacing) })
}

pub fn column(spacing: i32) -> Object {
    Object::new(unsafe { gtk_box_new(1, spacing) })
}

/// Things on top of each other. The first decides the size.
pub fn overlay(child: &Object) -> Object {
    let overlay = Object::new(unsafe { gtk_overlay_new() });
    unsafe { gtk_overlay_set_child(overlay.0, child.0) };
    overlay
}

pub fn fixed() -> Object {
    Object::new(unsafe { gtk_fixed_new() })
}

pub fn label(text: &str) -> Object {
    Object::new(unsafe { gtk_label_new(c(text).as_ptr()) })
}

pub fn button(text: &str) -> Object {
    Object::new(unsafe { gtk_button_new_with_label(c(text).as_ptr()) })
}

pub fn picture(texture: &Object, fit: Fit) -> Object {
    let picture = Object::new(unsafe { gtk_picture_new_for_paintable(texture.0) });
    unsafe { gtk_picture_set_content_fit(picture.0, fit as c_int) };
    picture
}

/// The icon in this file, or with this name in the icon theme. None when there is no such icon.
pub fn icon(name: &str, size: i32) -> Option<Object> {
    let from_file = |path: &Path| Object::new(unsafe { gtk_image_new_from_file(c_path(path).as_ptr()) });
    let theme = unsafe { gtk_icon_theme_get_for_display(gdk_display_get_default()) };
    let in_theme = |name: &str| (unsafe { gtk_icon_theme_has_icon(theme, c(name).as_ptr()) } != 0).then(|| c(name));
    let path = Path::new(name);
    let image = if path.is_absolute() {
        path.is_file().then(|| from_file(path))?
    } else if let Some(name) = in_theme(name).or_else(|| in_theme(&name.to_lowercase())) {
        Object::new(unsafe { gtk_image_new_from_icon_name(name.as_ptr()) })
    } else {
        from_file(&ashlar_native::apps::icon_file(name)?)
    };
    unsafe { gtk_image_set_pixel_size(image.0, size) };
    Some(image)
}

pub fn texture_from_file(path: &Path) -> Option<Object> {
    let mut error = null_mut();
    let texture = unsafe { gdk_texture_new_from_filename(c_path(path).as_ptr(), &mut error) };
    if !error.is_null() {
        unsafe { g_error_free(error) };
    }
    (!texture.is_null()).then_some(Object(texture))
}

/// A texture of premultiplied RGBA pixels. None when there are too few or too many.
pub fn texture_from_pixels(width: usize, height: usize, pixels: &[u8]) -> Option<Object> {
    if width == 0 || height == 0 || width > 16384 || height > 16384 || pixels.len() != width * height * 4 {
        return None;
    }
    unsafe {
        let bytes = g_bytes_new(pixels.as_ptr().cast(), pixels.len());
        let texture = gdk_memory_texture_new(width as c_int, height as c_int, 2, bytes, width * 4);
        g_bytes_unref(bytes);
        (!texture.is_null()).then_some(Object(texture))
    }
}

// ---- Input ------------------------------------------------------------------

/// Sees keys before the widgets do.
pub fn key_controller() -> Object {
    let controller = Object::owned(unsafe { gtk_event_controller_key_new() });
    unsafe { gtk_event_controller_set_propagation_phase(controller.0, 1) };
    controller
}

/// Scrolling up and down, a step at a time
pub fn scroll_controller() -> Object {
    Object::owned(unsafe { gtk_event_controller_scroll_new(1 | 4) })
}

pub fn drag_gesture() -> Object {
    Object::owned(unsafe { gtk_gesture_drag_new() })
}

pub fn click_gesture() -> Object {
    Object::owned(unsafe { gtk_gesture_click_new() })
}

/// The Shift, Super and other such keys that are down now
pub fn modifiers() -> u32 {
    unsafe {
        let seat = gdk_display_get_default_seat(gdk_display_get_default());
        let keyboard = if seat.is_null() { null_mut() } else { gdk_seat_get_keyboard(seat) };
        if keyboard.is_null() { 0 } else { gdk_device_get_modifier_state(keyboard) }
    }
}

// ---- Style ------------------------------------------------------------------

/// A style sheet for the whole shell
pub struct Style(Object);

impl Style {
    /// A higher priority wins: 600 is for the screens, 800 for the theme and the user's own changes.
    pub fn new(priority: u32) -> Self {
        let provider = Object::owned(unsafe { gtk_css_provider_new() });
        unsafe { gtk_style_context_add_provider_for_display(gdk_display_get_default(), provider.0, priority) };
        Self(provider)
    }

    pub fn load(&self, css: &str) {
        unsafe { gtk_css_provider_load_from_string(self.0.0, c(css).as_ptr()) }
    }
}

