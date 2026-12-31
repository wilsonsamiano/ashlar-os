//! The volume indicator: a small card at the top of the screen while the sound is being turned up or down.
//! The brightness keys show the same card (`ashlar-ctl brightness up`). Other changes of the brightness do not, as the
//! light sensor makes them all the time.
//!
//! It watches the speakers themselves, so the volume keys, the side rail, Settings and a voice command all show it.
//! The first reading is only remembered, so opening the shell does not flash the card.

use crate::gtk::{self, Object, Screen, Style};
use ashlar_native::sound::{Kind, Microphone, level_of, microphone, subscribe};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// How long the card stays after the last change
const HIDE_AFTER_MS: u32 = 1400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sound {
    pub percent: u8,
    pub muted: bool,
}

type Follower = Box<dyn Fn(Sound) -> bool>;
type Hearer = Box<dyn Fn(Option<&Microphone>) -> bool>;

thread_local! {
    static NOW: Cell<Option<Sound>> = const { Cell::new(None) };
    static FOLLOWERS: RefCell<Vec<Follower>> = const { RefCell::new(Vec::new()) };
    static LISTENS: RefCell<Option<Microphone>> = const { RefCell::new(None) };
    static HEARERS: RefCell<Vec<Hearer>> = const { RefCell::new(Vec::new()) };
}

/// Calls the function now and whenever the volume changes, for as long as it returns true.
pub fn follow(call: impl Fn(Sound) -> bool + 'static) {
    if NOW.get().is_none_or(&call) {
        FOLLOWERS.with_borrow_mut(|all| all.push(Box::new(call)));
    }
}

fn tell_followers(sound: Sound) {
    NOW.set(Some(sound));
    // A follower may add another one.
    let mut all = FOLLOWERS.take();
    all.retain(|call| call(sound));
    FOLLOWERS.with_borrow_mut(|new| {
        all.append(new);
        *new = all;
    });
}

/// The same for the microphone: whether it is off, and who listens. None: there is none
pub fn follow_microphone(call: impl Fn(Option<&Microphone>) -> bool + 'static) {
    if LISTENS.with_borrow(|now| call(now.as_ref())) {
        HEARERS.with_borrow_mut(|all| all.push(Box::new(call)));
    }
}

fn tell_hearers(now: Option<Microphone>) {
    let mut all = HEARERS.take();
    all.retain(|call| call(now.as_ref()));
    HEARERS.with_borrow_mut(|new| {
        all.append(new);
        *new = all;
    });
    LISTENS.set(now);
}

/// The icon for it in the taskbar
pub fn symbol(sound: Sound) -> &'static str {
    match sound {
        Sound { muted: true, .. } | Sound { percent: 0, .. } => "audio-volume-muted-symbolic",
        Sound { percent: ..34, .. } => "audio-volume-low-symbolic",
        Sound { percent: ..67, .. } => "audio-volume-medium-symbolic",
        _ => "audio-volume-high-symbolic",
    }
}

fn mark(sound: Sound) -> &'static str {
    if sound.muted {
        "🔇"
    } else if sound.percent < 34 {
        "🔈"
    } else if sound.percent < 67 {
        "🔉"
    } else {
        "🔊"
    }
}

struct Volume {
    me: Weak<Volume>,
    window: Object,
    card: Object,
    icon: Object,
    title: Object,
    percent: Object,
    meter: Object,
    /// Which showing this is, so an older timer does not hide a newer one
    generation: Cell<u64>,
}

thread_local! {
    static STYLE: Style = {
        let style = Style::new(900); // above the theme, so the card stays dark on a light wallpaper
        style.load(include_str!("volume.css"));
        style
    };
    static KEPT: RefCell<Option<Rc<Volume>>> = const { RefCell::new(None) };
}

impl Screen for Volume {
    fn me(&self) -> &Weak<Volume> {
        &self.me
    }
}

impl Volume {
    fn open() -> Rc<Volume> {
        STYLE.with(|_| ());
        let volume = Rc::new_cyclic(|me| Volume {
            me: me.clone(),
            window: gtk::osd_window("Volume", "ashlar-volume").class("vol-osd"),
            card: gtk::column(8).class("vol-card").size(300, -1),
            icon: gtk::label("🔊").class("vol-icon").valign(gtk::Align::Center),
            title: gtk::label("Volume").class("vol-title").left(),
            percent: gtk::label("0%").class("vol-percent").valign(gtk::Align::Center),
            meter: gtk::meter(),
            generation: Cell::new(0),
        });
        let words = gtk::column(4).hexpand().with(&volume.title).with(&volume.meter);
        let row = gtk::row(12).with(&volume.icon).with(&words).with(&volume.percent);
        volume.card.clone().with(&row);
        volume.window.set_child(&volume.card);
        volume.window.show(false);
        volume
    }

