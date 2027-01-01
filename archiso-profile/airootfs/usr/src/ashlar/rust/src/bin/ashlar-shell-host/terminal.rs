//! A view with a terminal in it, only for `ashlar-terminal`. What a terminal has to understand comes from VTE, GNOME's
//! library for it. It is looked for when the program starts: AshlarOS is built without it, also on tablets that do not
//! have the package (vte4) yet.

use super::*;
use std::ffi::CStr;
use std::ptr::null;

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> Ptr;
    fn dlsym(library: Ptr, name: *const c_char) -> Ptr;
}

#[link(name = "pango-1.0")]
unsafe extern "C" {
    fn pango_font_description_from_string(text: *const c_char) -> Ptr;
    fn pango_font_description_free(font: Ptr);
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_free(memory: *mut c_char);
}

#[link(name = "gtk-4")]
unsafe extern "C" {
    fn gtk_widget_observe_controllers(widget: Ptr) -> Ptr;
    fn gtk_event_controller_get_propagation_phase(controller: Ptr) -> c_int;
    fn gtk_gesture_single_get_type() -> usize;
}

type Started = unsafe extern "C" fn(Ptr, c_int, Ptr, Ptr);

/// Red, green, blue and how solid, from 0 to 1
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color(pub [f32; 4]);

macro_rules! vte {
    ($(fn $name:ident($($kind:ty),*) $(-> $answer:ty)?;)*) => {
        #[derive(Clone, Copy)]
        struct Vte { $($name: unsafe extern "C" fn($($kind),*) $(-> $answer)?,)* }

        impl Vte {
            fn load() -> Option<Vte> {
                // SAFETY: the types are those in the header files of VTE 0.84 for GTK 4.
                unsafe {
                    let library = dlopen(c"libvte-2.91-gtk4.so.0".as_ptr(), 2);
                    if library.is_null() {
                        return None;
                    }
                    $(
                        let $name = dlsym(library, concat!("vte_", stringify!($name), "\0").as_ptr().cast());
                        if $name.is_null() {
                            return None;
                        }
                    )*
                    Some(Vte { $($name: std::mem::transmute::<Ptr, unsafe extern "C" fn($($kind),*) $(-> $answer)?>($name),)* })
                }
            }
        }
    };
}

vte! {
    fn terminal_new() -> Ptr;
    fn terminal_spawn_async(Ptr, c_int, *const c_char, *const *const c_char, *const *const c_char, c_int, Ptr, Ptr, Ptr, c_int, Ptr, Started, Ptr);
    fn terminal_set_font(Ptr, Ptr);
    fn terminal_set_colors(Ptr, *const Color, *const Color, *const Color, usize);
    fn terminal_set_color_cursor(Ptr, *const Color);
    fn terminal_set_color_highlight(Ptr, *const Color);
    fn terminal_set_color_highlight_foreground(Ptr, *const Color);
    fn terminal_set_scrollback_lines(Ptr, std::ffi::c_long);
    fn terminal_set_scroll_unit_is_pixels(Ptr, c_int);
    fn terminal_set_enable_fallback_scrolling(Ptr, c_int);
    fn terminal_set_scroll_on_keystroke(Ptr, c_int);
    fn terminal_set_scroll_on_output(Ptr, c_int);
    fn terminal_set_mouse_autohide(Ptr, c_int);
    fn terminal_set_audible_bell(Ptr, c_int);
    fn terminal_set_allow_hyperlink(Ptr, c_int);
    fn terminal_match_add_regex(Ptr, Ptr, u32) -> c_int;
    fn terminal_match_set_cursor_name(Ptr, c_int, *const c_char);
    fn terminal_check_match_at(Ptr, f64, f64, *mut c_int) -> *mut c_char;
    fn terminal_check_hyperlink_at(Ptr, f64, f64) -> *mut c_char;
    fn terminal_get_text_range_format(Ptr, c_int, std::ffi::c_long, std::ffi::c_long, std::ffi::c_long, std::ffi::c_long, *mut usize) -> *mut c_char;
    fn terminal_get_text_format(Ptr, c_int) -> *mut c_char;
    fn terminal_get_cursor_position(Ptr, *mut std::ffi::c_long, *mut std::ffi::c_long);
    fn terminal_get_row_count(Ptr) -> std::ffi::c_long;
    fn terminal_get_has_selection(Ptr) -> c_int;
    fn terminal_copy_clipboard_format(Ptr, c_int);
    fn terminal_paste_clipboard(Ptr);
    fn terminal_select_all(Ptr);
    fn terminal_unselect_all(Ptr);
    fn terminal_feed(Ptr, *const c_char, isize);
    fn terminal_feed_child(Ptr, *const c_char, isize);
    fn terminal_get_char_width(Ptr) -> std::ffi::c_long;
    fn terminal_get_char_height(Ptr) -> std::ffi::c_long;
    fn terminal_get_column_count(Ptr) -> std::ffi::c_long;
    fn terminal_get_window_title(Ptr) -> *const c_char;
    fn terminal_search_set_regex(Ptr, Ptr, u32);
    fn terminal_search_set_wrap_around(Ptr, c_int);
    fn terminal_search_find_next(Ptr) -> c_int;
    fn terminal_search_find_previous(Ptr) -> c_int;
    fn regex_new_for_match(*const c_char, isize, u32, *mut Ptr) -> Ptr;
    fn regex_new_for_search(*const c_char, isize, u32, *mut Ptr) -> Ptr;
    fn regex_unref(Ptr) -> Ptr;
}

