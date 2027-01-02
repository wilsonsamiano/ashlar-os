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
    fn gtk_disable_portals();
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
    fn gsk_transform_rotate(transform: Ptr, degrees: f32) -> Ptr;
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
    fn gtk_widget_get_visible(widget: Ptr) -> c_int;
    fn gtk_widget_get_first_child(widget: Ptr) -> Ptr;
    fn gtk_widget_set_can_target(widget: Ptr, can: c_int);
    fn gtk_widget_set_opacity(widget: Ptr, opacity: f64);
    fn gtk_widget_set_tooltip_text(widget: Ptr, text: *const c_char);
    #[allow(dead_code)]
    fn gtk_widget_set_cursor_from_name(widget: Ptr, name: *const c_char);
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
    fn gtk_label_get_text(label: Ptr) -> *const c_char;
    fn gtk_widget_has_css_class(widget: Ptr, class: *const c_char) -> c_int;
    fn gtk_scale_new_with_range(orientation: c_int, least: f64, most: f64, step: f64) -> Ptr;
    fn gtk_range_set_value(range: Ptr, value: f64);
    fn gtk_range_get_value(range: Ptr) -> f64;
    fn gtk_range_set_inverted(range: Ptr, inverted: c_int);
    fn gtk_calendar_new() -> Ptr;
    fn gtk_calendar_select_day(calendar: Ptr, date: Ptr);
    fn gtk_scrolled_window_set_propagate_natural_height(scroller: Ptr, propagate: c_int);
    fn gtk_scrolled_window_set_max_content_height(scroller: Ptr, height: c_int);
    fn gtk_label_set_justify(label: Ptr, how: c_int);
    fn gtk_button_new_from_icon_name(name: *const c_char) -> Ptr;
    fn gtk_button_set_icon_name(button: Ptr, name: *const c_char);
    fn gtk_gesture_set_state(gesture: Ptr, state: c_int) -> c_int;
    fn gtk_gesture_single_set_touch_only(gesture: Ptr, only: c_int);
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
    fn gtk_widget_get_width(widget: Ptr) -> c_int;
    fn gtk_widget_compute_point(widget: Ptr, other: Ptr, at: *const Point, there: *mut Point) -> c_int;
    #[allow(dead_code)]
    fn gtk_widget_measure(widget: Ptr, across: c_int, other: c_int, min: *mut c_int, natural: *mut c_int, a: *mut c_int, b: *mut c_int);
    #[allow(dead_code)]
    fn gtk_widget_get_height(widget: Ptr) -> c_int;
    fn gtk_widget_set_name(widget: Ptr, name: *const c_char);
    fn gtk_overlay_set_child(overlay: Ptr, child: Ptr);
    fn gtk_overlay_remove_overlay(overlay: Ptr, child: Ptr);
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
    fn gtk_label_set_wrap_mode(label: Ptr, mode: c_int);
    fn gtk_label_set_max_width_chars(label: Ptr, chars: c_int);
    #[allow(dead_code)]
    fn gtk_label_set_lines(label: Ptr, chars: c_int);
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
    fn gtk_event_controller_scroll_new(flags: c_int) -> Ptr;
    fn gtk_event_controller_scroll_get_type() -> usize;
    fn gtk_widget_observe_controllers(widget: Ptr) -> Ptr;
    fn gtk_scrolled_window_get_type() -> usize;
    fn gtk_event_controller_set_propagation_phase(controller: Ptr, phase: c_int);
    fn gtk_gesture_drag_new() -> Ptr;
    fn gtk_event_controller_legacy_new() -> Ptr;
    fn gtk_event_controller_get_current_event(controller: Ptr) -> Ptr;
    fn gdk_event_get_event_type(event: Ptr) -> c_int;
    fn gdk_event_get_event_sequence(event: Ptr) -> Ptr;
    fn gdk_event_get_position(event: Ptr, x: *mut f64, y: *mut f64) -> c_int;
    fn gtk_gesture_click_new() -> Ptr;
    fn gtk_gesture_long_press_new() -> Ptr;
    fn gtk_gesture_long_press_set_delay_factor(gesture: Ptr, factor: f64);
    fn gtk_gesture_group(gesture: Ptr, with: Ptr);
    fn gtk_event_controller_get_current_event_device(controller: Ptr) -> Ptr;
    fn gdk_device_get_source(device: Ptr) -> c_int;
    fn gtk_widget_set_focus_on_click(widget: Ptr, on: c_int);
    fn gtk_widget_set_focusable(widget: Ptr, on: c_int);
}

#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn g_object_set(object: Ptr, property: *const c_char, ...);
    fn g_object_ref(object: Ptr) -> Ptr;
    fn g_object_ref_sink(object: Ptr) -> Ptr;
    fn g_object_unref(object: Ptr);
    fn g_type_check_instance_is_a(instance: Ptr, kind: usize) -> c_int;
    fn g_closure_new_simple(size: c_uint, data: Ptr) -> *mut Closure;
    fn g_closure_set_marshal(closure: *mut Closure, marshal: unsafe extern "C" fn(*mut Closure, *mut Value, c_uint, *const Value, Ptr, Ptr));
    fn g_closure_add_finalize_notifier(closure: *mut Closure, data: Ptr, done: unsafe extern "C" fn(Ptr, *mut Closure));
    fn g_signal_connect_closure(object: Ptr, signal: *const c_char, closure: *mut Closure, after: c_int) -> usize;
    fn g_signal_handler_disconnect(object: Ptr, handler: usize);
    fn g_value_get_object(value: *const Value) -> Ptr;
    fn g_value_get_enum(value: *const Value) -> c_int;
    fn g_value_get_double(value: *const Value) -> f64;
    fn g_value_get_uint(value: *const Value) -> c_uint;
    #[allow(dead_code)]
    fn g_value_get_int(value: *const Value) -> c_int;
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

