//! The lock screen: a curtain with the clock, and a keypad for the PIN below it. Face unlock looks for the
//! user meanwhile. Started by `ashlar-lock`, which starts it again after a crash.
//!
//! It uses Wayland's session lock: the compositor itself keeps everything else off the screen, and it stays
//! locked when this program ends without unlocking. Only a real unlock ends it with 0.

#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;

use ashlar_native::lock::{self, Entry, Tries, has_pin, is_right};
use ashlar_native::{clock, home, style_files};
use gtk::session::{self, SessionLock};
use gtk::{Align, Layer, Object, Screen};
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant, SystemTime};

/// Written by `faceunlock enroll`
const FACE_FILE: &str = "/etc/keyboardpop/face/ashlar.npy";
const FACE_TIMEOUT: Duration = Duration::from_secs(8);
const RETRY: &str = "👁 Retry IR Face Unlock";
const LOOKING: &str = "👁 Looking for you (Surface IR)…";
const SWIPE: f64 = 70.0;

/// The lock screen on one monitor. All of them show the same.
struct View {
    pages: Object,
    keypad: Object,
    clock: Object,
    date: Object,
    face: Object,
    dots: Object,
    retry: Object,
}

struct Lock {
    me: Weak<Self>,
    session: Option<SessionLock>,
    views: RefCell<Vec<View>>,
    entry: RefCell<Entry>,
    tries: RefCell<Tries>,
    /// A PIN is being checked.
    checking: Cell<bool>,
    curtain_is_up: Cell<bool>,
    looking: Cell<bool>,
    unlocking: Cell<bool>,
}

impl Screen for Lock {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

fn pin_file() -> std::path::PathBuf {
    home(".config/ashlar/pin.sha256")
}

fn knows_a_face() -> bool {
    Path::new(FACE_FILE).exists()
}

/// Whether the camera sees the user's face
fn face_is_right() -> bool {
    let child = Command::new("sudo")
        .args(["-n", "/usr/local/bin/faceunlock", "verify", "ashlar"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return false };
    let end = Instant::now() + FACE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                return false;
            }
        }
    }
}

/// The power button turns the light of the screen off.
fn is_dark() -> bool {
    fs::read_dir("/sys/class/backlight").into_iter().flatten().flatten().any(|light| {
        fs::read_to_string(light.path().join("brightness")).is_ok_and(|level| level.trim() == "0")
    })
}

impl Lock {
    /// Locks the screen. None when that is not possible now.
    fn start() -> Option<Rc<Self>> {
        let session = SessionLock::new();
        let lock = Rc::new_cyclic(|me: &Weak<Self>| Self {
            me: me.clone(),
            session,
            views: RefCell::default(),
            entry: RefCell::default(),
            tries: RefCell::new(Tries::load(home(".local/share/ashlar/pin-tries"))),
            checking: Cell::new(false),
            curtain_is_up: Cell::new(false),
            looking: Cell::new(false),
            unlocking: Cell::new(false),
        });
        if let Some(session) = &lock.session {
            // For every monitor there is, and for one that is plugged in later
            session.0.on("monitor", lock.handler(|lock, values| {
                let window = session::window();
                lock.fill(&window);
                session::cover(&values[0].object(), &values[1].object(), &window);
            }));
            // Another program holds the lock, or the compositor has ended it. `ashlar-lock` tries again.
            for signal in ["failed", "unlocked"] {
                session.0.on(signal, lock.handler(move |lock, _| {
                    if !lock.unlocking.get() {
                        eprintln!("the lock has {signal}");
                        std::process::exit(1)
                    }
                }));
            }
            if !session.lock() {
                return None;
            }
        } else {
            // A compositor without session lock: cover the screen at least.
            let window = gtk::screen_window("Ashlar Lock", "ashlar-lock", Layer::Overlay);
            lock.fill(&window);
            window.present();
        }
        lock.every(5000, Self::show_time);
        lock.look_for_face();
        Some(lock)
    }