thread_local!(static VTE: Option<Vte> = Vte::load());

/// Whether the library is installed
pub fn is_there() -> bool {
    VTE.with(Option::is_some)
}

fn vte() -> Vte {
    VTE.with(|vte| *vte).expect("is_there was asked")
}

// PCRE2's numbers: letters of every language, many lines, and no difference between small and capital letters
const UTF: u32 = 0x0008_0000;
const MULTILINE: u32 = 0x0000_0400;
const CASELESS: u32 = 0x0000_0008;
const TEXT: c_int = 1;

/// A text that the library gives away
unsafe fn taken(text: *mut c_char) -> Option<String> {
    (!text.is_null()).then(|| unsafe {
        let copy = CStr::from_ptr(text).to_string_lossy().into_owned();
        g_free(text);
        copy
    })
}

type Done = Box<dyn FnOnce(Result<u32, String>)>;

unsafe extern "C" fn on_started(_: Ptr, pid: c_int, error: Ptr, data: Ptr) {
    // SAFETY: `start` gave this box, and VTE calls back exactly once. The message is the third part of a GError.
    let done = unsafe { Box::from_raw(data.cast::<Done>()) };
    let result = if error.is_null() {
        Ok(pid as u32)
    } else {
        Err(unsafe { CStr::from_ptr(*error.cast::<*const c_char>().add(1)) }.to_string_lossy().into_owned())
    };
    guarded((), || done(result));
}

/// The view. Its child is only there after `start`.
#[derive(Clone)]
pub struct Terminal(pub Object);

impl Terminal {
    pub fn new(address: &str) -> Terminal {
        let vte = vte();
        // SAFETY: the widget is new, and every text lives until the call is over.
        unsafe {
            let terminal = Object::new((vte.terminal_new)());
            let it = terminal.0;
            (vte.terminal_set_scrollback_lines)(it, 10_000);
            // The scroller around it glides, which it can only with pixels.
            (vte.terminal_set_scroll_unit_is_pixels)(it, 1);
            (vte.terminal_set_enable_fallback_scrolling)(it, 0);
            (vte.terminal_set_scroll_on_keystroke)(it, 1);
            (vte.terminal_set_scroll_on_output)(it, 0);
            (vte.terminal_set_mouse_autohide)(it, 1);
            (vte.terminal_set_audible_bell)(it, 0);
            (vte.terminal_set_allow_hyperlink)(it, 1);
            (vte.terminal_search_set_wrap_around)(it, 1);
            let mut error = null_mut();
            let pattern = (vte.regex_new_for_match)(c(address).as_ptr(), -1, UTF | MULTILINE, &mut error);
            if pattern.is_null() {
                g_error_free(error);
            } else {
                let tag = (vte.terminal_match_add_regex)(it, pattern, 0);
                (vte.terminal_match_set_cursor_name)(it, tag, c"pointer".as_ptr());
                (vte.regex_unref)(pattern);
            }
            Terminal(terminal)
        }
    }