/// Before `start`: GTK then does without the desktop's portals. They are two programs with 35 MB that only Flatpak apps,
/// browsers and windows that open files need, and asking them for the colors would start them.
pub fn start_without_portals() -> bool {
    const COLORS: &str = "ADW_DISABLE_PORTAL";
    // SAFETY: only GTK's own threads run at this moment, and GTK changes the environment in the same way when it starts.
    // Apps that are opened later must not get it, or they would not know Day Mode from Night Mode.
    unsafe {
        gtk_disable_portals();
        std::env::set_var(COLORS, "1");
        let started = start();
        std::env::remove_var(COLORS);
        started
    }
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
    #[allow(dead_code)] // The calculator uses it.
    pub fn int(&self) -> i32 {
        unsafe { g_value_get_int(self) }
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
    #[allow(dead_code)] // Settings uses it.
    Fill = 0,
    Start = 1,
    End = 2,
    Center = 3,
}

#[derive(Clone, Copy)]
pub enum Fit {
    Fill = 0,
    #[allow(dead_code)]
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
    /// For a gesture: the finger is for this one only, not for what is below or around it.
    pub fn claim(&self) {
        unsafe { gtk_gesture_set_state(self.0, 1) };
    }
    /// For two gestures: a finger that one of them claims stays with the other, too.
    pub fn together_with(&self, other: &Object) {
        unsafe { gtk_gesture_group(self.0, other.0) }
    }
    /// For a long press: how long the finger has to stay, compared to the usual half second
    pub fn delay(&self, factor: f64) {
        unsafe { gtk_gesture_long_press_set_delay_factor(self.0, factor) }
    }
    /// For a gesture: a mouse or a touchpad does nothing.
    #[allow(dead_code)] // Files uses it.
    pub fn only_fingers(&self) {
        unsafe { gtk_gesture_single_set_touch_only(self.0, 1) }
    }
    /// For a gesture: whether it is a finger on the screen, and not a mouse or a touchpad
    pub fn is_finger(&self) -> bool {
        unsafe {
            let device = gtk_event_controller_get_current_event_device(self.0);
            !device.is_null() && gdk_device_get_source(device) == 3 // GDK_SOURCE_TOUCHSCREEN
        }
    }
    /// A tap does not give it the focus, which would scroll the page to it. Keys still reach it.
    pub fn no_focus_on_tap(self) -> Self {
        unsafe { gtk_widget_set_focus_on_click(self.0, 0) };
        self
    }
    /// It never gets the focus, so nothing jumps when it goes away.
    pub fn never_focused(self) -> Self {
        unsafe { gtk_widget_set_focusable(self.0, 0) };
        self
    }
    /// How wide it is on the screen, 0 before it is shown
    pub fn width(&self) -> i32 {
        unsafe { gtk_widget_get_width(self.0) }
    }
    /// How tall it is on the screen, 0 before it is shown
    #[allow(dead_code)] // The Store uses it.
    pub fn height(&self) -> i32 {
        unsafe { gtk_widget_get_height(self.0) }
    }
    /// Touches and clicks pass straight through this widget.
    #[allow(dead_code)] // The Store uses it.
    pub fn pass_through(self) -> Self {
        unsafe { gtk_widget_set_can_target(self.0, 0) };
        self
    }
    /// Shows or hides the widget without changing whether touches pass through it.
    #[allow(dead_code)] // The Store uses it.
    pub fn set_shown(&self, visible: bool) {
        unsafe { gtk_widget_set_visible(self.0, c_int::from(visible)) }
    }
    /// Puts it with its middle at this place across a window that is so wide, but never over the side of the window.
    #[allow(dead_code)] // The menus of the taskbar use it.
    pub fn centered_at(&self, middle: i32, window: i32, room: i32) {
        let mut wide = 0;
        unsafe {
            // Without its margins, which count in what is measured
            gtk_widget_set_margin_start(self.0, 0);
            gtk_widget_set_margin_end(self.0, 0);
            gtk_widget_measure(self.0, 0, -1, null_mut(), &mut wide, null_mut(), null_mut());
            gtk_widget_set_margin_start(self.0, (middle - wide / 2).min(window - wide - room).max(room));
        }
    }
    /// Where the middle of this widget is, across its window
    #[allow(dead_code)]
    pub fn middle_in(&self, window: &Object) -> i32 {
        let (at, mut there) = (Point { x: self.width() as f32 / 2.0, y: 0.0 }, Point { x: 0.0, y: 0.0 });
        unsafe { gtk_widget_compute_point(self.0, window.0, &at, &mut there) };
        there.x as i32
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
        self.set_halign(align);
        self
    }
    pub fn set_halign(&self, align: Align) {
        unsafe { gtk_widget_set_halign(self.0, align as c_int) };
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
    /// Shows this named cursor (e.g. "pointer", "text", "wait") while the pointer is over this widget.
    #[allow(dead_code)]
    pub fn set_cursor_name(&self, name: &str) {
        unsafe { gtk_widget_set_cursor_from_name(self.0, if name.is_empty() { std::ptr::null() } else { c(name).as_ptr() }) }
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
    pub fn remove_overlay(&self, child: &Object) {
        unsafe { gtk_overlay_remove_overlay(self.0, child.0) }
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
    pub fn scroll_to(&self, down: f64) {
        unsafe { gtk_adjustment_set_value(gtk_scrolled_window_get_vadjustment(self.0), down) }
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
    /// The same for one that is turned to the right around its corner by so many quarters
    #[allow(dead_code)] // The picture viewer uses it.
    pub fn place_turned(&self, child: &Object, (x, y): (f64, f64), scale: f64, turns: u8) {
        let point = Point { x: x as f32, y: y as f32 };
        unsafe {
            let turned = gsk_transform_rotate(gsk_transform_translate(gsk_transform_new(), &point), f32::from(turns % 4) * 90.0);
            let transform = gsk_transform_scale(turned, scale as f32, scale as f32);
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
    /// For a `wait_bar`: whether its light runs
    pub fn spin(&self, on: bool) {
        self.set_class("running", on);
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
        if unsafe { gtk_widget_has_css_class(self.0, c"says".as_ptr()) } != 0 {
            self.set_class("wait-text", text.ends_with('…'));
        }
    }
    /// A label that tells what is going on. While its text ends with "…", a light runs below it.
    pub fn says(self) -> Self {
        let text = unsafe { CStr::from_ptr(gtk_label_get_text(self.0)) }.to_string_lossy().ends_with('…');
        self.set_class("wait-text", text);
        self.class("says")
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
    /// A label that breaks long words too, such as the name of a file
    #[allow(dead_code)]
    pub fn anywhere(self) -> Self {
        unsafe {
            gtk_label_set_wrap(self.0, 1);
            gtk_label_set_wrap_mode(self.0, 2);
        }
        self
    }
    /// Ends with … after this many lines
    #[allow(dead_code)] // The Store uses it.
    pub fn lines_at_most(self, lines: i32) -> Self {
        unsafe {
            gtk_label_set_lines(self.0, lines);
            gtk_label_set_ellipsize(self.0, 3);
        }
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
    #[allow(dead_code)] // The Store uses it.
    pub fn no_picture(&self) {
        unsafe { gtk_picture_set_paintable(self.0, null_mut()) }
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

/// A small window in the middle of the top of the screen. It does not take the keyboard or push other windows aside.
pub fn osd_window(title: &str, namespace: &str) -> Object {
    unsafe {
        let window = Object::new(gtk_window_new());
        gtk_window_set_title(window.0, c(title).as_ptr());
        gtk_layer_init_for_window(window.0);
        gtk_layer_set_namespace(window.0, c(namespace).as_ptr());
        gtk_layer_set_layer(window.0, Layer::Overlay as c_int);
        gtk_layer_set_anchor(window.0, 2, 1); // top, and centered across
        gtk_layer_set_margin(window.0, 2, 28);
        gtk_layer_set_exclusive_zone(window.0, 0);
        gtk_layer_set_keyboard_mode(window.0, 0); // none: the keys stay with the app underneath
        window
    }
}

/// Moves a layer window against one side (left 0, right 1, top 2, bottom 3), centered on the other.
/// It does not take the keyboard or push other windows aside.
pub fn pin_to_edge(window: &Object, edge: i32, margin: i32) {
    unsafe {
        for side in 0..4 {
            let against = c_int::from(side == edge);
            gtk_layer_set_anchor(window.0, side, against);
            gtk_layer_set_margin(window.0, side, if against == 1 { margin } else { 0 });
        }
        gtk_layer_set_exclusive_zone(window.0, 0);
        gtk_layer_set_keyboard_mode(window.0, 0);
    }
}

/// Moves a layer window into a corner. The taskbar and the docked keyboard push it aside.
pub fn pin_to_corner(window: &Object, right: bool, bottom: bool, margin: i32) {
    unsafe {
        for (side, on) in [(0, !right), (1, right), (2, !bottom), (3, bottom)] {
            gtk_layer_set_anchor(window.0, side, c_int::from(on));
            gtk_layer_set_margin(window.0, side, if on { margin } else { 0 });
        }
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

/// For something that takes a while, and nobody knows how long. `spin` starts it. The look of all of these is in
/// theme/controls.css.
pub fn wait_bar() -> Object {
    row(0).class("wait-bar")
}

/// For something that is known to be how far: `set_meter`. A `meter` is for a level, such as the volume.
#[allow(dead_code)] // Settings and Files use it.
pub fn progress_bar() -> Object {
    meter().class("running")
}

/// Tells `value-changed`.
pub fn slider(least: f64, most: f64, step: f64, value: f64) -> Object {
    let scale = Object::new(unsafe { gtk_scale_new_with_range(0, least, most, step) });
    unsafe { gtk_range_set_value(scale.0, value) };
    leave_the_wheel(&scale);
    scale
}

/// On a page that scrolls, the wheel and two fingers move only the page: a slider that came below the pointer changed
/// its value, and with that the volume or the equalizer. Elsewhere, such as in the taskbar's menus, it still follows them.
fn leave_the_wheel(slider: &Object) {
    slider.on("map", |values| {
        // SAFETY: the slider lives as long as its signal, and the list and what is taken from it are given back.
        unsafe {
            let slider = g_value_get_object(&values[0]);
            if gtk_widget_get_ancestor(slider, gtk_scrolled_window_get_type()).is_null() {
                return false;
            }
            let controllers = gtk_widget_observe_controllers(slider);
            for at in 0.. {
                let controller = g_list_model_get_item(controllers, at);
                if controller.is_null() {
                    break;
                }
                if g_type_check_instance_is_a(controller, gtk_event_controller_scroll_get_type()) != 0 {
                    gtk_event_controller_set_propagation_phase(controller, 0);
                }
                g_object_unref(controller);
            }
            g_object_unref(controllers);
        }
        false
    });
}

/// The same upright, with the most on top
#[allow(dead_code)] // Settings uses it.
pub fn upright_slider(least: f64, most: f64, step: f64, value: f64) -> Object {
    let scale = Object::new(unsafe { gtk_scale_new_with_range(1, least, most, step) });
    unsafe {
        gtk_range_set_inverted(scale.0, 1);
        gtk_range_set_value(scale.0, value);
    }
    leave_the_wheel(&scale);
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

pub fn picture(texture: &Object, fit: Fit) -> Object {
    let picture = Object::new(unsafe { gtk_picture_new_for_paintable(texture.0) });
    unsafe { gtk_picture_set_content_fit(picture.0, fit as c_int) };
    picture
}

#[allow(dead_code)]
pub fn picture_empty(fit: Fit) -> Object {
    let picture = Object::new(unsafe { gtk_picture_new_for_paintable(null_mut()) });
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

/// Scrolling up and down, a step at a time
pub fn scroll_controller() -> Object {
    Object::owned(unsafe { gtk_event_controller_scroll_new(1 | 4) })
}

#[derive(Clone, Copy, PartialEq)]
pub enum Touch {
    Down,
    Move,
    Up,
}

/// Every finger on a widget by itself: what it does, which one it is, and where it is in the window.
/// A mouse is none.
pub fn on_touch(widget: &Object, call: impl Fn(Touch, usize, (f64, f64)) + 'static) {
    let controller = Object::owned(unsafe { gtk_event_controller_legacy_new() });
    controller.on("event", move |values| {
        // SAFETY: the event belongs to the controller, and lives as long as this signal.
        let (kind, finger, at) = unsafe {
            let event = gtk_event_controller_get_current_event(g_value_get_object(&values[0]));
            if event.is_null() {
                return false;
            }
            let (mut x, mut y) = (0.0, 0.0);
            gdk_event_get_position(event, &mut x, &mut y);
            (gdk_event_get_event_type(event), gdk_event_get_event_sequence(event) as usize, (x, y))
        };
        let touch = match kind {
            17 => Touch::Down, // GDK_TOUCH_BEGIN
            18 => Touch::Move,
            19 | 20 => Touch::Up, // also when it is taken away
            _ => return false,
        };
        call(touch, finger, at);
        true
    });
    widget.add_controller(controller);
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

// ---- Programs with a window of their own -------------------------------------

#[allow(dead_code)]
#[path = "web.rs"]
pub mod web;
#[allow(dead_code)] // Only `ashlar-terminal` uses it.
#[path = "terminal.rs"]
pub mod terminal;
#[allow(dead_code)] // Only `ashlar-player` uses it.
#[path = "film_view.rs"]
pub mod film_view;

/// Only for Settings, the App Store and the web apps
#[allow(dead_code)]
pub mod app {
    use super::*;

    #[link(name = "adwaita-1")]
    unsafe extern "C" {
        fn adw_window_new() -> Ptr;
        fn adw_window_set_content(window: Ptr, content: Ptr);
        fn adw_window_add_breakpoint(window: Ptr, breakpoint: Ptr);
        fn adw_breakpoint_condition_parse(text: *const c_char) -> Ptr;
        fn adw_breakpoint_new(condition: Ptr) -> Ptr;
        fn adw_breakpoint_add_setters(breakpoint: Ptr, object: Ptr, property: *const c_char, ...);
        fn adw_header_bar_new() -> Ptr;
        fn adw_header_bar_pack_start(bar: Ptr, child: Ptr);
        fn adw_header_bar_set_title_widget(bar: Ptr, title: Ptr);
        fn adw_overlay_split_view_new() -> Ptr;
        fn adw_overlay_split_view_set_sidebar(split: Ptr, child: Ptr);
        fn adw_overlay_split_view_set_content(split: Ptr, child: Ptr);
        fn adw_overlay_split_view_get_min_sidebar_width(split: Ptr) -> f64;
        fn adw_overlay_split_view_set_min_sidebar_width(split: Ptr, width: f64);
        fn adw_overlay_split_view_set_max_sidebar_width(split: Ptr, width: f64);
        fn adw_overlay_split_view_get_collapsed(split: Ptr) -> c_int;
        fn adw_overlay_split_view_set_show_sidebar(split: Ptr, show: c_int);
        fn adw_wrap_box_new() -> Ptr;
        fn adw_wrap_box_append(parent: Ptr, child: Ptr);
        fn adw_wrap_box_set_child_spacing(parent: Ptr, spacing: c_int);
        fn adw_wrap_box_set_line_spacing(parent: Ptr, spacing: c_int);
        fn adw_wrap_box_set_justify(parent: Ptr, how: c_int);
        fn adw_wrap_box_set_justify_last_line(parent: Ptr, justify: c_int);
        fn adw_wrap_box_set_wrap_policy(parent: Ptr, policy: c_int);
        fn adw_toolbar_view_new() -> Ptr;
        fn adw_toolbar_view_add_top_bar(view: Ptr, bar: Ptr);
        fn adw_toolbar_view_set_content(view: Ptr, content: Ptr);
        fn adw_toolbar_view_set_reveal_top_bars(view: Ptr, show: c_int);
        fn adw_toast_overlay_new() -> Ptr;
        fn adw_toast_overlay_set_child(overlay: Ptr, child: Ptr);
        fn adw_toast_overlay_dismiss_all(overlay: Ptr);
        fn adw_toast_overlay_add_toast(overlay: Ptr, toast: Ptr);
        fn adw_toast_new(text: *const c_char) -> Ptr;
        fn adw_toast_set_use_markup(toast: Ptr, markup: c_int);
        fn adw_toast_set_timeout(toast: Ptr, seconds: c_uint);
        fn adw_header_bar_pack_end(bar: Ptr, child: Ptr);
        fn adw_style_manager_get_default() -> Ptr;
        fn adw_style_manager_set_color_scheme(manager: Ptr, scheme: c_int);
    }

    #[link(name = "gtk-4")]
    unsafe extern "C" {
        fn gtk_window_set_default_size(window: Ptr, width: c_int, height: c_int);
        fn gtk_window_get_default_size(window: Ptr, width: *mut c_int, height: *mut c_int);
        fn gtk_window_maximize(window: Ptr);
        fn gtk_window_unmaximize(window: Ptr);
        fn gtk_window_is_maximized(window: Ptr) -> c_int;
        fn gtk_window_fullscreen(window: Ptr);
        fn gtk_event_controller_motion_new() -> Ptr;
        fn gtk_gesture_zoom_new() -> Ptr;
        fn gtk_window_unfullscreen(window: Ptr);
        fn gtk_window_is_fullscreen(window: Ptr) -> c_int;
        fn gtk_widget_pick(widget: Ptr, x: f64, y: f64, flags: c_int) -> Ptr;
        fn gtk_button_get_type() -> usize;
        fn gtk_stack_remove(stack: Ptr, page: Ptr);
        fn gtk_stack_set_interpolate_size(stack: Ptr, smooth: c_int);
        fn gtk_string_list_new(texts: *const *const c_char) -> Ptr;
        fn gtk_string_list_splice(list: Ptr, at: c_uint, away: c_uint, texts: *const *const c_char);
        fn gtk_multi_selection_new(model: Ptr) -> Ptr;
        fn gtk_selection_model_get_selection(model: Ptr) -> Ptr;
        fn gtk_selection_model_select_item(model: Ptr, at: c_uint, alone: c_int) -> c_int;
        fn gtk_selection_model_unselect_item(model: Ptr, at: c_uint) -> c_int;
        fn gtk_selection_model_is_selected(model: Ptr, at: c_uint) -> c_int;
        fn gtk_selection_model_select_all(model: Ptr) -> c_int;
        fn gtk_selection_model_unselect_all(model: Ptr) -> c_int;
        fn gtk_bitset_get_size(set: Ptr) -> u64;
        fn gtk_bitset_get_nth(set: Ptr, at: c_uint) -> c_uint;
        fn gtk_bitset_unref(set: Ptr);
        fn gtk_signal_list_item_factory_new() -> Ptr;
        fn gtk_grid_view_new(model: Ptr, factory: Ptr) -> Ptr;
        fn gtk_grid_view_set_factory(view: Ptr, factory: Ptr);
        fn gtk_grid_view_set_max_columns(view: Ptr, most: c_uint);
        fn gtk_grid_view_set_enable_rubberband(view: Ptr, on: c_int);
        fn gtk_grid_view_set_single_click_activate(view: Ptr, on: c_int);
        fn gtk_grid_view_scroll_to(view: Ptr, at: c_uint, how: c_int, info: Ptr);
        fn gtk_list_item_set_child(item: Ptr, child: Ptr);
        fn gtk_list_item_get_position(item: Ptr) -> c_uint;
        fn gtk_image_new() -> Ptr;
        fn gtk_image_set_from_gicon(image: Ptr, icon: Ptr);
        fn gtk_image_set_from_paintable(image: Ptr, picture: Ptr);
        fn gtk_editable_select_region(field: Ptr, from: c_int, to: c_int);
        fn gtk_text_view_get_type() -> usize;
        fn gtk_file_dialog_new() -> Ptr;
        fn gtk_file_dialog_set_default_filter(dialog: Ptr, filter: Ptr);
        fn gtk_file_filter_new() -> Ptr;
        fn gtk_file_filter_set_name(filter: Ptr, name: *const c_char);
        fn gtk_file_filter_add_mime_type(filter: Ptr, kind: *const c_char);
        fn gtk_file_dialog_set_title(dialog: Ptr, title: *const c_char);
        fn gtk_file_dialog_open(dialog: Ptr, window: Ptr, stop: Ptr, done: unsafe extern "C" fn(Ptr, Ptr, Ptr), data: Ptr);
        fn gtk_file_dialog_open_finish(dialog: Ptr, result: Ptr, error: *mut Ptr) -> Ptr;
        fn gtk_file_dialog_set_initial_name(dialog: Ptr, name: *const c_char);
        fn gtk_file_dialog_save(dialog: Ptr, window: Ptr, stop: Ptr, done: unsafe extern "C" fn(Ptr, Ptr, Ptr), data: Ptr);
        fn gtk_file_dialog_save_finish(dialog: Ptr, result: Ptr, error: *mut Ptr) -> Ptr;
        fn gtk_drawing_area_set_draw_func(area: Ptr, draw: unsafe extern "C" fn(Ptr, Ptr, c_int, c_int, Ptr), data: Ptr, free: Notify);
        fn gtk_widget_queue_draw(widget: Ptr);
        fn gtk_text_view_set_top_margin(view: Ptr, margin: c_int);
        fn gtk_text_view_set_bottom_margin(view: Ptr, margin: c_int);
        fn gtk_text_view_set_left_margin(view: Ptr, margin: c_int);
        fn gtk_text_view_set_right_margin(view: Ptr, margin: c_int);
        fn gtk_text_view_scroll_to_iter(view: Ptr, at: *mut TextIter, margin: f64, align: c_int, x: f64, y: f64) -> c_int;
        fn gtk_text_buffer_get_bounds(buffer: Ptr, start: *mut TextIter, end: *mut TextIter);
        fn gtk_text_buffer_get_text(buffer: Ptr, start: *const TextIter, end: *const TextIter, hidden: c_int) -> *mut c_char;
        fn gtk_text_buffer_get_iter_at_offset(buffer: Ptr, at: *mut TextIter, offset: c_int);
        fn gtk_text_buffer_get_selection_bounds(buffer: Ptr, start: *mut TextIter, end: *mut TextIter) -> c_int;
        fn gtk_text_buffer_select_range(buffer: Ptr, start: *const TextIter, end: *const TextIter);
        fn gtk_text_buffer_begin_irreversible_action(buffer: Ptr);
        fn gtk_text_buffer_end_irreversible_action(buffer: Ptr);
        fn gtk_text_buffer_set_modified(buffer: Ptr, modified: c_int);
        fn gtk_text_buffer_get_modified(buffer: Ptr) -> c_int;
        fn gtk_text_buffer_undo(buffer: Ptr);
        fn gtk_text_buffer_begin_user_action(buffer: Ptr);
        fn gtk_text_buffer_end_user_action(buffer: Ptr);
        fn gtk_text_buffer_delete(buffer: Ptr, start: *mut TextIter, end: *mut TextIter);
        fn gtk_text_buffer_redo(buffer: Ptr);
        fn gtk_text_iter_get_offset(at: *const TextIter) -> c_int;
        fn gtk_native_get_surface(window: Ptr) -> Ptr;
        fn gdk_toplevel_get_state(surface: Ptr) -> c_uint;
        fn gtk_widget_get_root(widget: Ptr) -> Ptr;
        fn gtk_root_get_focus(root: Ptr) -> Ptr;
        fn gtk_widget_is_ancestor(widget: Ptr, above: Ptr) -> c_int;
        fn gtk_widget_get_parent(widget: Ptr) -> Ptr;
        fn gtk_text_get_type() -> usize;
        fn gtk_toggle_button_new() -> Ptr;
        fn gtk_label_set_selectable(label: Ptr, selectable: c_int);
        fn gtk_flow_box_new() -> Ptr;
        fn gtk_flow_box_append(parent: Ptr, child: Ptr);
        fn gtk_flow_box_remove_all(parent: Ptr);
        fn gtk_flow_box_set_selection_mode(parent: Ptr, mode: c_int);
        fn gtk_flow_box_set_homogeneous(parent: Ptr, same: c_int);
        fn gtk_flow_box_set_min_children_per_line(parent: Ptr, count: c_uint);
        fn gtk_flow_box_set_max_children_per_line(parent: Ptr, count: c_uint);
        fn gtk_flow_box_set_column_spacing(parent: Ptr, spacing: c_uint);
        fn gtk_flow_box_set_row_spacing(parent: Ptr, spacing: c_uint);
        fn gtk_drawing_area_new() -> Ptr;
        fn gtk_list_box_new() -> Ptr;
        fn gtk_list_box_append(list: Ptr, child: Ptr);
        fn gtk_list_box_select_row(list: Ptr, row: Ptr);
        fn gtk_list_box_get_row_at_index(list: Ptr, index: c_int) -> Ptr;
        fn gtk_list_box_get_selected_row(list: Ptr) -> Ptr;
        fn gtk_list_box_row_get_index(row: Ptr) -> c_int;
        fn gtk_color_dialog_new() -> Ptr;
        fn gtk_color_dialog_set_with_alpha(dialog: Ptr, with: c_int);
        fn gtk_color_dialog_button_new(dialog: Ptr) -> Ptr;
        fn gtk_color_dialog_button_get_rgba(button: Ptr) -> *const Rgba;
        fn gtk_color_dialog_button_set_rgba(button: Ptr, color: *const Rgba);
        fn gdk_rgba_parse(color: *mut Rgba, text: *const c_char) -> c_int;
        fn gtk_string_object_get_type() -> usize;
        fn gtk_property_expression_new(kind: usize, of: Ptr, property: *const c_char) -> Ptr;
        fn gtk_expression_unref(expression: Ptr);
        fn gtk_drop_down_set_expression(list: Ptr, expression: Ptr);
        fn gtk_drop_down_set_enable_search(list: Ptr, enable: c_int);
        fn gtk_drop_down_set_search_match_mode(list: Ptr, mode: c_int);
        fn gtk_text_view_set_monospace(view: Ptr, monospace: c_int);
        fn gtk_text_buffer_create_tag(buffer: Ptr, name: *const c_char, property: *const c_char, ...) -> Ptr;
        fn gtk_text_buffer_get_end_iter(buffer: Ptr, end: *mut TextIter);
        fn gtk_text_buffer_insert_with_tags_by_name(buffer: Ptr, at: *mut TextIter, text: *const c_char, size: c_int, tag: *const c_char, ...);
        fn gtk_text_buffer_insert(buffer: Ptr, at: *mut TextIter, text: *const c_char, size: c_int);
        fn gtk_scrolled_window_set_min_content_height(scroller: Ptr, height: c_int);
        fn gtk_entry_set_max_length(entry: Ptr, length: c_int);
        fn gtk_editable_set_width_chars(entry: Ptr, characters: c_int);
        fn gdk_display_get_clipboard(display: Ptr) -> Ptr;
        fn gdk_clipboard_set_text(clipboard: Ptr, text: *const c_char);
        fn gtk_css_provider_load_from_path(provider: Ptr, path: *const c_char);
        fn gtk_popover_new() -> Ptr;
        fn gtk_popover_set_child(popover: Ptr, child: Ptr);
        fn gtk_popover_set_pointing_to(popover: Ptr, rect: *const [c_int; 4]);
        fn gtk_popover_set_has_arrow(popover: Ptr, arrow: c_int);
        fn gtk_popover_set_autohide(popover: Ptr, autohide: c_int);
        fn gtk_popover_popup(popover: Ptr);
        fn gtk_popover_popdown(popover: Ptr);
        fn gtk_widget_set_parent(widget: Ptr, parent: Ptr);
        fn gtk_gesture_single_get_current_button(gesture: Ptr) -> c_uint;
        fn gtk_drag_source_new() -> Ptr;
        fn gtk_drag_source_set_actions(source: Ptr, actions: c_uint);
        fn gtk_drag_icon_get_for_drag(drag: Ptr) -> Ptr;
        fn gtk_drag_icon_set_child(icon: Ptr, child: Ptr);
        fn gdk_drag_set_hotspot(drag: Ptr, hot_x: c_int, hot_y: c_int);
        fn gtk_drop_controller_motion_new() -> Ptr;
        fn gtk_drop_target_new(kind: usize, actions: c_uint) -> Ptr;
        fn gtk_drop_target_get_current_drop(target: Ptr) -> Ptr;
        fn gtk_event_controller_get_widget(controller: Ptr) -> Ptr;
        fn gdk_file_list_get_type() -> usize;
        fn gdk_file_list_new_from_array(files: *const Ptr, count: usize) -> Ptr;
        fn gdk_file_list_get_files(list: Ptr) -> *mut SLink;
        fn gdk_content_provider_new_typed(kind: usize, ...) -> Ptr;
    }

    #[repr(C)]
    struct SLink {
        data: Ptr,
        next: *mut SLink,
    }

    #[link(name = "gobject-2.0")]
    unsafe extern "C" {
        fn g_object_bind_property(from: Ptr, property: *const c_char, to: Ptr, other: *const c_char, flags: c_uint) -> Ptr;
        fn g_signal_connect_data(
            instance: Ptr,
            signal: *const c_char,
            handler: unsafe extern "C" fn(),
            data: Ptr,
            destroy: unsafe extern "C" fn(Ptr, *mut Closure),
            flags: c_uint,
        ) -> usize;
        fn g_value_get_boxed(value: *const Value) -> Ptr;
        fn g_boxed_free(kind: usize, boxed: Ptr);
    }

    #[link(name = "gio-2.0")]
    unsafe extern "C" {
        fn g_file_new_for_path(path: *const c_char) -> Ptr;
        fn g_file_get_path(file: Ptr) -> *mut c_char;
        fn g_app_info_launch_default_for_uri(address: *const c_char, context: Ptr, error: *mut Ptr) -> c_int;
        fn g_file_monitor_file(file: Ptr, flags: c_int, stop: Ptr, error: *mut Ptr) -> Ptr;
    }

    #[link(name = "glib-2.0")]
    unsafe extern "C" {
        fn g_set_prgname(name: *const c_char);
        fn g_free(memory: *mut c_char);
        fn g_slist_free(list: *mut SLink);
        fn g_weak_ref_init(place: *mut Ptr, object: Ptr);
        fn g_weak_ref_get(place: *mut Ptr) -> Ptr;
        fn g_weak_ref_clear(place: *mut Ptr);
    }

    // GTK itself needs both, so they are always there.
    #[link(name = "gdk_pixbuf-2.0")]
    unsafe extern "C" {
        fn gdk_pixbuf_get_file_info(file: *const c_char, width: *mut c_int, height: *mut c_int) -> Ptr;
        fn gdk_pixbuf_new_from_file(file: *const c_char, error: *mut Ptr) -> Ptr;
        fn gdk_pixbuf_new_from_file_at_scale(file: *const c_char, width: c_int, height: c_int, keep: c_int, error: *mut Ptr) -> Ptr;
        fn gdk_pixbuf_new_subpixbuf(src: Ptr, src_x: c_int, src_y: c_int, width: c_int, height: c_int) -> Ptr;
        fn gdk_pixbuf_rotate_simple(src: Ptr, angle: c_int) -> Ptr;
        fn gdk_pixbuf_get_has_alpha(picture: Ptr) -> c_int;
        fn gdk_pixbuf_new_from_data(data: *const u8, colorspace: c_int, has_alpha: c_int, bits: c_int, width: c_int, height: c_int, rowstride: c_int, destroy: Ptr, destroy_data: Ptr) -> Ptr;
        fn gdk_pixbuf_savev(picture: Ptr, filename: *const c_char, kind: *const c_char, keys: *mut *const c_char, values: *mut *const c_char, error: *mut Ptr) -> c_int;
        fn gdk_pixbuf_apply_embedded_orientation(picture: Ptr) -> Ptr;
        fn gdk_pixbuf_get_width(picture: Ptr) -> c_int;
        fn gdk_pixbuf_get_height(picture: Ptr) -> c_int;
        fn gdk_pixbuf_get_n_channels(picture: Ptr) -> c_int;
        fn gdk_pixbuf_get_rowstride(picture: Ptr) -> c_int;
        fn gdk_pixbuf_read_pixels(picture: Ptr) -> *const u8;
        fn gdk_pixbuf_animation_new_from_file(file: *const c_char, error: *mut Ptr) -> Ptr;
        fn gdk_pixbuf_animation_is_static_image(film: Ptr) -> c_int;
        fn gdk_pixbuf_animation_get_iter(film: Ptr, start: Ptr) -> Ptr;
        fn gdk_pixbuf_animation_iter_advance(place: Ptr, now: Ptr) -> c_int;
        fn gdk_pixbuf_animation_iter_get_delay_time(place: Ptr) -> c_int;
        fn gdk_pixbuf_animation_iter_get_pixbuf(place: Ptr) -> Ptr;
    }

    #[link(name = "cairo")]
    unsafe extern "C" {
        fn cairo_move_to(pen: Ptr, x: f64, y: f64);
        fn cairo_line_to(pen: Ptr, x: f64, y: f64);
        fn cairo_rectangle(pen: Ptr, x: f64, y: f64, width: f64, height: f64);
        fn cairo_arc(pen: Ptr, x: f64, y: f64, radius: f64, from: f64, to: f64);
        fn cairo_set_source_rgba(pen: Ptr, red: f64, green: f64, blue: f64, alpha: f64);
        fn cairo_set_line_width(pen: Ptr, width: f64);
        fn cairo_set_line_cap(pen: Ptr, how: c_int);
        fn cairo_set_line_join(pen: Ptr, how: c_int);
        fn cairo_new_path(pen: Ptr);
        fn cairo_close_path(pen: Ptr);
        fn cairo_stroke(pen: Ptr);
        fn cairo_fill(pen: Ptr);
        fn cairo_select_font_face(pen: Ptr, name: *const c_char, slant: c_int, weight: c_int);
        fn cairo_set_font_size(pen: Ptr, size: f64);
        fn cairo_show_text(pen: Ptr, text: *const c_char);
        fn cairo_text_extents(pen: Ptr, text: *const c_char, size: *mut [f64; 6]);
    }

    /// Draws on an `area`, in points from its top left corner. It is only lent for one picture.
    pub struct Pen(Ptr);

    impl Pen {
        /// Red, green, blue and how solid, from 0 to 1
        pub fn color(&self, [red, green, blue, alpha]: [f64; 4]) {
            unsafe { cairo_set_source_rgba(self.0, red, green, blue, alpha) }
        }
        pub fn line(&self, points: &[(f64, f64)], width: f64) {
            let Some(((x, y), rest)) = points.split_first() else { return };
            unsafe {
                cairo_set_line_width(self.0, width);
                cairo_set_line_cap(self.0, 1); // round
                cairo_set_line_join(self.0, 1); // round
                cairo_move_to(self.0, *x, *y);
                for (x, y) in rest {
                    cairo_line_to(self.0, *x, *y);
                }
                cairo_stroke(self.0);
            }
        }
        pub fn rectangle(&self, x: f64, y: f64, width: f64, height: f64) {
            unsafe {
                cairo_rectangle(self.0, x, y, width, height);
                cairo_fill(self.0);
            }
        }
        pub fn frame(&self, x: f64, y: f64, width: f64, height: f64, line: f64) {
            unsafe {
                cairo_set_line_width(self.0, line);
                cairo_rectangle(self.0, x, y, width, height);
                cairo_stroke(self.0);
            }
        }
        pub fn pill(&self, x: f64, y: f64, width: f64, height: f64, radius: f64) {
            let r = radius.min(width / 2.0).min(height / 2.0);
            let q = std::f64::consts::FRAC_PI_2;
            unsafe {
                cairo_new_path(self.0);
                cairo_arc(self.0, x + width - r, y + r, r, -q, 0.0);
                cairo_arc(self.0, x + width - r, y + height - r, r, 0.0, q);
                cairo_arc(self.0, x + r, y + height - r, r, q, std::f64::consts::PI);
                cairo_arc(self.0, x + r, y + r, r, std::f64::consts::PI, 3.0 * q);
                cairo_close_path(self.0);
                cairo_fill(self.0);
            }
        }
        pub fn dot(&self, x: f64, y: f64, radius: f64) {
            unsafe {
                cairo_arc(self.0, x, y, radius, 0.0, std::f64::consts::TAU);
                cairo_fill(self.0);
            }
        }
        /// The size of all text that follows
        pub fn letters(&self, size: f64) {
            unsafe {
                cairo_select_font_face(self.0, c"Inter".as_ptr(), 0, 0);
                cairo_set_font_size(self.0, size);
            }
        }
        /// `part` of the text is on the left of x: 0 to begin there, 0.5 around it, 1 to end there. y is its lower edge.
        pub fn text(&self, text: &str, x: f64, y: f64, part: f64) {
            unsafe {
                cairo_move_to(self.0, x - self.width_of(text) * part, y);
                cairo_show_text(self.0, c(text).as_ptr());
            }
        }
        pub fn width_of(&self, text: &str) -> f64 {
            let mut size = [0.0; 6];
            unsafe { cairo_text_extents(self.0, c(text).as_ptr(), &mut size) };
            size[4]
        }
    }

    type Draw = Box<dyn Fn(&Pen, f64, f64)>;

    /// An `area` with what this function draws, which gets its width and height
    pub fn drawing(call: impl Fn(&Pen, f64, f64) + 'static) -> Object {
        unsafe extern "C" fn draw(_: Ptr, pen: Ptr, width: c_int, height: c_int, data: Ptr) {
            // SAFETY: GTK keeps the box until it calls `free`, and the pen for the time of this call.
            let call = unsafe { &*data.cast::<Draw>() };
            guarded((), || call(&Pen(pen), f64::from(width), f64::from(height)));
        }
        unsafe extern "C" fn free(data: Ptr) {
            // SAFETY: GTK calls this once, with the box from below.
            drop(unsafe { Box::from_raw(data.cast::<Draw>()) });
        }
        let area = area();
        let call: Draw = Box::new(call);
        unsafe { gtk_drawing_area_set_draw_func(area.0, draw, Box::into_raw(Box::new(call)).cast(), free) };
        area
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rgba {
        red: f32,
        green: f32,
        blue: f32,
        alpha: f32,
    }

    /// A place in a text. GTK's own is 80 bytes, and nothing in it is for others.
    #[repr(C, align(8))]
    struct TextIter([u8; 80]);

    /// How the desktop knows the program: the icon, the title bar and the taskbar go by it. Call it before `start`.
    pub fn name_program(id: &str) {
        unsafe { g_set_prgname(c(id).as_ptr()) }
    }

    /// The window of a program, which `close-request` may keep open
    pub fn window(title: &str, width: i32, height: i32) -> Object {
        unsafe {
            let window = Object::new(adw_window_new());
            gtk_window_set_title(window.0, c(title).as_ptr());
            gtk_window_set_default_size(window.0, width, height);
            window.class("frost")
        }
    }

    pub fn header_bar(title: &Object) -> Object {
        let bar = Object::new(unsafe { adw_header_bar_new() });
        unsafe { adw_header_bar_set_title_widget(bar.0, title.0) };
        bar
    }

    /// A list at the side, and next to it what was chosen there. In a narrow window the list is a drawer.
    pub fn split_view(side: &Object, content: &Object, width: (f64, f64)) -> Object {
        let split = Object::new(unsafe { adw_overlay_split_view_new() });
        unsafe {
            adw_overlay_split_view_set_sidebar(split.0, side.0);
            adw_overlay_split_view_set_content(split.0, content.0);
            adw_overlay_split_view_set_min_sidebar_width(split.0, width.0);
            adw_overlay_split_view_set_max_sidebar_width(split.0, width.1);
        }
        split
    }

    /// A row that goes on in the next line when there is no room. Everything in it is stretched to fill the line.
    pub fn wrapping_row(spacing: i32) -> Object {
        let row = Object::new(unsafe { adw_wrap_box_new() });
        unsafe {
            adw_wrap_box_set_child_spacing(row.0, spacing);
            adw_wrap_box_set_line_spacing(row.0, spacing);
            adw_wrap_box_set_justify(row.0, 1); // fill
            adw_wrap_box_set_justify_last_line(row.0, 1);
            adw_wrap_box_set_wrap_policy(row.0, 0); // only when the smallest sizes do not fit
        }
        row
    }

    /// Cells of the same size, between `least` and `most` in a line
    pub fn grid(least: u32, most: u32, spacing: u32) -> Object {
        let grid = Object::new(unsafe { gtk_flow_box_new() });
        unsafe {
            gtk_flow_box_set_selection_mode(grid.0, 0);
            gtk_flow_box_set_homogeneous(grid.0, 1);
            gtk_flow_box_set_min_children_per_line(grid.0, least);
            gtk_flow_box_set_max_children_per_line(grid.0, most);
            gtk_flow_box_set_column_spacing(grid.0, spacing);
            gtk_flow_box_set_row_spacing(grid.0, spacing);
        }
        grid
    }

    /// Tells `motion` where the pointer is.
    pub fn pointer_controller() -> Object {
        Object::owned(unsafe { gtk_event_controller_motion_new() })
    }

    /// Two fingers on a touchpad that go apart: tells `begin`, and `scale-changed` with how far since then.
    pub fn pinch_gesture() -> Object {
        Object::owned(unsafe { gtk_gesture_zoom_new() })
    }

    /// Empty room that tells `resize`
    pub fn area() -> Object {
        Object::new(unsafe { gtk_drawing_area_new() })
    }

    /// Tells `row-selected`.
    pub fn list() -> Object {
        Object::new(unsafe { gtk_list_box_new() })
    }

    /// For a `stack`: the next page fades in.
    pub fn fade(stack: &Object) {
        unsafe { gtk_stack_set_transition_type(stack.0, 1) }
    }

    pub fn toggle_button_with(child: &Object) -> Object {
        let button = Object::new(unsafe { gtk_toggle_button_new() });
        unsafe { gtk_button_set_child(button.0, child.0) };
        button
    }

    /// Opens a window to pick a color. Tells `notify::rgba`.
    pub fn color_button() -> Object {
        unsafe {
            let dialog = gtk_color_dialog_new();
            gtk_color_dialog_set_with_alpha(dialog, 0);
            let picker = gtk_color_dialog_button_new(dialog); // which takes the dialog over
            // So the theme's framed button rule leaves the circular swatch alone.
            let inner = gtk_widget_get_first_child(picker);
            if !inner.is_null() {
                gtk_widget_add_css_class(inner, c("flat").as_ptr());
            }
            Object::new(picker)
        }
    }

    /// Whether GTK understands this as a color
    pub fn is_color(text: &str) -> bool {
        unsafe { gdk_rgba_parse(&mut Rgba::default(), c(text).as_ptr()) != 0 }
    }

    /// Light or dark, for everything the theme leaves to GTK
    pub fn set_dark(dark: bool) {
        unsafe { adw_style_manager_set_color_scheme(adw_style_manager_get_default(), if dark { 4 } else { 1 }) }
    }

    /// Its first child is the bar, which can be hidden, and the other is below it.
    pub fn below_bar(bar: &Object, content: &Object) -> Object {
        let view = Object::new(unsafe { adw_toolbar_view_new() });
        unsafe {
            adw_toolbar_view_add_top_bar(view.0, bar.0);
            adw_toolbar_view_set_content(view.0, content.0);
        }
        view
    }

    /// Room for messages on top of something
    pub fn toasts(child: &Object) -> Object {
        let overlay = Object::new(unsafe { adw_toast_overlay_new() });
        unsafe { adw_toast_overlay_set_child(overlay.0, child.0) };
        overlay
    }

    /// Opens an address in the program that is for it.
    pub fn open_address(address: &str) {
        let mut error = null_mut();
        unsafe {
            g_app_info_launch_default_for_uri(c(address).as_ptr(), null_mut(), &mut error);
            if !error.is_null() {
                g_error_free(error);
            }
        }
    }

    type Finish = unsafe extern "C" fn(Ptr, Ptr, *mut Ptr) -> Ptr;
    type Picked = (Finish, Box<dyn FnOnce(std::path::PathBuf)>);

    /// Lets the user pick a file.
    pub fn pick_file(window: &Object, title: &str, call: impl FnOnce(std::path::PathBuf) + 'static) {
        ask_for_file(window, title, None, false, Box::new(call));
    }

    /// Lets the user choose where to save something, and under which name. A file that is there already is asked about.
    pub fn pick_place(window: &Object, title: &str, name: &str, call: impl FnOnce(std::path::PathBuf) + 'static) {
        ask_for_file(window, title, Some(name), false, Box::new(call));
    }

    /// Lets the user pick a photo or another picture.
    pub fn pick_picture(window: &Object, title: &str, call: impl FnOnce(std::path::PathBuf) + 'static) {
        ask_for_file(window, title, None, true, Box::new(call));
    }

    /// A picture as it is shown: RGBA, with the colors made darker by how much can be seen through
    pub struct Pixels {
        pub width: usize,
        pub height: usize,
        pub rgba: Vec<u8>,
        /// Whether something of it can be seen through
        pub clear: bool,
        /// Its size in the file, upright
        pub full: (i32, i32),
    }

    /// The pixels of a GdkPixbuf
    unsafe fn pixels_of(picture: Ptr) -> Option<Pixels> {
        // SAFETY: the pixels are copied while the picture is there. The last row may be shorter than the others.
        unsafe {
            let (width, height) = (gdk_pixbuf_get_width(picture) as usize, gdk_pixbuf_get_height(picture) as usize);
            let (parts, row) = (gdk_pixbuf_get_n_channels(picture) as usize, gdk_pixbuf_get_rowstride(picture) as usize);
            let start = gdk_pixbuf_read_pixels(picture);
            if start.is_null() || width == 0 || height == 0 || !(3..=4).contains(&parts) {
                return None;
            }
            let bytes = std::slice::from_raw_parts(start, row * (height - 1) + width * parts);
            let mut rgba = Vec::with_capacity(width * height * 4);
            let mut clear = false;
            for pixel in bytes.chunks(row).flat_map(|line| line[..width * parts].chunks_exact(parts)) {
                match pixel.get(3) {
                    Some(solid) if *solid < 255 => {
                        clear = true;
                        let part = |color: u8| (u32::from(color) * u32::from(*solid) / 255) as u8;
                        rgba.extend([part(pixel[0]), part(pixel[1]), part(pixel[2]), *solid]);
                    }
                    _ => rgba.extend([pixel[0], pixel[1], pixel[2], 255]),
                }
            }
            Some(Pixels { width, height, rgba, clear, full: (width as i32, height as i32) })
        }
    }

    /// Reads a picture of any kind that GTK knows, upright and not larger than this on its longer side. It is read in that
    /// size right away, as the photo of a phone would need 50 MB and more otherwise. A drawing (SVG) can be read `larger`
    /// than it says.
    pub fn read_pixels(file: &Path, most: i32, larger: bool) -> Option<Pixels> {
        let file = c_path(file);
        let (mut width, mut height, mut error) = (0, 0, null_mut());
        // SAFETY: both pictures are given back when this ends.
        unsafe {
            if gdk_pixbuf_get_file_info(file.as_ptr(), &mut width, &mut height).is_null() {
                return None;
            }
            let long = width.max(height);
            let most = if larger { most } else { most.min(long) }.max(1);
            let read = gdk_pixbuf_new_from_file_at_scale(file.as_ptr(), most, most, 1, &mut error);
            if !error.is_null() {
                g_error_free(error);
            }
            let read = (!read.is_null()).then(|| Object::owned(read))?;
            let upright = Object::owned(gdk_pixbuf_apply_embedded_orientation(read.0));
            let mut pixels = pixels_of(upright.0)?;
            if long > most {
                let turned = (width > height) != (pixels.width > pixels.height) && width != height;
                pixels.full = if turned { (height, width) } else { (width, height) };
            }
            Some(pixels)
        }
    }

    /// The same without anything to see through, which becomes dark
    pub fn read_picture(file: &Path, most: i32) -> Option<ashlar_native::png::Picture> {
        let Pixels { width, height, rgba, .. } = read_pixels(file, most, false)?;
        let pixels = rgba.chunks_exact(4).flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]).collect();
        Some(ashlar_native::png::Picture { width, height, pixels })
    }

    /// Crops `from` at full resolution after applying its EXIF orientation and `turns` clockwise quarter-turns,
    /// saving the result to `to` atomically. Returns the cropped `(width, height)` in pixels.
    pub fn crop_picture(from: &Path, to: &Path, turns: u8, crop: ashlar_native::pictures::Crop) -> Result<(i32, i32), String> {
        let from_c = c_path(from);
        let mut error = null_mut();
        // SAFETY: all created GdkPixbufs are owned and unref'd when dropped.
        unsafe {
            let raw = gdk_pixbuf_new_from_file(from_c.as_ptr(), &mut error);
            if !error.is_null() {
                g_error_free(error);
            }
            let raw = (!raw.is_null()).then(|| Object::owned(raw)).ok_or("This picture cannot be read.")?;
            let mut picture = Object::owned(gdk_pixbuf_apply_embedded_orientation(raw.0));
            let angle = match turns % 4 {
                1 => 270, // GDK_PIXBUF_ROTATE_CLOCKWISE
                2 => 180,
                3 => 90,  // GDK_PIXBUF_ROTATE_COUNTERCLOCKWISE
                _ => 0,
            };
            if angle != 0 {
                let turned = gdk_pixbuf_rotate_simple(picture.0, angle);
                if !turned.is_null() {
                    picture = Object::owned(turned);
                }
            }
            let full = (gdk_pixbuf_get_width(picture.0), gdk_pixbuf_get_height(picture.0));
            let (x, y, w, h) = crop.to_pixels(full);
            let sub = gdk_pixbuf_new_subpixbuf(picture.0, x, y, w, h);
            let sub = (!sub.is_null()).then(|| Object::owned(sub)).ok_or("Could not crop this picture.")?;

            let ext = to.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            let (kind, mut keys, mut vals): (&str, Vec<*const c_char>, Vec<*const c_char>) = match ext.as_str() {
                "jpg" | "jpeg" => ("jpeg", vec![c"quality".as_ptr(), std::ptr::null()], vec![c"92".as_ptr(), std::ptr::null()]),
                "bmp" => ("bmp", vec![std::ptr::null()], vec![std::ptr::null()]),
                "tif" | "tiff" => ("tiff", vec![std::ptr::null()], vec![std::ptr::null()]),
                _ => ("png", vec![std::ptr::null()], vec![std::ptr::null()]),
            };

            // JPEG cannot store transparency: flatten onto white if needed.
            let mut rgb_keep: Option<Vec<u8>> = None;
            let to_save = if kind == "jpeg" && gdk_pixbuf_get_has_alpha(sub.0) != 0 {
                let (width, height) = (w as usize, h as usize);
                let (parts, row) = (gdk_pixbuf_get_n_channels(sub.0) as usize, gdk_pixbuf_get_rowstride(sub.0) as usize);
                let start = gdk_pixbuf_read_pixels(sub.0);
                let bytes = std::slice::from_raw_parts(start, row * (height - 1) + width * parts);
                let mut rgb = Vec::with_capacity(width * height * 3);
                for px in bytes.chunks(row).flat_map(|line| line[..width * parts].chunks_exact(parts)) {
                    let a = u32::from(px[3]);
                    let blend = |v: u8| ((u32::from(v) * a + 255 * (255 - a)) / 255) as u8;
                    rgb.extend([blend(px[0]), blend(px[1]), blend(px[2])]);
                }
                let ptr = rgb.as_ptr();
                rgb_keep = Some(rgb);
                let flat = gdk_pixbuf_new_from_data(ptr, 0, 0, 8, w, h, w * 3, null_mut(), null_mut());
                (!flat.is_null()).then(|| Object::owned(flat)).ok_or("Could not save as JPEG.")?
            } else {
                sub
            };

            let folder = to.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let tmp_name = format!(".ashlar-crop-{}.{}", std::process::id(), if ext.is_empty() { "png" } else { &ext });
            let tmp = folder.join(tmp_name);
            let tmp_c = c_path(&tmp);
            let mut save_error = null_mut();
            let ok = gdk_pixbuf_savev(to_save.0, tmp_c.as_ptr(), c(kind).as_ptr(), keys.as_mut_ptr(), vals.as_mut_ptr(), &mut save_error);
            if !save_error.is_null() {
                g_error_free(save_error);
            }
            drop(rgb_keep);
            if ok == 0 {
                let _ = std::fs::remove_file(&tmp);
                return Err("Could not save the cropped picture.".into());
            }
            if let Err(err) = std::fs::rename(&tmp, to) {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("Could not save the picture: {err}."));
            }
            Ok((w, h))
        }
    }

    /// Reads a picture that moves, such as a GIF, one frame after another. `show` gets each and how many milliseconds it
    /// stays, waits that long, and says whether to go on. Nothing happens with one that is still.
    #[allow(deprecated)]
    pub fn play_picture(file: &Path, mut show: impl FnMut(Pixels, u64) -> bool) {
        let file = c_path(file);
        let mut error = null_mut();
        // SAFETY: the pixels of a frame are copied before the next one is asked for.
        unsafe {
            let film = gdk_pixbuf_animation_new_from_file(file.as_ptr(), &mut error);
            if !error.is_null() {
                g_error_free(error);
            }
            if film.is_null() {
                return;
            }
            let film = Object::owned(film);
            if gdk_pixbuf_animation_is_static_image(film.0) != 0 {
                return;
            }
            let place = Object::owned(gdk_pixbuf_animation_get_iter(film.0, null_mut()));
            loop {
                let stays = gdk_pixbuf_animation_iter_get_delay_time(place.0);
                let Some(pixels) = pixels_of(gdk_pixbuf_animation_iter_get_pixbuf(place.0)) else { return };
                // -1: the last one, which stays for good
                if !show(pixels, stays.max(20) as u64) || stays < 0 {
                    return;
                }
                gdk_pixbuf_animation_iter_advance(place.0, null_mut());
            }
        }
    }

    fn ask_for_file(window: &Object, title: &str, save_as: Option<&str>, pictures: bool, call: Box<dyn FnOnce(std::path::PathBuf)>) {
        unsafe extern "C" fn picked(dialog: Ptr, result: Ptr, data: Ptr) {
            // SAFETY: GTK calls this once, with the box from below.
            let (finish, call) = *unsafe { Box::from_raw(data.cast::<Picked>()) };
            let mut error = null_mut();
            let path = unsafe {
                let file = finish(dialog, result, &mut error);
                if !error.is_null() {
                    g_error_free(error); // nothing was picked
                }
                (!file.is_null()).then(|| g_file_get_path(Object::owned(file).0)).filter(|path| !path.is_null())
            };
            if let Some(path) = path {
                use std::os::unix::ffi::OsStrExt;
                let text = unsafe { std::ffi::CStr::from_ptr(path) };
                let file = std::ffi::OsStr::from_bytes(text.to_bytes()).into();
                unsafe { g_free(path) };
                guarded((), || call(file));
            }
        }
        unsafe {
            let dialog = Object::owned(gtk_file_dialog_new());
            gtk_file_dialog_set_title(dialog.0, c(title).as_ptr());
            if pictures {
                let filter = Object::owned(gtk_file_filter_new());
                gtk_file_filter_set_name(filter.0, c"Pictures".as_ptr());
                gtk_file_filter_add_mime_type(filter.0, c"image/*".as_ptr());
                gtk_file_dialog_set_default_filter(dialog.0, filter.0);
            }
            let data = |finish: Finish| Box::into_raw(Box::<Picked>::new((finish, call))).cast();
            if let Some(name) = save_as {
                gtk_file_dialog_set_initial_name(dialog.0, c(name).as_ptr());
                gtk_file_dialog_save(dialog.0, window.0, null_mut(), picked, data(gtk_file_dialog_save_finish));
            } else {
                gtk_file_dialog_open(dialog.0, window.0, null_mut(), picked, data(gtk_file_dialog_open_finish));
            }
        }
    }

    pub fn copy(text: &str) {
        unsafe { gdk_clipboard_set_text(gdk_display_get_clipboard(gdk_display_get_default()), c(text).as_ptr()) }
    }

    /// Calls the function when the file changes, for as long as the answer is kept.
    pub fn watch(path: &Path, call: impl Fn() + 'static) -> Option<Object> {
        unsafe {
            let file = Object::owned(g_file_new_for_path(c_path(path).as_ptr()));
            let mut error = null_mut();
            let monitor = g_file_monitor_file(file.0, 0, null_mut(), &mut error);
            if !error.is_null() {
                g_error_free(error);
            }
            let monitor = (!monitor.is_null()).then(|| Object(monitor))?;
            monitor.on("changed", move |_| {
                call();
                true
            });
            Some(monitor)
        }
    }

    // ---- Files

    unsafe extern "C" {
        fn g_content_type_guess(name: *const c_char, start: Ptr, size: usize, unsure: Ptr) -> *mut c_char;
        fn g_content_type_get_icon(kind: *const c_char) -> Ptr;
        fn g_content_type_get_description(kind: *const c_char) -> *mut c_char;
        fn g_app_info_get_all_for_type(kind: *const c_char) -> *mut Link;
        fn g_app_info_get_name(app: Ptr) -> *const c_char;
        fn g_app_info_launch_uris(app: Ptr, addresses: *mut Link, context: Ptr, error: *mut Ptr) -> c_int;
        fn g_file_monitor_directory(folder: Ptr, flags: c_int, stop: Ptr, error: *mut Ptr) -> Ptr;
        fn g_list_free(list: *mut Link);
        fn gdk_content_provider_new_for_bytes(kind: *const c_char, bytes: Ptr) -> Ptr;
        fn gdk_content_provider_new_union(providers: *mut Ptr, count: usize) -> Ptr;
        fn gdk_clipboard_set_content(clipboard: Ptr, provider: Ptr) -> c_int;
        fn gdk_clipboard_get_formats(clipboard: Ptr) -> Ptr;
        fn gdk_content_formats_contain_mime_type(formats: Ptr, kind: *const c_char) -> c_int;
        fn adw_toast_set_button_label(toast: Ptr, text: *const c_char);
    }

    /// `GList`
    #[repr(C)]
    struct Link {
        data: Ptr,
        next: *mut Link,
        before: *mut Link,
    }

    /// The kind of file that has a name like this
    fn kind_of(name: &str) -> CString {
        unsafe {
            let text = g_content_type_guess(c(name).as_ptr(), null_mut(), 0, null_mut());
            let kind = CStr::from_ptr(text).to_owned();
            g_free(text);
            kind
        }
    }

    /// For example "JPEG image"
    pub fn kind_of_file(name: &str) -> String {
        unsafe {
            let text = g_content_type_get_description(kind_of(name).as_ptr());
            let kind = CStr::from_ptr(text).to_string_lossy().into_owned();
            g_free(text);
            kind
        }
    }

    /// The apps that open files with a name like this: their names, and themselves for `open_with`
    pub fn apps_for(name: &str) -> Vec<(String, Object)> {
        let mut apps = Vec::new();
        // SAFETY: the list and its apps belong to this function, and each app is taken over by one Object.
        unsafe {
            let list = g_app_info_get_all_for_type(kind_of(name).as_ptr());
            let mut link = list;
            while !link.is_null() {
                let app = Object::owned((*link).data);
                apps.push((CStr::from_ptr(g_app_info_get_name(app.0)).to_string_lossy().into_owned(), app));
                link = (*link).next;
            }
            g_list_free(list);
        }
        apps
    }

    /// Returns whether the app was started.
    pub fn open_with(app: &Object, addresses: &[String]) -> bool {
        let texts: Vec<CString> = addresses.iter().map(|address| c(address)).collect();
        let mut error = null_mut();
        // SAFETY: the list is only read. It is built from its end, and its texts and links stay until the app was started.
        unsafe {
            let mut links: Vec<Box<Link>> = Vec::new();
            for text in texts.iter().rev() {
                let next = links.last_mut().map_or(null_mut(), |link| &raw mut **link);
                links.push(Box::new(Link { data: text.as_ptr().cast_mut().cast(), next, before: null_mut() }));
            }
            let first = links.last_mut().map_or(null_mut(), |link| &raw mut **link);
            let worked = g_app_info_launch_uris(app.0, first, null_mut(), &mut error) != 0;
            if !error.is_null() {
                g_error_free(error);
            }
            worked
        }
    }

    /// Calls the function whenever something in the folder changes, for as long as the answer is kept.
    pub fn watch_folder(folder: &Path, call: impl Fn() + 'static) -> Option<Object> {
        unsafe {
            let file = Object::owned(g_file_new_for_path(c_path(folder).as_ptr()));
            let mut error = null_mut();
            let monitor = g_file_monitor_directory(file.0, 0, null_mut(), &mut error);
            if !error.is_null() {
                g_error_free(error);
            }
            let monitor = (!monitor.is_null()).then(|| Object::owned(monitor))?;
            monitor.on("changed", move |_| {
                call();
                true
            });
            Some(monitor)
        }
    }

    /// Tells `changed`.
    pub fn clipboard() -> Object {
        Object(unsafe { g_object_ref(gdk_display_get_clipboard(gdk_display_get_default())) })
    }

    /// An empty picture for `set_file_icon`, `set_icon` or `set_small_picture`
    pub fn image(size: i32) -> Object {
        let image = Object::new(unsafe { gtk_image_new() });
        unsafe { gtk_image_set_pixel_size(image.0, size) };
        image
    }

    /// Cells for a list of any length. Only those in sight exist, and are used again for others.
    pub struct Cells {
        /// Tells `activate`.
        pub view: Object,
        texts: Object,
        /// Tells `selection-changed`.
        pub chosen: Object,
    }

    /// One of them. It has another position whenever it is used again.
    #[derive(Clone)]
    pub struct Spot(Object);

    impl Spot {
        /// The same for as long as the cell exists
        pub fn id(&self) -> usize {
            self.0.0 as usize
        }
        pub fn position(&self) -> Option<usize> {
            let at = unsafe { gtk_list_item_get_position(self.0.0) };
            (at != c_uint::MAX).then_some(at as usize)
        }
        pub fn set_child(&self, child: &Object) {
            unsafe { gtk_list_item_set_child(self.0.0, child.0) }
        }
        /// Where it is, for a function of its own child: that must not keep the cell.
        pub fn finder(&self) -> impl Fn() -> Option<usize> + 'static {
            let cell = self.0.0;
            // SAFETY: the child lives no longer than its cell does.
            move || {
                let at = unsafe { gtk_list_item_get_position(cell) };
                (at != c_uint::MAX).then_some(at as usize)
            }
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    pub enum Use {
        /// It is new, and needs a child.
        New,
        /// It has a position now.
        Shown,
        /// It is out of sight.
        Hidden,
        Gone,
    }

    impl Cells {
        pub fn new() -> Cells {
            unsafe {
                let texts = Object::owned(gtk_string_list_new(std::ptr::null()));
                // The selection takes the list over, and the view takes the selection over.
                let chosen = Object::owned(gtk_multi_selection_new(texts.clone().given()));
                let view = Object::new(gtk_grid_view_new(chosen.clone().given(), null_mut()));
                gtk_grid_view_set_enable_rubberband(view.0, 1);
                Cells { view, texts, chosen }
            }
        }

        /// One tap or click opens something, and nothing is chosen.
        pub fn open_at_once(&self) {
            unsafe {
                gtk_grid_view_set_enable_rubberband(self.view.0, 0);
                gtk_grid_view_set_single_click_activate(self.view.0, 1);
            }
        }

        /// Turns marquee (rubberband) selection on or off.
        pub fn set_rubberband(&self, on: bool) {
            unsafe { gtk_grid_view_set_enable_rubberband(self.view.0, c_int::from(on)) };
        }

        /// Makes the cells anew, at most this many side by side.
        pub fn make(&self, columns: u32, call: impl Fn(Use, &Spot) + 'static) {
            let factory = Object::owned(unsafe { gtk_signal_list_item_factory_new() });
            let call = Rc::new(call);
            for (signal, now) in [("setup", Use::New), ("bind", Use::Shown), ("unbind", Use::Hidden), ("teardown", Use::Gone)] {
                let call = call.clone();
                factory.on(signal, move |values| {
                    call(now, &Spot(values[1].object()));
                    true
                });
            }
            unsafe {
                gtk_grid_view_set_factory(self.view.0, factory.0);
                gtk_grid_view_set_max_columns(self.view.0, columns);
            }
        }

        /// Takes some away and puts others there. The texts are only for screen readers and searching.
        pub fn change(&self, at: usize, away: usize, new: &[String]) {
            let texts: Vec<CString> = new.iter().map(|text| c(text)).collect();
            let list: Vec<*const c_char> = texts.iter().map(|text| text.as_ptr()).chain([std::ptr::null()]).collect();
            // SAFETY: the list ends with a null, and GTK copies the texts.
            unsafe { gtk_string_list_splice(self.texts.0, at as c_uint, away as c_uint, list.as_ptr()) }
        }

        pub fn all_chosen(&self) -> Vec<usize> {
            unsafe {
                let set = gtk_selection_model_get_selection(self.chosen.0);
                let all = (0..gtk_bitset_get_size(set)).map(|at| gtk_bitset_get_nth(set, at as c_uint) as usize).collect();
                gtk_bitset_unref(set);
                all
            }
        }

        pub fn is_chosen(&self, at: usize) -> bool {
            unsafe { gtk_selection_model_is_selected(self.chosen.0, at as c_uint) != 0 }
        }

        pub fn choose(&self, at: usize, alone: bool) {
            unsafe { gtk_selection_model_select_item(self.chosen.0, at as c_uint, c_int::from(alone)) };
        }

        pub fn unchoose(&self, at: usize) {
            unsafe { gtk_selection_model_unselect_item(self.chosen.0, at as c_uint) };
        }

        pub fn choose_all(&self, all: bool) {
            let choose = if all { gtk_selection_model_select_all } else { gtk_selection_model_unselect_all };
            unsafe { choose(self.chosen.0) };
        }

        /// Scrolls there, and gives it the focus of the keyboard.
        pub fn go_to(&self, at: usize) {
            unsafe { gtk_grid_view_scroll_to(self.view.0, at as c_uint, 1, null_mut()) }
        }
    }

    impl Object {
        /// For a function that takes the reference over
        fn given(self) -> Ptr {
            let object = self.0;
            std::mem::forget(self);
            object
        }
        /// Takes everything out of a row or column.
        pub fn empty_box(&self) {
            unsafe {
                loop {
                    let child = gtk_widget_get_first_child(self.0);
                    if child.is_null() {
                        break;
                    }
                    gtk_box_remove(self.0, child);
                }
            }
        }
        /// Takes this out of the box it is in, if it is in one.
        pub fn leave_box(&self) {
            unsafe {
                let parent = gtk_widget_get_parent(self.0);
                if !parent.is_null() {
                    gtk_box_remove(parent, self.0);
                }
            }
        }
        /// Puts something else into `toasts`.
        pub fn set_toast_child(&self, child: &Object) {
            unsafe { adw_toast_overlay_set_child(self.0, child.0) }
        }
        /// Puts something else into both parts of a `split_view`.
        pub fn set_parts(&self, side: &Object, content: &Object) {
            unsafe {
                adw_overlay_split_view_set_sidebar(self.0, side.0);
                adw_overlay_split_view_set_content(self.0, content.0);
            }
        }
        /// For the `clipboard`: whether it holds this kind of content
        pub fn holds(&self, kind: &str) -> bool {
            unsafe { gdk_content_formats_contain_mime_type(gdk_clipboard_get_formats(self.0), c(kind).as_ptr()) != 0 }
        }
        /// For the `clipboard`: the same thing as several kinds of content. Without any the clipboard is empty.
        pub fn hold(&self, kinds: &[(&str, &str)]) {
            self.hold_bytes(&kinds.iter().map(|(kind, text)| (*kind, text.as_bytes())).collect::<Vec<_>>());
        }
        /// The same when some of it is no text
        pub fn hold_bytes(&self, kinds: &[(&str, &[u8])]) {
            // SAFETY: the union takes the providers over, and the clipboard keeps a reference of its own.
            unsafe {
                if kinds.is_empty() {
                    gdk_clipboard_set_content(self.0, null_mut());
                    return;
                }
                let provider = |(kind, content): &(&str, &[u8])| {
                    let bytes = g_bytes_new(content.as_ptr().cast(), content.len());
                    let provider = gdk_content_provider_new_for_bytes(c(kind).as_ptr(), bytes);
                    g_bytes_unref(bytes);
                    provider
                };
                let mut providers: Vec<Ptr> = kinds.iter().map(provider).collect();
                let all = Object::owned(gdk_content_provider_new_union(providers.as_mut_ptr(), providers.len()));
                gdk_clipboard_set_content(self.0, all.0);
            }
        }
        /// For an `image`: the icon of a folder, or of the kind of file that has a name like this
        pub fn set_file_icon(&self, name: &str, folder: bool) {
            let kind = if folder { c"inode/directory".to_owned() } else { kind_of(name) };
            unsafe {
                let icon = Object::owned(g_content_type_get_icon(kind.as_ptr()));
                gtk_image_set_from_gicon(self.0, icon.0);
            }
        }
        /// For an `image`
        pub fn set_small_picture(&self, texture: &Object) {
            unsafe { gtk_image_set_from_paintable(self.0, texture.0) }
        }
        /// Selects the first letters of a text field.
        pub fn select_first(&self, letters: usize) {
            unsafe { gtk_editable_select_region(self.0, 0, letters as c_int) }
        }
        /// For a window: whether keys go into a text now
        pub fn is_typing(&self) -> bool {
            unsafe {
                let field = gtk_root_get_focus(self.0);
                !field.is_null() && [gtk_text_get_type(), gtk_text_view_get_type()].iter().any(|kind| g_type_check_instance_is_a(field, *kind) != 0)
            }
        }
        /// Shows a message with a button in `toasts` for a while.
        /// The text of this button begins at its left side.
        pub fn align_button_text(&self) {
            unsafe {
                let text = gtk_widget_get_first_child(self.0);
                if !text.is_null() {
                    gtk_widget_set_halign(text, Align::Start as c_int);
                }
            }
        }
        /// Takes away what it shows, and what waits.
        pub fn clear_toasts(&self) {
            unsafe { adw_toast_overlay_dismiss_all(self.0) }
        }
        pub fn add_toast_with(&self, text: &str, button: &str, call: impl Fn() + 'static) {
            unsafe {
                let toast = Object::owned(adw_toast_new(c(text).as_ptr()));
                adw_toast_set_use_markup(toast.0, 0);
                adw_toast_set_timeout(toast.0, 8);
                adw_toast_set_button_label(toast.0, c(button).as_ptr());
                toast.on("button-clicked", move |_| {
                    call();
                    true
                });
                adw_toast_overlay_add_toast(self.0, toast.given()); // which takes it over
            }
        }
    }

    impl Style {
        /// Pictures that the file names are looked for next to it.
        pub fn load_file(&self, path: &Path) {
            unsafe { gtk_css_provider_load_from_path(self.0.0, c_path(path).as_ptr()) }
        }
    }

    impl Object {
        pub fn set_content(&self, content: &Object) {
            unsafe { adw_window_set_content(self.0, content.0) }
        }
        /// For a `header_bar`
        pub fn at_start(&self, child: &Object) {
            unsafe { adw_header_bar_pack_start(self.0, child.0) }
        }
        /// For a `header_bar`
        pub fn at_end(&self, child: &Object) {
            unsafe { adw_header_bar_pack_end(self.0, child.0) }
        }
        /// Shows or hides the bar of a `below_bar`.
        pub fn show_bar(&self, show: bool) {
            unsafe { adw_toolbar_view_set_reveal_top_bars(self.0, c_int::from(show)) }
        }
        /// Whether everything in a `row` or `column` gets the same room
        pub fn set_even(&self, even: bool) {
            unsafe { gtk_box_set_homogeneous(self.0, c_int::from(even)) }
        }
        /// Makes a `row` of it, or a `column`.
        pub fn set_across(&self, across: bool) {
            unsafe { gtk_orientable_set_orientation(self.0, c_int::from(!across)) }
        }
        /// Shows a message in `toasts` for a while.
        pub fn add_toast(&self, text: &str) {
            unsafe {
                let toast = adw_toast_new(c(text).as_ptr());
                adw_toast_set_use_markup(toast, 0);
                adw_toast_set_timeout(toast, 4);
                adw_toast_overlay_add_toast(self.0, toast); // which takes it over
            }
        }
        pub fn is_fullscreen(&self) -> bool {
            unsafe { gtk_window_is_fullscreen(self.0) != 0 }
        }
        pub fn set_fullscreen(&self, on: bool) {
            unsafe { if on { gtk_window_fullscreen(self.0) } else { gtk_window_unfullscreen(self.0) } }
        }
        /// Whether there is a button at this place in it
        pub fn has_button_at(&self, x: f64, y: f64) -> bool {
            unsafe {
                let hit = gtk_widget_pick(self.0, x, y, 0);
                !hit.is_null() && !gtk_widget_get_ancestor(hit, gtk_button_get_type()).is_null()
            }
        }
        /// Tells when a `scroller` is scrolled.
        pub fn on_scroll(&self, call: impl Fn(&[Value]) -> bool + 'static) {
            Object::new(unsafe { gtk_scrolled_window_get_vadjustment(self.0) }).on("value-changed", call);
        }
        pub fn right_margin(self, pixels: i32) -> Self {
            unsafe { gtk_widget_set_margin_end(self.0, pixels) };
            self
        }
        /// For a gesture: the finger is not for this one.
        pub fn leave(&self) {
            unsafe { gtk_gesture_set_state(self.0, 2) };
        }
        pub fn remove_page(&self, page: &Object) {
            unsafe { gtk_stack_remove(self.0, page.0) }
        }
        /// A `stack` that changes its size smoothly
        pub fn grows_smoothly(self) -> Self {
            unsafe { gtk_stack_set_interpolate_size(self.0, 1) };
            self
        }
        /// Shorter texts for these buttons while the window is like this
        pub fn short_texts_while(&self, condition: &str, texts: &[(&Object, &str)]) {
            unsafe {
                let breakpoint = adw_breakpoint_new(adw_breakpoint_condition_parse(c(condition).as_ptr()));
                for (button, text) in texts {
                    adw_breakpoint_add_setters(breakpoint, button.0, c"label".as_ptr(), c(text).as_ptr(), null_mut::<c_void>());
                }
                adw_window_add_breakpoint(self.0, breakpoint);
            }
        }
        /// Sets a yes-or-no property of a part of this window while the window is like this: "max-width: 740sp".
        pub fn while_window(&self, condition: &str, part: &Object, property: &str, on: bool) {
            unsafe {
                let breakpoint = adw_breakpoint_new(adw_breakpoint_condition_parse(c(condition).as_ptr()));
                adw_breakpoint_add_setters(breakpoint, part.0, c(property).as_ptr(), c_int::from(on), null_mut::<c_void>());
                adw_window_add_breakpoint(self.0, breakpoint);
            }
        }
        /// Sets the sidebar width range of a `split_view` while the window matches `condition`.
        #[allow(dead_code)] // Settings uses it.
        pub fn while_window_sidebar(&self, condition: &str, split: &Object, width: (f64, f64)) {
            unsafe {
                let breakpoint = adw_breakpoint_new(adw_breakpoint_condition_parse(c(condition).as_ptr()));
                adw_breakpoint_add_setters(
                    breakpoint,
                    split.0,
                    c"min-sidebar-width".as_ptr(),
                    width.0,
                    split.0,
                    c"max-sidebar-width".as_ptr(),
                    width.1,
                    null_mut::<c_void>(),
                );
                adw_window_add_breakpoint(self.0, breakpoint);
            }
        }
        /// The other object's property is always the same as this one's; `both` when it also goes the other way.
        pub fn ties(&self, property: &str, other: &Object, name: &str, both: bool) {
            unsafe { g_object_bind_property(self.0, c(property).as_ptr(), other.0, c(name).as_ptr(), 2 | c_uint::from(both)) };
        }
        #[allow(dead_code)] // Settings uses it.
        pub fn sidebar_min_width(&self) -> f64 {
            unsafe { adw_overlay_split_view_get_min_sidebar_width(self.0) }
        }
        pub fn is_drawer(&self) -> bool {
            unsafe { adw_overlay_split_view_get_collapsed(self.0) != 0 }
        }
        pub fn show_drawer(&self, show: bool) {
            unsafe { adw_overlay_split_view_set_show_sidebar(self.0, c_int::from(show)) }
        }
        /// Adds to a `wrapping_row`.
        pub fn wrap(self, child: &Object) -> Self {
            unsafe { adw_wrap_box_append(self.0, child.0) };
            self
        }
        /// Adds to a `grid`.
        pub fn cell(self, child: &Object) -> Self {
            unsafe { gtk_flow_box_append(self.0, child.0) };
            self
        }
        pub fn empty_grid(&self) {
            unsafe { gtk_flow_box_remove_all(self.0) }
        }
        /// Adds a row to a `list`.
        pub fn list_row(self, child: &Object) -> Self {
            unsafe { gtk_list_box_append(self.0, child.0) };
            self
        }
        pub fn select_row(&self, index: usize) {
            unsafe { gtk_list_box_select_row(self.0, gtk_list_box_get_row_at_index(self.0, index as c_int)) }
        }
        pub fn selected_row(&self) -> Option<usize> {
            unsafe {
                let row = gtk_list_box_get_selected_row(self.0);
                if row.is_null() { None } else { usize::try_from(gtk_list_box_row_get_index(row)).ok() }
            }
        }
        pub fn selectable(self) -> Self {
            unsafe { gtk_label_set_selectable(self.0, 1) };
            self
        }
        /// The color of a `color_button`, such as #0D9488
        pub fn color(&self) -> String {
            // SAFETY: the button keeps the color for as long as it is not changed.
            let color = unsafe { *gtk_color_dialog_button_get_rgba(self.0) };
            let part = |value: f32| (value * 255.0).round() as u8;
            format!("#{:02X}{:02X}{:02X}", part(color.red), part(color.green), part(color.blue))
        }
        pub fn set_color(&self, text: &str) {
            let mut color = Rgba::default();
            unsafe {
                if gdk_rgba_parse(&mut color, c(text).as_ptr()) != 0 {
                    gtk_color_dialog_button_set_rgba(self.0, &color);
                }
            }
        }
        /// Chooses this one of a `choice`, or none of them.
        pub fn choose(&self, position: Option<usize>) {
            unsafe { gtk_drop_down_set_selected(self.0, position.map_or(c_uint::MAX, |position| position as c_uint)) }
        }
        /// A `choice` with a search field, which finds every text that has the typed one in it
        pub fn searchable(self) -> Self {
            unsafe {
                let text = gtk_property_expression_new(gtk_string_object_get_type(), null_mut(), c"string".as_ptr());
                gtk_drop_down_set_expression(self.0, text);
                gtk_expression_unref(text);
                gtk_drop_down_set_enable_search(self.0, 1);
                gtk_drop_down_set_search_match_mode(self.0, 1); // Anywhere in the text
            }
            self
        }
        /// For a text field
        pub fn characters(self, shown: i32, most: i32) -> Self {
            unsafe {
                gtk_editable_set_width_chars(self.0, shown);
                gtk_entry_set_max_length(self.0, most);
            }
            self
        }
        pub fn set_title(&self, title: &str) {
            unsafe { gtk_window_set_title(self.0, c(title).as_ptr()) }
        }
        pub fn is_visible(&self) -> bool {
            unsafe { gtk_widget_get_visible(self.0) != 0 }
        }
        /// Another size for a window that is free
        pub fn widen(&self, width: i32, height: i32) {
            if self.is_free() {
                unsafe { gtk_window_set_default_size(self.0, width, height) }
            }
        }
        /// Draws an area again.
        pub fn redraw(&self) {
            unsafe { gtk_widget_queue_draw(self.0) }
        }
        /// A place in the window, counted from the corner of this widget
        pub fn from_window(&self, window: &Object, (x, y): (f64, f64)) -> (f64, f64) {
            let (at, mut here) = (Point { x: x as f32, y: y as f32 }, Point { x: 0.0, y: 0.0 });
            unsafe { gtk_widget_compute_point(window.0, self.0, &at, &mut here) };
            (f64::from(here.x), f64::from(here.y))
        }
        /// For a click gesture: which mouse button was pressed (1 left, 2 middle, 3 right, 8 back, 9 forward)
        pub fn button_used(&self) -> u32 {
            unsafe { gtk_gesture_single_get_current_button(self.0) }
        }
        /// Shows a popover menu at `(x, y)` inside its parent widget.
        pub fn popup_at(&self, content: &Object, x: i32, y: i32) {
            let area = [x, y, 1, 1];
            unsafe {
                gtk_popover_set_child(self.0, content.0);
                gtk_popover_set_pointing_to(self.0, &area);
                gtk_popover_popup(self.0);
            }
        }
        /// Closes an open popover menu.
        pub fn popdown(&self) {
            unsafe { gtk_popover_popdown(self.0) }
        }
    }

    /// A reusable popover attached to `parent`, without an arrow, for right-click and touch menus
    pub fn menu_popover(parent: &Object) -> Object {
        unsafe {
            let popover = Object::new(gtk_popover_new());
            gtk_popover_set_has_arrow(popover.0, 0);
            gtk_popover_set_autohide(popover.0, 1);
            gtk_widget_set_parent(popover.0, parent.0);
            popover
        }
    }

    /// Listens to every mouse button (left, middle, right, side back/forward)
    pub fn any_click_gesture() -> Object {
        let gesture = click_gesture();
        unsafe { gtk_gesture_single_set_button(gesture.0, 0) };
        gesture
    }

    /// Something that a handler of itself needs. With a clone, neither would ever be freed.
    pub struct Faint(Box<Cell<Ptr>>);

    impl Object {
        pub fn faint(&self) -> Faint {
            let place = Box::new(Cell::new(null_mut()));
            // SAFETY: GLib keeps the address, and that of what is in a box stays the same.
            unsafe { g_weak_ref_init(place.as_ptr(), self.0) };
            Faint(place)
        }
    }

    impl Faint {
        pub fn get(&self) -> Option<Object> {
            let object = unsafe { g_weak_ref_get(self.0.as_ptr()) };
            (!object.is_null()).then_some(Object(object))
        }
    }

    impl Drop for Faint {
        fn drop(&mut self) {
            unsafe { g_weak_ref_clear(self.0.as_ptr()) };
        }
    }

    /// Reads the pixel width and height of an image header without decoding the full image
    pub fn picture_dimensions(file: &Path) -> Option<(i32, i32)> {
        let file = c_path(file);
        let (mut width, mut height) = (0, 0);
        unsafe { (!gdk_pixbuf_get_file_info(file.as_ptr(), &mut width, &mut height).is_null() && width > 0 && height > 0).then_some((width, height)) }
    }

    type PrepareFiles = Box<dyn Fn(f64, f64) -> Vec<std::path::PathBuf>>;

    /// Lets the mouse or touchpad drag files from `widget` to folders, tabs, breadcrumbs, sidebar places or other apps.
    #[allow(dead_code)]
    pub fn drag_files(widget: &Object, files: impl Fn(f64, f64) -> Vec<std::path::PathBuf> + 'static) {
        drag_files_with(widget, files, |_| None, |_| {});
    }

    /// Like `drag_files`, with an optional floating preview widget and callbacks when the drag begins/ends.
    pub fn drag_files_with(
        widget: &Object,
        files: impl Fn(f64, f64) -> Vec<std::path::PathBuf> + 'static,
        preview: impl Fn(&[std::path::PathBuf]) -> Option<Object> + 'static,
        on_state: impl Fn(bool) + 'static,
    ) {
        struct DragState {
            files: PrepareFiles,
            chosen: Rc<RefCell<Vec<std::path::PathBuf>>>,
        }
        unsafe extern "C" fn prepare(source: Ptr, x: f64, y: f64, data: Ptr) -> Ptr {
            // Finger swipes belong to kinetic scrolling and touch gestures.
            let device = unsafe { gtk_event_controller_get_current_event_device(source) };
            if !device.is_null() && unsafe { gdk_device_get_source(device) } == 3 {
                return null_mut();
            }
            let state = unsafe { &*data.cast::<DragState>() };
            let paths = guarded(Vec::new(), || (state.files)(x, y));
            if paths.is_empty() {
                state.chosen.borrow_mut().clear();
                return null_mut();
            }
            *state.chosen.borrow_mut() = paths.clone();
            unsafe {
                let gfiles: Vec<Ptr> = paths.iter().map(|path| g_file_new_for_path(c_path(path).as_ptr())).collect();
                let kind = gdk_file_list_get_type();
                let list = gdk_file_list_new_from_array(gfiles.as_ptr(), gfiles.len());
                for file in gfiles {
                    g_object_unref(file);
                }
                let provider = gdk_content_provider_new_typed(kind, list);
                g_boxed_free(kind, list);
                provider
            }
        }
        unsafe extern "C" fn destroy(data: Ptr, _: *mut Closure) {
            drop(unsafe { Box::from_raw(data.cast::<DragState>()) });
        }
        let chosen: Rc<RefCell<Vec<std::path::PathBuf>>> = Rc::default();
        let on_state = Rc::new(on_state);
        let source = Object::owned(unsafe { gtk_drag_source_new() });
        let state = DragState { files: Box::new(files), chosen: chosen.clone() };
        unsafe {
            gtk_drag_source_set_actions(source.0, 1 | 2); // Copy | Move
            let handler: unsafe extern "C" fn() = std::mem::transmute(prepare as unsafe extern "C" fn(Ptr, f64, f64, Ptr) -> Ptr);
            g_signal_connect_data(source.0, c"prepare".as_ptr(), handler, Box::into_raw(Box::new(state)).cast(), destroy, 0);
        }
        let chosen_begin = chosen.clone();
        let on_begin = on_state.clone();
        source.on("drag-begin", move |values| {
            let paths = chosen_begin.borrow();
            if let Some(child) = preview(&paths) {
                let drag = values[1].object();
                unsafe {
                    let icon = gtk_drag_icon_get_for_drag(drag.0);
                    if !icon.is_null() {
                        gtk_drag_icon_set_child(icon, child.0);
                        gdk_drag_set_hotspot(drag.0, 20, 20);
                    }
                }
            }
            on_begin(true);
            false
        });
        let chosen_end = chosen.clone();
        let on_end = on_state.clone();
        source.on("drag-end", move |_| {
            chosen_end.borrow_mut().clear();
            on_end(false);
            false
        });
        let chosen_cancel = chosen;
        let on_cancel = on_state;
        source.on("drag-cancel", move |_| {
            chosen_cancel.borrow_mut().clear();
            on_cancel(false);
            false
        });
        widget.add_controller(source);
    }

    /// Tells where files are held above `widget`, and None when they are away again
    pub fn while_dragged(widget: &Object, call: impl Fn(Option<(f64, f64)>) + 'static) {
        let motion = Object::owned(unsafe { gtk_drop_controller_motion_new() });
        let call = Rc::new(call);
        let away = call.clone();
        motion.on("motion", move |values| {
            call(Some((values[1].double(), values[2].double())));
            true
        });
        motion.on("leave", move |_| {
            away(None);
            true
        });
        widget.add_controller(motion);
    }

    /// Accepts files dropped onto `widget`, adding CSS class `drop-hover` while hovered; `dropped` gets `(paths, copy)`.
    pub fn drop_files(widget: &Object, dropped: impl Fn(Vec<std::path::PathBuf>, bool) + 'static) {
        drop_files_at(widget, move |paths, copy, _| dropped(paths, copy));
    }

    /// The same, and where. Do not put one into another: the outer one gets what is dropped on the inner one.
    pub fn drop_files_at(widget: &Object, dropped: impl Fn(Vec<std::path::PathBuf>, bool, (f64, f64)) + 'static) {
        let target = Object::owned(unsafe { gtk_drop_target_new(gdk_file_list_get_type(), 1 | 2) });
        target.on("notify::current-drop", |values| {
            let target = values[0].object();
            unsafe {
                let widget = gtk_event_controller_get_widget(target.0);
                if !widget.is_null() {
                    let active = !gtk_drop_target_get_current_drop(target.0).is_null();
                    let set = if active { gtk_widget_add_css_class } else { gtk_widget_remove_css_class };
                    set(widget, c"drop-hover".as_ptr());
                }
            }
            true
        });
        target.on("drop", move |values| {
            use std::os::unix::ffi::OsStrExt;
            let mut paths = Vec::new();
            unsafe {
                // The signal wraps the dropped value in a value of its own.
                let dropped = g_value_get_boxed(&values[1]).cast::<Value>();
                let boxed = if dropped.is_null() { null_mut() } else { g_value_get_boxed(dropped) };
                if !boxed.is_null() {
                    let head = gdk_file_list_get_files(boxed);
                    let mut node = head;
                    while !node.is_null() {
                        let raw = g_file_get_path((*node).data);
                        if !raw.is_null() {
                            let bytes = CStr::from_ptr(raw).to_bytes();
                            paths.push(std::ffi::OsStr::from_bytes(bytes).into());
                            g_free(raw);
                        }
                        node = (*node).next;
                    }
                    g_slist_free(head);
                }
            }
            let copy = modifiers() & 4 != 0; // Ctrl held -> Copy, otherwise Move
            let ok = !paths.is_empty();
            if ok {
                dropped(paths, copy, (values[2].double(), values[3].double()));
            }
            ok
        });
        widget.add_controller(target);
    }

    impl Object {
        /// For a `text_view`: it can be written in, with room around the text.
        pub fn editable(self, room: i32) -> Self {
            unsafe {
                gtk_text_view_set_editable(self.0, 1);
                gtk_text_view_set_cursor_visible(self.0, 1);
                gtk_text_view_set_top_margin(self.0, room);
                gtk_text_view_set_bottom_margin(self.0, room);
                gtk_text_view_set_left_margin(self.0, room);
                gtk_text_view_set_right_margin(self.0, room);
            }
            self
        }
        /// What is in a `text_view`. It tells `changed`, and `modified-changed` when it is not as saved any more.
        pub fn text_buffer(&self) -> Object {
            Object(unsafe { g_object_ref(gtk_text_view_get_buffer(self.0)) })
        }
        /// The whole text of a `text_buffer`
        pub fn whole_text(&self) -> String {
            let (mut start, mut end) = (TextIter([0; 80]), TextIter([0; 80]));
            unsafe {
                gtk_text_buffer_get_bounds(self.0, &mut start, &mut end);
                let text = gtk_text_buffer_get_text(self.0, &start, &end, 1);
                let copy = CStr::from_ptr(text).to_string_lossy().into_owned();
                g_free(text);
                copy
            }
        }
        /// Another text in the `text_buffer`, as saved. Undo does not go back before it.
        pub fn begin_text(&self, text: &str) {
            let mut start = TextIter([0; 80]);
            unsafe {
                gtk_text_buffer_begin_irreversible_action(self.0);
                gtk_text_buffer_set_text(self.0, c(text).as_ptr(), -1);
                gtk_text_buffer_end_irreversible_action(self.0);
                gtk_text_buffer_get_iter_at_offset(self.0, &mut start, 0);
                gtk_text_buffer_select_range(self.0, &start, &start);
                gtk_text_buffer_set_modified(self.0, 0);
            }
        }
        /// Whether the `text_buffer` is not as saved
        pub fn is_modified(&self) -> bool {
            unsafe { gtk_text_buffer_get_modified(self.0) != 0 }
        }
        pub fn set_modified(&self, modified: bool) {
            unsafe { gtk_text_buffer_set_modified(self.0, c_int::from(modified)) }
        }
        pub fn undo(&self) {
            unsafe { gtk_text_buffer_undo(self.0) }
        }
        pub fn redo(&self) {
            unsafe { gtk_text_buffer_redo(self.0) }
        }
        /// Other letters in place of these in the `text_buffer`, as one step for Undo. The cursor is after them.
        pub fn put_text(&self, (from, to): (usize, usize), text: &str) {
            let (mut start, mut end) = (TextIter([0; 80]), TextIter([0; 80]));
            unsafe {
                gtk_text_buffer_begin_user_action(self.0);
                gtk_text_buffer_get_iter_at_offset(self.0, &mut start, from as c_int);
                gtk_text_buffer_get_iter_at_offset(self.0, &mut end, to as c_int);
                gtk_text_buffer_delete(self.0, &mut start, &mut end);
                gtk_text_buffer_insert(self.0, &mut start, c(text).as_ptr(), -1);
                gtk_text_buffer_select_range(self.0, &start, &start);
                gtk_text_buffer_end_user_action(self.0);
            }
        }
        /// Puts the cursor of a `text_buffer` behind this many letters.
        pub fn move_cursor(&self, at: usize) {
            let mut here = TextIter([0; 80]);
            unsafe {
                gtk_text_buffer_get_iter_at_offset(self.0, &mut here, at as c_int);
                gtk_text_buffer_select_range(self.0, &here, &here);
            }
        }
        /// For a `scroller`: whether it also scrolls sideways when that is needed
        pub fn scrolls_across(&self, across: bool) {
            unsafe { gtk_scrolled_window_set_policy(self.0, if across { 1 } else { 2 }, 1) }
        }
        /// For a `text_view`: whether long lines go on below, and whether all letters are as wide as the others
        pub fn writes_like(&self, wrapped: bool, same_width: bool) {
            unsafe {
                gtk_text_view_set_wrap_mode(self.0, if wrapped { 3 } else { 0 });
                gtk_text_view_set_monospace(self.0, c_int::from(same_width));
            }
        }
        /// Where the selection of the `text_buffer` begins and ends, in letters. Without one both are at the cursor.
        pub fn selection(&self) -> (usize, usize) {
            let (mut start, mut end) = (TextIter([0; 80]), TextIter([0; 80]));
            unsafe {
                gtk_text_buffer_get_selection_bounds(self.0, &mut start, &mut end);
                (gtk_text_iter_get_offset(&start) as usize, gtk_text_iter_get_offset(&end) as usize)
            }
        }
        /// Selects these letters of a `text_view`, and scrolls there.
        pub fn select_text(&self, (from, to): (usize, usize)) {
            let (mut start, mut end) = (TextIter([0; 80]), TextIter([0; 80]));
            unsafe {
                let buffer = gtk_text_view_get_buffer(self.0);
                gtk_text_buffer_get_iter_at_offset(buffer, &mut start, from as c_int);
                gtk_text_buffer_get_iter_at_offset(buffer, &mut end, to as c_int);
                gtk_text_buffer_select_range(buffer, &end, &start);
                gtk_text_view_scroll_to_iter(self.0, &mut end, 0.1, 0, 0.0, 0.0);
            }
        }
        /// For a `text_view`: letters of the same width, and a green style for `add_line`
        pub fn as_log(self) -> Self {
            unsafe {
                gtk_text_view_set_monospace(self.0, 1);
                let (color, bold) = (c"foreground".as_ptr(), c"weight".as_ptr());
                let buffer = gtk_text_view_get_buffer(self.0);
                gtk_text_buffer_create_tag(buffer, c"done".as_ptr(), color, c"#5aa574".as_ptr(), bold, 700 as c_int, null_mut::<c_void>());
            }
            self
        }
        /// Adds a line to a text `as_log`, and scrolls there.
        pub fn add_line(&self, line: &str, green: bool) {
            let line = c(&format!("{}\n", line.trim_end()));
            let mut end = TextIter([0; 80]);
            unsafe {
                let buffer = gtk_text_view_get_buffer(self.0);
                gtk_text_buffer_get_end_iter(buffer, &mut end);
                if green {
                    gtk_text_buffer_insert_with_tags_by_name(buffer, &mut end, line.as_ptr(), -1, c"done".as_ptr(), null_mut::<c_void>());
                } else {
                    gtk_text_buffer_insert(buffer, &mut end, line.as_ptr(), -1);
                }
            }
            self.show_end();
        }
        /// A scroller is at least this high.
        pub fn at_least(self, height: i32) -> Self {
            unsafe { gtk_scrolled_window_set_min_content_height(self.0, height) };
            self
        }
        /// Scrolls to the text field in use whenever the height changes, so that the on-screen keyboard does not hide it.
        pub fn keeps_typing_in_sight(self) -> Self {
            let page = self.clone();
            self.on_new_height(move |_| {
                let page = page.clone();
                once_after(1, move || unsafe {
                    let root = gtk_widget_get_root(page.0);
                    let field = if root.is_null() { null_mut() } else { gtk_root_get_focus(root) };
                    if !field.is_null() && g_type_check_instance_is_a(field, gtk_text_get_type()) != 0 && gtk_widget_is_ancestor(field, page.0) != 0 {
                        Object(g_object_ref(gtk_widget_get_parent(field))).scroll_into_view();
                    }
                });
                true
            });
            self
        }

        fn is_maximized(&self) -> bool {
            unsafe { gtk_window_is_maximized(self.0) != 0 }
        }
        /// Not beside another window, and not filling the screen already
        fn is_free(&self) -> bool {
            let surface = unsafe { gtk_native_get_surface(self.0) };
            let tiled = !surface.is_null() && unsafe { gdk_toplevel_get_state(surface) } & 1 << 7 != 0;
            !self.is_maximized() && !tiled
        }
        /// A window made for the wide screen leaves half of the upright one empty, so it gets all of it there, and its
        /// size back afterwards. Call it before `present`.
        pub fn fills_upright_screen(&self) {
            let Some(screen) = monitor() else { return };
            let (window, watched) = (self.clone(), screen.clone());
            let before = Cell::new(None);
            let fit = move || {
                let (width, height) = size(&watched);
                if height > width {
                    if before.get().is_none() && window.is_free() {
                        let mut size = (0, 0);
                        unsafe {
                            gtk_window_get_default_size(window.0, &mut size.0, &mut size.1);
                            gtk_window_maximize(window.0);
                        }
                        before.set(Some(size));
                    }
                } else if let Some((width, height)) = before.take()
                    && window.is_maximized() // not when it was put beside another window in the meantime
                {
                    unsafe { gtk_window_unmaximize(window.0) };
                    let window = window.clone();
                    // The desktop gives the window a size that fits the upright screen.
                    once_after(300, move || {
                        if width.min(height) > 0 && window.is_free() {
                            unsafe { gtk_window_set_default_size(window.0, width, height) };
                        }
                    });
                }
            };
            fit();
            screen.on("notify::geometry", move |_| {
                fit();
                true
            });
            // GTK keeps the monitor for as long as there is one.
        }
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
