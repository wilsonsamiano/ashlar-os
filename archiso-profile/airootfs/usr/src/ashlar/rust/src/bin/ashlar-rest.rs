//! ashlar-rest — turns the screen off, locks and puts the tablet to sleep when its cover closes or nobody uses it
//!
//! What it does when is decided in ../rest.rs, and chosen in Settings → Battery. The desktop tells how long nobody has
//! used the tablet (ext-idle-notify-v1), and leaves out the time in which a video is playing. Ends with the desktop.

use ashlar_native::rest::{Act, Plan, Rest};
use ashlar_native::wayland::{Connection, DISPLAY, REGISTRY, numbers, reader};
use ashlar_native::{POLL_GONE, PollFd, backlight, power, running, runtime_dir, output, screen_locked, settings, spawn, tablet, wait_for};
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime};

const IDLE: &str = "ext_idle_notifier_v1";
/// How often it looks whether something else was chosen, or the charger is there
const LOOK_MS: i32 = 5000;
/// The lock screen needs a moment before the tablet may sleep. Until then the screen is black.
const LOCK_TIME: Duration = Duration::from_secs(2);
/// Closed and awake for this long, it goes back to sleep.
const AGAIN: Duration = Duration::from_secs(20);
const MUSIC_MS: u32 = 60_000;

#[repr(C)]
struct Time {
    seconds: i64,
    nanos: i64,
}

unsafe extern "C" {
    fn clock_gettime(clock: i32, time: *mut Time) -> i32;
}

/// How many seconds the tablet has slept since it started: one of these clocks stands still meanwhile.
fn slept() -> f64 {
    let read = |clock: i32| {
        let mut time = Time { seconds: 0, nanos: 0 };
        // SAFETY: the struct has the layout of timespec on 64 bits.
        unsafe { clock_gettime(clock, &mut time) };
        time.seconds as f64 + time.nanos as f64 / 1e9
    };
    read(7) - read(1) // CLOCK_BOOTTIME, CLOCK_MONOTONIC
}

/// Music goes on with the screen off, so then it must not sleep by itself.
fn is_playing() -> bool {
    let folders = |path: &std::path::Path| fs::read_dir(path).into_iter().flatten().flatten().map(|entry| entry.path());
    let named = |path: &std::path::PathBuf, start: &str, end: &str| {
        path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(start) && name.to_string_lossy().ends_with(end))
    };
    let cards = folders("/proc/asound".as_ref()).filter(|card| named(card, "card", ""));
    let outputs = cards.flat_map(|card| folders(&card).filter(|part| named(part, "pcm", "p")).collect::<Vec<_>>());
    let mut streams = outputs.flat_map(|output| folders(&output).collect::<Vec<_>>());
    streams.any(|stream| fs::read_to_string(stream.join("status")).is_ok_and(|status| status.contains("RUNNING")))
}

/// By "Screen Off", or while it is locked by the backlight alone
fn is_dark() -> bool {
    running(backlight::PID_FILE).is_some() || backlight::is_off()
}

/// The questions to the desktop how long nobody has used it
struct Unused {
    desktop: Connection,
    notifier: u32,
    seat: u32,
    dark: Option<u32>,
    sleep: Option<u32>,
}

impl Unused {
    fn open() -> Option<Unused> {
        let mut desktop = Connection::open()?;
        let listed = desktop.new_id();
        desktop.send(DISPLAY, 0, &numbers(&[listed]));
        let (mut notifier, mut seat) = (None, None);
        loop {
            for (object, event, content) in desktop.receive()? {
                if object == listed {
                    return Some(Unused { notifier: notifier?, seat: seat?, desktop, dark: None, sleep: None });
                }
                if object == REGISTRY && event == 0 {
                    let mut content = reader(&content);
                    let (name, interface) = (content.number()?, content.text()?);
                    match interface.as_str() {
                        IDLE => notifier = Some(desktop.bind(name, IDLE, 1)),
                        "wl_seat" if seat.is_none() => seat = Some(desktop.bind(name, "wl_seat", 1)),
                        _ => {}
                    }
                }
            }
        }
    }

    fn ask(&mut self, ms: Option<u32>, before: Option<u32>) -> Option<u32> {
        if let Some(before) = before {
            self.desktop.send(before, 0, &[]);
        }
        let id = ms.map(|_| self.desktop.new_id())?;
        self.desktop.send(self.notifier, 1, &numbers(&[id, ms?, self.seat]));
        Some(id)
    }

    fn follow(&mut self, plan: &Plan) {
        let ms = |minutes: Option<u32>| minutes.map(|minutes| minutes * minute_ms());
        self.dark = self.ask(ms(plan.dark_after), self.dark);
        self.sleep = self.ask(ms(plan.sleep_after), self.sleep);
    }
}

/// Shorter in tests
fn minute_ms() -> u32 {
    std::env::var("ASHLAR_REST_MINUTE").ok().and_then(|ms| ms.parse().ok()).unwrap_or(60_000)
}

fn cover() -> Option<File> {
    // A pretend one in tests
    let path = std::env::var_os("ASHLAR_REST_COVER").map(Into::into).or_else(tablet::lid_switch)?;
    tablet::open_event(&path).ok()
}

