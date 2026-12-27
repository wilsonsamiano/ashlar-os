//! The part of GTK that the shell uses, called directly. Bindings for all of GTK exist, but every
//! tablet would have to download and compile 60 packages for them during an update.
//!
//! All `unsafe` code of the shell is in this file. What keeps it sound:
//!   - `Object` owns one reference, so what it points to exists for as long as it does.
//!   - GTK checks the type of the objects it is given, and only complains when one is wrong.
//!   - Pointers cannot go to another thread, so neither can an `Object`.
//!   - Functions given to GTK are kept until GTK says that it is done with them.
//!
//! A screen's functions must not own the screen, or it can never go away: see `Screen`.

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::ptr::null_mut;
use std::rc::{Rc, Weak};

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
    fn gtk_layer_set_margin(window: Ptr, edge: c_int, margin: c_int);
    fn gtk_layer_set_anchor(window: Ptr, edge: c_int, on: c_int);
    fn gtk_layer_auto_exclusive_zone_enable(window: Ptr);
    fn gtk_layer_set_exclusive_zone(window: Ptr, zone: c_int);
    fn gtk_layer_set_keyboard_mode(window: Ptr, mode: c_int);
}

#[link(name = "adwaita-1")]
unsafe extern "C" {
    fn adw_init();
    fn adw_carousel_new() -> Ptr;
    fn adw_carousel_append(carousel: Ptr, child: Ptr);
    fn adw_carousel_get_nth_page(carousel: Ptr, page: c_uint) -> Ptr;
    fn adw_carousel_scroll_to(carousel: Ptr, child: Ptr, animate: c_int);
    fn adw_carousel_set_allow_scroll_wheel(carousel: Ptr, allow: c_int);
}