    /// Runs the program in it. `done` gets its number, or why it did not start.
    pub fn start(&self, folder: &str, words: &[String], done: impl FnOnce(Result<u32, String>) + 'static) {
        const SEARCH_PATH: c_int = 1 << 2;
        let words: Vec<CString> = words.iter().map(|word| c(word)).collect();
        let pointers: Vec<*const c_char> = words.iter().map(|word| word.as_ptr()).chain([null()]).collect();
        let done: Done = Box::new(done);
        // SAFETY: VTE copies the words, and gives the box back to `on_started`.
        unsafe {
            (vte().terminal_spawn_async)(
                self.0.0, 0, c(folder).as_ptr(), pointers.as_ptr(), null(), SEARCH_PATH,
                null_mut(), null_mut(), null_mut(), -1, null_mut(), on_started, Box::into_raw(Box::new(done)).cast(),
            );
        }
    }

    /// VTE takes a finger for a mouse: it selects from the first moment on, and nothing scrolls. So its own gestures sleep
    /// from when a finger comes down until the next button of a mouse. `around` is any widget around it.
    pub fn leave_fingers(&self, around: &Object) {
        const BUTTON_PRESS: c_int = 2;
        const TOUCH_BEGIN: c_int = 17;
        let mut own = Vec::new();
        // SAFETY: the list gives each controller with a reference, which Object takes over.
        unsafe {
            let list = Object::owned(gtk_widget_observe_controllers(self.0.0));
            for at in 0.. {
                let controller = g_list_model_get_item(list.0, at);
                if controller.is_null() {
                    break;
                }
                let controller = Object::owned(controller);
                if g_type_check_instance_is_a(controller.0, gtk_gesture_single_get_type()) != 0 {
                    let phase = gtk_event_controller_get_propagation_phase(controller.0);
                    own.push((controller, phase));
                }
            }
        }
        let watch = first(Object::owned(unsafe { gtk_event_controller_legacy_new() }));
        let sleep = Cell::new(false);
        watch.on("event", move |values| {
            // SAFETY: the event belongs to the controller, and lives as long as this signal.
            let kind = unsafe {
                let event = gtk_event_controller_get_current_event(g_value_get_object(&values[0]));
                if event.is_null() { return false } else { gdk_event_get_event_type(event) }
            };
            if (kind == TOUCH_BEGIN || kind == BUTTON_PRESS) && sleep.replace(kind == TOUCH_BEGIN) != (kind == TOUCH_BEGIN) {
                for (controller, phase) in &own {
                    unsafe { gtk_event_controller_set_propagation_phase(controller.0, if kind == TOUCH_BEGIN { 0 } else { *phase }) };
                }
            }
            false
        });
        around.add_controller(watch);
    }

    pub fn set_font(&self, font: &str) {
        unsafe {
            let font = pango_font_description_from_string(c(font).as_ptr());
            (vte().terminal_set_font)(self.0.0, font);
            pango_font_description_free(font);
        }
    }

    pub fn set_colors(&self, text: Color, ground: Color, all: &[Color; 16], chosen: Color) {
        unsafe {
            (vte().terminal_set_colors)(self.0.0, &text, &ground, all.as_ptr(), all.len());
            (vte().terminal_set_color_cursor)(self.0.0, &text);
            (vte().terminal_set_color_highlight)(self.0.0, &chosen);
            (vte().terminal_set_color_highlight_foreground)(self.0.0, &text);
        }
    }

    /// The address below this point, from the text or from a program that marks its links
    pub fn address_at(&self, x: f64, y: f64) -> Option<String> {
        unsafe {
            let link = taken((vte().terminal_check_hyperlink_at)(self.0.0, x, y));
            link.or_else(|| taken((vte().terminal_check_match_at)(self.0.0, x, y, &mut 0)))
        }
    }