struct Program {
    rest: Rest,
    plugged_in: bool,
    /// When to send it to sleep, once it is locked
    sleeps_at: Option<Instant>,
}

impl Program {
    fn new(closed: bool) -> Program {
        let plugged_in = power::plugged_in();
        Program { rest: Rest::new(Plan::of(&settings::load(), plugged_in), closed), plugged_in, sleeps_at: None }
    }

    /// Something else was chosen, or the charger came or went.
    fn look(&mut self, unused: &mut Unused) {
        self.plugged_in = power::plugged_in();
        let plan = Plan::of(&settings::load(), self.plugged_in);
        // Asking again starts the time anew, so not for every other setting that was saved.
        if plan != self.rest.plan {
            unused.follow(&plan);
        }
        let acts = self.rest.change(plan);
        self.act(acts);
    }

    fn act(&mut self, acts: Vec<Act>) {
        let locks = acts.contains(&Act::Lock) && !screen_locked();
        for act in acts {
            match act {
                // Also before it sleeps: the power button wakes it, and also brings back a black screen.
                // It waits until the screen is black, so that nothing is seen when it locks.
                Act::Dark if !is_dark() => drop(output(5, &["/usr/local/bin/ashlar-blackout", "on"])),
                Act::Light => {
                    self.sleeps_at = None;
                    // A screen that is on keeps its brightness.
                    if is_dark() {
                        output(5, &["/usr/local/bin/ashlar-blackout", "wake"]);
                    }
                }
                Act::Lock if locks => spawn(&["/usr/local/bin/ashlar-lock"]),
                Act::Sleep => self.sleeps_at = Some(Instant::now() + if locks { LOCK_TIME } else { Duration::from_millis(500) }),
                Act::Dark | Act::Lock => {}
            }
        }
    }
}

fn changed() -> Option<SystemTime> {
    fs::metadata(settings::file()).and_then(|about| about.modified()).ok()
}

/// None when the desktop is gone
fn run() -> Option<()> {
    let mut unused = Unused::open()?;
    let mut switch = cover();
    let closed = switch.as_ref().is_some_and(|file| tablet::is_closed(file));
    let mut program = Program::new(closed);
    unused.follow(&program.rest.plan);
    let mut situation = None;
    let (mut read, mut slept_before, mut looked) = (changed(), slept(), Instant::now());
    loop {
        let wait = program.sleeps_at.map_or(LOOK_MS, |at| at.saturating_duration_since(Instant::now()).as_millis().min(LOOK_MS as u128) as i32);
        let mut files = vec![PollFd::readable(unused.desktop.as_raw_fd())];
        files.extend(switch.as_ref().map(|file| PollFd::readable(file.as_raw_fd())));
        wait_for(&mut files, wait);

        if files[0].revents != 0 {
            for (object, event, _) in unused.desktop.receive()? {
                if Some(object) == unused.dark || Some(object) == unused.sleep {
                    let acts = match event {
                        0 if Some(object) == unused.dark => program.rest.unused_for_dark(is_dark()),
                        0 if is_playing() => {
                            unused.sleep = unused.ask(Some(MUSIC_MS), unused.sleep);
                            vec![]
                        }
                        0 => program.rest.unused_for_sleep(is_dark()),
                        _ => program.rest.used(),
                    };
                    program.act(acts);
                }
            }
        }
        if let (Some(file), Some(poll)) = (switch.as_mut(), files.get(1)) {
            if poll.revents & POLL_GONE != 0 {
                switch = None;
            } else if poll.revents != 0 {
                let _ = file.read(&mut [0; 24 * 32]);
            }
        }
        // Asked and not only heard: while it sleeps, a change can get lost.
        if let Some(file) = &switch {
            let acts = program.rest.cover(tablet::is_closed(file));
            program.act(acts);
        }

        let slept_now = slept();
        if slept_now - slept_before > 1.0 {
            let acts = program.rest.woke();
            program.act(acts);
            // Back to sleep, but not at once: somebody may be about to open it.
            program.sleeps_at = program.sleeps_at.map(|_| Instant::now() + AGAIN);
            slept_before = slept_now;
        }
        if program.sleeps_at.is_some_and(|at| at <= Instant::now()) {
            program.sleeps_at = None;
            slept_before = slept();
            spawn(&["systemctl", "suspend"]);
        }
        if looked.elapsed() >= Duration::from_millis(LOOK_MS as u64 - 100) {
            looked = Instant::now();
            switch = switch.or_else(cover);
            // Plugged in Performance, unplugged Balanced, and Battery Saver from 30 % on. udev starts the same, but not every
            // battery tells the kernel when it has less, and a charger may come or go during sleep. A mode that was chosen
            // by hand stays: the script only does something when one of the three begins.
            let now = Some(power::situation());
            if now != situation {
                situation = now;
                spawn(&["sudo", "-n", "/usr/local/sbin/ashlar-power", "auto"]);
            }
            // The charger has no message for programs like this one, and the file is only read when it is new.
            let new = changed();
            if new != read || power::plugged_in() != program.plugged_in {
                read = new;
                program.look(&mut unused);
            }
        }
    }
}

fn main() -> ExitCode {
    let _ = fs::write(runtime_dir().join("ashlar-rest.pid"), std::process::id().to_string());
    run();
    ExitCode::SUCCESS
}