#[link(name = "gtk-4")]
unsafe extern "C" {
    fn gtk_init_check() -> c_int;
    fn gdk_display_get_default() -> Ptr;
    fn gdk_display_get_default_seat(display: Ptr) -> Ptr;
    fn gdk_display_get_monitors(display: Ptr) -> Ptr;
    fn gdk_monitor_get_geometry(monitor: Ptr, area: *mut [c_int; 4]);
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
    fn gtk_style_context_remove_provider_for_display(display: Ptr, provider: Ptr);
    fn gtk_style_context_add_provider_for_display(display: Ptr, provider: Ptr, priority: c_uint);
    fn gtk_icon_theme_get_for_display(display: Ptr) -> Ptr;
    fn gtk_icon_theme_has_icon(theme: Ptr, name: *const c_char) -> c_int;

    fn gtk_window_new() -> Ptr;
    fn gtk_window_set_title(window: Ptr, title: *const c_char);
    fn gtk_window_set_child(window: Ptr, child: Ptr);
    fn gtk_window_present(window: Ptr);
    fn gtk_window_destroy(window: Ptr);
    fn gtk_window_is_active(window: Ptr) -> c_int;
    fn gtk_window_set_focus(window: Ptr, widget: Ptr);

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
    fn gtk_widget_set_tooltip_text(widget: Ptr, text: *const c_char);
    fn gtk_widget_grab_focus(widget: Ptr) -> c_int;
    fn gtk_widget_insert_before(widget: Ptr, parent: Ptr, next: Ptr);

    fn gtk_box_new(orientation: c_int, spacing: c_int) -> Ptr;
    fn gtk_box_append(parent: Ptr, child: Ptr);
    fn gtk_box_remove(parent: Ptr, child: Ptr);
    fn gtk_widget_set_sensitive(widget: Ptr, sensitive: c_int);
    fn gtk_separator_new(orientation: c_int) -> Ptr;
    fn gtk_switch_new() -> Ptr;
    fn gtk_switch_set_active(switch: Ptr, on: c_int);
    fn gtk_switch_get_active(switch: Ptr) -> c_int;
    fn gtk_revealer_new() -> Ptr;
    fn gtk_revealer_set_child(revealer: Ptr, child: Ptr);
    fn gtk_revealer_set_reveal_child(revealer: Ptr, reveal: c_int);
    fn gtk_revealer_get_reveal_child(revealer: Ptr) -> c_int;
    fn gtk_password_entry_new() -> Ptr;
    fn gtk_password_entry_set_show_peek_icon(entry: Ptr, show: c_int);
    fn gtk_editable_set_text(entry: Ptr, text: *const c_char);
    fn gtk_spinner_new() -> Ptr;
    fn gtk_spinner_set_spinning(spinner: Ptr, spinning: c_int);
    fn gtk_scale_new_with_range(orientation: c_int, least: f64, most: f64, step: f64) -> Ptr;
    fn gtk_range_set_value(range: Ptr, value: f64);
    fn gtk_range_get_value(range: Ptr) -> f64;
    fn gtk_calendar_new() -> Ptr;
    fn gtk_calendar_select_day(calendar: Ptr, date: Ptr);
    fn gtk_scrolled_window_set_propagate_natural_height(scroller: Ptr, propagate: c_int);
    fn gtk_scrolled_window_set_max_content_height(scroller: Ptr, height: c_int);
    fn gtk_label_set_justify(label: Ptr, how: c_int);
    fn gtk_button_new_from_icon_name(name: *const c_char) -> Ptr;
    fn gtk_button_set_icon_name(button: Ptr, name: *const c_char);
    fn gtk_gesture_set_state(gesture: Ptr, state: c_int) -> c_int;
    fn gtk_gesture_single_set_button(gesture: Ptr, button: c_uint);
    fn gtk_box_set_homogeneous(parent: Ptr, same: c_int);
    fn gtk_orientable_set_orientation(widget: Ptr, orientation: c_int);
    fn gtk_scrolled_window_new() -> Ptr;
    fn gtk_scrolled_window_set_policy(scroller: Ptr, across: c_int, down: c_int);
    fn gtk_scrolled_window_set_child(scroller: Ptr, child: Ptr);
    fn gtk_scrolled_window_get_vadjustment(scroller: Ptr) -> Ptr;
    fn gtk_viewport_get_type() -> usize;
    fn gtk_viewport_scroll_to(viewport: Ptr, child: Ptr, how: Ptr);
    fn gtk_widget_get_ancestor(widget: Ptr, kind: usize) -> Ptr;
    fn gtk_adjustment_get_value(adjustment: Ptr) -> f64;
    fn gtk_adjustment_set_value(adjustment: Ptr, value: f64);
    fn gtk_adjustment_get_upper(adjustment: Ptr) -> f64;
    fn gtk_adjustment_get_page_size(adjustment: Ptr) -> f64;
    fn gtk_overlay_new() -> Ptr;
    fn gtk_scrolled_window_set_propagate_natural_width(scroller: Ptr, propagate: c_int);
    fn gtk_stack_new() -> Ptr;
    fn gtk_stack_add_child(stack: Ptr, child: Ptr) -> Ptr;
    fn gtk_stack_set_hhomogeneous(stack: Ptr, same: c_int);
    fn gtk_stack_set_transition_duration(stack: Ptr, ms: c_uint);
    fn gtk_stack_set_transition_type(stack: Ptr, kind: c_int);
    fn gtk_stack_set_visible_child(stack: Ptr, child: Ptr);
    fn gtk_widget_compute_point(widget: Ptr, target: Ptr, point: *const Point, result: *mut Point) -> c_int;
    fn gtk_widget_get_width(widget: Ptr) -> c_int;
    fn gtk_widget_set_name(widget: Ptr, name: *const c_char);
    fn gtk_overlay_set_child(overlay: Ptr, child: Ptr);
    fn gtk_overlay_add_overlay(overlay: Ptr, child: Ptr);
    fn gtk_fixed_new() -> Ptr;
    fn gtk_fixed_put(fixed: Ptr, child: Ptr, x: f64, y: f64);
    fn gtk_fixed_remove(fixed: Ptr, child: Ptr);
    fn gtk_fixed_set_child_transform(fixed: Ptr, child: Ptr, transform: Ptr);
    fn gtk_label_new(text: *const c_char) -> Ptr;
    fn gtk_label_set_text(label: Ptr, text: *const c_char);
    fn gtk_label_set_xalign(label: Ptr, align: f32);
    fn gtk_label_set_ellipsize(label: Ptr, mode: c_int);
    fn gtk_label_set_wrap(label: Ptr, wrap: c_int);
    fn gtk_label_set_max_width_chars(label: Ptr, chars: c_int);
    fn gtk_button_new() -> Ptr;
    fn gtk_button_new_with_label(text: *const c_char) -> Ptr;
    fn gtk_button_set_child(button: Ptr, child: Ptr);
    fn gtk_button_set_label(button: Ptr, text: *const c_char);
    fn gtk_toggle_button_new_with_label(text: *const c_char) -> Ptr;
    fn gtk_toggle_button_set_active(button: Ptr, on: c_int);
    fn gtk_toggle_button_get_active(button: Ptr) -> c_int;
    fn gtk_search_entry_new() -> Ptr;
    fn gtk_search_entry_set_placeholder_text(entry: Ptr, text: *const c_char);
    fn gtk_search_entry_set_key_capture_widget(entry: Ptr, widget: Ptr);
    fn gtk_editable_get_text(entry: Ptr) -> *const c_char;
    fn gtk_entry_new() -> Ptr;
    fn gtk_entry_set_placeholder_text(entry: Ptr, text: *const c_char);
    fn gtk_check_button_new_with_label(label: *const c_char) -> Ptr;
    fn gtk_check_button_get_active(button: Ptr) -> c_int;
    fn gtk_check_button_set_active(button: Ptr, active: c_int);
    fn gtk_drop_down_new_from_strings(strings: *const *const c_char) -> Ptr;
    fn gtk_drop_down_get_selected(list: Ptr) -> c_uint;
    fn gtk_drop_down_set_selected(list: Ptr, position: c_uint);
    fn gtk_progress_bar_new() -> Ptr;
    fn gtk_progress_bar_set_fraction(bar: Ptr, fraction: f64);
    fn gtk_text_view_new() -> Ptr;
    fn gtk_text_view_set_editable(view: Ptr, editable: c_int);
    fn gtk_text_view_set_cursor_visible(view: Ptr, visible: c_int);
    fn gtk_text_view_set_wrap_mode(view: Ptr, mode: c_int);
    fn gtk_text_view_get_buffer(view: Ptr) -> Ptr;
    fn gtk_text_view_scroll_to_mark(view: Ptr, mark: Ptr, margin: f64, align: c_int, x: f64, y: f64);
    fn gtk_text_buffer_set_text(buffer: Ptr, text: *const c_char, size: c_int);
    fn gtk_text_buffer_get_insert(buffer: Ptr) -> Ptr;
    fn gtk_picture_new_for_paintable(paintable: Ptr) -> Ptr;
    fn gtk_picture_set_paintable(picture: Ptr, paintable: Ptr);
    fn gtk_picture_set_content_fit(picture: Ptr, fit: c_int);
    fn gtk_image_new_from_file(path: *const c_char) -> Ptr;
    fn gtk_image_new_from_icon_name(name: *const c_char) -> Ptr;
    fn gtk_image_set_from_icon_name(image: Ptr, name: *const c_char);
    fn gtk_image_set_pixel_size(image: Ptr, size: c_int);

    fn gtk_event_controller_key_new() -> Ptr;
    fn gtk_event_controller_focus_new() -> Ptr;
    fn gtk_event_controller_scroll_new(flags: c_int) -> Ptr;
    fn gtk_event_controller_set_propagation_phase(controller: Ptr, phase: c_int);
    fn gtk_gesture_drag_new() -> Ptr;
    fn gtk_gesture_click_new() -> Ptr;
    fn gtk_gesture_long_press_new() -> Ptr;
}