    fn show_sound(&self, sound: Sound) {
        self.show_level(mark(sound), if sound.muted { "Muted" } else { "Volume" }, sound);
    }

    fn show_level(&self, icon: &str, title: &str, Sound { percent, muted }: Sound) {
        self.icon.set_text(icon);
        self.title.set_text(title);
        self.percent.set_text(&format!("{percent}%"));
        self.meter.set_meter(f64::from(percent) / 100.0);
        self.card.set_class("muted", muted);
        self.window.show(true);
        self.window.present();
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        self.later(HIDE_AFTER_MS, move |volume| {
            if volume.generation.get() == generation {
                volume.window.show(false);
            }
        });
    }
}

/// Starts the indicator. It stays for as long as the shell does.
pub fn start() -> std::io::Result<()> {
    let volume = Volume::open();
    let me = Rc::downgrade(&volume);
    let updates = gtk::line(move |update| {
        let (sound, changed) = match update {
            Update::Sound(sound, changed) => (sound, changed),
            Update::Microphone(now) => {
                tell_hearers(now);
                return true;
            }
        };
        tell_followers(sound);
        if let Some(volume) = me.upgrade().filter(|_| changed) {
            volume.show_sound(sound);
        }
        true
    })?;
    std::thread::spawn(move || watch(updates));
    KEPT.with(|kept| kept.replace(Some(volume)));
    Ok(())
}

/// Shows how bright the screen is now, in percent.
pub fn show_brightness(percent: &str) -> String {
    let Ok(percent) = percent.parse::<u8>() else { return "err percent".into() };
    let Some(card) = KEPT.with(|kept| kept.borrow().clone()) else { return "err no-screen".into() };
    card.show_level("☀", "Brightness", Sound { percent: percent.min(100), muted: false });
    "ok brightness".into()
}

/// The keys for a call
pub fn show_microphone(on: bool) -> String {
    let Some(card) = KEPT.with(|kept| kept.borrow().clone()) else { return "err no-screen".into() };
    let level = Sound { percent: if on { 100 } else { 0 }, muted: !on };
    card.show_level("🎤", if on { "Microphone on" } else { "Microphone off" }, level);
    card.percent.set_text(if on { "On" } else { "Off" });
    "ok microphone".into()
}

fn read_sound() -> Option<Sound> {
    level_of(Kind::Output).map(|now| Sound { percent: now.percent.round() as u8, muted: now.muted })
}

/// Sends `now` when it is not the first reading and not the same as the last one.
fn changed(last: &mut Option<Sound>, now: Sound) -> bool {
    match last.replace(now) {
        Some(before) => before != now,
        None => false,
    }
}

enum Update {
    /// And whether it is to be shown in the card. Otherwise it is only for those who follow it.
    Sound(Sound, bool),
    Microphone(Option<Microphone>),
}

fn tell(updates: &gtk::Line<Update>, last: &mut Option<Sound>) {
    let first = last.is_none();
    if let Some(now) = read_sound()
        && (changed(last, now) || first)
    {
        updates.send(Update::Sound(now, !first));
    }
}

fn watch(updates: gtk::Line<Update>) {
    let mut last = None;
    tell(&updates, &mut last);
    updates.send(Update::Microphone(microphone()));
    loop {
        let Some((mut program, output)) = subscribe() else {
            // No way to be told, so look every so often instead.
            loop {
                std::thread::sleep(Duration::from_millis(200));
                tell(&updates, &mut last);
            }
        };
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            // Also "source-output": an app that begins or ends to listen
            if line.contains(" on source") || line.contains(" on server") {
                updates.send(Update::Microphone(microphone()));
            }
            // "sink-input" is an app playing, not the speaker level. A space keeps those out.
            if line.contains(" on sink ") || line.contains(" on server") {
                tell(&updates, &mut last);
            }
        }
        // The sound service is not there (yet), or starts again. Ended programs stay in the list until they are asked for.
        let _ = program.kill();
        let _ = program.wait();
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::{Sound, changed, symbol};

    #[test]
    fn the_icon_shows_how_loud_it_is() {
        let icon = |percent, muted| symbol(Sound { percent, muted });
        assert_eq!(icon(60, true), icon(0, false));
        assert_eq!([icon(5, false), icon(50, false), icon(100, false)], ["audio-volume-low-symbolic", "audio-volume-medium-symbolic", "audio-volume-high-symbolic"]);
    }

    #[test]
    fn the_first_reading_is_not_a_change() {
        let mut last = None;
        assert!(!changed(&mut last, Sound { percent: 60, muted: false }));
        assert!(!changed(&mut last, Sound { percent: 60, muted: false }));
        assert!(changed(&mut last, Sound { percent: 65, muted: false }));
        assert!(changed(&mut last, Sound { percent: 65, muted: true }));
    }
}
