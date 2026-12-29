//! The volume indicator: a small card at the top of the screen while the sound is being turned up or down.
//! The brightness keys show the same card (`ashlar-ctl brightness up`). Other changes of the brightness do not, as the
//! light sensor makes them all the time.
//!
//! It watches the speakers themselves, so the volume keys, the side rail, Settings and a voice command all show it.
//! The first reading is only remembered, so opening the shell does not flash the card.

use crate::gtk::{self, Object, Screen, Style};
use ashlar_native::output;
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// How long the card stays after the last change
const HIDE_AFTER_MS: u32 = 1400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sound {
    pub percent: u8,
    pub muted: bool,
}

/// What `wpctl get-volume` prints: "Volume: 0.55 [MUTED]"
pub fn sound(printed: &str) -> Option<Sound> {
    let percent = ashlar_native::volume(printed)?.round().clamp(0.0, 100.0) as u8;
    let muted = printed.split_whitespace().any(|word| word.eq_ignore_ascii_case("[MUTED]"));
    Some(Sound { percent, muted })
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
    let updates = gtk::line(move |sound| {
        if let Some(volume) = me.upgrade() {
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

fn read_sound() -> Option<Sound> {
    sound(&output(2, &["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"]).1)
}

/// Sends `now` when it is not the first reading and not the same as the last one.
fn changed(last: &mut Option<Sound>, now: Sound) -> bool {
    match last.replace(now) {
        Some(before) => before != now,
        None => false,
    }
}

fn tell(updates: &gtk::Line<Sound>, last: &mut Option<Sound>) {
    if let Some(now) = read_sound()
        && changed(last, now)
    {
        updates.send(now);
    }
}

fn watch(updates: gtk::Line<Sound>) {
    let mut last = None;
    tell(&updates, &mut last);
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
            // "sink-input" is an app playing, not the speaker level. A space keeps those out.
            if line.contains(" on sink ") {
                tell(&updates, &mut last);
            }
        }
        // The sound service is not there (yet), or starts again. Ended programs stay in the list until they are asked for.
        let _ = program.kill();
        let _ = program.wait();
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Lines from `pactl subscribe`, as they are printed. None when that cannot be started.
fn subscribe() -> Option<(Child, ChildStdout)> {
    let mut command = Command::new("stdbuf");
    // A pipe would otherwise hold the lines back until a whole block was full.
    command.args(["-oL", "pactl", "subscribe"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    // SAFETY: this runs in the child, before pactl. PR_SET_PDEATHSIG (1) ends it when the shell ends,
    // and that request is kept across exec.
    unsafe {
        command.pre_exec(|| {
            unsafe extern "C" {
                fn prctl(option: i32, signal: u64) -> i32;
            }
            prctl(1, 15);
            Ok(())
        });
    }
    let mut program = command.spawn().ok()?;
    let output = program.stdout.take()?;
    Some((program, output))
}

#[cfg(test)]
mod tests {
    use super::{Sound, changed, sound};

    #[test]
    fn reads_what_wpctl_prints() {
        assert_eq!(sound("Volume: 0.55 [MUTED]"), Some(Sound { percent: 55, muted: true }));
        assert_eq!(sound("Volume: 1.40\n"), Some(Sound { percent: 100, muted: false }));
        assert_eq!(sound("Volume: 0.00"), Some(Sound { percent: 0, muted: false }));
        assert_eq!(sound("Volume: 0.60"), Some(Sound { percent: 60, muted: false }));
        assert_eq!((sound(""), sound("nope")), (None, None));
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