    fn fill(&self, window: &Object) {
        window.set_class("lock-bg", true);
        let wake = gtk::first(gtk::click_gesture());
        wake.on("pressed", self.handler(|_, values| {
            // The first touch only turns the light on again.
            if is_dark() {
                values[0].object().claim();
                let _ = Command::new("/usr/local/bin/ashlar-blackout").arg("wake").stdin(Stdio::null()).spawn();
            }
        }));
        window.add_controller(wake);
        let keys = gtk::key_controller();
        keys.on("key-pressed", self.handler(|lock, values| lock.on_key(values[1].uint())));
        window.add_controller(keys);

        let view = View {
            pages: gtk::stack(320),
            keypad: gtk::column(12).centered(),
            clock: gtk::label("").class("lock-time").left(),
            date: gtk::label("").class("lock-date").left(),
            face: gtk::label("").class("lock-face").left().wrapped(),
            dots: gtk::label("Enter PIN").class("lock-dots"),
            retry: gtk::button(RETRY).class("flat"),
        };
        session::slide_up(&view.pages);
        let texts = gtk::column(4)
            .with(&view.clock)
            .with(&view.date)
            .with(&view.face)
            .with(&gtk::label("↑ Swipe up to unlock").class("lock-hint").left())
            .halign(Align::Start)
            .margins(0, 56, 64);
        let curtain = gtk::column(0).hexpand().vexpand().with(&gtk::column(0).vexpand()).with(&texts);
        let swipe = gtk::drag_gesture();
        swipe.on("drag-end", self.handler(|lock, values| {
            if values[2].double() < -SWIPE {
                lock.raise_curtain();
            }
        }));
        curtain.add_controller(swipe);
        let tap = gtk::click_gesture();
        tap.on("released", self.handler(|lock, _| lock.raise_curtain()));
        curtain.add_controller(tap);

        let mut keypad = view.keypad.clone().with(&gtk::label("👤 ashlar").class("lock-date")).with(&view.dots);
        for keys in [["1", "2", "3"], ["4", "5", "6"], ["7", "8", "9"], ["⌫", "0", "✓"]] {
            let mut row = gtk::row(8).even().halign(Align::Center);
            for key in keys {
                let button = gtk::button(key).class("pad-btn");
                self.on_click(&button, move |lock| lock.press(key));
                row = row.with(&button);
            }
            keypad = keypad.with(&row);
        }
        if knows_a_face() {
            self.on_click(&view.retry, Self::look_for_face);
            keypad = keypad.with(&view.retry);
        }

        view.pages.add_page(&curtain);
        view.pages.add_page(&keypad);
        window.set_child(&view.pages);
        if self.curtain_is_up.get() {
            view.pages.show_page(&view.keypad);
        }
        self.views.borrow_mut().push(view);
        self.show_time();
    }

    fn each(&self, call: impl Fn(&View)) {
        self.views.borrow().iter().for_each(call);
    }

    fn show_time(&self) {
        let (time, date) = (clock::text("%-I:%M"), clock::text("%A, %B %-d"));
        self.each(|view| {
            view.clock.set_text(&time);
            view.date.set_text(&date);
        });
    }

    fn unlock(&self) -> ! {
        self.unlocking.set(true);
        self.tries.borrow_mut().forget();
        if let Some(session) = &self.session {
            session.unlock();
        }
        std::process::exit(0)
    }

    fn raise_curtain(&self) {
        if !has_pin(&pin_file()) {
            self.unlock();
        }
        if !self.curtain_is_up.replace(true) && self.must_wait() {
            self.count_down();
        }
        self.each(|view| view.pages.show_page(&view.keypad));
    }

    // ---- PIN

    /// Whether it is too early for another PIN
    fn must_wait(&self) -> bool {
        let wait = self.tries.borrow().wait(SystemTime::now());
        if !wait.is_zero() {
            self.say(&lock::wait_text(wait));
        }
        !wait.is_zero()
    }