#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn g_object_set(object: Ptr, property: *const c_char, ...);
    fn g_object_ref(object: Ptr) -> Ptr;
    fn g_object_ref_sink(object: Ptr) -> Ptr;
    fn g_object_unref(object: Ptr);
    fn g_closure_new_simple(size: c_uint, data: Ptr) -> *mut Closure;
    fn g_closure_set_marshal(closure: *mut Closure, marshal: unsafe extern "C" fn(*mut Closure, *mut Value, c_uint, *const Value, Ptr, Ptr));
    fn g_closure_add_finalize_notifier(closure: *mut Closure, data: Ptr, done: unsafe extern "C" fn(Ptr, *mut Closure));
    fn g_signal_connect_closure(object: Ptr, signal: *const c_char, closure: *mut Closure, after: c_int) -> usize;
    fn g_signal_handler_disconnect(object: Ptr, handler: usize);
    fn g_value_get_object(value: *const Value) -> Ptr;
    fn g_value_get_enum(value: *const Value) -> c_int;
    fn g_value_get_double(value: *const Value) -> f64;
    fn g_value_get_uint(value: *const Value) -> c_uint;
    fn g_value_get_flags(value: *const Value) -> c_uint;
    fn g_value_set_boolean(value: *mut Value, to: c_int);
}

#[link(name = "gio-2.0")]
unsafe extern "C" {
    fn g_list_model_get_item(list: Ptr, position: c_uint) -> Ptr;
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_date_time_new_local(year: c_int, month: c_int, day: c_int, hour: c_int, minute: c_int, seconds: f64) -> Ptr;
    fn g_date_time_unref(time: Ptr);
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

/// Does the work on another thread, and then calls `done` with the result here.
pub fn in_background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || send.send(work()));
    let mut done = Some(done);
    every(50, move || match receive.try_recv() {
        Ok(result) => {
            if let Some(done) = done.take() {
                done(result);
            }
            false
        }
        Err(error) => error == std::sync::mpsc::TryRecvError::Empty,
    });
}

/// Brings what other threads have to say to this one.
pub struct Line<T> {
    messages: std::sync::mpsc::Sender<T>,
    bell: std::sync::Arc<UnixStream>,
}

impl<T> Clone for Line<T> {
    fn clone(&self) -> Self {
        Self { messages: self.messages.clone(), bell: self.bell.clone() }
    }
}

impl<T> Line<T> {
    pub fn send(&self, message: T) {
        if self.messages.send(message).is_ok() {
            // When it is full there is enough to wake up for.
            let _ = (&*self.bell).write(&[1]);
        }
    }
}

/// `receive` gets every message, on this thread, until the last copy of the line is gone or it returns false.
pub fn line<T: 'static>(mut receive: impl FnMut(T) -> bool + 'static) -> std::io::Result<Line<T>> {
    let (send, messages) = std::sync::mpsc::channel();
    let (bell, mut rung) = UnixStream::pair()?;
    bell.set_nonblocking(true)?;
    rung.set_nonblocking(true)?;
    on_readable(rung.as_raw_fd(), move || {
        let more = !matches!(rung.read(&mut [0; 256]), Ok(0));
        while let Ok(message) = messages.try_recv() {
            if !receive(message) {
                return false;
            }
        }
        more
    });
    Ok(Line { messages: send, bell: std::sync::Arc::new(bell) })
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
    /// The widget or gesture that sent the signal, as the first value
    pub fn object(&self) -> Object {
        Object(unsafe { g_object_ref(g_value_get_object(self)) })
    }
    pub fn enumeration(&self) -> i32 {
        unsafe { g_value_get_enum(self) }
    }
    pub fn flags(&self) -> u32 {
        unsafe { g_value_get_flags(self) }
    }
}

#[derive(Clone, Copy)]
pub enum Align {
    Start = 1,
    End = 2,
    Center = 3,
}