    /// How wide and high a letter is
    pub fn letter(&self) -> (f64, f64) {
        unsafe { ((vte().terminal_get_char_width)(self.0.0).max(1) as f64, (vte().terminal_get_char_height)(self.0.0).max(1) as f64) }
    }

    pub fn columns(&self) -> i64 {
        unsafe { (vte().terminal_get_column_count)(self.0.0) }
    }

    /// The number of the first row that can be scrolled to. VTE counts from the very first line there ever was, also after
    /// old ones were cleared, and has no function that tells. But what is seen is known, and where the cursor is: one of
    /// the rows around it is the first one in sight. `above` and `below` are how many rows are out of sight.
    pub fn first_row(&self, above: i64, below: i64) -> i64 {
        let (mut row, rows) = (0, unsafe { (vte().terminal_get_row_count)(self.0.0) });
        unsafe { (vte().terminal_get_cursor_position)(self.0.0, null_mut(), &mut row) };
        let seen = unsafe { taken((vte().terminal_get_text_format)(self.0.0, TEXT)) }.unwrap_or_default();
        let is_first = |first: &i64| {
            // The window can show a part of a row above and one below.
            (rows - 1..=rows + 2).any(|count| self.text((*first, 0), (first + count, 0)).trim_end() == seen.trim_end())
        };
        (row - rows - 1 - below..=row + 1 - below).rev().find(is_first).unwrap_or(above).max(above) - above
    }

    /// The text from one place to another: rows and columns from the very first line on, without the last column
    pub fn text(&self, from: (i64, i64), to: (i64, i64)) -> String {
        unsafe { taken((vte().terminal_get_text_range_format)(self.0.0, TEXT, from.0, from.1, to.0, to.1, null_mut())) }.unwrap_or_default()
    }

    pub fn has_selection(&self) -> bool {
        unsafe { (vte().terminal_get_has_selection)(self.0.0) != 0 }
    }

    pub fn copy(&self) {
        unsafe { (vte().terminal_copy_clipboard_format)(self.0.0, TEXT) }
    }

    pub fn paste(&self) {
        unsafe { (vte().terminal_paste_clipboard)(self.0.0) }
    }

    pub fn select_all(&self) {
        unsafe { (vte().terminal_select_all)(self.0.0) }
    }

    pub fn unselect(&self) {
        unsafe { (vte().terminal_unselect_all)(self.0.0) }
    }

    /// Writes onto the screen, as if the program had said it
    pub fn say(&self, text: &str) {
        unsafe { (vte().terminal_feed)(self.0.0, text.as_ptr().cast(), text.len() as isize) }
    }

    /// Types it for the program
    pub fn type_in(&self, text: &str) {
        unsafe { (vte().terminal_feed_child)(self.0.0, text.as_ptr().cast(), text.len() as isize) }
    }

    pub fn title(&self) -> String {
        unsafe {
            let title = (vte().terminal_get_window_title)(self.0.0);
            if title.is_null() { String::new() } else { CStr::from_ptr(title).to_string_lossy().into_owned() }
        }
    }

    /// Looks for this text, which is none when it is empty.
    pub fn look_for(&self, text: &str) {
        let plain: String = text.chars().flat_map(|letter| (!letter.is_alphanumeric() && letter.is_ascii() && letter != ' ').then_some('\\').into_iter().chain([letter])).collect();
        unsafe {
            let mut error = null_mut();
            let pattern = if text.is_empty() { null_mut() } else { (vte().regex_new_for_search)(c(&plain).as_ptr(), -1, UTF | MULTILINE | CASELESS, &mut error) };
            if !error.is_null() {
                g_error_free(error);
            }
            (vte().terminal_search_set_regex)(self.0.0, pattern, 0);
            if !pattern.is_null() {
                (vte().regex_unref)(pattern);
            }
        }
    }

    /// Goes to the next place with that text, `up` to the one before. False when there is none.
    pub fn find(&self, up: bool) -> bool {
        unsafe { (if up { vte().terminal_search_find_previous } else { vte().terminal_search_find_next })(self.0.0) != 0 }
    }
}