    /// Counts down until the next PIN may be entered
    fn count_down(&self) {
        if self.must_wait() {
            self.later(500, Self::count_down);
        } else {
            self.say("Enter PIN");
        }
    }

    fn press(&self, key: &str) {
        if self.checking.get() || self.must_wait() {
            return;
        }
        match key {
            "✓" => return self.submit(),
            "⌫" => self.entry.borrow_mut().remove_last(),
            digit => digit.chars().for_each(|digit| self.entry.borrow_mut().add(digit)),
        }
        let dots = self.entry.borrow().dots();
        self.say(if dots.is_empty() { "Enter PIN" } else { &dots });
    }

    fn submit(&self) {
        if self.checking.get() || self.must_wait() {
            return;
        }
        let entered = self.entry.borrow_mut().take();
        if entered.is_empty() {
            return self.say("Enter PIN");
        }
        self.checking.set(true);
        self.tries.borrow_mut().count(SystemTime::now());
        self.say("Checking…");
        let check = move || {
            let file = pin_file();
            let is_right = is_right(&file, &entered);
            if is_right && lock::is_old(&file) {
                // Stored by an older version. If this fails, the old one still works.
                let _ = lock::store(&file, &entered);
            }
            is_right
        };
        self.work(check, |lock, is_right| {
            if is_right {
                lock.unlock();
            }
            lock.checking.set(false);
            if lock.must_wait() {
                lock.count_down();
            } else {
                lock.say("Wrong PIN");
            }
        });
    }

    fn say(&self, text: &str) {
        self.each(|view| view.dots.set_text(text));
    }

    fn on_key(&self, key: u32) {
        const KEYPAD_0: u32 = 0xffb0;
        const KEYPAD_9: u32 = 0xffb9;
        let digit = match key {
            0x30..=0x39 => char::from_u32(key),
            KEYPAD_0..=KEYPAD_9 => char::from_u32(key - KEYPAD_0 + 0x30),
            _ => None,
        };
        let is_enter = matches!(key, 0xff0d | 0xff8d);
        if !self.curtain_is_up.get() && (is_enter || matches!(key, 0x20 | 0xff52) || digit.is_some()) {
            self.raise_curtain(); // Enter, Space, Up, or the PIN right away
            if digit.is_none() {
                return;
            }
        }
        match digit {
            Some(digit) => self.press(digit.encode_utf8(&mut [0; 4])),
            None if !self.curtain_is_up.get() => {}
            None if is_enter => self.submit(),
            None if key == 0xff08 => self.press("⌫"),
            None => {}
        }
    }

    // ---- Face

    fn look_for_face(&self) {
        if !knows_a_face() || self.looking.replace(true) {
            return;
        }
        self.each(|view| {
            view.face.set_text(LOOKING);
            view.retry.set_button_text(LOOKING);
        });
        self.work(face_is_right, |lock, is_right| {
            lock.looking.set(false);
            let (text, button) = if is_right {
                lock.later(240, |lock| lock.unlock());
                ("✓ Face recognized — Welcome back!", "✓ Welcome back!")
            } else {
                ("Swipe up to enter PIN or retry Face Unlock", RETRY)
            };
            lock.each(|view| {
                view.face.set_text(text);
                view.retry.set_button_text(button);
            });
        });
    }
}

fn main() -> ExitCode {
    if !gtk::start() {
        return ExitCode::FAILURE;
    }
    gtk::Style::new(600).load(include_str!("style.css"));
    let own: Vec<_> = style_files().iter().filter_map(|file| fs::read_to_string(file).ok()).collect();
    gtk::Style::new(800).load(&own.join("\n"));
    let lock = Lock::start();
    if lock.is_some() {
        gtk::run_main_loop();
    }
    // Told to stop, and not unlocked: `ashlar-lock` starts it again.
    ExitCode::FAILURE
}