#[derive(Clone, Copy)]
pub enum Fit {
    Fill = 0,
    Contain = 1,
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
    /// has dealt with it (which matters only for keys and scrolling). The answer is for `off`.
    pub fn on(&self, signal: &str, call: impl Fn(&[Value]) -> bool + 'static) -> usize {
        let handler: Handler = Box::new(call);
        let data = Box::into_raw(Box::new(handler)).cast();
        unsafe {
            let closure = g_closure_new_simple(size_of::<Closure>() as c_uint, data);
            g_closure_set_marshal(closure, on_signal);
            g_closure_add_finalize_notifier(closure, data, drop_handler);
            g_signal_connect_closure(self.0, c(signal).as_ptr(), closure, 0)
        }
    }
    /// Only needed for an object that stays after the function has become useless.
    pub fn off(&self, handler: usize) {
        unsafe { g_signal_handler_disconnect(self.0, handler) }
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
    /// For a style that is only for this widget
    pub fn name(self, name: &str) -> Self {
        unsafe { gtk_widget_set_name(self.0, c(name).as_ptr()) };
        self
    }
    /// Where a place in this widget is in another one, from the left
    pub fn x_in(&self, other: &Object, x: f64, y: f64) -> f64 {
        let (point, mut result) = (Point { x: x as f32, y: y as f32 }, Point { x: x as f32, y: y as f32 });
        unsafe { gtk_widget_compute_point(self.0, other.0, &point, &mut result) };
        f64::from(result.x)
    }
    /// For a gesture: the finger is for this one only, not for what is below or around it.
    pub fn claim(&self) {
        unsafe { gtk_gesture_set_state(self.0, 1) };
    }
    /// How wide it is on the screen, 0 before it is shown
    pub fn width(&self) -> i32 {
        unsafe { gtk_widget_get_width(self.0) }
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
    pub fn tooltip(self, text: &str) -> Self {
        self.set_tooltip(text);
        self
    }
    pub fn set_tooltip(&self, text: &str) {
        unsafe { gtk_widget_set_tooltip_text(self.0, c(text).as_ptr()) }
    }
    pub fn focus(&self) {
        unsafe { gtk_widget_grab_focus(self.0) };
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
    pub fn put(&self, child: &Object, x: i32, y: i32) {
        unsafe { gtk_fixed_put(self.0, child.0, f64::from(x), f64::from(y)) }
    }
    /// Takes a child out of a `fixed`.
    pub fn remove(&self, child: &Object) {
        unsafe { gtk_fixed_remove(self.0, child.0) }
    }
    /// All children of a row or column get the same space.
    pub fn even(self) -> Self {
        unsafe { gtk_box_set_homogeneous(self.0, 1) };
        self
    }
    /// How far a `scroller` is scrolled down, and how far it can be
    pub fn scrolled(&self) -> (f64, f64) {
        unsafe {
            let down = gtk_scrolled_window_get_vadjustment(self.0);
            let most = gtk_adjustment_get_upper(down) - gtk_adjustment_get_page_size(down);
            (gtk_adjustment_get_value(down), most.max(0.0))
        }
    }
    pub fn scroll_to_top(&self) {
        unsafe { gtk_adjustment_set_value(gtk_scrolled_window_get_vadjustment(self.0), 0.0) }
    }
    /// Tells when the height of a `scroller` or of what is in it changes.
    pub fn on_new_height(&self, call: impl Fn(&[Value]) -> bool + 'static) {
        Object::new(unsafe { gtk_scrolled_window_get_vadjustment(self.0) }).on("changed", call);
    }
    /// Scrolls the `scroller` around this so far that all of this is in sight.
    pub fn scroll_into_view(&self) {
        unsafe {
            let viewport = gtk_widget_get_ancestor(self.0, gtk_viewport_get_type());
            if !viewport.is_null() {
                gtk_viewport_scroll_to(viewport, self.0, null_mut());
            }
        }
    }
    /// Adds a page to a `stack`.
    pub fn add_page(&self, page: &Object) {
        unsafe { gtk_stack_add_child(self.0, page.0) };
    }
    pub fn show_page(&self, page: &Object) {
        unsafe { gtk_stack_set_visible_child(self.0, page.0) }
    }
    /// Goes to a page of `pages`.
    pub fn go_to_page(&self, page: u32, animate: bool) {
        unsafe { adw_carousel_scroll_to(self.0, adw_carousel_get_nth_page(self.0, page), c_int::from(animate)) }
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
    /// Only the space on the left
    pub fn left_margin(self, pixels: i32) -> Self {
        unsafe { gtk_widget_set_margin_start(self.0, pixels) };
        self
    }
    /// Whether it can be used, or is grey
    pub fn enable(&self, on: bool) {
        unsafe { gtk_widget_set_sensitive(self.0, c_int::from(on)) }
    }
    /// Takes a child out of a row or column.
    pub fn take_out(&self, child: &Object) {
        unsafe { gtk_box_remove(self.0, child.0) }
    }
    /// Folds a `folded` part out, or in again.
    pub fn unfold(&self, out: bool) {
        unsafe { gtk_revealer_set_reveal_child(self.0, c_int::from(out)) }
    }
    pub fn set_folded(&self, child: &Object) {
        unsafe { gtk_revealer_set_child(self.0, child.0) }
    }
    pub fn is_unfolded(&self) -> bool {
        unsafe { gtk_revealer_get_reveal_child(self.0) != 0 }
    }
    /// Turns a `switch`.
    pub fn switch_to(&self, on: bool) {
        unsafe { gtk_switch_set_active(self.0, c_int::from(on)) }
    }
    pub fn is_switched_on(&self) -> bool {
        unsafe { gtk_switch_get_active(self.0) != 0 }
    }
    pub fn spin(&self, on: bool) {
        unsafe { gtk_spinner_set_spinning(self.0, c_int::from(on)) }
    }
    pub fn set_slider(&self, value: f64) {
        unsafe { gtk_range_set_value(self.0, value) }
    }
    pub fn slider_value(&self) -> f64 {
        unsafe { gtk_range_get_value(self.0) }
    }
    pub fn set_button_child(&self, child: &Object) {
        unsafe { gtk_button_set_child(self.0, child.0) }
    }
    pub fn set_button_icon(&self, name: &str) {
        unsafe { gtk_button_set_icon_name(self.0, c(name).as_ptr()) }
    }
    pub fn clear_typed(&self) {
        unsafe { gtk_editable_set_text(self.0, c"".as_ptr()) }
    }
    /// Several lines of a label below each other in the middle
    pub fn lines_centered(self) -> Self {
        unsafe { gtk_label_set_justify(self.0, 2) };
        self
    }
    /// Marks a day in a `calendar`.
    pub fn select_day(&self, (year, month, day): (i32, i32, i32)) {
        unsafe {
            let date = g_date_time_new_local(year, month, day, 0, 0, 0.0);
            if !date.is_null() {
                gtk_calendar_select_day(self.0, date);
                g_date_time_unref(date);
            }
        }
    }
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
    pub fn left(self) -> Self {
        unsafe { gtk_label_set_xalign(self.0, 0.0) };
        self
    }
    /// A label that goes on in the next line when there is no room
    pub fn wrapped(self) -> Self {
        unsafe { gtk_label_set_wrap(self.0, 1) };
        self
    }
    pub fn at_most(self, characters: i32) -> Self {
        unsafe { gtk_label_set_max_width_chars(self.0, characters) };
        self
    }
    pub fn set_button_text(&self, text: &str) {
        unsafe { gtk_button_set_label(self.0, c(text).as_ptr()) }
    }
    pub fn is_on(&self) -> bool {
        unsafe { gtk_toggle_button_get_active(self.0) != 0 }
    }
    pub fn turn(&self, on: bool) {
        unsafe { gtk_toggle_button_set_active(self.0, c_int::from(on)) }
    }
    /// What has been typed into a `search_field`
    pub fn typed(&self) -> String {
        // SAFETY: GTK gives text that ends with a zero, and it is copied before anything can change it.
        unsafe { CStr::from_ptr(gtk_editable_get_text(self.0)) }.to_string_lossy().into_owned()
    }
    /// Puts this text into a field.
    pub fn type_in(&self, text: &str) {
        unsafe { gtk_editable_set_text(self.0, c(text).as_ptr()) }
    }
    pub fn is_checked(&self) -> bool {
        unsafe { gtk_check_button_get_active(self.0) != 0 }
    }
    /// The one that is chosen in a `choice`
    pub fn chosen(&self) -> usize {
        unsafe { gtk_drop_down_get_selected(self.0) as usize }
    }
    /// How full a `meter` is, from 0 to 1
    pub fn set_meter(&self, level: f64) {
        unsafe { gtk_progress_bar_set_fraction(self.0, level) }
    }
    /// The text of a `text_view`, whose end is then in sight
    pub fn show_end_of(&self, text: &str) {
        unsafe {
            let buffer = gtk_text_view_get_buffer(self.0);
            gtk_text_buffer_set_text(buffer, c(text).as_ptr(), -1);
        }
        self.show_end();
    }
    /// Scrolls to the end of a `text_view`. Setting its text leaves the insert mark there.
    pub fn show_end(&self) {
        unsafe {
            let mark = gtk_text_buffer_get_insert(gtk_text_view_get_buffer(self.0));
            gtk_text_view_scroll_to_mark(self.0, mark, 0.0, 1, 0.0, 1.0);
        }
    }
    /// What is typed anywhere in the window goes to this `search_field`, which then tells `search-started`.
    pub fn takes_keys_of(&self, window: &Object) {
        unsafe { gtk_search_entry_set_key_capture_widget(self.0, window.0) }
    }
    pub fn set_icon(&self, name: &str) {
        unsafe { gtk_image_set_from_icon_name(self.0, c(name).as_ptr()) }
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
    /// Nothing in the window has the focus, so the on-screen keyboard stays away.
    pub fn focus_nothing(&self) {
        unsafe { gtk_window_set_focus(self.0, null_mut()) }
    }
    /// A `screen_window` that ends above the taskbar
    pub fn above_taskbar(self) -> Self {
        unsafe { gtk_layer_set_exclusive_zone(self.0, 0) };
        self
    }
    pub fn is_active(&self) -> bool {
        unsafe { gtk_window_is_active(self.0) != 0 }
    }
    pub fn destroy(&self) {
        unsafe { gtk_window_destroy(self.0) }
    }
}

#[derive(Clone, Copy)]
pub enum Layer {
    /// Above windows, and below the taskbar's menus and the side rail
    Top = 2,
    /// On top of everything
    Overlay = 3,
}

/// A bar at the bottom of the screen, as wide as it. Windows do not go below it.
pub fn bar_window(title: &str, namespace: &str) -> Object {
    unsafe {
        let window = Object::new(gtk_window_new());
        gtk_window_set_title(window.0, c(title).as_ptr());
        gtk_layer_init_for_window(window.0);
        gtk_layer_set_namespace(window.0, c(namespace).as_ptr());
        gtk_layer_set_layer(window.0, Layer::Top as c_int);
        for edge in [0, 1, 3] {
            gtk_layer_set_anchor(window.0, edge, 1); // left, right, bottom
        }
        gtk_layer_auto_exclusive_zone_enable(window.0);
        window
    }
}

/// A window over the whole screen, which gets all keys
pub fn screen_window(title: &str, namespace: &str, layer: Layer) -> Object {
    unsafe {
        let window = Object::new(gtk_window_new());
        gtk_window_set_title(window.0, c(title).as_ptr());
        gtk_layer_init_for_window(window.0);
        gtk_layer_set_namespace(window.0, c(namespace).as_ptr());
        gtk_layer_set_layer(window.0, layer as c_int);
        for edge in 0..4 {
            gtk_layer_set_anchor(window.0, edge, 1);
        }
        gtk_layer_set_exclusive_zone(window.0, -1);
        gtk_layer_set_keyboard_mode(window.0, 1); // exclusive
        window
    }
}

/// A window as big as what is in it, in the bottom right corner. It gets the keys after a tap on it.
pub fn corner_window(title: &str, namespace: &str, bottom: i32, right: i32) -> Object {
    unsafe {
        let window = Object::new(gtk_window_new());
        gtk_window_set_title(window.0, c(title).as_ptr());
        gtk_layer_init_for_window(window.0);
        gtk_layer_set_namespace(window.0, c(namespace).as_ptr());
        gtk_layer_set_layer(window.0, Layer::Overlay as c_int);
        for (edge, margin) in [(3, bottom), (1, right)] {
            gtk_layer_set_anchor(window.0, edge, 1);
            gtk_layer_set_margin(window.0, edge, margin);
        }
        gtk_layer_set_keyboard_mode(window.0, 2); // on demand
        window
    }
}

/// The same, but without the taskbar and the on-screen keyboard, so that these never hide a part of it
pub fn menu_window(title: &str, namespace: &str) -> Object {
    let window = screen_window(title, namespace, Layer::Overlay);
    unsafe { gtk_layer_set_exclusive_zone(window.0, 0) };
    window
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

/// A button with something else than text in it
pub fn button_with(child: &Object) -> Object {
    let button = Object::new(unsafe { gtk_button_new() });
    unsafe { gtk_button_set_child(button.0, child.0) };
    button
}

/// A button with an icon of the theme that can change
pub fn icon_button(name: &str) -> Object {
    Object::new(unsafe { gtk_button_new_from_icon_name(c(name).as_ptr()) })
}

/// The icon, or this text when there is none
pub fn icon_or(name: &str, size: i32, otherwise: &str) -> Object {
    icon(name, size).unwrap_or_else(|| label(otherwise))
}

pub fn toggle_button(text: &str) -> Object {
    Object::new(unsafe { gtk_toggle_button_new_with_label(c(text).as_ptr()) })
}

pub fn search_field(hint: &str) -> Object {
    let entry = Object::new(unsafe { gtk_search_entry_new() });
    unsafe { gtk_search_entry_set_placeholder_text(entry.0, c(hint).as_ptr()) };
    entry
}

/// Something that may be bigger than its place. It scrolls down, and also `across` (without a bar) if allowed.
pub fn scroller(child: &Object, across: bool) -> Object {
    let scroller = Object::new(unsafe { gtk_scrolled_window_new() });
    unsafe {
        gtk_scrolled_window_set_policy(scroller.0, if across { 3 } else { 2 }, 1); // external, never, automatic
        gtk_scrolled_window_set_child(scroller.0, child.0);
    }
    scroller
}

/// As high as the child, up to this height. It scrolls when there is more.
pub fn list_scroller(child: &Object, most: i32) -> Object {
    let scroller = scroller(child, false);
    unsafe {
        gtk_scrolled_window_set_propagate_natural_height(scroller.0, 1);
        gtk_scrolled_window_set_max_content_height(scroller.0, most);
    }
    scroller
}

/// As wide as the child. It scrolls when that is higher than the place for it.
pub fn column_scroller(child: &Object) -> Object {
    let scroller = scroller(child, false);
    unsafe { gtk_scrolled_window_set_propagate_natural_width(scroller.0, 1) };
    scroller
}

/// Shows one of its pages, as wide as that one. Another slides in from the side.
pub fn stack(ms: u32) -> Object {
    let stack = Object::new(unsafe { gtk_stack_new() });
    unsafe {
        gtk_stack_set_hhomogeneous(stack.0, 0);
        gtk_stack_set_transition_type(stack.0, 6); // left and right
        gtk_stack_set_transition_duration(stack.0, ms);
    }
    stack
}

/// A row that scrolls to the side when there is no room
pub fn row_scroller(child: &Object) -> Object {
    let scroller = scroller(child, false);
    unsafe { gtk_scrolled_window_set_policy(scroller.0, 1, 2) }; // automatic, never
    scroller
}

/// A line between two parts of a column
pub fn separator() -> Object {
    Object::new(unsafe { gtk_separator_new(0) })
}

/// Tells `notify::active` when it is turned, also by `switch_to`.
pub fn switch(on: bool) -> Object {
    let switch = Object::new(unsafe { gtk_switch_new() }).valign(Align::Center);
    switch.switch_to(on);
    switch
}

/// A part that is hidden until `unfold`. It gets its content with `set_folded`.
pub fn folded() -> Object {
    Object::new(unsafe { gtk_revealer_new() })
}

/// Tells `activate` for the Enter key.
pub fn password_field(hint: &str) -> Object {
    let entry = Object::new(unsafe { gtk_password_entry_new() });
    unsafe {
        gtk_password_entry_set_show_peek_icon(entry.0, 1);
        g_object_set(entry.0, c"placeholder-text".as_ptr(), c(hint).as_ptr(), null_mut::<c_void>());
    }
    entry
}

/// Tells `activate` for the Enter key.
pub fn text_field(hint: &str) -> Object {
    let entry = Object::new(unsafe { gtk_entry_new() });
    unsafe { gtk_entry_set_placeholder_text(entry.0, c(hint).as_ptr()) };
    entry
}

/// Tells `toggled`.
pub fn check_box(text: &str, on: bool) -> Object {
    let button = Object::new(unsafe { gtk_check_button_new_with_label(c(text).as_ptr()) });
    unsafe { gtk_check_button_set_active(button.0, c_int::from(on)) };
    button
}

/// One of these can be chosen from a list. Tells `notify::selected`.
pub fn choice(texts: &[String], chosen: usize) -> Object {
    let texts: Vec<_> = texts.iter().map(|text| c(text)).collect();
    let mut pointers: Vec<_> = texts.iter().map(|text| text.as_ptr()).collect();
    pointers.push(std::ptr::null());
    // SAFETY: the list ends with a null, and GTK copies the texts.
    let list = Object::new(unsafe { gtk_drop_down_new_from_strings(pointers.as_ptr()) });
    unsafe { gtk_drop_down_set_selected(list.0, chosen as c_uint) };
    list
}

pub fn meter() -> Object {
    Object::new(unsafe { gtk_progress_bar_new() })
}

/// A long text that can be selected but not changed
pub fn text_view() -> Object {
    let view = Object::new(unsafe { gtk_text_view_new() });
    unsafe {
        gtk_text_view_set_editable(view.0, 0);
        gtk_text_view_set_cursor_visible(view.0, 0);
        gtk_text_view_set_wrap_mode(view.0, 3); // between words, or inside of long ones
    }
    view
}

pub fn spinner() -> Object {
    Object::new(unsafe { gtk_spinner_new() })
}

/// Tells `value-changed`.
pub fn slider(least: f64, most: f64, step: f64, value: f64) -> Object {
    let scale = Object::new(unsafe { gtk_scale_new_with_range(0, least, most, step) });
    unsafe { gtk_range_set_value(scale.0, value) };
    scale
}

pub fn calendar() -> Object {
    Object::new(unsafe { gtk_calendar_new() })
}

/// Pages below each other. A swipe moves them with the finger.
pub fn pages(pages: &[&Object]) -> Object {
    let carousel = Object::new(unsafe { adw_carousel_new() });
    unsafe {
        gtk_orientable_set_orientation(carousel.0, 1);
        adw_carousel_set_allow_scroll_wheel(carousel.0, 0);
        for page in pages {
            adw_carousel_append(carousel.0, page.0);
        }
    }
    carousel
}

/// A picture that shows nothing until `set_picture`
pub fn empty_picture(fit: Fit) -> Object {
    let picture = Object::new(unsafe { gtk_picture_new_for_paintable(null_mut()) });
    unsafe { gtk_picture_set_content_fit(picture.0, fit as c_int) };
    picture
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
    let bare = [".png", ".svg", ".xpm"].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(name);
    let names = [name, &name.to_lowercase(), bare, &bare.to_lowercase()];
    let path = Path::new(name);
    let image = if path.is_absolute() {
        path.is_file().then(|| from_file(path))?
    } else if let Some(name) = names.iter().filter(|name| !name.is_empty()).find_map(|name| in_theme(name)) {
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
    first(Object::owned(unsafe { gtk_event_controller_key_new() }))
}

/// Tells `enter` when a widget, or something in it, gets the focus
pub fn focus_controller() -> Object {
    Object::owned(unsafe { gtk_event_controller_focus_new() })
}

/// Scrolling up and down, a step at a time
pub fn scroll_controller() -> Object {
    Object::owned(unsafe { gtk_event_controller_scroll_new(1 | 4) })
}

pub fn drag_gesture() -> Object {
    Object::owned(unsafe { gtk_gesture_drag_new() })
}

pub fn long_press_gesture() -> Object {
    Object::owned(unsafe { gtk_gesture_long_press_new() })
}

/// The gesture sees the finger before the widgets below do.
pub fn first(gesture: Object) -> Object {
    unsafe { gtk_event_controller_set_propagation_phase(gesture.0, 1) };
    gesture
}

/// The screen: tells `notify::geometry` when it is turned
pub fn monitor() -> Option<Object> {
    let monitor = unsafe { g_list_model_get_item(gdk_display_get_monitors(gdk_display_get_default()), 0) };
    (!monitor.is_null()).then_some(Object(monitor))
}

/// The width of a `monitor`
pub fn width(monitor: &Object) -> i32 {
    size(monitor).0
}

/// The width and height of a `monitor`
pub fn size(monitor: &Object) -> (i32, i32) {
    let mut area = [0; 4]; // x, y, width, height
    unsafe { gdk_monitor_get_geometry(monitor.0, &mut area) };
    (area[2], area[3])
}

/// The right mouse button
pub fn right_click_gesture() -> Object {
    let gesture = click_gesture();
    unsafe { gtk_gesture_single_set_button(gesture.0, 3) };
    gesture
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

// ---- The lock screen --------------------------------------------------------

/// Only for `ashlar-lock-screen`
#[allow(dead_code)]
pub mod session {
    use super::*;

    #[link(name = "gtk4-layer-shell")]
    unsafe extern "C" {
        fn gtk_session_lock_is_supported() -> c_int;
        fn gtk_session_lock_instance_new() -> Ptr;
        fn gtk_session_lock_instance_lock(lock: Ptr) -> c_int;
        fn gtk_session_lock_instance_unlock(lock: Ptr);
        fn gtk_session_lock_instance_assign_window_to_monitor(lock: Ptr, window: Ptr, monitor: Ptr);
    }

    unsafe extern "C" {
        fn gdk_display_sync(display: Ptr);
    }

    /// Keeps everything else off the screen, whatever happens to this program. Its signals: `monitor` for every
    /// monitor there is and for one that comes later, `failed`, `unlocked`.
    pub struct SessionLock(pub Object);

    impl SessionLock {
        /// None when the compositor cannot do it
        pub fn new() -> Option<Self> {
            unsafe { (gtk_session_lock_is_supported() != 0).then(|| Self(Object::owned(gtk_session_lock_instance_new()))) }
        }
        /// False when it failed at once
        pub fn lock(&self) -> bool {
            unsafe { gtk_session_lock_instance_lock(self.0.0) != 0 }
        }
        /// Returns when the compositor has unlocked the screen. Ending before that would leave it locked.
        pub fn unlock(&self) {
            unsafe {
                gtk_session_lock_instance_unlock(self.0.0);
                gdk_display_sync(gdk_display_get_default());
            }
        }
    }

    /// Shows a new window on a monitor while the screen is locked. `lock` is what sent the signal `monitor`.
    pub fn cover(lock: &Object, monitor: &Object, window: &Object) {
        unsafe { gtk_session_lock_instance_assign_window_to_monitor(lock.0, window.0, monitor.0) }
    }

    pub fn window() -> Object {
        Object::new(unsafe { gtk_window_new() })
    }

    /// For a `stack`: the next page comes from below.
    pub fn slide_up(stack: &Object) {
        unsafe { gtk_stack_set_transition_type(stack.0, 4) }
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

    pub fn remove(&self) {
        unsafe { gtk_style_context_remove_provider_for_display(gdk_display_get_default(), self.0.0) }
    }

    pub fn load(&self, css: &str) {
        unsafe { gtk_css_provider_load_from_string(self.0.0, c(css).as_ptr()) }
    }
}

/// A screen, or a part of one. GTK keeps the functions for its buttons and timers, and they must not keep
/// the screen, or it would never be freed. These only hold it weakly, and do nothing once it is gone.
pub trait Screen: Sized + 'static {
    fn me(&self) -> &Weak<Self>;

    fn handler(&self, call: impl Fn(&Self, &[Value]) + 'static) -> impl Fn(&[Value]) -> bool + 'static {
        let me = self.me().clone();
        move |values| {
            if let Some(screen) = me.upgrade() {
                call(&screen, values);
            }
            true
        }
    }

    fn later(&self, ms: u32, call: impl Fn(&Self) + 'static) {
        let me = self.me().clone();
        once_after(ms, move || {
            if let Some(screen) = me.upgrade() {
                call(&screen);
            }
        });
    }

    fn every(&self, ms: u32, call: impl Fn(&Self) + 'static) {
        let me = self.me().clone();
        every(ms, move || me.upgrade().inspect(|screen| call(screen)).is_some());
    }

    /// Does the work on another thread, and then calls `done` with the result.
    fn work<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&Self, T) + 'static) {
        let me = self.me().clone();
        in_background(work, move |result| {
            if let Some(screen) = me.upgrade() {
                done(&screen, result);
            }
        });
    }

    fn on_click(&self, button: &Object, call: impl Fn(&Self) + 'static) {
        button.on("clicked", self.handler(move |screen, _| call(screen)));
    }

    /// The right mouse button, or a finger that stays
    fn on_hold(&self, widget: &Object, call: impl Fn(&Self) + 'static) {
        self.on_hold_with(widget, long_press_gesture(), call);
    }

    /// The same for a button, which would otherwise take the finger for itself
    fn on_button_hold(&self, button: &Object, call: impl Fn(&Self) + 'static) {
        self.on_hold_with(button, first(long_press_gesture()), call);
    }

    fn on_hold_with(&self, widget: &Object, long_press: Object, call: impl Fn(&Self) + 'static) {
        let call = Rc::new(call);
        for gesture in [right_click_gesture(), long_press] {
            let call = call.clone();
            gesture.on("pressed", self.handler(move |screen, values| {
                values[0].object().claim();
                call(screen);
            }));
            widget.add_controller(gesture);
        }
    }
}
