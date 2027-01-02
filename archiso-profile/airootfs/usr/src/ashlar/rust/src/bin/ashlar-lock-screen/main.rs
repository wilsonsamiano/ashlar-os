//! The lock screen: a curtain with the clock, and a keypad for the PIN below it. Face unlock looks for the
//! user meanwhile, and the fingerprint reader waits for a finger. Started by `ashlar-lock`, which starts it again after a crash.
//!
//! It uses Wayland's session lock: the compositor itself keeps everything else off the screen, and it stays
//! locked when this program ends without unlocking. Only a real unlock ends it with 0.

#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;

use ashlar_native::accounts::{Person, face_file, my_uid};
use ashlar_native::approve::{self, Answer, Safe};
use ashlar_native::lock::{self, Entry};
use ashlar_native::{clock, finger, first_lock, guard, style_files, take_over_lock, tell_first_lock};
use gtk::session::{self, SessionLock};
use gtk::{Align, Layer, Object, Screen};
use std::cell::{Cell, RefCell};
use std::fs;
use std::process::{Command, ExitCode, Stdio};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const RETRY: &str = "👁 Retry Face Unlock";
const LOOKING: &str = "👁 Looking for you…";
const SWIPE: f64 = 70.0;
const HINT: &str = "Enter PIN";
/// `ashlar-lock` passes this on: somebody tapped "Switch Account", so the keypad is there at once.
const SWITCH: &str = "ASHLAR_LOCK_SWITCH";
/// Another desktop takes at most so long. Then something went wrong.
const SWITCHING: u32 = 60_000;
/// After so many wrong fingers only the PIN or the face opens it, until it is locked again.
const MOST_WRONG: usize = 5;

enum Finger {
    Right,
    Wrong,
    /// Nothing is looked for anymore.
    Ended,
}

/// The lock screen on one monitor. All of them show the same.
struct View {
    pages: Object,
    keypad: Object,
    /// The picture and the name of whoever is to enter the PIN: one page for everybody with an account
    faces: Object,
    people: Vec<Object>,
    /// The buttons to change to somebody
    others: Vec<Object>,
    note: Object,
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
    /// No PIN is looked at before this.
    next_try: Cell<Instant>,
    /// A PIN is being checked.
    checking: Cell<bool>,
    curtain_is_up: Cell<bool>,
    looking: Cell<bool>,
    /// The fingerprint reader waits for a finger.
    feeling: Cell<bool>,
    finger_wanted: Arc<AtomicBool>,
    wrong_fingers: Cell<usize>,
    unlocking: Cell<bool>,
    /// Everybody with an account. The first is the one whose desktop this is.
    people: Vec<Person>,
    /// Whose PIN is entered
    chosen: Cell<usize>,
    /// The PIN was right, and the other desktop is on its way.
    switching: Cell<bool>,
}

impl Screen for Lock {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

fn knows_a_face() -> bool {
    face_file(my_uid()).exists()
}

/// Whether the camera sees the user's face
fn face_is_right() -> bool {
    approve::ask("face-check", "").is_some_and(|answer| Answer::read(&answer) == Some(Answer::Right))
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
            next_try: Cell::new(Instant::now()),
            checking: Cell::new(false),
            curtain_is_up: Cell::new(false),
            looking: Cell::new(false),
            feeling: Cell::new(false),
            finger_wanted: Arc::default(),
            wrong_fingers: Cell::new(0),
            unlocking: Cell::new(false),
            people: Person::all(),
            chosen: Cell::new(0),
            switching: Cell::new(false),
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
            if let Some(first) = first_lock() {
                session.0.on("locked", move |_| {
                    // Locked comes before the first picture of this lock screen.
                    gtk::once_after(500, move || tell_first_lock(first));
                    true
                });
                take_over_lock(first);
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
        lock.feel_for_finger();
        lock.every(3000, Self::feel_for_finger);
        lock.work(|| approve::ask("pin-wait", ""), |lock, answer| {
            if let Some(Answer::Wait(time)) = answer.and_then(|answer| Answer::read(&answer)) {
                lock.wait(time);
            }
        });
        if std::env::var_os(SWITCH).is_some() {
            lock.raise_curtain();
        }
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

        let faces = gtk::stack(160);
        let people: Vec<_> = self.people.iter().map(|person| {
            let picture = person.picture.as_ref().and_then(|file| gtk::icon(&file.to_string_lossy(), 88));
            let page = picture.iter().fold(gtk::column(6), |page, picture| page.with(picture)).with(&gtk::label(&person.name).class("lock-date"));
            faces.add_page(&page);
            page
        }).collect();
        let others: Vec<_> = self.people.iter().enumerate().map(|(at, person)| {
            let picture = person.picture.as_ref().and_then(|file| gtk::icon(&file.to_string_lossy(), 34));
            let parts = picture.iter().fold(gtk::row(8), |row, picture| row.with(picture)).with(&gtk::label(&person.name));
            let button = gtk::button_with(&parts).class("lock-other");
            self.on_click(&button, move |lock| lock.choose(at));
            button
        }).collect();
        let view = View {
            pages: gtk::stack(320),
            keypad: gtk::column(12).centered(),
            faces,
            people,
            others,
            note: gtk::label("").class("lock-note").wrapped().at_most(44),
            clock: gtk::label("").class("lock-time").left(),
            date: gtk::label("").class("lock-date").left(),
            face: gtk::label("").class("lock-face").left().wrapped(),
            dots: gtk::label(HINT).class("lock-dots").wrapped().lines_centered().at_most(32).halign(Align::Center),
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

        let mut keypad = view.keypad.clone().with(&view.faces).with(&view.note).with(&view.dots);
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
        if self.people.len() > 1 {
            let row = view.others.iter().fold(gtk::row(10), |row, button| row.with(button)).halign(Align::Center);
            keypad = keypad.with(&if self.people.len() > 4 { gtk::row_scroller(&row) } else { row });
        }

        view.pages.add_page(&curtain);
        view.pages.add_page(&keypad);
        window.set_child(&view.pages);
        if self.curtain_is_up.get() {
            view.pages.show_page(&view.keypad);
        }
        self.views.borrow_mut().push(view);
        self.show_person();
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

    // ---- Another account

    /// Shows whose PIN is wanted, and the others to change to.
    fn show_person(&self) {
        let (chosen, me) = (self.chosen.get(), &self.people[0].name);
        let is_other = chosen != 0;
        let note = format!("This opens another desktop. Everything that is open in the account of {me} closes, and what is not saved there is lost.");
        self.each(|view| {
            view.faces.show_page(&view.people[chosen]);
            view.note.set_text(if is_other { &note } else { "" });
            view.note.show(is_other);
            view.retry.show(!is_other);
            view.others.iter().enumerate().for_each(|(at, button)| button.show(at != chosen));
        });
    }

    fn choose(&self, at: usize) {
        if self.checking.get() || self.switching.get() {
            return;
        }
        self.chosen.set(at);
        self.entry.borrow_mut().take();
        self.next_try.set(Instant::now()); // Everybody has wrong PINs of their own.
        self.show_person();
        self.say(HINT);
    }

    /// The other desktop ends this one, with the lock screen. Until then it stays locked.
    fn switch(&self) {
        self.switching.set(true);
        self.say("");
        let text = format!("Opening the desktop of {}…", self.people[self.chosen.get()].name);
        self.each(|view| view.note.set_text(&text));
        self.later(SWITCHING, |lock| {
            lock.switching.set(false);
            lock.choose(0);
            lock.say("That did not work. Try again.");
        });
    }

    fn unlock(&self) -> ! {
        self.unlocking.set(true);
        if let Some(session) = &self.session {
            session.unlock();
        }
        std::process::exit(0)
    }

    fn raise_curtain(&self) {
        if !Safe::default().is_set() {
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
        let wait = self.next_try.get().saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            self.say(&lock::wait_text(wait));
        }
        !wait.is_zero()
    }

    fn wait(&self, time: Duration) {
        self.next_try.set(Instant::now() + time);
        if self.curtain_is_up.get() && !time.is_zero() {
            self.count_down();
        }
    }

    /// Counts down until the next PIN may be entered
    fn count_down(&self) {
        if self.must_wait() {
            self.later(500, Self::count_down);
        } else {
            self.say(HINT);
        }
    }

    fn press(&self, key: &str) {
        if self.checking.get() || self.switching.get() || self.must_wait() {
            return;
        }
        match key {
            "✓" => return self.submit(),
            "⌫" => self.entry.borrow_mut().remove_last(),
            digit => digit.chars().for_each(|digit| self.entry.borrow_mut().add(digit)),
        }
        let dots = self.entry.borrow().dots();
        self.say(if dots.is_empty() { HINT } else { &dots });
    }

    fn submit(&self) {
        if self.checking.get() || self.switching.get() || self.must_wait() {
            return;
        }
        let entered = self.entry.borrow_mut().take();
        if entered.is_empty() {
            return self.say(HINT);
        }
        self.checking.set(true);
        self.say("Checking…");
        // Only root can read the PIN, and counts the wrong ones.
        let chosen = self.chosen.get();
        let command = if chosen == 0 { "pin-check".to_string() } else { format!("switch-to-{}", self.people[chosen].uid) };
        self.work(move || approve::ask(&command, &entered), move |lock, answer| {
            lock.checking.set(false);
            match answer.and_then(|answer| Answer::read(&answer)) {
                Some(Answer::Right) if chosen != 0 => lock.switch(),
                Some(Answer::Right) => lock.unlock(),
                Some(Answer::Wrong) => lock.say("Wrong PIN"),
                Some(Answer::Wait(time)) => lock.wait(time),
                Some(Answer::Closed(why)) => lock.say(&format!("{why}. An administrator’s PIN gives {} more minutes.", guard::MORE)),
                None => lock.say("Could not check the PIN. Try again."),
            }
        });
    }

    fn say(&self, text: &str) {
        // A sentence has to break, or it is wider than a screen that is upright, and the lock screen ends.
        let long = text.chars().count() > 20;
        self.each(|view| {
            view.dots.set_class("lock-says", long);
            view.dots.set_text(text);
        });
    }

    fn on_key(&self, key: u32) {
        let digit = lock::digit(key);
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
            if lock.switching.get() {
                return;
            }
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

impl Lock {
    // ---- Finger

    /// Has the reader wait for a finger while the screen is lit. Called all the time, as the reader is gone for a moment
    /// after sleep.
    fn feel_for_finger(&self) {
        let is_wanted = finger::is_saved() && !is_dark() && self.wrong_fingers.get() < MOST_WRONG;
        self.finger_wanted.store(is_wanted, Ordering::Relaxed);
        if !is_wanted || self.feeling.get() {
            return;
        }
        let me = self.me.clone();
        let line = gtk::line(move |news| me.upgrade().is_some_and(|lock| {
            lock.on_finger(news);
            true
        }));
        let Ok(line) = line else { return };
        self.feeling.set(true);
        let wanted = self.finger_wanted.clone();
        std::thread::spawn(move || {
            let is_right = finger::follow("finger-check", |word, _| {
                if word == "wrong" {
                    line.send(Finger::Wrong);
                }
                wanted.load(Ordering::Relaxed)
            });
            line.send(if is_right { Finger::Right } else { Finger::Ended });
        });
    }

    fn on_finger(&self, news: Finger) {
        match news {
            Finger::Right | Finger::Wrong if self.switching.get() => {}
            Finger::Right => {
                self.each(|view| view.face.set_text("✓ Fingerprint recognized — Welcome back!"));
                self.later(160, |lock| lock.unlock());
            }
            Finger::Wrong => {
                self.wrong_fingers.set(self.wrong_fingers.get() + 1);
                let text = if self.wrong_fingers.get() < MOST_WRONG { "Fingerprint not recognized. Try again" } else { "Too many wrong fingerprints. Enter your PIN" };
                self.each(|view| view.face.set_text(text));
            }
            Finger::Ended => self.feeling.set(false),
        }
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
